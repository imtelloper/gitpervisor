//! 원격 = 원격 데스크톱으로 붙은 PC(DOCS/remote-file-transfer-design.md §7). 파일은 그 탭의 뷰어 net 이 호스트와 주고받는다 — 여기는
//! 파일 창이 쓰는 모양으로 잇는다: RPC(정보 · 루트 · 나열 · 확인 · 새 폴더 · 이름 바꾸기 · 휴지통) 하나를 보내고 답을 기다린다.
//! 받기 · 보내기의 바이트 · `.gpv-part` · rename · 수정 시각 복원은 뷰어 net 이 한다 — 엔진(transfer_run.rs)은 맡기고 진행 · 끝만 듣는다.
//!
//! 연결이라 부를 것이 없다: 접속은 뷰어 창의 탭이 쥐고, 파일 창은 요청마다 그 탭의 지금 접속을 찾는다(remote_viewer_link.rs 의
//! `viewer_file_rpc_begin`). 탭이 끊긴 동안의 요청은 "원격 세션이 끝났습니다"이고, 그 탭이 다시 접속하면 같은 창이 다시 쓴다.

use std::fmt;

use gpv_remote_core::file_wire::{FilePathStyle, FileRpcOk, FileRpcOp, FileRpcReply, FileWireEntry, FileWireEntryKind, FileWireError, FileWireErrorCode};
use gpv_remote_core::local_frame::{FileTransferResult, GuiToViewerNetMessage};
use tokio_util::sync::CancellationToken;

use super::transfer_plan::{fm_remote_join, fm_remote_name, fm_remote_parent, FmDestStat, FmWalkKind, FM_WALK_MAX_ENTRIES};
use super::{FileManagerRemote, FmEntry, FmEntryKind, FmPathStyle, FmRemoteConn, FmRemoteInfo};
use crate::commands::validate_new_name;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_file_manager, text_files, text_remote};
use crate::remote_viewer_link::{
    viewer_file_rpc_begin, viewer_file_session_is_open, viewer_file_transfer_begin, viewer_files_host_name, viewer_net_send_to_session, ViewerFileTransferNews,
};

/// 폴더 크기 하나에 방문할 폴더 상한 — 호스트가 RPC 를 초당 50건으로 늦춰(`FILE_RPC_PER_SECOND_MAX`) 3천 개면 1분이다.
const FM_RD_SIZE_MAX_DIRS: usize = 3_000;

pub(crate) struct FmRdRemote {
    /// 뷰어 창의 탭 번호 — 그 탭이 다시 접속해도 같다.
    pub(crate) session_id: u64,
    pub(crate) style: FmPathStyle,
}

/// RPC 하나가 실패한 까닭 — 호스트(또는 뷰어 net)가 준 오류 코드 · 문구, 아니면 이쪽 길(세션이 끝났다 · 뷰어 net 이 읽지 않는다)의 오류.
#[derive(Debug)]
pub(crate) enum FmRdFailure {
    Host(FileWireError),
    Link(IpcError),
}

impl FmRdFailure {
    /// 호스트의 문구는 텍스트 그대로 `describe` 의 사유 자리에 넣는다(뷰어 net 이 제어 문자를 지우고 잘랐다). 이쪽 길의 오류는 이미 문구다.
    fn into_ipc(self, describe: impl FnOnce(&str) -> String) -> IpcError {
        match self {
            Self::Host(e) => IpcError::new(fm_rd_error_code(e.code), describe(&fm_rd_reason(e))),
            Self::Link(e) => e,
        }
    }

    fn is_host(&self, code: FileWireErrorCode) -> bool {
        matches!(self, Self::Host(e) if e.code == code)
    }
}

impl fmt::Display for FmRdFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(e) => f.write_str(&e.message),
            Self::Link(e) => f.write_str(&e.message),
        }
    }
}

/// 화면에 넣을 사유 — 권한 거부면 무엇을 하면 되는지 덧붙인다(2026-12-21: `C:\Users` 로 보내기가 "액세스가 거부되었습니다"만 보였다).
fn fm_rd_reason(e: FileWireError) -> String {
    match e.code {
        FileWireErrorCode::PermissionDenied => format!("{} — {}", e.message, text_file_manager::fm_permission_denied_hint()),
        _ => e.message,
    }
}

