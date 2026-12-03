//! SSH 호스트 목록 커맨드(설계 DOCS/ssh-manager-design.md §5) — 저장·검사·파서는 `crate::ssh` 에 있고 여기는 얇게 잇는다.
//! 접속 자체는 커맨드가 아니라 `term_open` 의 `ssh_host_id` 다(터미널 세션 자리에 끼운다).

use tauri::AppHandle;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_ssh;
use crate::ssh::ssh_config_import::{ssh_config_candidates_from_home, SshConfigCandidate};
use crate::ssh::ssh_hosts::{self, SshHost};

#[tauri::command(async)]
pub fn ssh_hosts_list(app: AppHandle) -> Result<Vec<SshHost>, IpcError> {
    Ok(ssh_hosts::ssh_hosts_load(&app))
}

/// `host.id` 가 빈 문자열이면 새로 만든다. 돌려주는 값이 저장된 그대로다(정리된 값 · 새 id).
#[tauri::command(async)]
pub fn ssh_host_save(app: AppHandle, host: SshHost) -> Result<SshHost, IpcError> {
    ssh_hosts::ssh_host_put(&app, host)
}

#[tauri::command(async)]
pub fn ssh_host_delete(app: AppHandle, id: String) -> Result<(), IpcError> {
    ssh_hosts::ssh_host_remove(&app, &id)
}

/// `~/.ssh/config` 의 가져오기 후보. config 가 없으면 빈 목록.
#[tauri::command(async)]
pub fn ssh_config_import_candidates() -> Result<Vec<SshConfigCandidate>, IpcError> {
    let home = crate::claude_usage::home_dir()
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_ssh::ssh_home_not_found()))?;
    ssh_config_candidates_from_home(&home).map_err(|m| IpcError::new(ErrorCode::Io, m))
}
