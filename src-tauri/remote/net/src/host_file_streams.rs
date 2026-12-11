//! 파일이 허용된 세션에서 뷰어가 여는 양방향 스트림을 받는다(DOCS/remote-file-transfer-design.md §5 · §6).
//!
//! 이 루프는 `HelloAck { files: true }` 를 보낸 연결에서만 돈다. 그 전 · 그 밖의 연결은 QUIC 이 양방향 스트림을 하나(제어)만 열게
//! 해서 둘째 스트림이 생기지조차 않는다(`host_session` 이 이 연결의 한도를 올린다). 스트림마다 첫 프레임이 종류를 정하고, 종류마다
//! 동시에 하나만 받는다(RPC 1 · 전송 1). 세션이 끝나면 태스크를 전부 중단한다 — 각 태스크의 지킴이(drop)가 송신 스트림을 reset 하고
//! 쓰던 `.gpv-part` 를 지운다(이어받기를 아는 뷰어의 올리기면 지우지 않고 표식을 찍어 남긴다 — §12).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpv_remote_core::file_wire::{
    FileDownloadHead, FileRpcReply, FileRpcRequest, FileRpcResponse, FileStreamOpen, FileUploadReply, FileWireError, FileWireErrorCode, FILE_RPC_FRAME_MAX_BYTES, FILE_RPC_PER_SECOND_MAX,
    FILE_STREAM_HEAD_MAX_BYTES, FILE_STREAM_HEAD_TIMEOUT_MS,
};
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use tokio::sync::oneshot;
use tokio::task::JoinSet;

use crate::file_transfer_io::{copy_exact_file_bytes, file_read_error_is_peer_reset, FileCopyFailure, FilePartWriter, FileSendStreamGuard};
use crate::host_file_audit::{HostFileAuditLog, HostFileAuditOp};
use crate::host_file_zip::serve_host_file_zip;
use crate::host_files::{host_file_open_for_download, host_file_rpc_answer, host_file_upload_target, HostFileTrash};
use crate::remote_frame_io::{read_wire_message_within, write_wire_message_within};

#[derive(Clone)]
pub(crate) struct HostFileStreamsContext {
    pub audit: Arc<HostFileAuditLog>,
    pub trash: HostFileTrash,
}

/// RPC 를 초당 `FILE_RPC_PER_SECOND_MAX` 건으로 늦춘다 — 버리지 않는다(폴더 걷기는 정상적으로 수천 건을 낸다). 돌려주는 값은
/// 이 요청을 처리하기 전에 기다릴 시간(ms).
#[derive(Debug, Default)]
pub(crate) struct HostFileRpcPace {
    window_started_ms: u64,
    in_window: u32,
}

impl HostFileRpcPace {
    pub(crate) fn delay_before_next_ms(&mut self, now_ms: u64) -> u64 {
        if now_ms.saturating_sub(self.window_started_ms) >= 1_000 {
            self.window_started_ms = now_ms;
            self.in_window = 0;
        }
        if self.in_window < FILE_RPC_PER_SECOND_MAX {
            self.in_window += 1;
            return 0;
        }
        // 다음 창의 첫 건으로 센다
        let wait = 1_000 - now_ms.saturating_sub(self.window_started_ms);
        self.window_started_ms += 1_000;
        self.in_window = 1;
        wait
    }
}

/// 종류마다 동시에 하나. 놓이면 자리가 빈다.
struct HostFileStreamSlot(Arc<AtomicBool>);

impl HostFileStreamSlot {
    fn take(busy: &Arc<AtomicBool>) -> Option<Self> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self(busy.clone()))
    }
}

impl Drop for HostFileStreamSlot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// `shutdown` 이 오거나(보내는 쪽이 놓여도) 연결이 끝나면 열린 파일 스트림을 전부 거두고 돌아온다.
pub(crate) async fn serve_host_file_streams(conn: Connection, ctx: HostFileStreamsContext, mut shutdown: oneshot::Receiver<()>) {
    let rpc_busy = Arc::new(AtomicBool::new(false));
    let transfer_busy = Arc::new(AtomicBool::new(false));
    let mut streams = JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            accepted = conn.accept_bi() => match accepted {
                Ok((send, recv)) => {
                    streams.spawn(serve_host_file_stream(send, recv, ctx.clone(), rpc_busy.clone(), transfer_busy.clone()));
                }
                // 연결이 끝났다 — 세션 루프가 제어 스트림에서 같은 것을 본다
                Err(_) => break,
            },
            Some(joined) = streams.join_next(), if !streams.is_empty() => {
                if let Err(e) = joined {
                    eprintln!("remote-net: a file stream task ended abnormally: {e}");
                }
            }
        }
    }
    let open = streams.len();
    // 중단된 태스크의 지킴이가 송신 스트림을 reset 하고 `.gpv-part` 를 지우거나 표식을 찍는다 — 다 끝날 때까지 기다린다
    streams.shutdown().await;
    if open > 0 {
        eprintln!("remote-net: session ended with {open} file stream(s) open, they were reset");
    }
}

