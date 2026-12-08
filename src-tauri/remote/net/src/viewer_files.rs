//! 뷰어 net 의 파일 쪽(DOCS/remote-file-transfer-design.md §7): GUI 가 보낸 파일 요청을 호스트로 나르고, 받기 · 보내기를 이 PC 의
//! 디스크와 잇는다.
//!
//! 호스트는 믿지 않는다. 로컬 경로는 GUI 가 완성한 `local_path` 만 쓴다 — 호스트가 준 글자로 이 PC 의 경로를 만들지 않는다(FT3).
//! 호스트의 응답에는 상한을 건다: 프레임 256KiB · 한 페이지 1000개 · 255바이트를 넘는 이름은 버림 · 30초 안에 답이 없으면 오류 ·
//! 받기는 머리에 적은 `size` 를 넘는 바이트가 오면 끊는다. 진행 통지는 전송 하나당 초당 10건으로 줄인다(FT6).

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use gpv_remote_core::file_paths::{FILE_NAME_MAX_BYTES, HOST_FILE_PATH_MAX_BYTES};
use gpv_remote_core::file_wire::{
    FileDownloadHead, FileRpcOk, FileRpcOp, FileRpcReply, FileRpcRequest, FileRpcResponse, FileStreamOpen, FileUploadReply, FileWireError, FileWireErrorCode, FileZipFrame, FILE_LIST_PAGE_MAX_ENTRIES,
    FILE_RPC_FRAME_MAX_BYTES, FILE_RPC_REPLY_TIMEOUT_MS, FILE_STREAM_HEAD_MAX_BYTES, FILE_TRANSFER_IDLE_TIMEOUT_MS, FILE_TRANSFER_PROGRESS_PER_SECOND_MAX,
};
use gpv_remote_core::local_frame::{FileTransferResult, ViewerNetToGuiMessage};
use gpv_remote_core::peer_text::{sanitize_peer_text, PEER_TEXT_MAX_CHARS};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::de::DeserializeOwned;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::file_transfer_io::{copy_exact_file_bytes, file_mtime_ms, file_unix_mode, file_wire_error_of_io, FilePartWriter, FileSendStreamGuard};
use crate::remote_frame_io::{read_wire_message_within, write_wire_message_within};
use crate::viewer::ViewerGuiSink;

const VIEWER_FILE_RPC_QUEUE: usize = 64;

/// 응답이 요청의 종류와 같은 모양이어야 GUI 로 넘긴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewerFileRpcExpect {
    Info,
    Roots,
    List,
    Stat,
    Done,
}

impl ViewerFileRpcExpect {
    fn of(op: &FileRpcOp) -> Option<Self> {
        match op {
            FileRpcOp::Info => Some(Self::Info),
            FileRpcOp::Roots => Some(Self::Roots),
            FileRpcOp::List { .. } => Some(Self::List),
            FileRpcOp::Stat { .. } => Some(Self::Stat),
            FileRpcOp::Mkdir { .. } | FileRpcOp::Rename { .. } | FileRpcOp::Trash { .. } => Some(Self::Done),
            FileRpcOp::Unknown => None,
        }
    }
}

fn viewer_file_error(code: FileWireErrorCode, message: &str) -> FileWireError {
    FileWireError::new(code, message)
}

/// 호스트가 고른 문구는 제어 · 양방향 제어 문자를 지우고 잘라서 넘긴다(본 설계서 §8.3).
fn viewer_file_error_cleaned(error: FileWireError) -> FileWireError {
    FileWireError { code: error.code, message: sanitize_peer_text(&error.message, PEER_TEXT_MAX_CHARS) }
}

/// 호스트가 준 경로 글자(홈 · 루트 · 커서)가 GUI 로 넘겨도 되는 모양인가 — 상한 안 · 제어 문자 없음.
fn viewer_file_host_path_text_is_sane(text: &str) -> bool {
    !text.is_empty() && text.len() <= HOST_FILE_PATH_MAX_BYTES && !text.chars().any(char::is_control)
}

