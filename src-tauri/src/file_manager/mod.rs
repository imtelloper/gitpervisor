//! 양쪽 창 파일 매니저(DOCS/file-manager-design.md) — 왼쪽은 이 PC, 오른쪽은 원격. 커맨드는 commands/file_manager.rs(얇게).
//!
//! 원격 연결 · 진행 중 전송의 주인은 **창**이다(설계 F10) — 창 라벨로 묶어 여기 두고, 창이 사라지면 Rust 가 스스로
//! 정리한다(`fm_window_destroyed`, lib.rs 의 Destroyed 훅). 페이지는 닫히는 중에 끊기를 부르지 못할 수 있다.
//!
//! 원격은 `FileManagerRemote` 하나로 갈린다(설계 F3) — SSH(SFTP)는 remote_ssh.rs, 원격 데스크톱은 remote_desktop.rs.

pub mod local_files;
pub mod remote_desktop;
pub mod remote_ssh;
pub mod transfer_plan;
pub mod transfer_run;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_file_manager;
use remote_desktop::FmRdRemote;
use remote_ssh::FmSshRemote;
use transfer_run::FmConflictReply;

/// TS `FileManagerRemote`(src/lib/ipc.ts) — `{kind:"ssh",hostId}` | `{kind:"remoteDesktop",sessionId}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileManagerRemote {
    Ssh { host_id: String },
    RemoteDesktop { session_id: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FmEntryKind {
    Dir,
    File,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FmEntry {
    pub name: String,
    pub kind: FmEntryKind,
    /// 폴더는 0
    pub size: u64,
    pub mtime_ms: Option<i64>,
}

/// 원격 경로의 구분자 · 루트 모양(transfer_plan.rs 머리 주석).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FmPathStyle {
    Windows,
    Unix,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FmRemoteInfo {
    pub label: String,
    pub path_style: FmPathStyle,
    pub home: String,
    pub delete_is_permanent: bool,
}

// ── 창 가드(설계 F6) ─────────────────────────────────────────────────────────

/// 파일 매니저 문서 창의 docId 접두어 — 직접 만든 창의 라벨은 `doc-fm-…`, 프리워밍 풀에서 꺼낸 창은 라벨이
/// `float-pool-N` 이고 docId 가 `fm-…` 다(lib.rs `open_doc_window`).
const FM_DOC_ID_PREFIX: &str = "fm-";
const FM_DOC_LABEL_PREFIX: &str = "doc-fm-";

/// 임의 절대 경로를 읽고 지우는 커맨드라 파일 매니저 창에만 연다. `pool_doc_id` = 그 라벨이 풀 창이면 배정된 docId.
pub(crate) fn fm_window_label_allowed(label: &str, pool_doc_id: Option<&str>) -> bool {
    label.starts_with(FM_DOC_LABEL_PREFIX) || pool_doc_id.is_some_and(|d| d.starts_with(FM_DOC_ID_PREFIX))
}

// ── 창마다의 연결 · 전송 ──────────────────────────────────────────────────────

/// 창이 쥔 원격 연결 — 종류마다 입출력이 갈린다(설계 F3). 원격 데스크톱은 접속을 뷰어 창의 탭이 쥐므로 여기에는 그 탭의 번호와
/// 경로 모양만 있다.
#[derive(Clone)]
pub(crate) enum FmRemoteConn {
    Ssh(Arc<FmSshRemote>),
    RemoteDesktop(Arc<FmRdRemote>),
}

impl FmRemoteConn {
    pub(crate) fn style(&self) -> FmPathStyle {
        match self {
            Self::Ssh(ssh) => ssh.style,
            Self::RemoteDesktop(rd) => rd.style,
        }
    }

    pub(crate) async fn fm_roots(&self) -> Result<Vec<String>, IpcError> {
        match self {
            Self::Ssh(ssh) => Ok(ssh.fm_ssh_roots().await),
            Self::RemoteDesktop(rd) => rd.fm_rd_roots().await,
        }
    }

    pub(crate) async fn fm_list(&self, path: &str) -> Result<Vec<FmEntry>, IpcError> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_list(path).await,
            Self::RemoteDesktop(rd) => rd.fm_rd_list(path).await,
        }
    }

    pub(crate) async fn fm_mkdir(&self, path: &str) -> Result<(), IpcError> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_mkdir(path).await,
            Self::RemoteDesktop(rd) => rd.fm_rd_mkdir(path).await,
        }
    }

    /// 새 경로(원격 표기)를 돌려준다.
    pub(crate) async fn fm_rename(&self, path: &str, new_name: &str) -> Result<String, IpcError> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_rename(path, new_name).await,
            Self::RemoteDesktop(rd) => rd.fm_rd_rename(path, new_name).await,
        }
    }

    /// SSH 는 영구 삭제, 원격 데스크톱은 호스트의 휴지통(`FmRemoteInfo.deleteIsPermanent`).
    pub(crate) async fn fm_delete(&self, paths: &[String]) -> Result<(), IpcError> {
        match self {
            Self::Ssh(ssh) => ssh.fm_ssh_delete(paths).await,
            Self::RemoteDesktop(rd) => rd.fm_rd_trash(paths).await,
        }
    }
}

