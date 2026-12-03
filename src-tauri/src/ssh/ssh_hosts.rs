//! SSH 호스트 목록(`ssh-hosts.json`) — 저장 전 검사(순수 함수)와 읽기·쓰기. 비밀은 넣지 않는다(설계 S-K8).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_ssh;

const SSH_HOSTS_FILE: &str = "ssh-hosts.json";
const SSH_HOSTS_KEY: &str = "hosts";
const SSH_HOST_FIELD_MAX: usize = 255;

/// 읽고-고치고-쓰기를 한 줄로 세운다. 파일 쓰기 자체는 `save_json` 이 원자적이지만, 편집 저장과 접속 시각 기록이
/// 겹치면 둘 다 옛 목록을 읽고 나중에 쓴 쪽이 먼저 쓴 쪽을 지운다.
static SSH_HOSTS_LOCK: Mutex<()> = Mutex::new(());

/// 설계 §5. TS `SshHost`(src/lib/ipc.ts)와 같은 모양이다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHost {
    pub id: String,
    pub label: String,
    pub group: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub identity_file: Option<String>,
    pub last_connected_at_ms: Option<i64>,
}

pub fn ssh_hosts_load(app: &AppHandle) -> Vec<SshHost> {
    crate::state::load_json(app, SSH_HOSTS_FILE, SSH_HOSTS_KEY).unwrap_or_default()
}

fn ssh_hosts_store(app: &AppHandle, hosts: &[SshHost]) -> Result<(), IpcError> {
    crate::state::save_json(app, SSH_HOSTS_FILE, SSH_HOSTS_KEY, &hosts, text_ssh::ssh_hosts_save_label())
}

pub fn ssh_host_get(app: &AppHandle, id: &str) -> Option<SshHost> {
    ssh_hosts_load(app).into_iter().find(|h| h.id == id)
}

/// 검사 → 넣기/바꾸기 → 저장. 돌려주는 값이 저장된 그대로다(id 가 새로 생겼을 수 있다).
pub fn ssh_host_put(app: &AppHandle, host: SshHost) -> Result<SshHost, IpcError> {
    let home = crate::claude_usage::home_dir();
    let host = ssh_host_check(host, home.as_deref()).map_err(|m| IpcError::new(ErrorCode::Io, m))?;
    let _guard = SSH_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hosts = ssh_hosts_load(app);
    let saved = ssh_host_upsert(&mut hosts, host, || uuid::Uuid::new_v4().to_string())
        .map_err(|m| IpcError::new(ErrorCode::NotFound, m))?;
    ssh_hosts_store(app, &hosts)?;
    Ok(saved)
}

/// 없는 id 는 성공으로 본다 — 다른 창에서 먼저 지운 것과 결과가 같다.
pub fn ssh_host_remove(app: &AppHandle, id: &str) -> Result<(), IpcError> {
    let _guard = SSH_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hosts = ssh_hosts_load(app);
    let before = hosts.len();
    hosts.retain(|h| h.id != id);
    if hosts.len() == before {
        return Ok(());
    }
    ssh_hosts_store(app, &hosts)
}

/// 접속(인증 성공) 시각 — 목록 정렬에 쓴다. 그새 지워진 호스트면 아무것도 하지 않는다.
pub fn ssh_host_mark_connected(app: &AppHandle, id: &str, at_ms: i64) -> Result<(), IpcError> {
    let _guard = SSH_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hosts = ssh_hosts_load(app);
    let Some(h) = hosts.iter_mut().find(|h| h.id == id) else {
        return Ok(());
    };
    h.last_connected_at_ms = Some(at_ms);
    ssh_hosts_store(app, &hosts)
}

/// 빈 id = 새 호스트(새 id), 아니면 같은 id 를 바꾼다. 접속 시각은 프런트 값을 믿지 않고 저장된 것을 지킨다.
fn ssh_host_upsert(
    hosts: &mut Vec<SshHost>,
    mut host: SshHost,
    new_id: impl FnOnce() -> String,
) -> Result<SshHost, String> {
    if host.id.is_empty() {
        host.id = new_id();
        host.last_connected_at_ms = None;
        hosts.push(host.clone());
        return Ok(host);
    }
    let Some(slot) = hosts.iter_mut().find(|h| h.id == host.id) else {
        return Err(text_ssh::ssh_host_not_found(&host.id));
    };
    host.last_connected_at_ms = slot.last_connected_at_ms;
    *slot = host.clone();
    Ok(host)
}