/// 악성 호스트 기준의 상한을 건 응답. 모양이 요청과 다르면 오류로 바꾼다.
fn viewer_file_rpc_reply_checked(expect: ViewerFileRpcExpect, reply: FileRpcReply) -> FileRpcReply {
    let wrong_shape = || FileRpcReply::Err(viewer_file_error(FileWireErrorCode::Io, "the host answered a file request with a reply of the wrong kind"));
    let ok = match reply {
        FileRpcReply::Err(e) => return FileRpcReply::Err(viewer_file_error_cleaned(e)),
        FileRpcReply::Ok(ok) => ok,
    };
    match (expect, ok) {
        (ViewerFileRpcExpect::Info, FileRpcOk::Info { path_style, home }) if viewer_file_host_path_text_is_sane(&home) => FileRpcReply::Ok(FileRpcOk::Info { path_style, home }),
        (ViewerFileRpcExpect::Roots, FileRpcOk::Roots { roots }) => {
            FileRpcReply::Ok(FileRpcOk::Roots { roots: roots.into_iter().filter(|root| viewer_file_host_path_text_is_sane(root)).take(FILE_LIST_PAGE_MAX_ENTRIES).collect() })
        }
        (ViewerFileRpcExpect::List, FileRpcOk::List { mut entries, next }) => {
            if next.as_deref().is_some_and(|next| !viewer_file_host_path_text_is_sane(next)) {
                return wrong_shape();
            }
            entries.retain(|entry| !entry.name.is_empty() && entry.name.len() <= FILE_NAME_MAX_BYTES);
            entries.truncate(FILE_LIST_PAGE_MAX_ENTRIES);
            FileRpcReply::Ok(FileRpcOk::List { entries, next })
        }
        (ViewerFileRpcExpect::Stat, stat @ FileRpcOk::Stat { .. }) => FileRpcReply::Ok(stat),
        (ViewerFileRpcExpect::Done, FileRpcOk::Done {}) => FileRpcReply::Ok(FileRpcOk::Done {}),
        _ => wrong_shape(),
    }
}

/// 진행 통지를 전송 하나당 초당 `FILE_TRANSFER_PROGRESS_PER_SECOND_MAX` 건 이하로 — 첫 통지는 곧바로.
#[derive(Debug, Default)]
struct ViewerFileProgressPace {
    last_sent: Option<tokio::time::Instant>,
}

impl ViewerFileProgressPace {
    fn due(&mut self, now: tokio::time::Instant) -> bool {
        let interval = Duration::from_millis(1_000 / u64::from(FILE_TRANSFER_PROGRESS_PER_SECOND_MAX));
        let due = self.last_sent.is_none_or(|last| now.duration_since(last) >= interval);
        if due {
            self.last_sent = Some(now);
        }
        due
    }
}

/// 호스트에 파일 스트림 하나를 연다. 호스트가 한도를 올려 주지 않으면 열기가 끝나지 않는다 — 기한을 건다.
async fn viewer_file_open_stream(conn: &Connection) -> Result<(SendStream, RecvStream), FileWireError> {
    match tokio::time::timeout(Duration::from_millis(FILE_RPC_REPLY_TIMEOUT_MS), conn.open_bi()).await {
        Ok(Ok(opened)) => Ok(opened),
        Ok(Err(e)) => Err(viewer_file_error(FileWireErrorCode::Io, &format!("a file stream to the host could not be opened: {e}"))),
        Err(_) => Err(viewer_file_error(FileWireErrorCode::Io, "the host did not let a file stream open")),
    }
}

fn viewer_file_link_error(e: &io::Error) -> FileWireError {
    viewer_file_error(FileWireErrorCode::Io, &format!("the file stream to the host broke: {e}"))
}

async fn viewer_file_read_head<T: DeserializeOwned>(recv: &mut RecvStream) -> Result<T, FileWireError> {
    match tokio::time::timeout(Duration::from_millis(FILE_TRANSFER_IDLE_TIMEOUT_MS), read_wire_message_within::<_, T>(recv, FILE_STREAM_HEAD_MAX_BYTES)).await {
        Ok(Ok(Some(head))) => Ok(head),
        Ok(Ok(None)) => Err(viewer_file_error(FileWireErrorCode::Io, "the host closed the file stream without an answer")),
        Ok(Err(e)) => Err(viewer_file_link_error(&e)),
        Err(_) => Err(viewer_file_error(FileWireErrorCode::Io, "the host did not answer the file transfer")),
    }
}

