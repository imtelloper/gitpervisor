//! 호스트별 비밀번호 · 키 패스프레이즈를 OS 키체인에 둔다(설계 DOCS/ssh-manager-design.md §7 S3). `ssh-hosts.json` 에는
//! 넣지 않는다. 서비스명 `gitpervisor-ssh`, 계정 = `<호스트 id>:password` · `<호스트 id>:passphrase`.
//!
//! 저장소가 trait 인 이유: 접속 코드(ssh_connect.rs)의 테스트가 실제 키체인(Windows 자격 증명 관리자)에 쓰지 않게 —
//! 구현이 실제(keyring)와 테스트용 메모리 둘이다. 값은 `Redacted` 로 감싸 Debug · 로그에 찍히지 않게 한다.

use std::sync::Arc;

use gpv_remote_core::redacted::Redacted;
use serde::{Deserialize, Serialize};

const SSH_KEYRING_SERVICE: &str = "gitpervisor-ssh";

/// TS `SshSecretKind`(src/lib/ipc.ts)와 같은 모양이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SshSecretKind {
    Password,
    Passphrase,
}

impl SshSecretKind {
    fn ssh_secret_account(self, host_id: &str) -> String {
        let suffix = match self {
            SshSecretKind::Password => "password",
            SshSecretKind::Passphrase => "passphrase",
        };
        format!("{host_id}:{suffix}")
    }
}

/// 읽기 실패는 "저장된 것 없음"으로 본다(구현이 값 없이 로그 한 줄). 쓰기 · 지우기 실패는 사용자에게 보일 사유를 돌려준다.
/// 지우기는 없던 것을 지워도 성공이다.
pub trait SshSecretStore: Send + Sync {
    fn ssh_secret_read(&self, host_id: &str, kind: SshSecretKind) -> Option<Redacted<String>>;
    fn ssh_secret_write(&self, host_id: &str, kind: SshSecretKind, value: &Redacted<String>) -> Result<(), String>;
    fn ssh_secret_delete(&self, host_id: &str, kind: SshSecretKind) -> Result<(), String>;
}

pub struct SshKeyringStore;

impl SshKeyringStore {
    fn ssh_keyring_entry(host_id: &str, kind: SshSecretKind) -> Result<keyring::Entry, keyring::Error> {
        keyring::Entry::new(SSH_KEYRING_SERVICE, &kind.ssh_secret_account(host_id))
    }
}

impl SshSecretStore for SshKeyringStore {
    fn ssh_secret_read(&self, host_id: &str, kind: SshSecretKind) -> Option<Redacted<String>> {
        match Self::ssh_keyring_entry(host_id, kind).and_then(|e| e.get_password()) {
            Ok(v) => Some(Redacted::new(v)),
            Err(keyring::Error::NoEntry) => None,
            Err(e) => {
                log::warn!("ssh keychain read failed {}: {e}", kind.ssh_secret_account(host_id));
                None
            }
        }
    }

    fn ssh_secret_write(&self, host_id: &str, kind: SshSecretKind, value: &Redacted<String>) -> Result<(), String> {
        Self::ssh_keyring_entry(host_id, kind)
            .and_then(|e| e.set_password(value.expose()))
            .map_err(|e| e.to_string())
    }

    fn ssh_secret_delete(&self, host_id: &str, kind: SshSecretKind) -> Result<(), String> {
        match Self::ssh_keyring_entry(host_id, kind).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// 접속 하나가 쓰는 "이 호스트의 비밀" — `SshClientEnv.secrets`. 저장된 호스트가 아닌 접속(테스트)은 None 이다.
pub struct SshHostSecrets {
    pub host_id: String,
    pub store: Arc<dyn SshSecretStore>,
}

impl SshHostSecrets {
    pub fn ssh_keyring(host_id: &str) -> Self {
        Self {
            host_id: host_id.to_string(),
            store: Arc::new(SshKeyringStore),
        }
    }

    pub fn ssh_secret_read(&self, kind: SshSecretKind) -> Option<Redacted<String>> {
        self.store.ssh_secret_read(&self.host_id, kind)
    }

    pub fn ssh_secret_delete(&self, kind: SshSecretKind) -> Result<(), String> {
        self.store.ssh_secret_delete(&self.host_id, kind)
    }
}

/// 호스트를 지울 때 그 호스트의 비밀 둘을 지운다. 하나가 실패해도 나머지는 지워 본다.
pub fn ssh_host_secrets_forget(store: &dyn SshSecretStore, host_id: &str) -> Result<(), String> {
    let mut failed = Vec::new();
    for kind in [SshSecretKind::Password, SshSecretKind::Passphrase] {
        if let Err(e) = store.ssh_secret_delete(host_id, kind) {
            failed.push(e);
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("; "))
    }
}

/// 테스트용 — 실제 키체인을 건드리지 않는다.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct SshMemorySecretStore {
    pub values: std::sync::Mutex<std::collections::HashMap<(String, SshSecretKind), String>>,
}

#[cfg(test)]
impl SshMemorySecretStore {
    pub fn ssh_has(&self, host_id: &str, kind: SshSecretKind) -> bool {
        self.values
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&(host_id.to_string(), kind))
    }
}

#[cfg(test)]
impl SshSecretStore for SshMemorySecretStore {
    fn ssh_secret_read(&self, host_id: &str, kind: SshSecretKind) -> Option<Redacted<String>> {
        let values = self.values.lock().unwrap_or_else(|e| e.into_inner());
        values.get(&(host_id.to_string(), kind)).cloned().map(Redacted::new)
    }

    fn ssh_secret_write(&self, host_id: &str, kind: SshSecretKind, value: &Redacted<String>) -> Result<(), String> {
        let mut values = self.values.lock().unwrap_or_else(|e| e.into_inner());
        values.insert((host_id.to_string(), kind), value.expose().clone());
        Ok(())
    }

    fn ssh_secret_delete(&self, host_id: &str, kind: SshSecretKind) -> Result<(), String> {
        let mut values = self.values.lock().unwrap_or_else(|e| e.into_inner());
        values.remove(&(host_id.to_string(), kind));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_secret_account_names() {
        assert_eq!(SshSecretKind::Password.ssh_secret_account("h1"), "h1:password");
        assert_eq!(SshSecretKind::Passphrase.ssh_secret_account("h1"), "h1:passphrase");
    }

    #[test]
    fn ssh_host_secrets_forget_removes_both_kinds_only_for_that_host() {
        let store = SshMemorySecretStore::default();
        let v = Redacted::new("x".to_string());
        for id in ["a", "b"] {
            for kind in [SshSecretKind::Password, SshSecretKind::Passphrase] {
                store.ssh_secret_write(id, kind, &v).expect("write");
            }
        }
        ssh_host_secrets_forget(&store, "a").expect("forget");
        assert!(!store.ssh_has("a", SshSecretKind::Password));
        assert!(!store.ssh_has("a", SshSecretKind::Passphrase));
        assert!(store.ssh_has("b", SshSecretKind::Password));
        assert!(store.ssh_has("b", SshSecretKind::Passphrase));
        // 이미 없는 것을 지워도 성공(다른 창이 먼저 지웠다).
        ssh_host_secrets_forget(&store, "a").expect("forget again");
    }

    #[test]
    fn ssh_secret_value_never_prints_in_debug() {
        let store = SshMemorySecretStore::default();
        store
            .ssh_secret_write("a", SshSecretKind::Password, &Redacted::new("hunter2".to_string()))
            .expect("write");
        let read = store.ssh_secret_read("a", SshSecretKind::Password);
        assert!(!format!("{read:?}").contains("hunter2"));
    }
}