/// 보기 전용으로 낮춘 세션(session-7): 뷰어가 이미 받은 스트림 한도로 더 여는 양방향 스트림을 머리도 읽지 않고 거둔다 — 아무도
/// 받지 않으면 뷰어의 파일 요청은 응답 없이 매달린다. 연결이 끝나면 돌아온다.
pub(crate) async fn reject_host_file_streams(conn: Connection) {
    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
        // 이미 닫힌 스트림이면 거둘 것이 없다
        let _already_closed = send.reset(VarInt::from_u32(0));
        let _already_stopped = recv.stop(VarInt::from_u32(0));
        eprintln!("remote-net: a file stream opened after the session was lowered to view-only was reset");
    }
}

async fn serve_host_file_stream(send: SendStream, mut recv: RecvStream, ctx: HostFileStreamsContext, rpc_busy: Arc<AtomicBool>, transfer_busy: Arc<AtomicBool>) {
    let mut send = FileSendStreamGuard::new(send);
    let head = tokio::time::timeout(Duration::from_millis(FILE_STREAM_HEAD_TIMEOUT_MS), read_wire_message_within::<_, FileStreamOpen>(&mut recv, FILE_STREAM_HEAD_MAX_BYTES)).await;
    // 기한 안에 머리가 없다 · 상한 초과 · JSON 아님 · 모르는 종류 · 같은 종류가 이미 열려 있다 → 지킴이가 reset 한다
    let head = match head {
        Ok(Ok(Some(head))) => head,
        _ => {
            eprintln!("remote-net: a file stream was reset (no valid head within {FILE_STREAM_HEAD_TIMEOUT_MS}ms)");
            return;
        }
    };
    match head {
        FileStreamOpen::Rpc => {
            let Some(_slot) = HostFileStreamSlot::take(&rpc_busy) else {
                eprintln!("remote-net: a second file RPC stream was reset");
                return;
            };
            serve_host_file_rpc(&mut send, &mut recv, &ctx).await;
        }
        FileStreamOpen::Download { path, offset } => {
            let Some(_slot) = HostFileStreamSlot::take(&transfer_busy) else {
                eprintln!("remote-net: a second file transfer stream was reset");
                return;
            };
            serve_host_file_download(&mut send, &path, offset, &ctx).await;
        }
        FileStreamOpen::Upload { dir, name, size, mtime_ms, mode, overwrite, resume } => {
            let Some(_slot) = HostFileStreamSlot::take(&transfer_busy) else {
                eprintln!("remote-net: a second file transfer stream was reset");
                return;
            };
            serve_host_file_upload(&mut send, &mut recv, HostFileUpload { dir, name, size, mtime_ms, mode, overwrite, resume }, &ctx).await;
        }
        // 묶기는 디스크를 받기 · 보내기만큼 오래 붙잡는다 — 같은 자리를 쓴다
        FileStreamOpen::Zip { dir, names, zip_name } => {
            let Some(_slot) = HostFileStreamSlot::take(&transfer_busy) else {
                eprintln!("remote-net: a second file transfer stream was reset");
                return;
            };
            serve_host_file_zip(&mut send, dir, names, zip_name, &ctx.audit).await;
        }
        FileStreamOpen::Unknown => eprintln!("remote-net: a file stream of an unknown kind was reset"),
    }
}

/// 요청을 순서대로 하나씩 답한다. 프레임이 깨지면(상한 · JSON) 지킴이가 reset 한다 — 뷰어 net 이 다음 요청에 새로 연다.
async fn serve_host_file_rpc(send: &mut FileSendStreamGuard, recv: &mut RecvStream, ctx: &HostFileStreamsContext) {
    let started = tokio::time::Instant::now();
    let mut pace = HostFileRpcPace::default();
    let mut answered = 0u64;
    loop {
        let request = match read_wire_message_within::<_, FileRpcRequest>(recv, FILE_RPC_FRAME_MAX_BYTES).await {
            Ok(Some(request)) => request,
            Ok(None) => {
                send.finish();
                break;
            }
            Err(e) => {
                eprintln!("remote-net: file RPC stream broke after {answered} request(s): {e}");
                return;
            }
        };
        let delay_ms = pace.delay_before_next_ms(started.elapsed().as_millis() as u64);
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        let FileRpcRequest { id, op } = request;
        let (trash, audit) = (ctx.trash.clone(), ctx.audit.clone());
        let reply = tokio::task::spawn_blocking(move || host_file_rpc_answer(op, &trash, &audit))
            .await
            .unwrap_or_else(|e| FileRpcReply::Err(FileWireError::new(FileWireErrorCode::Io, format!("the file operation stopped: {e}"))));
        let response = FileRpcResponse { id, reply };
        if let Err(e) = write_wire_message_within(send.stream(), &response, FILE_RPC_FRAME_MAX_BYTES).await {
            eprintln!("remote-net: file RPC reply could not be written: {e}");
            return;
        }
        answered += 1;
    }
}