/// 호스트 오류 코드 → IPC 코드. 프런트는 `AlreadyExists` 로 이름 충돌을 가른다.
pub(crate) fn fm_rd_error_code(code: FileWireErrorCode) -> ErrorCode {
    match code {
        FileWireErrorCode::NotFound => ErrorCode::NotFound,
        FileWireErrorCode::PermissionDenied | FileWireErrorCode::FilesNotAllowed => ErrorCode::PermissionDenied,
        FileWireErrorCode::Exists => ErrorCode::AlreadyExists,
        FileWireErrorCode::UnsupportedPath | FileWireErrorCode::TrashUnavailable => ErrorCode::Unsupported,
        FileWireErrorCode::NotADirectory
        | FileWireErrorCode::InvalidPath
        | FileWireErrorCode::DiskFull
        | FileWireErrorCode::TooManyEntries
        | FileWireErrorCode::Io
        | FileWireErrorCode::Unknown => ErrorCode::Io,
    }
}

fn fm_rd_session_ended() -> FmRdFailure {
    FmRdFailure::Link(IpcError::new(ErrorCode::NotFound, text_remote::remote_viewer_files_session_ended()))
}

fn fm_rd_unexpected() -> FmRdFailure {
    FmRdFailure::Link(IpcError::new(ErrorCode::Io, text_file_manager::fm_rd_reply_unexpected()))
}

/// 답을 받고서야 돌아온다 — 파일 창의 요청은 하나씩 간다(뷰어 링크의 JSON 건수 상한 계산이 여기에 기댄다: `ViewerFileWaiters` 주석).
async fn fm_rd_rpc(session_id: u64, op: FileRpcOp) -> Result<FileRpcOk, FmRdFailure> {
    let reply = viewer_file_rpc_begin(session_id, op).map_err(FmRdFailure::Link)?;
    match reply.await {
        Ok(FileRpcReply::Ok(ok)) => Ok(ok),
        Ok(FileRpcReply::Err(e)) => Err(FmRdFailure::Host(e)),
        // 기다리는 사이 접속이 끝났다 — 대기자가 버려졌다
        Err(_) => Err(fm_rd_session_ended()),
    }
}

fn fm_rd_path_style(style: FilePathStyle) -> FmPathStyle {
    match style {
        FilePathStyle::Windows => FmPathStyle::Windows,
        FilePathStyle::Unix => FmPathStyle::Unix,
    }
}

fn fm_rd_entry(entry: FileWireEntry) -> FmEntry {
    let kind = match entry.kind {
        FileWireEntryKind::Dir => FmEntryKind::Dir,
        FileWireEntryKind::File => FmEntryKind::File,
        FileWireEntryKind::Symlink => FmEntryKind::Symlink,
        FileWireEntryKind::Other | FileWireEntryKind::Unknown => FmEntryKind::Other,
    };
    FmEntry { name: entry.name, kind, size: if kind == FmEntryKind::File { entry.size } else { 0 }, mtime_ms: entry.mtime_ms }
}

/// 걷기가 볼 종류. 호스트의 `stat` · 목록은 링크를 따라가지 않아 링크가 파일인지 폴더인지 모른다 — 파일로 치고 받기를 맡긴다(받기는
/// 링크를 따라간다). 폴더 링크면 그 받기가 실패로 적힌다 — 링크를 조용히 건너뛰면 파일 링크의 내용이 말없이 빠진다.
fn fm_rd_walk_kind_of(kind: FileWireEntryKind, size: u64, mtime_ms: Option<i64>) -> FmWalkKind {
    match kind {
        FileWireEntryKind::Dir => FmWalkKind::Dir,
        FileWireEntryKind::File | FileWireEntryKind::Symlink => FmWalkKind::File { bytes: size, mtime_secs: mtime_ms.map(|ms| ms.div_euclid(1000)), mode: None },
        FileWireEntryKind::Other | FileWireEntryKind::Unknown => FmWalkKind::Skip,
    }
}

/// 호스트 목록은 링크를 따라가지 않는다 — 링크는 파일이 아니다(같은 파일로 보지 않는다).
fn fm_rd_dest_stat(entry: FileWireEntry) -> (String, FmDestStat) {
    let stat = FmDestStat { is_file: entry.kind == FileWireEntryKind::File, bytes: entry.size, mtime_secs: entry.mtime_ms.map(|ms| ms.div_euclid(1000)) };
    (entry.name, stat)
}