struct FmWindow {
    /// 이 창의 가장 최근 `fm_remote_open` 번호 — 늦게 끝난 옛 접속이 새 연결 자리를 덮지 않게.
    open_seq: u64,
    remote: Option<(FileManagerRemote, FmRemoteConn)>,
    transfer: Option<FmTransferSlot>,
}

struct FmTransferSlot {
    id: String,
    cancel: CancellationToken,
    answers: mpsc::UnboundedSender<FmConflictReply>,
}

static FM_WINDOWS: LazyLock<Mutex<HashMap<String, FmWindow>>> = LazyLock::new(Default::default);
/// 전역 번호 — 창이 닫히고 같은 라벨로 다시 열려도(같은 호스트의 파일 창) 옛 접속의 번호와 겹치지 않는다.
static FM_OPEN_SEQ: AtomicU64 = AtomicU64::new(0);

fn fm_windows() -> std::sync::MutexGuard<'static, HashMap<String, FmWindow>> {
    FM_WINDOWS.lock().unwrap_or_else(|e| e.into_inner())
}

fn fm_window_entry<'a>(map: &'a mut HashMap<String, FmWindow>, label: &str) -> &'a mut FmWindow {
    map.entry(label.to_string()).or_insert_with(|| FmWindow {
        open_seq: 0,
        remote: None,
        transfer: None,
    })
}

/// 연결을 닫는다 — 이 훅·커맨드를 막지 않게 뒤에서. 진행 중이던 요청은 끊긴 연결로 실패한다. 원격 데스크톱은 닫을 것이 없다 —
/// 접속은 뷰어 창의 탭 것이고, 파일 창이 닫혀도 화면 세션은 이어진다.
pub(crate) fn fm_close_in_background(conn: FmRemoteConn) {
    match conn {
        FmRemoteConn::Ssh(ssh) => {
            tauri::async_runtime::spawn(async move { ssh.fm_ssh_close().await });
        }
        FmRemoteConn::RemoteDesktop(_) => {}
    }
}

/// 새 접속을 시작한다 — 옛 연결 · 전송 · 질문을 접고 이번 접속의 번호를 돌려준다.
pub(crate) fn fm_open_begin(label: &str) -> u64 {
    let seq = FM_OPEN_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let old = {
        let mut map = fm_windows();
        let w = fm_window_entry(&mut map, label);
        w.open_seq = seq;
        if let Some(t) = w.transfer.take() {
            t.cancel.cancel();
        }
        w.remote.take()
    };
    crate::ssh::ssh_sftp::ssh_fm_prompts_cancel(label);
    if let Some((_, conn)) = old {
        fm_close_in_background(conn);
    }
    seq
}

