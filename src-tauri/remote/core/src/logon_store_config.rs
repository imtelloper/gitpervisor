//! 로그온 화면 서비스의 사본 저장소 `%ProgramData%\Gitpervisor\remote-logon\` 의 파일 이름과 `logon.json` 해석
//! (DOCS/remote-logon-screen-design.md §3.2) — 쓰는 쪽(메인 exe 의 승격 단계)과 읽는 쪽(도우미의 서비스 본체)이 같은 모양을 쓰게 core 에 둔다.

use std::path::{Path, PathBuf};

use crate::host_address::decode_viewer_id;
use crate::host_config_file::HostPeerRecord;
use crate::host_control_messages::RemoteHostPeer;
use crate::logon_store_check::is_plain_sid_string;

pub const LOGON_STORE_PARENT_DIR_NAME: &str = "Gitpervisor";
pub const LOGON_STORE_DIR_NAME: &str = "remote-logon";
pub const LOGON_STORE_CONFIG_FILE_NAME: &str = "logon.json";
pub const LOGON_STORE_HOST_KEY_FILE_NAME: &str = "host.key";
pub const LOGON_STORE_AUDIT_FILE_NAME: &str = "audit.log";
pub const LOGON_STORE_HANDOVER_FILE_NAME: &str = "handover.json";
pub const LOGON_STORE_SAS_POLICY_FILE_NAME: &str = "sas-policy.json";
pub const LOGON_STORE_REVOKE_QUEUE_DIR_NAME: &str = "revoke-queue";
/// 서비스 자체 로그 — 설계서에 자리가 없어 저장소 안에 둔다. 저장소 검사를 통과했을 때만 쓴다(검사에 걸린 폴더는 남이 심은 정션일 수 있다).
pub const LOGON_SERVICE_LOG_FILE_NAME: &str = "service.log";

pub struct LogonStorePaths {
    pub parent: PathBuf,
    pub store: PathBuf,
    pub config: PathBuf,
    pub host_key: PathBuf,
    pub audit_log: PathBuf,
    pub handover: PathBuf,
    pub sas_policy: PathBuf,
    pub revoke_queue: PathBuf,
    pub service_log: PathBuf,
}

pub fn logon_store_paths(program_data: &Path) -> LogonStorePaths {
    let parent = program_data.join(LOGON_STORE_PARENT_DIR_NAME);
    let store = parent.join(LOGON_STORE_DIR_NAME);
    LogonStorePaths {
        config: store.join(LOGON_STORE_CONFIG_FILE_NAME),
        host_key: store.join(LOGON_STORE_HOST_KEY_FILE_NAME),
        audit_log: store.join(LOGON_STORE_AUDIT_FILE_NAME),
        handover: store.join(LOGON_STORE_HANDOVER_FILE_NAME),
        sas_policy: store.join(LOGON_STORE_SAS_POLICY_FILE_NAME),
        revoke_queue: store.join(LOGON_STORE_REVOKE_QUEUE_DIR_NAME),
        service_log: store.join(LOGON_SERVICE_LOG_FILE_NAME),
        parent,
        store,
    }
}

/// `logon.json`(§3.2 표). 기기는 시작 프레임에 그대로 넣을 모양(`HostPeerRecord`)으로 들고 있다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonStoreConfig {
    pub owner_sid: String,
    pub relay_urls: Vec<String>,
    pub peers: Vec<HostPeerRecord>,
    pub endpoint_id: String,
    pub enabled_at_utc: Option<String>,
    pub app_version: Option<String>,
}

pub fn logon_store_peer(viewer_id: &str, name: &str) -> HostPeerRecord {
    // 로그온 화면에는 승인할 사람이 없다 — 사본의 기기는 지금의 승인 경로가 그대로 `AutoGranted` 를 내도록 켜서 담는다(§4.1 4)
    HostPeerRecord {
        peer: RemoteHostPeer {
            viewer_id: viewer_id.to_string(),
            name: name.to_string(),
            allow_control: true,
            added_at_ms: 0,
            last_connected_at_ms: None,
            auto_approve: true,
            logon_access: true,
        },
        control_granted_before: true,
    }
}

/// 틀린 것이 하나라도 있으면 통째로 거절한다 — 받지 않는 쪽으로만 틀린다. `allowControl` 이 거짓인 기기는 빼고 읽는다(켤 수 있는 것은
/// 제어 허용 기기뿐이다, §3.3).
pub fn parse_logon_store_config(bytes: &[u8]) -> Result<LogonStoreConfig, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| format!("logon.json is not JSON: {e}"))?;
    let text = |field: &str| value.get(field).and_then(|v| v.as_str()).map(str::to_string);
    let owner_sid = text("ownerSid").ok_or("logon.json has no ownerSid")?;
    if !is_plain_sid_string(&owner_sid) {
        return Err(format!("logon.json ownerSid {owner_sid:?} is not a SID"));
    }
    let endpoint_id = text("endpointId").filter(|id| !id.trim().is_empty()).ok_or("logon.json has no endpointId")?;
    let relay_urls: Vec<String> = value
        .get("relayUrls")
        .and_then(|v| v.as_array())
        .ok_or("logon.json has no relayUrls array")?
        .iter()
        .map(|url| url.as_str().map(str::to_string).ok_or_else(|| format!("logon.json relayUrls holds a non-string {url}")))
        .collect::<Result<_, _>>()?;
    let mut peers = Vec::new();
    for entry in value.get("peers").and_then(|v| v.as_array()).ok_or("logon.json has no peers array")? {
        let viewer_id = entry.get("viewerId").and_then(|v| v.as_str()).ok_or_else(|| format!("logon.json peer {entry} has no viewerId"))?;
        decode_viewer_id(viewer_id).map_err(|e| format!("logon.json peer {viewer_id}: {e}"))?;
        let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or_default();
        if entry.get("allowControl").and_then(|v| v.as_bool()) == Some(true) {
            peers.push(logon_store_peer(viewer_id, name));
        }
    }
    Ok(LogonStoreConfig { owner_sid, relay_urls, peers, endpoint_id, enabled_at_utc: text("enabledAtUtc"), app_version: text("appVersion") })
}