/// RPC 스트림 하나. 읽기는 따로 도는 태스크가 프레임 단위로 채널에 옮긴다 — select 안에서 프레임을 반쯤 읽다 버리지 않게.
struct ViewerFileRpcLink {
    send: FileSendStreamGuard,
    responses: mpsc::Receiver<io::Result<FileRpcResponse>>,
    reader: JoinHandle<()>,
}

impl Drop for ViewerFileRpcLink {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

async fn viewer_file_rpc_link_open(conn: &Connection) -> Result<ViewerFileRpcLink, FileWireError> {
    let (send, mut recv) = viewer_file_open_stream(conn).await?;
    let mut send = FileSendStreamGuard::new(send);
    write_wire_message_within(send.stream(), &FileStreamOpen::Rpc, FILE_STREAM_HEAD_MAX_BYTES).await.map_err(|e| viewer_file_link_error(&e))?;
    let (responses_tx, responses) = mpsc::channel(VIEWER_FILE_RPC_QUEUE);
    let reader = tokio::spawn(async move {
        loop {
            let read = read_wire_message_within::<_, FileRpcResponse>(&mut recv, FILE_RPC_FRAME_MAX_BYTES).await;
            let last = !matches!(read, Ok(Some(_)));
            let Some(read) = read.transpose() else { break };
            if responses_tx.send(read).await.is_err() || last {
                break;
            }
        }
    });
    Ok(ViewerFileRpcLink { send, responses, reader })
}

/// 열린 링크의 다음 응답. 링크가 없으면 끝나지 않는다. None = 스트림이 끝났다.
async fn viewer_file_rpc_next_response(link: &mut Option<ViewerFileRpcLink>) -> Option<io::Result<FileRpcResponse>> {
    match link {
        Some(link) => link.responses.recv().await,
        None => std::future::pending().await,
    }
}

async fn viewer_file_rpc_reply(sink: &ViewerGuiSink, id: u32, reply: FileRpcReply) {
    // GUI 가 떠났으면 세션 루프가 곧 본다 — 여기서는 보낼 곳이 없을 뿐이다
    let _gui_gone = sink.message(&ViewerNetToGuiMessage::FileRpcReply { id, reply }).await;
}

async fn viewer_file_rpc_fail_all(sink: &ViewerGuiSink, pending: &mut VecDeque<(u32, ViewerFileRpcExpect, tokio::time::Instant)>, error: &FileWireError) {
    while let Some((id, _, _)) = pending.pop_front() {
        viewer_file_rpc_reply(sink, id, FileRpcReply::Err(error.clone())).await;
    }
}

/// RPC 요청을 순서대로 보내고 순서대로 받는다(호스트도 순서대로 답한다). 스트림이 깨지거나 30초 안에 답이 없으면 기다리던 요청을
/// 전부 오류로 끝내고 링크를 버린다 — 다음 요청이 새로 연다.
async fn run_viewer_file_rpc(conn: Connection, sink: ViewerGuiSink, mut requests: mpsc::Receiver<(FileRpcRequest, ViewerFileRpcExpect)>) {
    let mut link: Option<ViewerFileRpcLink> = None;
    let mut pending: VecDeque<(u32, ViewerFileRpcExpect, tokio::time::Instant)> = VecDeque::new();
    let reply_wait = Duration::from_millis(FILE_RPC_REPLY_TIMEOUT_MS);
    loop {
        // 기다리는 것이 없으면 쓰이지 않는 기한이다(branch 가 꺼져 있어도 식은 평가된다)
        let deadline = pending.front().map_or_else(|| tokio::time::Instant::now() + reply_wait, |(_, _, sent)| *sent + reply_wait);
        tokio::select! {
            request = requests.recv() => {
                let Some((request, expect)) = request else { break };
                if link.is_none() {
                    match viewer_file_rpc_link_open(&conn).await {
                        Ok(opened) => link = Some(opened),
                        Err(e) => {
                            viewer_file_rpc_reply(&sink, request.id, FileRpcReply::Err(e)).await;
                            continue;
                        }
                    }
                }
                let Some(open) = link.as_mut() else { continue };
                match write_wire_message_within(open.send.stream(), &request, FILE_RPC_FRAME_MAX_BYTES).await {
                    Ok(()) => pending.push_back((request.id, expect, tokio::time::Instant::now())),
                    Err(e) => {
                        let error = viewer_file_link_error(&e);
                        link = None;
                        viewer_file_rpc_fail_all(&sink, &mut pending, &error).await;
                        viewer_file_rpc_reply(&sink, request.id, FileRpcReply::Err(error)).await;
                    }
                }
            }
            response = viewer_file_rpc_next_response(&mut link) => match response {
                Some(Ok(response)) => match pending.front() {
                    Some((id, expect, _)) if *id == response.id => {
                        let (id, expect) = (*id, *expect);
                        pending.pop_front();
                        viewer_file_rpc_reply(&sink, id, viewer_file_rpc_reply_checked(expect, response.reply)).await;
                    }
                    // 청하지 않은 답 · 순서가 어긋난 답 — 이 링크의 답은 더 믿지 않는다
                    _ => {
                        eprintln!("remote-net: host answered a file request out of order, the file RPC stream is dropped");
                        link = None;
                        viewer_file_rpc_fail_all(&sink, &mut pending, &viewer_file_error(FileWireErrorCode::Io, "the host answered file requests out of order")).await;
                    }
                },
                Some(Err(e)) => {
                    link = None;
                    viewer_file_rpc_fail_all(&sink, &mut pending, &viewer_file_link_error(&e)).await;
                }
                None => {
                    link = None;
                    viewer_file_rpc_fail_all(&sink, &mut pending, &viewer_file_error(FileWireErrorCode::Io, "the host closed the file request stream")).await;
                }
            },
            _ = tokio::time::sleep_until(deadline), if !pending.is_empty() => {
                eprintln!("remote-net: host did not answer a file request within {FILE_RPC_REPLY_TIMEOUT_MS}ms, the file RPC stream is dropped");
                link = None;
                let error = viewer_file_error(FileWireErrorCode::Io, &format!("the host did not answer within {}s", FILE_RPC_REPLY_TIMEOUT_MS / 1000));
                viewer_file_rpc_fail_all(&sink, &mut pending, &error).await;
            }
        }
    }
}

/// 진행 통지 — 버려도 되는 것이라 GUI 대기열이 차 있으면 기다리지 않는다.
fn viewer_file_progress(sink: &ViewerGuiSink, pace: &mut ViewerFileProgressPace, transfer_id: u32, bytes_done: u64) {
    if pace.due(tokio::time::Instant::now()) {
        // 가득 찼으면 다음 통지가 따라잡는다. GUI 가 떠났으면 세션 루프가 본다
        let _offered = sink.offer_message(&ViewerNetToGuiMessage::FileTransferProgress { transfer_id, bytes_done });
    }
}

async fn viewer_file_download(conn: Connection, sink: ViewerGuiSink, transfer_id: u32, remote_path: String, local_path: String, overwrite: bool) -> Result<(), FileWireError> {
    let local = PathBuf::from(local_path);
    if !local.is_absolute() {
        return Err(viewer_file_error(FileWireErrorCode::InvalidPath, "the destination on this computer must be an absolute path"));
    }
    // 호스트에 묻기 전에 — 충돌 질문은 GUI 의 몫이다
    if !overwrite && tokio::fs::symlink_metadata(&local).await.is_ok() {
        return Err(viewer_file_error(FileWireErrorCode::Exists, "an item with that name already exists on this computer"));
    }
    let (send, mut recv) = viewer_file_open_stream(&conn).await?;
    let mut send = FileSendStreamGuard::new(send);
    write_wire_message_within(send.stream(), &FileStreamOpen::Download { path: remote_path }, FILE_STREAM_HEAD_MAX_BYTES).await.map_err(|e| viewer_file_link_error(&e))?;
    // 머리 뒤로 보낼 것이 없다 — 취소는 받는 쪽을 놓아(stop_sending) 알린다
    send.finish();
    let (size, mtime_ms, mode) = match viewer_file_read_head::<FileDownloadHead>(&mut recv).await? {
        FileDownloadHead::Ok { size, mtime_ms, mode } => (size, mtime_ms, mode),
        FileDownloadHead::Err(e) => return Err(e),
    };
    let mut part = FilePartWriter::create(&local).await.map_err(|e| file_wire_error_of_io(&e))?;
    let mut pace = ViewerFileProgressPace::default();
    // 머리의 size 를 넘는 바이트가 오면 실패다 — `.gpv-part` 는 drop 이 지우고, 놓인 수신 스트림이 호스트에 멈춤을 알린다
    copy_exact_file_bytes(&mut recv, part.file(), size, true, |done| viewer_file_progress(&sink, &mut pace, transfer_id, done)).await.map_err(|failure| failure.wire_error())?;
    // 권한 비트는 호스트가 유닉스일 때만 실려 오고, 이 PC 가 유닉스일 때만 적용된다
    part.commit(mtime_ms, mode, overwrite).await
}

struct ViewerFileUpload {
    local_path: String,
    remote_dir: String,
    name: String,
    overwrite: bool,
}

async fn viewer_file_upload(conn: Connection, sink: ViewerGuiSink, transfer_id: u32, upload: ViewerFileUpload) -> Result<(), FileWireError> {
    let mut file = tokio::fs::File::open(&upload.local_path).await.map_err(|e| file_wire_error_of_io(&e))?;
    let meta = file.metadata().await.map_err(|e| file_wire_error_of_io(&e))?;
    if !meta.is_file() {
        return Err(viewer_file_error(FileWireErrorCode::Io, "only files can be sent — folders are walked by the file window"));
    }
    let size = meta.len();
    let (send, mut recv) = viewer_file_open_stream(&conn).await?;
    let mut send = FileSendStreamGuard::new(send);
    let head = FileStreamOpen::Upload { dir: upload.remote_dir, name: upload.name, size, mtime_ms: file_mtime_ms(&meta), mode: file_unix_mode(&meta), overwrite: upload.overwrite };
    write_wire_message_within(send.stream(), &head, FILE_STREAM_HEAD_MAX_BYTES).await.map_err(|e| viewer_file_link_error(&e))?;
    if let FileUploadReply::Err(e) = viewer_file_read_head::<FileUploadReply>(&mut recv).await? {
        return Err(e);
    }
    let mut pace = ViewerFileProgressPace::default();
    // 보내는 도중 이 PC 의 파일이 줄면 실패다 — 끝내지 못한 송신 스트림은 지킴이가 reset 해서 호스트가 `.gpv-part` 를 지운다
    copy_exact_file_bytes(&mut file, send.stream(), size, false, |done| viewer_file_progress(&sink, &mut pace, transfer_id, done)).await.map_err(|failure| failure.wire_error())?;
    send.finish();
    match viewer_file_read_head::<FileUploadReply>(&mut recv).await? {
        FileUploadReply::Ok {} => Ok(()),
        FileUploadReply::Err(e) => Err(e),
    }
}

struct ViewerFileZip {
    remote_dir: String,
    names: Vec<String>,
    zip_name: String,
}

/// 호스트가 자기 디스크에서 묶는 것을 지켜본다 — 바이트는 오가지 않고 진행 프레임만 온다. 취소는 받는 쪽을 놓아 알린다(이 future 가
/// 놓이면 수신 스트림이 stop 된다).
async fn viewer_file_zip(conn: Connection, sink: ViewerGuiSink, transfer_id: u32, zip: ViewerFileZip) -> Result<(), FileWireError> {
    let head = FileStreamOpen::Zip { dir: zip.remote_dir, names: zip.names, zip_name: zip.zip_name };
    // 넘는 머리를 보내면 호스트가 스트림을 reset 해서 "옛 호스트"와 구별되지 않는다 — 열기 전에 거른다
    if gpv_remote_core::wire::encode_wire_frame_within(&head, FILE_STREAM_HEAD_MAX_BYTES).is_err() {
        return Err(viewer_file_error(FileWireErrorCode::TooManyEntries, "too many items are selected to compress at once — select fewer and try again"));
    }
    let (send, mut recv) = viewer_file_open_stream(&conn).await?;
    let mut send = FileSendStreamGuard::new(send);
    write_wire_message_within(send.stream(), &head, FILE_STREAM_HEAD_MAX_BYTES).await.map_err(|e| viewer_file_link_error(&e))?;
    send.finish();
    let mut total: Option<u64> = None;
    let mut first_frame = true;
    let mut pace = ViewerFileProgressPace::default();
    loop {
        let read = tokio::time::timeout(Duration::from_millis(FILE_TRANSFER_IDLE_TIMEOUT_MS), read_wire_message_within::<_, FileZipFrame>(&mut recv, FILE_STREAM_HEAD_MAX_BYTES)).await;
        let frame = match read {
            Ok(Ok(Some(frame))) => frame,
            // 이 스트림 종류를 모르는 호스트는 머리를 받자마자 reset 한다. 취소 직후 다시 청해 호스트가 아직 전송 자리를 쥔 채
            // reset 한 경우도 이 문구로 읽힌다
            Ok(Ok(None) | Err(_)) if first_frame => {
                return Err(viewer_file_error(FileWireErrorCode::Io, "the host did not start compressing — its app may be older than this feature"));
            }
            Ok(Ok(None)) => return Err(viewer_file_error(FileWireErrorCode::Io, "the host closed the zip stream before the zip was finished")),
            Ok(Err(e)) => return Err(viewer_file_link_error(&e)),
            Err(_) => return Err(viewer_file_error(FileWireErrorCode::Io, &format!("the host sent nothing about the zip for {}s", FILE_TRANSFER_IDLE_TIMEOUT_MS / 1000))),
        };
        first_frame = false;
        match frame {
            FileZipFrame::Started { total_bytes } => {
                if total.is_some() {
                    return Err(viewer_file_error(FileWireErrorCode::Io, "the host started the same zip twice"));
                }
                total = Some(total_bytes);
                // GUI 가 떠났으면 세션 루프가 곧 본다
                let _gui_gone = sink.message(&ViewerNetToGuiMessage::FileZipStarted { transfer_id, total_bytes }).await;
            }
            // 호스트를 믿지 않는다 — 알린 합을 넘는 진행은 자르고, 합을 알리기 전(걷는 중)의 것은 넘기지 않는다
            FileZipFrame::Progress { bytes_done } => {
                if let Some(total) = total {
                    viewer_file_progress(&sink, &mut pace, transfer_id, bytes_done.min(total));
                }
            }
            FileZipFrame::Done { .. } => return Ok(()),
            FileZipFrame::Err(e) => return Err(e),
        }
    }
}

/// 전송 하나의 일생: 끝(성공 · 실패) 또는 취소 중 먼저 온 것. 취소면 `work` 가 놓이며 송신 스트림 reset · `.gpv-part` 삭제가 먼저
/// 끝나고, 그 뒤에 GUI 가 끝을 듣는다.
async fn run_viewer_file_transfer(sink: ViewerGuiSink, transfer_id: u32, cancel: oneshot::Receiver<()>, work: impl Future<Output = Result<(), FileWireError>>) {
    let result = tokio::select! {
        done = work => match done {
            Ok(()) => FileTransferResult::Ok,
            Err(e) => FileTransferResult::Err(viewer_file_error_cleaned(e)),
        },
        _ = cancel => FileTransferResult::Cancelled,
    };
    let _gui_gone = sink.message(&ViewerNetToGuiMessage::FileTransferEnded { transfer_id, result }).await;
}

struct ViewerFileTransfer {
    transfer_id: u32,
    cancel: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

/// 세션 하나의 파일 쪽. `allowed` 는 `HelloAck.files` 를 받기 전까지 false 다.
pub(crate) struct ViewerFileSession {
    conn: Connection,
    sink: ViewerGuiSink,
    allowed: bool,
    rpc: Option<(mpsc::Sender<(FileRpcRequest, ViewerFileRpcExpect)>, JoinHandle<()>)>,
    transfer: Option<ViewerFileTransfer>,
}

impl ViewerFileSession {
    pub(crate) fn new(conn: Connection, sink: ViewerGuiSink) -> Self {
        Self { conn, sink, allowed: false, rpc: None, transfer: None }
    }