/// `fm_remote_open(RemoteDesktop)` — 묻는 것은 없다(승인은 화면 세션이 이미 받았다). 그 탭의 접속이 살아 있고 호스트가 파일을 허락했을 때만.
pub(crate) async fn fm_rd_open(owner: &str, remote: &FileManagerRemote, session_id: u64) -> Result<FmRemoteInfo, IpcError> {
    let seq = super::fm_open_begin(owner);
    let label = viewer_files_host_name(None, session_id)?;
    let (path_style, home) = match fm_rd_rpc(session_id, FileRpcOp::Info).await.map_err(|f| f.into_ipc(|m| text_file_manager::fm_rd_info_failed(&m)))? {
        FileRpcOk::Info { path_style, home } => (fm_rd_path_style(path_style), home),
        _ => return Err(fm_rd_unexpected().into_ipc(str::to_string)),
    };
    let info = FmRemoteInfo { label, path_style, home, delete_is_permanent: false };
    let conn = FmRemoteConn::RemoteDesktop(std::sync::Arc::new(FmRdRemote { session_id, style: path_style }));
    if let Err(conn) = super::fm_open_finish(owner, seq, remote.clone(), conn) {
        // 그사이 창이 닫혔거나 같은 창이 다시 열기를 눌렀다
        super::fm_close_in_background(conn);
        return Err(IpcError::new(ErrorCode::Cancelled, text_file_manager::fm_connect_cancelled()));
    }
    log::info!("[file-manager] remote desktop session #{session_id} files opened style={path_style:?}");
    Ok(info)
}

/// 받기 · 보내기 하나의 끝(엔진이 파일 결과로 옮긴다).
#[derive(Debug, PartialEq)]
pub(crate) enum FmRdTransferEnd {
    Done,
    /// 뷰어 net(또는 호스트)이 준 사유 — 문구에 넣을 텍스트.
    Failed(String),
    Cancelled,
    /// 접속이 끝나서 끝났다 — 엔진은 그 파일을 실패로 세지 않고 멈춘다(remote-file-transfer-design §12 ③).
    Disconnected,
}

/// 뷰어 net 이 알린 끝(`None` = 끝을 듣기 전에 접속이 끝났다 — 수신기는 접속이 끝날 때만 끝 없이 닫힌다)과 이쪽이 취소를 보냈는지로 전송
/// 하나의 끝을 정한다. 취소를 보낸 뒤의 실패는 취소다 — 뷰어 net 은 취소를 스트림 reset 으로 하고, 그 reset 이 실패로 먼저 보고될 수 있다.
/// 취소를 보냈어도 다 끝난 파일은 끝난 것이다.
pub(crate) fn fm_rd_transfer_end(ended: Option<FileTransferResult>, cancel_sent: bool) -> FmRdTransferEnd {
    match ended {
        Some(FileTransferResult::Ok) => FmRdTransferEnd::Done,
        Some(FileTransferResult::Cancelled) => FmRdTransferEnd::Cancelled,
        Some(FileTransferResult::Err(_)) | None if cancel_sent => FmRdTransferEnd::Cancelled,
        Some(FileTransferResult::Err(e)) => FmRdTransferEnd::Failed(fm_rd_reason(e)),
        None => FmRdTransferEnd::Disconnected,
    }
}

/// 전송을 뷰어 net 에 맡기지조차 못했다(`viewer_file_transfer_begin` 실패). 그 탭의 접속이 지금 파일을 못 쓰면(끊김 · 끝내는 중) 접속이
/// 끝난 것이고, 쓸 수 있는데 실패했으면(뷰어 net 이 바쁨) 그 파일만의 실패다. "다른 전송이 진행 중"은 여기가 아니라 뷰어 net 의 끝
/// 소식(`Some(Err)`)으로 온다 — 끊김으로 세지 않는다.
pub(crate) fn fm_rd_transfer_begin_failed(reason: String, session_open: bool) -> FmRdTransferEnd {
    if session_open {
        FmRdTransferEnd::Failed(reason)
    } else {
        FmRdTransferEnd::Disconnected
    }
}