/// 회수 뒤 다시 쓸 때 — 승격 단계가 쓴 모양 그대로.
pub fn encode_logon_store_config(config: &LogonStoreConfig) -> Vec<u8> {
    let peers: Vec<serde_json::Value> =
        config.peers.iter().map(|record| serde_json::json!({ "viewerId": record.peer.viewer_id, "name": record.peer.name, "allowControl": true })).collect();
    let mut value = serde_json::json!({ "ownerSid": config.owner_sid, "relayUrls": config.relay_urls, "peers": peers, "endpointId": config.endpoint_id });
    if let Some(at) = &config.enabled_at_utc {
        value["enabledAtUtc"] = serde_json::json!(at);
    }
    if let Some(version) = &config.app_version {
        value["appVersion"] = serde_json::json!(version);
    }
    let mut bytes = serde_json::to_vec_pretty(&value).expect("a JSON value always serializes");
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_address::{encode_viewer_id, ENDPOINT_ID_BYTES};

    fn viewer(byte: u8) -> String {
        encode_viewer_id(&[byte; ENDPOINT_ID_BYTES])
    }

    // Windows 경로를 Path::join 으로 잇는다 — Linux 에서는 역슬래시가 구분자가 아니라 같은 값이 나오지 않는다. 저장소는 Windows 서비스 전용
    #[cfg(windows)]
    #[test]
    fn store_paths_live_under_program_data_gitpervisor_remote_logon() {
        let paths = logon_store_paths(Path::new(r"C:\ProgramData"));
        assert_eq!(paths.parent, Path::new(r"C:\ProgramData\Gitpervisor"));
        assert_eq!(paths.store, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon"));
        assert_eq!(paths.config, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\logon.json"));
        assert_eq!(paths.host_key, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\host.key"));
        assert_eq!(paths.revoke_queue, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\revoke-queue"));
        assert_eq!(paths.service_log, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\service.log"));
        assert_eq!(paths.audit_log, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\audit.log"));
    }

    #[test]
    fn logon_json_round_trips_and_bootstrap_peers_are_auto_approved_control_peers() {
        let json = serde_json::json!({
            "ownerSid": "S-1-5-21-1-2-3-1001",
            "relayUrls": ["https://relay.example"],
            "peers": [
                { "viewerId": viewer(1), "name": "desk", "allowControl": true },
                { "viewerId": viewer(2), "name": "view-only", "allowControl": false },
            ],
            "endpointId": "EP",
            "enabledAtUtc": "2026-12-09T00:00:00Z",
            "appVersion": "0.24.0",
            "futureField": 1,
        });
        let config = parse_logon_store_config(json.to_string().as_bytes()).unwrap();
        assert_eq!(config.owner_sid, "S-1-5-21-1-2-3-1001");
        assert_eq!(config.peers.len(), 1, "a peer without allowControl never enters the copy");
        let peer = &config.peers[0].peer;
        assert_eq!((peer.viewer_id.as_str(), peer.name.as_str()), (viewer(1).as_str(), "desk"));
        assert!(peer.auto_approve && peer.allow_control && peer.logon_access);
        assert_eq!(parse_logon_store_config(&encode_logon_store_config(&config)).unwrap(), config);
    }

    #[test]
    fn logon_json_with_anything_wrong_is_refused_whole() {
        let base = || serde_json::json!({ "ownerSid": "S-1-5-21-1-1001", "relayUrls": ["https://r"], "peers": [], "endpointId": "EP" });
        assert!(parse_logon_store_config(base().to_string().as_bytes()).is_ok());
        let broken: [(&str, serde_json::Value); 6] = [
            ("ownerSid", serde_json::json!("S-1-5-21)(A;;GA;;;WD")),
            ("ownerSid", serde_json::Value::Null),
            ("endpointId", serde_json::json!("  ")),
            ("relayUrls", serde_json::json!([1])),
            ("peers", serde_json::json!([{ "viewerId": "not-a-viewer", "name": "x", "allowControl": true }])),
            ("peers", serde_json::json!({})),
        ];
        for (field, value) in broken {
            let mut json = base();
            json[field] = value.clone();
            assert!(parse_logon_store_config(json.to_string().as_bytes()).is_err(), "{field} = {value}");
        }
        assert!(parse_logon_store_config(b"not json").is_err());
    }
}