    pub(crate) fn set_allowed(&mut self, allowed: bool) {
        self.allowed = allowed;
    }

    fn not_allowed() -> FileWireError {
        viewer_file_error(FileWireErrorCode::FilesNotAllowed, "files are not available in this session")
    }

    pub(crate) async fn rpc(&mut self, id: u32, op: FileRpcOp) {
        if !self.allowed {
            return viewer_file_rpc_reply(&self.sink, id, FileRpcReply::Err(Self::not_allowed())).await;
        }
        let Some(expect) = ViewerFileRpcExpect::of(&op) else {
            return viewer_file_rpc_reply(&self.sink, id, FileRpcReply::Err(viewer_file_error(FileWireErrorCode::Io, "unknown file operation"))).await;
        };
        if self.rpc.as_ref().is_none_or(|(requests, _)| requests.is_closed()) {
            let (requests, requests_rx) = mpsc::channel(VIEWER_FILE_RPC_QUEUE);
            self.rpc = Some((requests, tokio::spawn(run_viewer_file_rpc(self.conn.clone(), self.sink.clone(), requests_rx))));
        }
        let Some((requests, _)) = &self.rpc else { return };
        if requests.send((FileRpcRequest { id, op }, expect)).await.is_err() {
            viewer_file_rpc_reply(&self.sink, id, FileRpcReply::Err(viewer_file_error(FileWireErrorCode::Io, "the file request link stopped"))).await;
        }
    }

