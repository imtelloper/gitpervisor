//! 호스트 net 상태 폴더의 `host.json` — 켬/끔 · 릴레이 URL · 페어 목록의 정본(설계서 §9.4).
//!
//! GUI 가 쓰는 settings.json 에 두지 않는 이유: 정본이 GUI 쪽 파일에 있으면 "껐다고 믿는데 듣고 있는" 상태가 생기고
//! 세션 잠금(§5.7)이 무의미해진다. 자식 모드에는 무인 플래그·PIN 필드가 없다 — 그것들은 서비스 모드(M2)의 파일에만 있다.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use gpv_remote_core::host_address::{decode_viewer_id, validate_relay_urls, ENDPOINT_ID_BYTES};
use gpv_remote_core::host_control_messages::{RemoteHostPeer, DEFAULT_HOST_RELAY_URLS};
use serde::{Deserialize, Serialize};

pub const HOST_CONFIG_FILE_NAME: &str = "host.json";
pub const HOST_KEY_FILE_NAME: &str = "host.key";
pub const HOST_AUDIT_FILE_NAME: &str = "audit.log";
pub const HOST_PID_FILE_NAME: &str = "host.pid";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPeerRecord {
    #[serde(flatten)]
    pub peer: RemoteHostPeer,
    /// 이 기기에 제어를 허용한 적이 있는가 — 없으면 승인 창이 [제어 허용]을 10초 묶는다(§5.4).
    #[serde(default)]
    pub control_granted_before: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostConfigFile {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub relay_urls: Vec<String>,
    #[serde(default)]
    pub peers: Vec<HostPeerRecord>,
    /// 제어 세션 유휴 끊김(분, 0 = 끔). 이 필드 전의 파일은 끔으로 읽는다.
    #[serde(default)]
    pub idle_disconnect_minutes: u32,
}

impl HostConfigFile {
    pub fn never_enabled() -> Self {
        Self { relay_urls: DEFAULT_HOST_RELAY_URLS.iter().map(|url| url.to_string()).collect(), ..Self::default() }
    }

    pub fn peer_index_of_key(&self, viewer_key: &[u8; ENDPOINT_ID_BYTES]) -> Option<usize> {
        self.peers.iter().position(|record| decode_viewer_id(&record.peer.viewer_id).as_ref() == Ok(viewer_key))
    }
}

pub struct HostStateDir {
    dir: PathBuf,
}

impl HostStateDir {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn ensure_exists(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)
    }

    /// 파일이 없으면 한 번도 켠 적 없는 것 — 기본값(꺼짐 · 기본 릴레이 · 기기 없음).
    /// 손으로 고친 파일의 릴레이 URL·뷰어 ID 가 규칙 밖이면 통째로 거절한다: 일부만 읽으면 지운 적 없는 기기가 사라져 보인다.
    pub fn load_config(&self) -> io::Result<HostConfigFile> {
        let path = self.file(HOST_CONFIG_FILE_NAME);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(HostConfigFile::never_enabled()),
            Err(e) => return Err(e),
        };
        let invalid = |what: String| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {what}", path.display()));
        let config: HostConfigFile = serde_json::from_slice(&bytes).map_err(|e| invalid(format!("not valid host state JSON (line {}, column {})", e.line(), e.column())))?;
        validate_relay_urls(&config.relay_urls).map_err(|e| invalid(e.to_string()))?;
        for record in &config.peers {
            decode_viewer_id(&record.peer.viewer_id).map_err(|e| invalid(format!("peer {}: {e}", record.peer.viewer_id)))?;
        }
        Ok(config)
    }

    /// tmp 에 쓰고 rename 한다 — 쓰는 도중 죽어도 옛 파일이 온전히 남는다.
    pub fn save_config(&self, config: &HostConfigFile) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(config).map_err(io::Error::other)?;
        write_file_atomically(&self.file(HOST_CONFIG_FILE_NAME), &bytes)
    }
}

pub fn write_file_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp_path = path.with_file_name(tmp_name);
    let mut file = std::fs::File::create(&tmp_path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp_path, path)
}

#[cfg(test)]
pub(crate) fn scratch_state_dir(label: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("gpv-rnet-{label}-{}-{serial}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_address::encode_viewer_id;

    #[test]
    fn config_round_trips_and_a_missing_file_means_never_enabled() {
        let dir = scratch_state_dir("peers");
        let store = HostStateDir::new(dir.clone());
        assert_eq!(store.load_config().unwrap(), HostConfigFile::never_enabled());
        assert!(!store.load_config().unwrap().enabled);

        let key = [7u8; ENDPOINT_ID_BYTES];
        let config = HostConfigFile {
            enabled: true,
            relay_urls: vec!["https://relay.example.com".into()],
            peers: vec![HostPeerRecord {
                peer: RemoteHostPeer { viewer_id: encode_viewer_id(&key), name: "desk".into(), allow_control: true, added_at_ms: 5, last_connected_at_ms: None, auto_approve: false },
                control_granted_before: false,
            }],
            idle_disconnect_minutes: 15,
        };
        store.save_config(&config).unwrap();
        assert_eq!(store.load_config().unwrap(), config);
        assert_eq!(config.peer_index_of_key(&key), Some(0));
        assert_eq!(config.peer_index_of_key(&[8u8; ENDPOINT_ID_BYTES]), None);
        // 덮어쓴 뒤 tmp 가 남지 않는다
        store.save_config(&HostConfigFile { enabled: false, ..config.clone() }).unwrap();
        assert!(!store.load_config().unwrap().enabled);
        assert!(!dir.join("host.json.tmp").exists());

        // 페어 항목은 GUI 로 올리는 모양(RemoteHostPeer) 그대로에 한 필드가 붙는다
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join(HOST_CONFIG_FILE_NAME)).unwrap()).unwrap();
        assert_eq!(json["peers"][0]["name"], "desk");
        assert_eq!(json["peers"][0]["controlGrantedBefore"], false);
        assert_eq!(json["relayUrls"][0], "https://relay.example.com");
        assert_eq!(json["idleDisconnectMinutes"], 15);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hand_edited_config_outside_the_rules_is_rejected_whole() {
        let dir = scratch_state_dir("peers-bad");
        let store = HostStateDir::new(dir.clone());
        for bad in [
            r#"{"enabled":true,"relayUrls":["http://relay.example.com"]}"#,
            r#"{"enabled":true,"relayUrls":["https://a.example","https://b.example","https://c.example"]}"#,
            r#"{"peers":[{"viewerId":"gpv-rv1:AAAA","name":"x","allowControl":true,"addedAtMs":1,"lastConnectedAtMs":null}]}"#,
            r#"{"enabled":"yes"}"#,
            "{",
        ] {
            std::fs::write(dir.join(HOST_CONFIG_FILE_NAME), bad).unwrap();
            assert_eq!(store.load_config().unwrap_err().kind(), io::ErrorKind::InvalidData, "{bad}");
        }
        // 빠진 필드는 기본값이다(옛 파일 · 서비스 모드가 나중에 더할 필드와 함께 읽힌다)
        std::fs::write(dir.join(HOST_CONFIG_FILE_NAME), r#"{"enabled":true,"futureField":1}"#).unwrap();
        assert_eq!(store.load_config().unwrap(), HostConfigFile { enabled: true, relay_urls: vec![], peers: vec![], idle_disconnect_minutes: 0 });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