/// 저장 전 검사(설계 §5) — 앞뒤 공백을 걷고, 빈 선택 값은 None 으로, `~/` 키 경로는 편다.
/// 이름·주소는 터미널 안내문에 그대로 찍히므로 제어 문자를 막는다(이스케이프 시퀀스 주입).
pub fn ssh_host_check(host: SshHost, home: Option<&Path>) -> Result<SshHost, String> {
    let label = host.label.trim().to_string();
    let addr = host.host.trim().to_string();
    let user = ssh_non_empty(host.user);
    let group = ssh_non_empty(host.group);
    let identity_file = ssh_non_empty(host.identity_file);

    ssh_check_text(&label, text_ssh::ssh_field_label(), false)?;
    ssh_check_text(&addr, text_ssh::ssh_field_host(), true)?;
    if let Some(u) = &user {
        ssh_check_text(u, text_ssh::ssh_field_user(), true)?;
    }
    if let Some(g) = &group {
        ssh_check_text(g, text_ssh::ssh_field_group(), false)?;
    }
    if host.port == Some(0) {
        return Err(text_ssh::ssh_host_port_invalid().to_string());
    }
    let identity_file = match identity_file {
        None => None,
        Some(raw) => {
            if raw.chars().any(char::is_control) {
                return Err(text_ssh::ssh_host_field_has_control(text_ssh::ssh_field_identity_file()));
            }
            let path = ssh_expand_tilde(&raw, home).ok_or_else(|| text_ssh::ssh_host_identity_not_absolute(&raw))?;
            if !path.is_absolute() {
                return Err(text_ssh::ssh_host_identity_not_absolute(&raw));
            }
            Some(path.to_string_lossy().into_owned())
        }
    };
    Ok(SshHost {
        id: host.id,
        label,
        group,
        host: addr,
        port: host.port,
        user,
        identity_file,
        last_connected_at_ms: host.last_connected_at_ms,
    })
}

fn ssh_non_empty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `no_space`: 주소·사용자처럼 한 낱말이어야 하는 칸.
fn ssh_check_text(v: &str, field: &str, no_space: bool) -> Result<(), String> {
    if v.is_empty() {
        return Err(text_ssh::ssh_host_field_empty(field));
    }
    if no_space && v.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(text_ssh::ssh_host_field_has_space_or_control(field));
    }
    if v.chars().any(char::is_control) {
        return Err(text_ssh::ssh_host_field_has_control(field));
    }
    if v.len() > SSH_HOST_FIELD_MAX {
        return Err(text_ssh::ssh_host_field_too_long(field, SSH_HOST_FIELD_MAX));
    }
    Ok(())
}