    /// 지금 새 전송을 시작할 수 없는 이유.
    fn transfer_refusal(&self) -> Option<FileWireError> {
        if !self.allowed {
            return Some(Self::not_allowed());
        }
        self.transfer.as_ref().filter(|transfer| !transfer.task.is_finished()).map(|_| viewer_file_error(FileWireErrorCode::Io, "another file transfer is in progress"))
    }

    async fn start_transfer(&mut self, transfer_id: u32, work: impl Future<Output = Result<(), FileWireError>> + Send + 'static) {
        if let Some(refusal) = self.transfer_refusal() {
            let _gui_gone = self.sink.message(&ViewerNetToGuiMessage::FileTransferEnded { transfer_id, result: FileTransferResult::Err(refusal) }).await;
            return;
        }
        let (cancel, cancelled) = oneshot::channel();
        let task = tokio::spawn(run_viewer_file_transfer(self.sink.clone(), transfer_id, cancelled, work));
        self.transfer = Some(ViewerFileTransfer { transfer_id, cancel: Some(cancel), task });
    }

    pub(crate) async fn download(&mut self, transfer_id: u32, remote_path: String, local_path: String, overwrite: bool) {
        let work = viewer_file_download(self.conn.clone(), self.sink.clone(), transfer_id, remote_path, local_path, overwrite);
        self.start_transfer(transfer_id, work).await;
    }