/// 접속이 끝났다 — 그사이 창이 닫혔거나 같은 창이 다시 열기를 불렀으면 들여놓지 않고 돌려준다(호출부가 닫는다).
pub(crate) fn fm_open_finish(
    label: &str,
    seq: u64,
    remote: FileManagerRemote,
    conn: FmRemoteConn,
) -> Result<(), FmRemoteConn> {
    let mut map = fm_windows();
    match map.get_mut(label) {
        Some(w) if w.open_seq == seq => {
            w.remote = Some((remote, conn));
            Ok(())
        }
        _ => Err(conn),
    }
}

/// 이 창이 지금 쥔 원격 연결(`fm_remote_open` 이 들여놓은 것).
pub(crate) fn fm_remote_connection(label: &str, remote: &FileManagerRemote) -> Result<FmRemoteConn, IpcError> {
    let map = fm_windows();
    match map.get(label).and_then(|w| w.remote.as_ref()) {
        Some((key, conn)) if key == remote => Ok(conn.clone()),
        _ => Err(IpcError::new(ErrorCode::NotFound, text_file_manager::fm_remote_not_connected())),
    }
}

/// `fm_remote_close` — 그 원격이 이 창의 연결이 아니면(이미 닫혔다) 할 일이 없다.
pub(crate) fn fm_remote_close(label: &str, remote: &FileManagerRemote) {
    let conn = {
        let mut map = fm_windows();
        let Some(w) = map.get_mut(label) else { return };
        if !w.remote.as_ref().is_some_and(|(key, _)| key == remote) {
            return;
        }
        if let Some(t) = w.transfer.take() {
            t.cancel.cancel();
        }
        w.remote.take()
    };
    if let Some((_, conn)) = conn {
        fm_close_in_background(conn);
    }
}

/// 창 하나에 전송 하나(설계 F9). 돌려준 수신기로 충돌 답을 받는다.
pub(crate) fn fm_transfer_begin(
    label: &str,
    id: &str,
) -> Result<(CancellationToken, mpsc::UnboundedReceiver<FmConflictReply>), IpcError> {
    let mut map = fm_windows();
    let w = fm_window_entry(&mut map, label);
    if w.transfer.is_some() {
        return Err(IpcError::new(ErrorCode::Busy, text_file_manager::fm_transfer_busy()));
    }
    let cancel = CancellationToken::new();
    let (tx, rx) = mpsc::unbounded_channel();
    w.transfer = Some(FmTransferSlot {
        id: id.to_string(),
        cancel: cancel.clone(),
        answers: tx,
    });
    Ok((cancel, rx))
}

pub(crate) fn fm_transfer_end(label: &str, id: &str) {
    let mut map = fm_windows();
    if let Some(w) = map.get_mut(label) {
        if w.transfer.as_ref().is_some_and(|t| t.id == id) {
            w.transfer = None;
        }
    }
}

pub(crate) fn fm_transfer_answer(label: &str, id: &str, reply: FmConflictReply) -> Result<(), IpcError> {
    let map = fm_windows();
    let slot = map
        .get(label)
        .and_then(|w| w.transfer.as_ref())
        .filter(|t| t.id == id)
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_file_manager::fm_transfer_not_found(id)))?;
    // 받는 쪽이 이미 끝났다 = 전송이 막 끝났다. 답할 질문이 없다.
    let _ = slot.answers.send(reply);
    Ok(())
}

/// 이미 끝난 전송이면 아무것도 하지 않는다 — 바라던 상태가 이미 됐다.
pub(crate) fn fm_transfer_cancel(label: &str, id: &str) {
    let map = fm_windows();
    if let Some(t) = map.get(label).and_then(|w| w.transfer.as_ref()).filter(|t| t.id == id) {
        t.cancel.cancel();
    }
}