impl FmRdRemote {
    pub(crate) async fn fm_rd_roots(&self) -> Result<Vec<String>, IpcError> {
        match fm_rd_rpc(self.session_id, FileRpcOp::Roots).await.map_err(|f| f.into_ipc(|m| text_file_manager::fm_remote_roots_failed(&m)))? {
            FileRpcOk::Roots { roots } => Ok(roots),
            _ => Err(fm_rd_unexpected().into_ipc(str::to_string)),
        }
    }

    /// 한 폴더의 항목 전부 — 호스트는 1000개씩 준다(커서로 끝까지). 걷기와 같은 상한(20만)을 넘으면 멈춘다.
    async fn fm_rd_list_all(&self, path: &str) -> Result<Vec<FileWireEntry>, FmRdFailure> {
        let mut entries = Vec::new();
        let mut cursor = None;
        loop {
            let (page, next) = match fm_rd_rpc(self.session_id, FileRpcOp::List { path: path.to_string(), cursor: cursor.take() }).await? {
                FileRpcOk::List { entries, next } => (entries, next),
                _ => return Err(fm_rd_unexpected()),
            };
            // 빈 페이지에 다음 커서를 붙이면 끝나지 않는다 — 정상 호스트는 그러지 않는다
            if page.is_empty() && next.is_some() {
                return Err(fm_rd_unexpected());
            }
            entries.extend(page);
            if entries.len() > FM_WALK_MAX_ENTRIES {
                return Err(FmRdFailure::Link(IpcError::new(ErrorCode::Io, text_file_manager::fm_walk_too_many(FM_WALK_MAX_ENTRIES))));
            }
            match next {
                Some(next) => cursor = Some(next),
                None => return Ok(entries),
            }
        }
    }

    pub(crate) async fn fm_rd_list(&self, path: &str) -> Result<Vec<FmEntry>, IpcError> {
        let entries = self.fm_rd_list_all(path).await.map_err(|f| f.into_ipc(|m| text_file_manager::fm_list_failed(path, &m)))?;
        Ok(entries.into_iter().map(fm_rd_entry).collect())
    }

    async fn fm_rd_done(&self, op: FileRpcOp) -> Result<(), FmRdFailure> {
        match fm_rd_rpc(self.session_id, op).await? {
            FileRpcOk::Done {} => Ok(()),
            _ => Err(fm_rd_unexpected()),
        }
    }

    pub(crate) async fn fm_rd_mkdir(&self, path: &str) -> Result<(), IpcError> {
        self.fm_rd_done(FileRpcOp::Mkdir { path: path.to_string() }).await.map_err(|f| f.into_ipc(|m| text_file_manager::fm_mkdir_failed(path, &m)))
    }

    /// 같은 폴더 안에서 이름만 바꾸고 새 경로(원격 표기)를 돌려준다. 새 이름 검사는 이 PC 쪽 · SSH 와 같다(호스트도 다시 본다).
    pub(crate) async fn fm_rd_rename(&self, path: &str, new_name: &str) -> Result<String, IpcError> {
        let new_name = validate_new_name(new_name)?;
        let (Some(parent), Some(old_name)) = (fm_remote_parent(path, self.style), fm_remote_name(path, self.style)) else {
            return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
        };
        let to = fm_remote_join(&parent, new_name, self.style);
        if old_name == new_name {
            return Ok(to);
        }
        self.fm_rd_done(FileRpcOp::Rename { path: path.to_string(), new_name: new_name.to_string() })
            .await
            .map_err(|f| f.into_ipc(|m| text_file_manager::fm_rename_failed(path, &m)))?;
        Ok(to)
    }

    /// 호스트의 휴지통으로(파일 전송 설계서 R-K8) — 휴지통이 없으면 오류로 끝난다(영구 삭제로 넘어가지 않는다).
    pub(crate) async fn fm_rd_trash(&self, paths: &[String]) -> Result<(), IpcError> {
        let first = paths.first().map(String::as_str).unwrap_or_default();
        self.fm_rd_done(FileRpcOp::Trash { paths: paths.to_vec() }).await.map_err(|f| f.into_ipc(|m| text_file_manager::fm_delete_failed(first, &m)))
    }