    pub(crate) async fn upload(&mut self, transfer_id: u32, local_path: String, remote_dir: String, name: String, overwrite: bool) {
        let work = viewer_file_upload(self.conn.clone(), self.sink.clone(), transfer_id, ViewerFileUpload { local_path, remote_dir, name, overwrite });
        self.start_transfer(transfer_id, work).await;
    }

    /// 묶기도 전송 하나로 센다 — 동시에 하나 · 취소 · 허용 검사가 받기 · 보내기와 같다.
    pub(crate) async fn zip(&mut self, transfer_id: u32, remote_dir: String, names: Vec<String>, zip_name: String) {
        let work = viewer_file_zip(self.conn.clone(), self.sink.clone(), transfer_id, ViewerFileZip { remote_dir, names, zip_name });
        self.start_transfer(transfer_id, work).await;
    }

    pub(crate) fn cancel(&mut self, transfer_id: u32) {
        let Some(transfer) = self.transfer.as_mut().filter(|transfer| transfer.transfer_id == transfer_id) else { return };
        if let Some(cancel) = transfer.cancel.take() {
            // 이미 끝난 전송이면 받을 쪽이 없다 — 그 끝은 GUI 가 이미 들었다
            let _already_ended = cancel.send(());
        }
    }

    /// 세션이 끝났다: 태스크를 중단하고 기다린다 — 놓이는 전송이 송신 스트림을 reset 하고 `.gpv-part` 를 지운다. GUI 에는 전송의 끝을
    /// 따로 알리지 않는다(`State { disconnected }` 가 간다).
    pub(crate) async fn shutdown(&mut self) {
        let rpc = self.rpc.take().map(|(_, task)| task);
        let transfer = self.transfer.take().map(|transfer| transfer.task);
        for task in rpc.into_iter().chain(transfer) {
            task.abort();
            if let Err(e) = task.await {
                if !e.is_cancelled() {
                    eprintln!("remote-net: a file task ended abnormally: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::file_wire::{FilePathStyle, FileWireEntry, FileWireEntryKind};

    fn entry(name: &str) -> FileWireEntry {
        FileWireEntry { name: name.into(), kind: FileWireEntryKind::File, size: 1, mtime_ms: None }
    }

    #[test]
    fn host_replies_are_held_to_the_shape_of_the_request_and_to_the_limits() {
        use ViewerFileRpcExpect as Expect;
        let long_name = "a".repeat(FILE_NAME_MAX_BYTES + 1);
        let mut entries: Vec<FileWireEntry> = (0..FILE_LIST_PAGE_MAX_ENTRIES + 10).map(|index| entry(&format!("f{index}"))).collect();
        entries.insert(3, entry(&long_name));
        entries.insert(4, entry(""));
        let FileRpcReply::Ok(FileRpcOk::List { entries: kept, next }) = viewer_file_rpc_reply_checked(Expect::List, FileRpcReply::Ok(FileRpcOk::List { entries, next: Some("f9".into()) })) else {
            panic!("목록이 통과해야 한다")
        };
        assert_eq!((kept.len(), next.as_deref()), (FILE_LIST_PAGE_MAX_ENTRIES, Some("f9")));
        assert!(kept.iter().all(|entry| !entry.name.is_empty() && entry.name.len() <= FILE_NAME_MAX_BYTES));

        let wrong = |reply: FileRpcReply| matches!(reply, FileRpcReply::Err(FileWireError { code: FileWireErrorCode::Io, .. }));
        // 요청과 다른 모양 · 커서에 제어 문자 · 홈에 제어 문자
        assert!(wrong(viewer_file_rpc_reply_checked(Expect::List, FileRpcReply::Ok(FileRpcOk::Done {}))));
        assert!(wrong(viewer_file_rpc_reply_checked(Expect::Done, FileRpcReply::Ok(FileRpcOk::Roots { roots: vec![] }))));
        assert!(wrong(viewer_file_rpc_reply_checked(Expect::List, FileRpcReply::Ok(FileRpcOk::List { entries: vec![], next: Some("a\nb".into()) }))));
        assert!(wrong(viewer_file_rpc_reply_checked(Expect::Info, FileRpcReply::Ok(FileRpcOk::Info { path_style: FilePathStyle::Unix, home: "/home/\u{1b}x".into() }))));
        assert!(matches!(
            viewer_file_rpc_reply_checked(Expect::Roots, FileRpcReply::Ok(FileRpcOk::Roots { roots: vec!["C:\\".into(), "D:\\\u{0}".into()] })),
            FileRpcReply::Ok(FileRpcOk::Roots { roots }) if roots == ["C:\\"]
        ));
        // 호스트의 오류 문구는 정리된다
        let reply = viewer_file_rpc_reply_checked(Expect::Stat, FileRpcReply::Err(FileWireError::new(FileWireErrorCode::NotFound, format!("gone\u{202E}\r\n{}", "x".repeat(500)))));
        let FileRpcReply::Err(e) = reply else { panic!("오류가 그대로 가야 한다") };
        assert_eq!(e.code, FileWireErrorCode::NotFound);
        assert!(e.message.starts_with("gonex") && e.message.chars().count() == PEER_TEXT_MAX_CHARS);
    }

    #[tokio::test(start_paused = true)]
    async fn progress_reports_are_at_most_ten_a_second_and_the_first_goes_at_once() {
        let mut pace = ViewerFileProgressPace::default();
        let start = tokio::time::Instant::now();
        assert!(pace.due(start));
        assert!(!pace.due(start + Duration::from_millis(99)));
        assert!(pace.due(start + Duration::from_millis(100)));
        let sent = (0..1_000u64).filter(|ms| pace.due(start + Duration::from_millis(100 + ms))).count();
        assert_eq!(sent, 9, "1초에 10건(앞의 하나 포함)");
    }
}