/// 받기 이어받기(§12): 뷰어가 가진 조각 뒤(`offset`)부터 보낸다. 원본보다 긴 `offset` 은 거절한다.
fn host_file_open_for_download_from(path: &str, offset: u64) -> Result<(std::fs::File, u64, Option<i64>, Option<u32>), FileWireError> {
    use std::io::{Seek, SeekFrom};
    let (mut file, size, mtime_ms, mode) = host_file_open_for_download(path)?;
    if offset > size {
        return Err(FileWireError::new(FileWireErrorCode::InvalidPath, format!("the resume offset {offset} is past the end of the {size}-byte file")));
    }
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).map_err(|e| crate::file_transfer_io::file_wire_error_of_io(&e))?;
    }
    Ok((file, size, mtime_ms, mode))
}

async fn serve_host_file_download(send: &mut FileSendStreamGuard, path: &str, offset: u64, ctx: &HostFileStreamsContext) {
    let owned_path = path.to_string();
    let opened = tokio::task::spawn_blocking(move || host_file_open_for_download_from(&owned_path, offset))
        .await
        .unwrap_or_else(|e| Err(FileWireError::new(FileWireErrorCode::Io, format!("opening the file stopped: {e}"))));
    let (file, size, mtime_ms, mode) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            ctx.audit.record(HostFileAuditOp::Download, path, None, false);
            if write_wire_message_within(send.stream(), &FileDownloadHead::Err(e), FILE_STREAM_HEAD_MAX_BYTES).await.is_ok() {
                send.finish();
            }
            return;
        }
    };
    if write_wire_message_within(send.stream(), &FileDownloadHead::Ok { size, mtime_ms, mode, offset }, FILE_STREAM_HEAD_MAX_BYTES).await.is_err() {
        ctx.audit.record(HostFileAuditOp::Download, path, None, false);
        return;
    }
    let mut file = tokio::fs::File::from_std(file);
    // 보내는 도중 파일이 줄면 실패다 — 지킴이가 reset 해서 뷰어가 짧은 파일을 완성본으로 받지 않는다
    match copy_exact_file_bytes(&mut file, send.stream(), size - offset, false, |_| {}).await {
        Ok(()) => {
            send.finish();
            // bytes 는 파일 크기다(이어 보낸 양이 아니다) — 감사 줄은 "무엇이 나갔나"를 적는다
            ctx.audit.record(HostFileAuditOp::Download, path, Some(size), true);
        }
        Err(failure) => {
            eprintln!("remote-net: a {size}-byte download stopped: {}", failure.wire_error().message);
            ctx.audit.record(HostFileAuditOp::Download, path, None, false);
        }
    }
}

struct HostFileUpload {
    dir: String,
    name: String,
    size: u64,
    mtime_ms: Option<i64>,
    mode: Option<u32>,
    overwrite: bool,
    resume: bool,
}

/// 올리기의 받을 조각: 이어받기를 아는 뷰어 ∧ 원본 수정 시각을 알면(§12) 표식이 맞는 조각 뒤부터 · 남기기 모드, 아니면 지금처럼 0 부터 ·
/// 놓이면 지움.
async fn host_file_upload_part(target: &std::path::Path, upload: &HostFileUpload) -> std::io::Result<(FilePartWriter, u64)> {
    match (upload.resume, upload.mtime_ms) {
        (true, Some(mark_ms)) => {
            let (mut part, offset) = FilePartWriter::resume_or_create(target, upload.size, Some(mark_ms)).await?;
            part.keep_on_drop(mark_ms, None);
            Ok((part, offset))
        }
        _ => Ok((FilePartWriter::create(target).await?, 0)),
    }
}

/// 받다 멈춘 올리기의 조각을 남겨도 되는가(§12): 연결이 끊겼거나 · 오가지 않았으면 남긴다. 뷰어의 reset(사용자의 취소) · 크기 어긋남 ·
/// 쓰기 오류는 버린다.
fn host_upload_failure_keeps_part(failure: &FileCopyFailure) -> bool {
    match failure {
        FileCopyFailure::Read(e) => !file_read_error_is_peer_reset(e),
        FileCopyFailure::Idle => true,
        FileCopyFailure::SourceEndedEarly { .. } | FileCopyFailure::SourceTooLong | FileCopyFailure::Write(_) => false,
    }
}