    /// 폴더 안 파일 크기의 합 `(바이트, 다 셌나)` — 취소되면 None(`fm_dir_sizes`). 링크는 따라가지 않는다(호스트 목록은 링크의 대상을
    /// 알려 주지 않는다). 방문 폴더가 `FM_RD_SIZE_MAX_DIRS` 를 넘으면 거기까지의 하한.
    pub(crate) async fn fm_rd_dir_size(&self, path: &str, cancel: &CancellationToken) -> Option<(u64, bool)> {
        // ponytail: 폴더마다 RPC 왕복 — 느리면 호스트 쪽에 dir-size RPC 를 더한다(프로토콜 변경)
        let (mut bytes, mut entries, mut dirs, mut complete) = (0u64, 0usize, 0usize, true);
        let mut stack = vec![path.to_string()];
        while let Some(dir) = stack.pop() {
            if cancel.is_cancelled() {
                return None;
            }
            dirs += 1;
            if dirs > FM_RD_SIZE_MAX_DIRS {
                return Some((bytes, false));
            }
            let listing = match self.fm_rd_list_all(&dir).await {
                Ok(listing) => listing,
                // 권한 없는 폴더 하나 때문에 전체 값을 버리지 않는다 — 건너뛰고 하한(complete=false)으로 보인다.
                Err(FmRdFailure::Host(_)) => {
                    complete = false;
                    continue;
                }
                // 접속이 끝났거나(남은 폴더도 다 실패한다) 한 폴더가 항목 상한을 넘었다 — 거기까지의 하한.
                Err(FmRdFailure::Link(_)) => return Some((bytes, false)),
            };
            for entry in listing {
                entries += 1;
                if entries > FM_WALK_MAX_ENTRIES {
                    return Some((bytes, false));
                }
                match entry.kind {
                    FileWireEntryKind::Dir => stack.push(fm_remote_join(&dir, &entry.name, self.style)),
                    FileWireEntryKind::File => bytes = bytes.saturating_add(entry.size),
                    FileWireEntryKind::Symlink | FileWireEntryKind::Other | FileWireEntryKind::Unknown => {}
                }
            }
        }
        Some((bytes, complete))
    }

    // ── 전송이 쓰는 것(transfer_run.rs) ────────────────────────────────────────

    pub(crate) async fn fm_rd_walk_kind(&self, path: &str) -> Result<FmWalkKind, FmRdFailure> {
        match fm_rd_rpc(self.session_id, FileRpcOp::Stat { path: path.to_string() }).await? {
            FileRpcOk::Stat { kind, size, mtime_ms } => Ok(fm_rd_walk_kind_of(kind, size, mtime_ms)),
            _ => Err(fm_rd_unexpected()),
        }
    }

    /// 폴더 안 항목들 `(원격 경로, 이름, 이름이 UTF-8 인가, 종류)` — 호스트의 이름은 늘 UTF-8 이다(JSON).
    pub(crate) async fn fm_rd_walk_dir(&self, dir: &str) -> Result<Vec<(String, String, bool, FmWalkKind)>, FmRdFailure> {
        Ok(self
            .fm_rd_list_all(dir)
            .await?
            .into_iter()
            .map(|entry| {
                let kind = fm_rd_walk_kind_of(entry.kind, entry.size, entry.mtime_ms);
                (fm_remote_join(dir, &entry.name, self.style), entry.name, true, kind)
            })
            .collect())
    }