/// 창이 사라졌다(lib.rs Destroyed 훅 — 메인 이벤트 루프 위다, 막지 않는다): 전송 취소 · 질문 취소 · SFTP 세션 종료.
pub(crate) fn fm_window_destroyed(label: &str) {
    let removed = fm_windows().remove(label);
    crate::ssh::ssh_sftp::ssh_fm_prompts_cancel(label);
    let Some(w) = removed else { return };
    if let Some(t) = w.transfer {
        t.cancel.cancel();
    }
    if let Some((_, conn)) = w.remote {
        log::info!("[file-manager] window closed, closing its remote connection");
        fm_close_in_background(conn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_window_guard_accepts_only_file_manager_windows() {
        assert!(fm_window_label_allowed("doc-fm-ssh-abc", None));
        assert!(fm_window_label_allowed("float-pool-3", Some("fm-ssh-abc")));
        assert!(!fm_window_label_allowed("float-pool-3", Some("folder-x")));
        assert!(!fm_window_label_allowed("float-pool-3", None));
        assert!(!fm_window_label_allowed("main", None));
        assert!(!fm_window_label_allowed("doc-folder-1", None));
        assert!(!fm_window_label_allowed("doc-fmx", None));
    }

    #[test]
    fn fm_remote_json_matches_ts_union() {
        let ssh: FileManagerRemote = serde_json::from_str(r#"{"kind":"ssh","hostId":"h1"}"#).unwrap();
        assert_eq!(ssh, FileManagerRemote::Ssh { host_id: "h1".into() });
        let rd: FileManagerRemote = serde_json::from_str(r#"{"kind":"remoteDesktop","sessionId":7}"#).unwrap();
        assert_eq!(rd, FileManagerRemote::RemoteDesktop { session_id: 7 });
        let e = FmEntry { name: "a".into(), kind: FmEntryKind::Symlink, size: 0, mtime_ms: None };
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"name":"a","kind":"symlink","size":0,"mtimeMs":null}"#);
        let info = FmRemoteInfo { label: "l".into(), path_style: FmPathStyle::Windows, home: "C:\\".into(), delete_is_permanent: true };
        assert_eq!(
            serde_json::to_string(&info).unwrap(),
            r#"{"label":"l","pathStyle":"windows","home":"C:\\","deleteIsPermanent":true}"#
        );
    }

    #[test]
    fn fm_transfer_slot_is_one_per_window_and_answers_reach_it() {
        let label = "doc-fm-test-slot";
        let (cancel, mut rx) = fm_transfer_begin(label, "t1").unwrap();
        assert_eq!(fm_transfer_begin(label, "t2").unwrap_err().code, ErrorCode::Busy);
        assert_eq!(fm_transfer_answer(label, "t2", FmConflictReply::skip_once()).unwrap_err().code, ErrorCode::NotFound);
        fm_transfer_answer(label, "t1", FmConflictReply::skip_once()).unwrap();
        assert!(rx.try_recv().is_ok());
        fm_transfer_cancel(label, "other");
        assert!(!cancel.is_cancelled());
        fm_window_destroyed(label);
        assert!(cancel.is_cancelled(), "closing the window cancels its transfer");
        // 창이 닫힌 뒤 같은 라벨로 다시 시작할 수 있다.
        let (_c, _rx) = fm_transfer_begin(label, "t3").unwrap();
        fm_transfer_end(label, "t3");
        fm_transfer_begin(label, "t4").unwrap();
        fm_window_destroyed(label);
    }

    #[test]
    fn fm_open_finish_refuses_superseded_or_closed_opens() {
        let label = "doc-fm-test-open";
        let first = fm_open_begin(label);
        let second = fm_open_begin(label);
        assert!(second > first);
        assert_eq!(fm_windows().get(label).map(|w| w.open_seq), Some(second));
        fm_window_destroyed(label);
        assert!(fm_windows().get(label).is_none());
        // 같은 라벨로 다시 연 창의 번호는 옛 접속의 번호와 겹치지 않는다.
        let third = fm_open_begin(label);
        assert!(third != first && third != second);
        fm_window_destroyed(label);
    }
}
