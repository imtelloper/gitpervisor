//! 양쪽 창 파일 매니저 커맨드(설계 DOCS/file-manager-design.md §4) — 본체는 `crate::file_manager`, 여기는 얇게 잇는다.
//!
//! **모든 `fm_*` 커맨드는 먼저 `file_manager_window_guard` 를 부른다**(설계 F6) — 임의 절대 경로를 읽고 지우는 커맨드가
//! 모든 창에 열리지 않게, 파일 매니저 창(라벨 `doc-fm-…` 또는 docId `fm-…` 로 배정된 풀 창)만 받는다. 아래 테스트가
//! 소스를 읽어 이 규칙을 지킨다. 호출한 창의 라벨이 곧 원격 연결 · 전송의 주인이다.

use tauri::ipc::Channel;
use tauri::{AppHandle, Window};

use crate::error::{ErrorCode, IpcError};
use crate::file_manager::transfer_run::{
    fm_transfer_execute, FmConflictAnswer, FmConflictReply, FmTransferDirection, FmTransferEvent, FmTransferItem, FmTransferSummary,
};
use crate::file_manager::{self as fm, local_files, local_unzip, remote_desktop, remote_ssh, remote_zip, FileManagerRemote, FmDirSize, FmEntry, FmRemoteInfo};
use crate::i18n::text_file_manager;
use crate::ssh::ssh_sftp::{ssh_fm_prompt_answer, FmPromptRequest};

/// 호출한 창이 파일 매니저 창이면 그 라벨.
fn file_manager_window_guard(window: &Window) -> Result<String, IpcError> {
    let label = window.label();
    let pool_doc_id = crate::pool_window_doc_id(label);
    if fm::fm_window_label_allowed(label, pool_doc_id.as_deref()) {
        Ok(label.to_string())
    } else {
        log::warn!("[file-manager] command refused for a non file-manager window");
        Err(IpcError::new(ErrorCode::PermissionDenied, text_file_manager::fm_window_not_allowed(label)))
    }
}

#[tauri::command(async)]
pub async fn fm_local_home(window: Window) -> Result<String, IpcError> {
    file_manager_window_guard(&window)?;
    local_files::fm_local_home()
}

#[tauri::command(async)]
pub async fn fm_local_roots(window: Window) -> Result<Vec<String>, IpcError> {
    file_manager_window_guard(&window)?;
    Ok(local_files::fm_local_roots())
}

#[tauri::command(async)]
pub async fn fm_local_list(window: Window, path: String) -> Result<Vec<FmEntry>, IpcError> {
    file_manager_window_guard(&window)?;
    local_files::fm_local_list(&path).await
}

#[tauri::command(async)]
pub async fn fm_local_mkdir(window: Window, path: String) -> Result<(), IpcError> {
    file_manager_window_guard(&window)?;
    local_files::fm_local_mkdir(&path).await
}

/// 새 절대 경로를 돌려준다.
#[tauri::command(async)]
pub async fn fm_local_rename(window: Window, path: String, new_name: String) -> Result<String, IpcError> {
    file_manager_window_guard(&window)?;
    local_files::fm_local_rename(&path, &new_name).await
}

#[tauri::command(async)]
pub async fn fm_local_trash(window: Window, paths: Vec<String>) -> Result<(), IpcError> {
    file_manager_window_guard(&window)?;
    local_files::fm_local_trash(&paths)
}

/// 원격에 붙는다 — 묻는 것은 `on_prompt` 로 보내고 `fm_prompt_answer` 를 기다린다(원격 데스크톱은 묻지 않는다 — 승인은 화면 세션이
/// 받았다). 같은 창이 다시 부르면 옛 연결을 닫는다.
#[tauri::command(async)]
pub async fn fm_remote_open(
    app: AppHandle,
    window: Window,
    remote: FileManagerRemote,
    on_prompt: Channel<FmPromptRequest>,
) -> Result<FmRemoteInfo, IpcError> {
    let label = file_manager_window_guard(&window)?;
    match &remote {
        FileManagerRemote::Ssh { host_id } => remote_ssh::fm_ssh_open(&app, &label, &remote, host_id, on_prompt).await,
        FileManagerRemote::RemoteDesktop { session_id } => remote_desktop::fm_rd_open(&label, &remote, *session_id).await,
    }
}