/// `~` · `~/x` · `~\x` 를 홈 아래로 편다. 홈을 모르면 None. `~user/` 꼴은 펴지 않는다(그대로 돌려줘 절대 경로 검사에서 걸린다).
pub(crate) fn ssh_expand_tilde(raw: &str, home: Option<&Path>) -> Option<PathBuf> {
    let rest = if raw == "~" {
        Some("")
    } else {
        raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
    };
    match rest {
        Some(rest) => home.map(|h| if rest.is_empty() { h.to_path_buf() } else { h.join(rest) }),
        None => Some(PathBuf::from(raw)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_sample() -> SshHost {
        SshHost {
            id: String::new(),
            label: " web-1 ".into(),
            group: Some("  ".into()),
            host: " 10.0.0.5 ".into(),
            port: None,
            user: Some("deploy".into()),
            identity_file: None,
            last_connected_at_ms: Some(5),
        }
    }

    #[test]
    fn ssh_host_check_trims_and_drops_empty_optionals() {
        let h = ssh_host_check(ssh_sample(), None).expect("ok");
        assert_eq!(h.label, "web-1");
        assert_eq!(h.host, "10.0.0.5");
        assert_eq!(h.group, None);
        assert_eq!(h.user.as_deref(), Some("deploy"));
    }

    #[test]
    fn ssh_host_check_rejects_bad_fields() {
        let bad = |f: fn(&mut SshHost)| {
            let mut h = ssh_sample();
            f(&mut h);
            ssh_host_check(h, None).is_err()
        };
        assert!(bad(|h| h.label = "  ".into()));
        assert!(bad(|h| h.host = String::new()));
        assert!(bad(|h| h.host = "a b".into()));
        assert!(bad(|h| h.host = "a\tb".into()));
        assert!(bad(|h| h.user = Some("de ploy".into())));
        assert!(bad(|h| h.user = Some("x\u{1b}[2J".into())));
        assert!(bad(|h| h.label = "evil\u{1b}]0;title\u{7}".into()));
        assert!(bad(|h| h.host = "h".repeat(256)));
        assert!(!bad(|h| h.host = "h".repeat(255)));
        assert!(bad(|h| h.port = Some(0)));
        assert!(!bad(|h| h.port = Some(2222)));
        // 이름은 공백을 받는다(한 낱말일 필요가 없다).
        assert!(!bad(|h| h.label = "운영 서버 1".into()));
    }

    #[test]
    fn ssh_host_check_identity_file_must_be_absolute_and_expands_tilde() {
        let home = std::env::temp_dir().join("gpv-ssh-home");
        let mut h = ssh_sample();
        h.identity_file = Some("~/.ssh/id_ed25519".into());
        let got = ssh_host_check(h.clone(), Some(&home)).expect("expand");
        assert_eq!(got.identity_file.map(PathBuf::from), Some(home.join(".ssh/id_ed25519")));

        h.identity_file = Some("relative/id_rsa".into());
        assert!(ssh_host_check(h.clone(), Some(&home)).is_err());
        // 홈을 모르면 ~ 는 펼 수 없다 → 거절.
        h.identity_file = Some("~/.ssh/id_rsa".into());
        assert!(ssh_host_check(h.clone(), None).is_err());
        h.identity_file = Some(String::new());
        assert_eq!(ssh_host_check(h, None).expect("empty = none").identity_file, None);
    }

    #[test]
    fn ssh_host_upsert_new_replace_and_missing() {
        let mut hosts = Vec::new();
        let a = ssh_host_upsert(&mut hosts, ssh_sample(), || "id-a".into()).expect("new");
        assert_eq!(a.id, "id-a");
        // 새 호스트는 접속한 적이 없다 — 프런트가 보낸 값을 받지 않는다.
        assert_eq!(a.last_connected_at_ms, None);
        hosts[0].last_connected_at_ms = Some(42);

        let mut edit = a.clone();
        edit.label = "renamed".into();
        edit.last_connected_at_ms = None;
        let b = ssh_host_upsert(&mut hosts, edit, || unreachable!()).expect("replace");
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].label, "renamed");
        assert_eq!(b.last_connected_at_ms, Some(42));

        let mut ghost = a;
        ghost.id = "gone".into();
        assert!(ssh_host_upsert(&mut hosts, ghost, || unreachable!()).is_err());
    }

    /// 복제(SshPanel)는 빈 id 로 저장한다 — 새 id 에는 원본의 비밀이 따라오지 않는다.
    #[test]
    fn ssh_host_duplicate_gets_no_secrets() {
        use crate::ssh::ssh_secrets::{SshMemorySecretStore, SshSecretKind, SshSecretStore};
        use gpv_remote_core::redacted::Redacted;

        let store = SshMemorySecretStore::default();
        let mut hosts = Vec::new();
        let a = ssh_host_upsert(&mut hosts, ssh_sample(), || "id-a".into()).expect("new");
        for kind in [SshSecretKind::Password, SshSecretKind::Passphrase] {
            store.ssh_secret_write(&a.id, kind, &Redacted::new("s".into())).expect("write");
        }
        let copy = ssh_host_upsert(&mut hosts, SshHost { id: String::new(), ..a.clone() }, || "id-b".into()).expect("copy");
        assert_ne!(copy.id, a.id);
        assert!(store.ssh_secret_read(&copy.id, SshSecretKind::Password).is_none());
        assert!(store.ssh_secret_read(&copy.id, SshSecretKind::Passphrase).is_none());
        assert!(store.ssh_has(&a.id, SshSecretKind::Password));
    }
}
