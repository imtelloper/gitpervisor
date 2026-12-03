//! SSH 호스트 목록 커맨드(설계 DOCS/ssh-manager-design.md §5) — 저장·검사·파서는 `crate::ssh` 에 있고 여기는 얇게 잇는다.
//! 접속 자체는 커맨드가 아니라 `term_open` 의 `ssh_host_id` 다(터미널 세션 자리에 끼운다).

use gpv_remote_core::redacted::Redacted;
use serde::Serialize;
use tauri::AppHandle;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_ssh;
use crate::ssh::ssh_config_import::{ssh_config_candidates_from_home, SshConfigCandidate};
use crate::ssh::ssh_hosts::{self, SshHost};
use crate::ssh::ssh_secrets::{ssh_host_secrets_forget, SshKeyringStore, SshSecretKind, SshSecretStore};

#[tauri::command(async)]
pub fn ssh_hosts_list(app: AppHandle) -> Result<Vec<SshHost>, IpcError> {
    Ok(ssh_hosts::ssh_hosts_load(&app))
}

/// `host.id` 가 빈 문자열이면 새로 만든다. 돌려주는 값이 저장된 그대로다(정리된 값 · 새 id).
#[tauri::command(async)]
pub fn ssh_host_save(app: AppHandle, host: SshHost) -> Result<SshHost, IpcError> {
    ssh_hosts::ssh_host_put(&app, host)
}

/// 비밀을 먼저 지운다 — 키체인이 실패하면 호스트가 남아 다시 지울 수 있다(반대 순서면 고아 자격 증명이 남는다).
#[tauri::command(async)]
pub fn ssh_host_delete(app: AppHandle, id: String) -> Result<(), IpcError> {
    ssh_host_secrets_forget(&SshKeyringStore, &id)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_ssh::ssh_secret_delete_failed(&e)))?;
    ssh_hosts::ssh_host_remove(&app, &id)
}

/// TS `SshHostSecretState`(src/lib/ipc.ts). 값은 돌려주지 않는다 — 있다/없다만.
#[derive(Serialize)]
pub struct SshHostSecretState {
    pub password: bool,
    pub passphrase: bool,
}

#[tauri::command(async)]
pub fn ssh_host_secret_state(id: String) -> Result<SshHostSecretState, IpcError> {
    let store = SshKeyringStore;
    Ok(SshHostSecretState {
        password: store.ssh_secret_read(&id, SshSecretKind::Password).is_some(),
        passphrase: store.ssh_secret_read(&id, SshSecretKind::Passphrase).is_some(),
    })
}

/// `value` None = 지우기. 빈 문자열은 거절한다(지우려면 None). 없는 호스트에는 저장하지 않는다(고아 자격 증명).
#[tauri::command(async)]
pub fn ssh_host_secret_set(
    app: AppHandle,
    id: String,
    kind: SshSecretKind,
    value: Option<Redacted<String>>,
) -> Result<(), IpcError> {
    let store = SshKeyringStore;
    let Some(value) = value else {
        return store
            .ssh_secret_delete(&id, kind)
            .map_err(|e| IpcError::new(ErrorCode::Io, text_ssh::ssh_secret_delete_failed(&e)));
    };
    if value.expose().is_empty() {
        return Err(IpcError::new(ErrorCode::Io, text_ssh::ssh_secret_empty()));
    }
    if ssh_hosts::ssh_host_get(&app, &id).is_none() {
        return Err(IpcError::new(ErrorCode::NotFound, text_ssh::ssh_host_not_found(&id)));
    }
    store
        .ssh_secret_write(&id, kind, &value)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_ssh::ssh_secret_save_failed(&e)))
}

/// `~/.ssh/config` 의 가져오기 후보. config 가 없으면 빈 목록.
#[tauri::command(async)]
pub fn ssh_config_import_candidates() -> Result<Vec<SshConfigCandidate>, IpcError> {
    let home = crate::claude_usage::home_dir()
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_ssh::ssh_home_not_found()))?;
    ssh_config_candidates_from_home(&home).map_err(|m| IpcError::new(ErrorCode::Io, m))
}