/// `answer: None` = 취소(접속을 그만둔다).
#[tauri::command(async)]
pub async fn fm_prompt_answer(window: Window, prompt_id: String, answer: Option<String>) -> Result<(), IpcError> {
    let label = file_manager_window_guard(&window)?;
    ssh_fm_prompt_answer(&label, &prompt_id, answer)
}

#[tauri::command(async)]
pub async fn fm_remote_close(window: Window, remote: FileManagerRemote) -> Result<(), IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_remote_close(&label, &remote);
    Ok(())
}

#[tauri::command(async)]
pub async fn fm_remote_roots(window: Window, remote: FileManagerRemote) -> Result<Vec<String>, IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_remote_connection(&label, &remote)?.fm_roots().await
}

#[tauri::command(async)]
pub async fn fm_remote_list(window: Window, remote: FileManagerRemote, path: String) -> Result<Vec<FmEntry>, IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_remote_connection(&label, &remote)?.fm_list(&path).await
}

#[tauri::command(async)]
pub async fn fm_remote_mkdir(window: Window, remote: FileManagerRemote, path: String) -> Result<(), IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_remote_connection(&label, &remote)?.fm_mkdir(&path).await
}

/// 새 경로(원격 표기)를 돌려준다.
#[tauri::command(async)]
pub async fn fm_remote_rename(
    window: Window,
    remote: FileManagerRemote,
    path: String,
    new_name: String,
) -> Result<String, IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_remote_connection(&label, &remote)?.fm_rename(&path, &new_name).await
}

/// SSH 는 영구 삭제(SFTP 에는 휴지통이 없다), 원격 데스크톱은 호스트의 휴지통 — `FmRemoteInfo.deleteIsPermanent`.
#[tauri::command(async)]
pub async fn fm_remote_delete(window: Window, remote: FileManagerRemote, paths: Vec<String>) -> Result<(), IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_remote_connection(&label, &remote)?.fm_delete(&paths).await
}

/// 전송 하나를 끝까지 돌고 요약을 돌려준다. `transfer_id` 는 호출부가 만든 id — 취소 · 충돌 답이 이것으로 가리킨다.
/// `skip_identical` = 끊긴 전송을 잇는 호출(전송 목록의 [이어서 전송]) — `fm_transfer_execute` 주석.
#[tauri::command(async)]
pub async fn fm_transfer_run(
    window: Window,
    transfer_id: String,
    remote: FileManagerRemote,
    direction: FmTransferDirection,
    items: Vec<FmTransferItem>,
    dest_dir: String,
    skip_identical: bool,
    on_event: Channel<FmTransferEvent>,
) -> Result<FmTransferSummary, IpcError> {
    let label = file_manager_window_guard(&window)?;
    let conn = fm::fm_remote_connection(&label, &remote)?;
    let (cancel, mut answers) = fm::fm_transfer_begin(&label, &transfer_id)?;
    // 창이 사라져 이벤트를 못 받으면 Destroyed 훅이 이 전송을 취소한다 — 여기서는 버린다.
    let emit = |e: FmTransferEvent| {
        let _ = on_event.send(e);
    };
    let result = fm_transfer_execute(&conn, direction, &items, &dest_dir, skip_identical, emit, &cancel, &mut answers).await;
    fm::fm_transfer_end(&label, &transfer_id);
    result
}

/// 원격 PC 가 자기 디스크에서 `dir` 바로 아래 `names` 를 같은 폴더의 `zip_name` 으로 묶는다(원격 데스크톱만). 전송과 같은 창 자리 · 같은
/// 취소(`fm_transfer_cancel`)를 쓰고, 진행은 파일 하나짜리 전송의 이벤트로 온다.
#[tauri::command(async)]
pub async fn fm_remote_zip_run(
    window: Window,
    transfer_id: String,
    remote: FileManagerRemote,
    dir: String,
    names: Vec<String>,
    zip_name: String,
    on_event: Channel<FmTransferEvent>,
) -> Result<FmTransferSummary, IpcError> {
    let label = file_manager_window_guard(&window)?;
    let conn = fm::fm_remote_connection(&label, &remote)?;
    let (cancel, _answers) = fm::fm_transfer_begin(&label, &transfer_id)?;
    // 창이 사라져 이벤트를 못 받으면 Destroyed 훅이 이 zip 을 취소한다 — 여기서는 버린다.
    let emit = |e: FmTransferEvent| {
        let _ = on_event.send(e);
    };
    let result = remote_zip::fm_remote_zip_execute(&conn, &dir, &names, &zip_name, emit, &cancel).await;
    fm::fm_transfer_end(&label, &transfer_id);
    result
}