async fn serve_host_file_upload(send: &mut FileSendStreamGuard, recv: &mut RecvStream, upload: HostFileUpload, ctx: &HostFileStreamsContext) {
    let audit_path = std::path::Path::new(&upload.dir).join(&upload.name).to_string_lossy().into_owned();
    let (dir, name, overwrite) = (upload.dir.clone(), upload.name.clone(), upload.overwrite);
    let target = tokio::task::spawn_blocking(move || host_file_upload_target(&dir, &name, overwrite))
        .await
        .unwrap_or_else(|e| Err(FileWireError::new(FileWireErrorCode::Io, format!("checking the destination stopped: {e}"))));
    let prepared = match target {
        Ok(target) => host_file_upload_part(&target, &upload).await.map_err(|e| crate::file_transfer_io::file_wire_error_of_io(&e)),
        Err(e) => Err(e),
    };
    let (mut part, offset) = match prepared {
        Ok(part) => part,
        Err(e) => {
            ctx.audit.record(HostFileAuditOp::Upload, &audit_path, None, false);
            if write_wire_message_within(send.stream(), &FileUploadReply::Err(e), FILE_STREAM_HEAD_MAX_BYTES).await.is_ok() {
                send.finish();
            }
            return;
        }
    };
    // 시작 응답을 못 보냈다 = 뷰어가 이미 떠났다 — 남기기 모드면 이어 쓴 것이 없어도 조각은 그대로 남는다(drop)
    if write_wire_message_within(send.stream(), &FileUploadReply::Ok { offset }, FILE_STREAM_HEAD_MAX_BYTES).await.is_err() {
        ctx.audit.record(HostFileAuditOp::Upload, &audit_path, None, false);
        return;
    }
    // 받은 양이 남은 크기와 다르면(짧게 끝남 · 더 옴 · 뷰어의 취소 reset) 조각을 지운다. 연결이 끊긴 것이면 남기기 모드에서 남긴다
    let received = copy_exact_file_bytes(recv, part.file(), upload.size - offset, true, |_| {}).await;
    let finished = match received {
        Ok(()) => part.commit(upload.mtime_ms, upload.mode, upload.overwrite).await,
        Err(failure) => {
            if host_upload_failure_keeps_part(&failure) {
                part.leave_marked().await;
            } else {
                part.discard();
            }
            Err(failure.wire_error())
        }
    };
    ctx.audit.record(HostFileAuditOp::Upload, &audit_path, finished.is_ok().then_some(upload.size), finished.is_ok());
    let reply = match finished {
        Ok(()) => FileUploadReply::Ok { offset: 0 },
        Err(e) => {
            eprintln!("remote-net: a {}-byte upload was not kept: {}", upload.size, e.message);
            FileUploadReply::Err(e)
        }
    };
    // 취소한 뷰어는 이미 듣지 않는다
    if write_wire_message_within(send.stream(), &reply, FILE_STREAM_HEAD_MAX_BYTES).await.is_ok() {
        send.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_requests_over_the_rate_are_delayed_not_dropped() {
        let mut pace = HostFileRpcPace::default();
        let max = u64::from(FILE_RPC_PER_SECOND_MAX);
        for _ in 0..max {
            assert_eq!(pace.delay_before_next_ms(10), 0);
        }
        // 51번째는 창이 끝날 때까지(990ms) 기다리고, 그다음 창의 첫 건이 된다
        assert_eq!(pace.delay_before_next_ms(10), 990);
        for _ in 1..max {
            assert_eq!(pace.delay_before_next_ms(1_000), 0);
        }
        assert_eq!(pace.delay_before_next_ms(1_000), 1_000);
        // 몰림이 끝나면 다시 곧바로
        assert_eq!(pace.delay_before_next_ms(10_000), 0);
    }

    #[test]
    fn a_stopped_upload_keeps_its_part_on_a_lost_link_but_not_on_the_viewers_reset() {
        use iroh::endpoint::{ConnectionError, ReadError};
        let lost = FileCopyFailure::Read(std::io::Error::from(ReadError::ConnectionLost(ConnectionError::TimedOut)));
        assert!(host_upload_failure_keeps_part(&lost));
        assert!(host_upload_failure_keeps_part(&FileCopyFailure::Idle));
        let reset = FileCopyFailure::Read(std::io::Error::from(ReadError::Reset(VarInt::from_u32(0))));
        assert!(!host_upload_failure_keeps_part(&reset), "뷰어의 reset 은 사용자의 취소다");
        assert!(!host_upload_failure_keeps_part(&FileCopyFailure::SourceTooLong));
        assert!(!host_upload_failure_keeps_part(&FileCopyFailure::SourceEndedEarly { done: 1 }));
        assert!(!host_upload_failure_keeps_part(&FileCopyFailure::Write(std::io::Error::from(std::io::ErrorKind::StorageFull))));
    }
}