    pub(crate) async fn fm_rd_exists(&self, path: &str) -> Result<bool, FmRdFailure> {
        match self.fm_rd_walk_kind(path).await {
            Ok(_) => Ok(true),
            Err(e) if e.is_host(FileWireErrorCode::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// 받는 폴더의 항목 `(이름, 종류 · 크기 · 수정 시각)` — 올리기의 충돌 확인(transfer_run.rs `fm_dest_dir`). 목록에 이미 크기 · 수정
    /// 시각이 있어 와이어는 그대로다.
    pub(crate) async fn fm_rd_dest_listing(&self, dir: &str) -> Result<Vec<(String, FmDestStat)>, FmRdFailure> {
        Ok(self.fm_rd_list_all(dir).await?.into_iter().map(fm_rd_dest_stat).collect())
    }

    /// 폴더끼리는 합친다(file-manager 설계 §5-3) — 이미 있는 폴더면 성공이다.
    pub(crate) async fn fm_rd_mkdir_merge(&self, path: &str) -> Result<(), FmRdFailure> {
        match self.fm_rd_done(FileRpcOp::Mkdir { path: path.to_string() }).await {
            Err(e) if e.is_host(FileWireErrorCode::Exists) => match self.fm_rd_walk_kind(path).await {
                Ok(FmWalkKind::Dir) => Ok(()),
                _ => Err(e),
            },
            done => done,
        }
    }

    /// 뷰어 net 에 받기 · 보내기 · zip 하나를 맡기고 끝까지 기다린다. `on_news` 는 끝을 뺀 소식(진행 = 이 전송에서 오간 누적 바이트, zip 이면
    /// 그 앞의 시작 소식)을 받는다 — 끝은 반환값이다. 취소하면 뷰어 net 에 취소를 보내고 그 끝을 기다린다 — 뷰어 net(받기) · 호스트(보내기 ·
    /// zip)가 `.gpv-part` 를 지운 뒤에 끝을 알린다.
    pub(crate) async fn fm_rd_transfer(
        &self,
        start: impl FnOnce(u32) -> GuiToViewerNetMessage,
        cancel: &CancellationToken,
        mut on_news: impl FnMut(ViewerFileTransferNews),
    ) -> FmRdTransferEnd {
        let (transfer_id, mut news) = match viewer_file_transfer_begin(self.session_id, start) {
            Ok(begun) => begun,
            Err(e) => return fm_rd_transfer_begin_failed(e.message, viewer_file_session_is_open(self.session_id)),
        };
        let mut cancel_sent = false;
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled(), if !cancel_sent => {
                    cancel_sent = true;
                    if let Err(e) = viewer_net_send_to_session(self.session_id, &GuiToViewerNetMessage::FileTransferCancel { transfer_id }) {
                        // 접속이 끝났으면 곧 아래 news 가 닫히고, 뷰어 net 이 바쁘면 그 전송은 끝까지 간다 — 어느 쪽이든 끝을 기다린다
                        log::warn!("[file-manager] could not ask the viewer to cancel file transfer {transfer_id} of session #{}: {}", self.session_id, e.message);
                    }
                    continue;
                }
                news = news.recv() => news,
            };
            match next {
                Some(ViewerFileTransferNews::Ended(result)) => return fm_rd_transfer_end(Some(result), cancel_sent),
                Some(news) => on_news(news),
                None => return fm_rd_transfer_end(None, cancel_sent),
            }
        }
    }

    /// 호스트가 자기 디스크에서 `dir` 바로 아래 `names` 를 같은 폴더의 `zip_name` 으로 묶게 맡긴다 — 받기 · 보내기와 같은 전송 하나로 흐른다.
    pub(crate) async fn fm_rd_zip(
        &self,
        dir: &str,
        names: &[String],
        zip_name: &str,
        cancel: &CancellationToken,
        on_news: impl FnMut(ViewerFileTransferNews),
    ) -> FmRdTransferEnd {
        let start = |transfer_id| GuiToViewerNetMessage::FileZip { transfer_id, remote_dir: dir.to_string(), names: names.to_vec(), zip_name: zip_name.to_string() };
        self.fm_rd_transfer(start, cancel, on_news).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_rd_host_errors_keep_their_meaning_and_their_text() {
        let cases = [
            (FileWireErrorCode::NotFound, ErrorCode::NotFound),
            (FileWireErrorCode::PermissionDenied, ErrorCode::PermissionDenied),
            (FileWireErrorCode::FilesNotAllowed, ErrorCode::PermissionDenied),
            (FileWireErrorCode::Exists, ErrorCode::AlreadyExists),
            (FileWireErrorCode::UnsupportedPath, ErrorCode::Unsupported),
            (FileWireErrorCode::TrashUnavailable, ErrorCode::Unsupported),
            (FileWireErrorCode::DiskFull, ErrorCode::Io),
            (FileWireErrorCode::Unknown, ErrorCode::Io),
        ];
        for (wire, ipc) in cases {
            assert_eq!(fm_rd_error_code(wire), ipc, "{wire:?}");
        }
        // 호스트의 문구는 대상 경로와 함께 텍스트 그대로 실린다 — 코드는 프런트가 가르는 값이다
        let e = FmRdFailure::Host(FileWireError::new(FileWireErrorCode::Exists, "already there")).into_ipc(|m| text_file_manager::fm_mkdir_failed(r"C:\x", &m));
        assert_eq!(e.code, ErrorCode::AlreadyExists);
        assert!(e.message.contains(r"C:\x") && e.message.contains("already there"), "{}", e.message);
        // 이쪽 길의 오류(세션이 끝났다)는 덧씌우지 않는다
        let ended = fm_rd_session_ended().into_ipc(|_| unreachable!("a link failure is already worded"));
        assert_eq!((ended.code, ended.message.as_str()), (ErrorCode::NotFound, text_remote::remote_viewer_files_session_ended()));
    }

    #[test]
    fn fm_rd_entries_and_walk_kinds_follow_the_wire_kinds() {
        let entry = |kind, size| FileWireEntry { name: "a".into(), kind, size, mtime_ms: Some(1_700_000_000_999) };
        assert_eq!(fm_rd_entry(entry(FileWireEntryKind::File, 5)).kind, FmEntryKind::File);
        assert_eq!(fm_rd_entry(entry(FileWireEntryKind::File, 5)).size, 5);
        assert_eq!(fm_rd_entry(entry(FileWireEntryKind::Dir, 9)).size, 0, "폴더는 0");
        assert_eq!(fm_rd_entry(entry(FileWireEntryKind::Unknown, 0)).kind, FmEntryKind::Other);
        assert_eq!(
            fm_rd_walk_kind_of(FileWireEntryKind::File, 5, Some(1_700_000_000_999)),
            FmWalkKind::File { bytes: 5, mtime_secs: Some(1_700_000_000), mode: None }
        );
        // 링크는 파일로 친다(받기가 따라간다 — 폴더 링크면 그 받기가 실패로 보인다)
        assert!(matches!(fm_rd_walk_kind_of(FileWireEntryKind::Symlink, 0, None), FmWalkKind::File { .. }));
        assert_eq!(fm_rd_walk_kind_of(FileWireEntryKind::Dir, 0, None), FmWalkKind::Dir);
        assert_eq!(fm_rd_walk_kind_of(FileWireEntryKind::Other, 0, None), FmWalkKind::Skip);
        assert_eq!(fm_rd_walk_kind_of(FileWireEntryKind::Unknown, 0, None), FmWalkKind::Skip);
    }

    #[test]
    fn fm_rd_transfer_end_counts_failures_after_a_cancel_as_cancelled() {
        let failed = || Some(FileTransferResult::Err(FileWireError::new(FileWireErrorCode::Io, "reset")));
        assert_eq!(fm_rd_transfer_end(Some(FileTransferResult::Ok), false), FmRdTransferEnd::Done);
        // 취소가 닿기 전에 다 끝났다 — 끝난 파일은 끝난 것이다
        assert_eq!(fm_rd_transfer_end(Some(FileTransferResult::Ok), true), FmRdTransferEnd::Done);
        assert_eq!(fm_rd_transfer_end(Some(FileTransferResult::Cancelled), false), FmRdTransferEnd::Cancelled);
        assert_eq!(fm_rd_transfer_end(failed(), false), FmRdTransferEnd::Failed("reset".into()));
        assert_eq!(fm_rd_transfer_end(failed(), true), FmRdTransferEnd::Cancelled);
        // 권한 거부는 무엇을 하면 되는지 덧붙인다
        let denied = Some(FileTransferResult::Err(FileWireError::new(FileWireErrorCode::PermissionDenied, "denied (os error 5)")));
        let want = format!("denied (os error 5) — {}", text_file_manager::fm_permission_denied_hint());
        assert_eq!(fm_rd_transfer_end(denied, false), FmRdTransferEnd::Failed(want));
        assert_eq!(fm_rd_transfer_end(None, true), FmRdTransferEnd::Cancelled);
        // 끝 소식 없이 닫혔다 = 접속이 끝났다 — 실패가 아니라 멈춤(재접속 뒤 이어 간다)
        assert_eq!(fm_rd_transfer_end(None, false), FmRdTransferEnd::Disconnected);
    }

    #[test]
    fn fm_rd_begin_failures_count_as_disconnected_only_when_the_session_is_gone() {
        assert_eq!(fm_rd_transfer_begin_failed("ended".into(), false), FmRdTransferEnd::Disconnected);
        // 접속은 살아 있는데 뷰어 net 이 바빴다 — 그 파일만의 실패다(끊김으로 세면 자동 이어 가기가 헛돈다)
        assert_eq!(fm_rd_transfer_begin_failed("busy".into(), true), FmRdTransferEnd::Failed("busy".into()));
    }
}