#[tauri::command(async)]
pub async fn fm_transfer_answer(
    window: Window,
    transfer_id: String,
    answer: FmConflictAnswer,
    apply_to_rest: bool,
    skip_identical: bool,
) -> Result<(), IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_transfer_answer(&label, &transfer_id, FmConflictReply { answer, apply_to_rest, skip_identical })
}

#[tauri::command(async)]
pub async fn fm_transfer_cancel(window: Window, transfer_id: String) -> Result<(), IpcError> {
    let label = file_manager_window_guard(&window)?;
    fm::fm_transfer_cancel(&label, &transfer_id);
    Ok(())
}

/// `dir` 안의 폴더 `names` 를 차례로 재어 다 잴 때마다 `on_size` 로 보낸다(`remote: None` = 이 PC). (창, 이 PC/원격)마다 스캔은
/// 하나 — 새 호출이 앞 스캔을 멈춘다(프런트는 폴더를 옮길 때마다 부른다, names 가 비어도).
#[tauri::command(async)]
pub async fn fm_dir_sizes(
    window: Window,
    remote: Option<FileManagerRemote>,
    dir: String,
    names: Vec<String>,
    on_size: Channel<FmDirSize>,
) -> Result<(), IpcError> {
    let label = file_manager_window_guard(&window)?;
    let side = remote.is_some();
    // 연결을 찾기 전에 시작한다 — 연결이 끊겨 실패하는 호출도 앞 스캔은 멈춘다.
    let (scan_id, cancel) = fm::fm_size_scan_begin(&label, side);
    let result = match remote.as_ref().map(|r| fm::fm_remote_connection(&label, r)).transpose() {
        Ok(conn) => fm::fm_dir_sizes_run(conn, &dir, &names, &cancel, |s| on_size.send(s).is_ok()).await,
        Err(e) => Err(e),
    };
    fm::fm_size_scan_end(&label, side, scan_id);
    result
}

/// 이 PC 의 zip 을 옆의 새 폴더에 풀고 그 폴더의 절대 경로를 돌려준다.
#[tauri::command(async)]
pub async fn fm_local_unzip(window: Window, path: String) -> Result<String, IpcError> {
    file_manager_window_guard(&window)?;
    local_unzip::fm_local_unzip(&path).await
}

#[cfg(test)]
mod tests {
    /// 새 `fm_*` 커맨드가 창 가드 없이 추가되지 않게 — 본문에 가드 호출이 있어야 한다.
    #[test]
    fn every_fm_command_calls_the_window_guard() {
        let src = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/file_manager.rs"))
            .expect("file_manager.rs");
        // 검사 문자열을 조각내 이어 붙인다 — 리터럴로 쓰면 이 테스트가 자기 자신을 잡는다.
        let (async_decl, sync_decl) = (concat!("pub async fn ", "fm_"), concat!("pub fn ", "fm_"));
        let mut seen = 0;
        for (at, _) in src.match_indices(async_decl) {
            let body_end = at + src[at..].find("\n}\n").expect("end of fn");
            let name = src[at + "pub async fn ".len()..].split('(').next().unwrap_or_default();
            assert!(
                src[at..body_end].contains("file_manager_window_guard(&window)?"),
                "{name} 가 창 가드를 부르지 않는다"
            );
            assert!(src[..at].trim_end().ends_with("#[tauri::command(async)]"), "{name} 는 #[tauri::command(async)] 여야 한다");
            seen += 1;
        }
        // 다른 모양(동기 `pub fn`)으로 선언해 이 검사를 비껴가지 못하게.
        assert!(!src.contains(sync_decl), "fm_ 커맨드는 pub async fn 으로 선언한다");
        assert_eq!(seen, 20,"fm_ 커맨드 수가 바뀌었다 — lib.rs invoke_handler 와 이 숫자를 함께 고쳐라");
    }
}
