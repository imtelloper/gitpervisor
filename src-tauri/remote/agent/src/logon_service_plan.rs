//! 로그온 화면 서비스(`--logon-service`) 본체의 OS 호출 없는 몫(DOCS/remote-logon-screen-design.md §3.2 · §3.4 · §4.1 · §4.3 · §4.4) —
//! 저장소 파일 이름 · `logon.json` 해석 · 시작 프레임의 기기 · 파이프 이름과 SDDL · `--logon-child` 인자 계약 · 감사 줄 · 기동 횟수 제한.
//!
//! Win32 실행부는 `logon_service_windows`(디스패처 · 판정 루프 · 동작 실행)와 `logon_service_win32`(API 호출)다. 이 모듈은 OS 를 가리지
//! 않는다 — 맥 감독(L2)이 저장소 해석 · 감사 줄을 같이 쓴다.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use gpv_remote_core::host_address::decode_viewer_id;
use gpv_remote_core::host_config_file::HostPeerRecord;
use gpv_remote_core::host_control_messages::{RemoteAuditEntry, RemoteHostPeer};
use gpv_remote_core::local_frame::{AGENT_LOGON_CHILD_ARG, AGENT_LOGON_CHILD_HANDED_OVER_EVENT_ARG, AGENT_LOGON_CHILD_OWNER_CONFIRMED_EVENT_ARG};
use gpv_remote_core::wire::RemoteSessionEndReason;

use crate::logon_service_decision::LogonServiceByeReason;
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
/// 접속 기록(net `host_audit.rs` 와 같은 1MiB 한 세대) · 서비스 로그 모두.
pub const LOGON_SERVICE_LOG_MAX_BYTES: u64 = 1024 * 1024;
/// handover.json · sas-policy.json 의 크기 상한 — 서비스 자신이 쓴 수십 바이트짜리다.
pub const LOGON_SMALL_STATE_FILE_MAX_BYTES: u64 = 4 * 1024;

/// 설치 폴더에서 서비스 exe 옆의 두 실행 파일(`src-tauri/tauri.remote-bins.conf.json` externalBin · `remote_host_link.rs` 와 같은 이름).
pub const LOGON_NET_EXE_FILE_NAME: &str = "gitpervisor-remote-net.exe";
pub const LOGON_GUI_EXE_FILE_NAME: &str = "gitpervisor.exe";
/// net 의 인자(`remote/net/src/lib.rs` 의 `HOST_LOGON_MODE_FLAG`).
pub const LOGON_NET_ARGS: &str = "--host --logon-mode";

/// 서비스 → net 도우미 파이프(§4.1 ②ⓑ). LS 에 읽기 · 쓰기를 주는 대신 연결한 클라이언트 PID 를 net 자식과 대조한다(ⓔ).
pub const LOGON_AGENT_PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GRGW;;;LS)";
/// 도우미 기동 상한 — net 실행당 분당 6회`[가정]`(검토 L2).
pub const LOGON_AGENT_LAUNCHES_PER_MINUTE: usize = 6;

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

fn logon_store_peer(viewer_id: &str, name: &str) -> HostPeerRecord {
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

/// `host.key` 사본은 사용자 `host.key` 의 바이트 그대로(§3.2) — 시작 프레임에는 그 텍스트를 싣는다(`LogonBootstrap.host_secret_key`).
pub fn logon_host_key_text(bytes: &[u8]) -> Result<String, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "host.key copy is not text".to_string())?.trim();
    if text.is_empty() {
        return Err("host.key copy is empty".into());
    }
    Ok(text.to_string())
}

pub fn logon_agent_pipe_name(service_process_id: u32, number: u32) -> String {
    format!(r"\\.\pipe\gitpervisor-remote-logon-agent-{service_process_id}-{number}")
}

/// 임대 파이프(§4.4) — SYSTEM 과 주인만. SID 모양이 아니면 만들지 않는다(받지 않음으로 간다).
pub fn logon_lease_pipe_sddl(owner_sid: &str) -> Option<String> {
    is_plain_sid_string(owner_sid).then(|| format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{owner_sid})"))
}

/// `--logon-child` 의 명령줄 인자(실행 파일 경로 뒤). 계약은 core `AGENT_LOGON_CHILD_ARG` 위 주석.
pub fn logon_child_command_args(owner_confirmed_event: usize, handed_over_event: usize) -> String {
    format!("{AGENT_LOGON_CHILD_ARG} {AGENT_LOGON_CHILD_OWNER_CONFIRMED_EVENT_ARG} {owner_confirmed_event} {AGENT_LOGON_CHILD_HANDED_OVER_EVENT_ARG} {handed_over_event}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogonChildArgs {
    pub owner_confirmed_event: usize,
    pub handed_over_event: usize,
}

/// 도우미 쪽(P5)이 읽는다 — 정확히 그 모양만. 다른 인자와 섞이면 None.
pub fn parse_logon_child_args(args: &[String]) -> Option<LogonChildArgs> {
    let handle = |text: &str| (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten();
    match args {
        [mode, owner_flag, owner, handed_flag, handed]
            if mode == AGENT_LOGON_CHILD_ARG && owner_flag == AGENT_LOGON_CHILD_OWNER_CONFIRMED_EVENT_ARG && handed_flag == AGENT_LOGON_CHILD_HANDED_OVER_EVENT_ARG =>
        {
            Some(LogonChildArgs { owner_confirmed_event: handle(owner)?, handed_over_event: handle(handed)? })
        }
        _ => None,
    }
}

/// §5.3 — 서비스는 Program Files 아래의 설치본으로만 돈다(dev 빌드 · 사용자 폴더에 놓인 exe 는 바로 끝난다). 경로 구성 요소 단위로
/// 대소문자만 접어 비교한다 — `C:\Program Files Evil\` 이 걸리지 않게.
pub fn logon_service_exe_location_allowed(exe: &Path, program_files_dirs: &[PathBuf]) -> bool {
    let lower = |path: &Path| path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    let exe_parts = lower(exe);
    program_files_dirs.iter().filter(|dir| !dir.as_os_str().is_empty()).any(|dir| {
        let dir_parts = lower(dir);
        exe_parts.len() > dir_parts.len() && exe_parts.starts_with(&dir_parts)
    })
}

pub fn logon_bye_reason_on_wire(reason: LogonServiceByeReason) -> RemoteSessionEndReason {
    match reason {
        LogonServiceByeReason::HostHandover => RemoteSessionEndReason::HostHandover,
        LogonServiceByeReason::ConsoleUserChanged => RemoteSessionEndReason::ConsoleUserChanged,
        LogonServiceByeReason::HostDisabled => RemoteSessionEndReason::HostDisabled,
        LogonServiceByeReason::HostShutdown => RemoteSessionEndReason::HostShutdown,
    }
}

/// `WTSINFOEX_LEVEL1_W.SessionFlags`. 모르는 값은 "풀림"으로 읽는다 — 판정이 받지 않는 쪽 · 잠그는 쪽으로 간다.
pub fn wts_session_flags_locked(session_flags: i32) -> bool {
    session_flags == 0 // WTS_SESSIONSTATE_LOCK
}

/// 분당 [`LOGON_AGENT_LAUNCHES_PER_MINUTE`] 회. net 이 새로 뜨면 새로 만든다(net 실행당).
#[derive(Default)]
pub struct LogonAgentLaunchLimiter {
    recent_ms: VecDeque<u64>,
}

impl LogonAgentLaunchLimiter {
    pub fn try_launch(&mut self, now_ms: u64) -> bool {
        while self.recent_ms.front().is_some_and(|&at| now_ms.saturating_sub(at) >= 60_000) {
            self.recent_ms.pop_front();
        }
        if self.recent_ms.len() >= LOGON_AGENT_LAUNCHES_PER_MINUTE {
            return false;
        }
        self.recent_ms.push_back(now_ms);
        true
    }
}

/// net 재시작의 빠른 실패 제한 — `remote_host_link.rs:host_net_restart_allowed` 와 같은 규칙(30초 안에 죽으면 빠른 실패, 3번 넘으면
/// 1분에 한 번).
#[derive(Default)]
pub struct LogonNetRestartLimiter {
    quick_failures: u32,
    last_exit_ms: Option<u64>,
}

const LOGON_NET_STABLE_AFTER_MS: u64 = 30_000;
const LOGON_NET_MAX_QUICK_FAILURES: u32 = 3;
const LOGON_NET_RETRY_COOLDOWN_MS: u64 = 60_000;

impl LogonNetRestartLimiter {
    pub fn note_exit(&mut self, lived_ms: u64, now_ms: u64) {
        self.quick_failures = if lived_ms >= LOGON_NET_STABLE_AFTER_MS { 0 } else { self.quick_failures.saturating_add(1) };
        self.last_exit_ms = Some(now_ms);
    }

    pub fn start_allowed(&self, now_ms: u64) -> bool {
        self.quick_failures < LOGON_NET_MAX_QUICK_FAILURES || self.last_exit_ms.is_none_or(|at| now_ms.saturating_sub(at) >= LOGON_NET_RETRY_COOLDOWN_MS)
    }
}

/// net 의 감사 줄(`LogonAuditLine`)을 디스크 줄로 — net `host_audit.rs:HostAuditLine` 과 같은 모양(`atUtcMs`) + `logonScreen: true`(§3.4).
pub fn logon_net_audit_line(entry: &RemoteAuditEntry) -> serde_json::Value {
    let mut value = serde_json::to_value(entry).expect("audit entries always serialize");
    if let Some(object) = value.as_object_mut() {
        if let Some(at) = object.remove("atMs") {
            object.insert("atUtcMs".into(), at);
        }
        object.insert("logonScreen".into(), serde_json::Value::Bool(true));
    }
    value
}

/// 서비스가 직접 본 것(§3.4) — net 이 뚫려도 지워지거나 꾸며지지 않게 서비스가 쓴다. 디스크 줄은 `kind: "logonService"` 라 GUI 의 지금
/// 독자(`tail`)는 모르는 줄로 건너뛴다 — 접속 기록 화면에 합치는 것은 P6 몫이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogonServiceAuditEvent {
    ServiceStarted { app_version: String },
    ServiceStopping,
    ReceivingStarted { console_session: u32 },
    ReceivingStopped { reason: Option<&'static str> },
    ConsoleUserJudged { console_session: Option<u32>, judgement: &'static str },
    OwnerConfirmed { console_session: u32 },
    HandoverStarted { console_session: u32 },
    HandoverSucceeded,
    HandoverFailed,
    ConsoleLocked { console_session: u32, method: &'static str },
    AgentLaunched { console_session: u32, number: u32 },
    AgentLaunchFailed { number: u32, error: String },
    StoreRejected { path: String, reason: String },
    RevokeApplied { removed_viewer_ids: Vec<String> },
    LogonAccessDisabled { why: String },
    LeaseGranted { lock_on_session_end: bool },
}

impl LogonServiceAuditEvent {
    fn name_and_fields(&self) -> (&'static str, serde_json::Value) {
        use serde_json::json;
        match self {
            Self::ServiceStarted { app_version } => ("serviceStarted", json!({ "appVersion": app_version })),
            Self::ServiceStopping => ("serviceStopping", json!({})),
            Self::ReceivingStarted { console_session } => ("receivingStarted", json!({ "consoleSession": console_session })),
            Self::ReceivingStopped { reason } => ("receivingStopped", json!({ "reason": reason })),
            Self::ConsoleUserJudged { console_session, judgement } => ("consoleUserJudged", json!({ "consoleSession": console_session, "judgement": judgement })),
            Self::OwnerConfirmed { console_session } => ("ownerConfirmed", json!({ "consoleSession": console_session })),
            Self::HandoverStarted { console_session } => ("handoverStarted", json!({ "consoleSession": console_session })),
            Self::HandoverSucceeded => ("handoverSucceeded", json!({})),
            Self::HandoverFailed => ("handoverFailed", json!({})),
            Self::ConsoleLocked { console_session, method } => ("consoleLocked", json!({ "consoleSession": console_session, "method": method })),
            Self::AgentLaunched { console_session, number } => ("agentLaunched", json!({ "consoleSession": console_session, "number": number })),
            Self::AgentLaunchFailed { number, error } => ("agentLaunchFailed", json!({ "number": number, "error": error })),
            Self::StoreRejected { path, reason } => ("storeRejected", json!({ "path": path, "reason": reason })),
            Self::RevokeApplied { removed_viewer_ids } => ("revokeApplied", json!({ "removedViewerIds": removed_viewer_ids })),
            Self::LogonAccessDisabled { why } => ("logonAccessDisabled", json!({ "why": why })),
            Self::LeaseGranted { lock_on_session_end } => ("leaseGranted", json!({ "lockOnSessionEnd": lock_on_session_end })),
        }
    }

    /// 이벤트 로그(Application)에 남길 한 줄 — 관리자가 앱 없이 본다(§3.4).
    pub fn event_log_text(&self) -> String {
        let (name, fields) = self.name_and_fields();
        format!("Gitpervisor logon-screen remote access: {name} {fields}")
    }

    pub fn is_warning(&self) -> bool {
        matches!(self, Self::HandoverFailed | Self::AgentLaunchFailed { .. } | Self::StoreRejected { .. } | Self::LogonAccessDisabled { .. })
    }
}

pub fn logon_service_audit_line(at_utc_ms: u64, event: &LogonServiceAuditEvent) -> serde_json::Value {
    let (name, mut fields) = event.name_and_fields();
    fields["atUtcMs"] = serde_json::json!(at_utc_ms);
    fields["kind"] = serde_json::json!("logonService");
    fields["event"] = serde_json::json!(name);
    fields
}

/// handover.json(§4.4 · 크래시 뒤 복구). 복구 판정은 있음 · 없음만 본다(`logon_service_startup_actions`) — 내용은 사람이 읽는 기록이다.
pub fn encode_logon_handover_file(console_session: u32, written_at_utc_ms: u64) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({ "consoleSession": console_session, "writtenAtUtcMs": written_at_utc_ms })).expect("a JSON value always serializes")
}

/// sas-policy.json(§4.2 · 검토 L1) — SAS 직전에 원래 `SoftwareSASGeneration` 값을 적어 둔다(쓰는 쪽은 P5 콘솔 도우미). None = 값이 없었다.
pub fn encode_logon_sas_policy_file(original_value: Option<u32>) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({ "originalValue": original_value })).expect("a JSON value always serializes")
}

pub fn parse_logon_sas_policy_file(bytes: &[u8]) -> Result<Option<u32>, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| format!("sas-policy.json is not JSON: {e}"))?;
    match value.get("originalValue") {
        Some(serde_json::Value::Null) => Ok(None),
        Some(number) => number.as_u64().and_then(|n| u32::try_from(n).ok()).map(Some).ok_or_else(|| format!("sas-policy.json originalValue {number} is not a DWORD")),
        None => Err("sas-policy.json has no originalValue".into()),
    }
}

/// 서비스 로그 한 줄. 사람이 읽는 것이라 JSON 이 아니다. 시각은 UTC epoch ms(로그 파일 이름 규칙과 같게 `Z` 를 붙이지 않는다 — 앱 로그도 UTC).
pub fn logon_service_log_line(at_utc_ms: u64, message: &str) -> String {
    format!("{at_utc_ms} {}\n", message.replace(['\r', '\n'], " "))
}

/// 붙이면 상한을 넘는가 — 넘으면 먼저 `.1` 로 돌린다(net `append_audit_json_line` 과 같은 규칙).
pub fn log_file_needs_rotation(current_len: u64, appended_len: u64, max_bytes: u64) -> bool {
    current_len > 0 && current_len + appended_len > max_bytes
}

pub fn rotated_log_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".1");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_address::{encode_viewer_id, ENDPOINT_ID_BYTES};
    use gpv_remote_core::host_control_messages::RemoteAuditEvent;
    use gpv_remote_core::wire::RemotePermission;

    fn viewer(byte: u8) -> String {
        encode_viewer_id(&[byte; ENDPOINT_ID_BYTES])
    }

    #[test]
    fn store_paths_live_under_program_data_gitpervisor_remote_logon() {
        let paths = logon_store_paths(Path::new(r"C:\ProgramData"));
        assert_eq!(paths.parent, Path::new(r"C:\ProgramData\Gitpervisor"));
        assert_eq!(paths.store, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon"));
        assert_eq!(paths.config, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\logon.json"));
        assert_eq!(paths.host_key, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\host.key"));
        assert_eq!(paths.revoke_queue, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\revoke-queue"));
        assert_eq!(paths.service_log, Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\service.log"));
        assert_eq!(rotated_log_path(&paths.audit_log), Path::new(r"C:\ProgramData\Gitpervisor\remote-logon\audit.log.1"));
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
        assert_eq!(logon_host_key_text(b"  abc\r\n").unwrap(), "abc");
        assert!(logon_host_key_text(b" \n").is_err());
        assert!(logon_host_key_text(&[0xff, 0xfe]).is_err());
    }

    #[test]
    fn pipe_names_sddl_and_logon_child_args_contract() {
        assert_eq!(logon_agent_pipe_name(40, 2), r"\\.\pipe\gitpervisor-remote-logon-agent-40-2");
        assert_eq!(logon_lease_pipe_sddl("S-1-5-21-1-1001").as_deref(), Some("D:P(A;;GA;;;SY)(A;;GRGW;;;S-1-5-21-1-1001)"));
        assert_eq!(logon_lease_pipe_sddl("S-1-5-21-1)(A;;GA;;;WD"), None);
        let args = logon_child_command_args(712, 716);
        assert_eq!(args, "--logon-child --owner-confirmed-event 712 --handed-over-event 716");
        let split: Vec<String> = args.split(' ').map(str::to_string).collect();
        assert_eq!(parse_logon_child_args(&split), Some(LogonChildArgs { owner_confirmed_event: 712, handed_over_event: 716 }));
        let parse = |args: &[&str]| parse_logon_child_args(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert_eq!(parse(&["--logon-child"]), None);
        assert_eq!(parse(&["--logon-child", "--owner-confirmed-event", "-1", "--handed-over-event", "2"]), None);
        assert_eq!(parse(&["--logon-child", "--handed-over-event", "1", "--owner-confirmed-event", "2"]), None);
        assert_eq!(parse(&["--child", "--owner-confirmed-event", "1", "--handed-over-event", "2"]), None);
    }

    #[test]
    fn service_runs_only_from_under_program_files() {
        let program_files = [PathBuf::from(r"C:\Program Files"), PathBuf::from(r"C:\Program Files (x86)"), PathBuf::new()];
        let allowed = |exe: &str| logon_service_exe_location_allowed(Path::new(exe), &program_files);
        assert!(allowed(r"C:\Program Files\Gitpervisor\gitpervisor-remote-agent.exe"));
        assert!(allowed(r"c:\program files (x86)\Gitpervisor\gitpervisor-remote-agent.exe"));
        assert!(!allowed(r"C:\Program Files Evil\gitpervisor-remote-agent.exe"));
        assert!(!allowed(r"F:\gitpervisor\src-tauri\target\debug\gitpervisor-remote-agent.exe"));
        assert!(!allowed(r"C:\Program Files"));
        assert!(!logon_service_exe_location_allowed(Path::new(r"C:\x\a.exe"), &[PathBuf::new()]));
    }

    #[test]
    fn bye_reasons_map_to_the_wire_and_unknown_session_flags_read_as_unlocked() {
        assert_eq!(logon_bye_reason_on_wire(LogonServiceByeReason::HostHandover), RemoteSessionEndReason::HostHandover);
        assert_eq!(logon_bye_reason_on_wire(LogonServiceByeReason::ConsoleUserChanged), RemoteSessionEndReason::ConsoleUserChanged);
        assert_eq!(logon_bye_reason_on_wire(LogonServiceByeReason::HostDisabled), RemoteSessionEndReason::HostDisabled);
        assert_eq!(logon_bye_reason_on_wire(LogonServiceByeReason::HostShutdown), RemoteSessionEndReason::HostShutdown);
        assert!(wts_session_flags_locked(0));
        assert!(!wts_session_flags_locked(1));
        assert!(!wts_session_flags_locked(-1));
    }

    #[test]
    fn agent_launches_are_limited_per_minute_and_net_restarts_back_off_after_quick_failures() {
        let mut limiter = LogonAgentLaunchLimiter::default();
        assert!((0..6).all(|i| limiter.try_launch(1_000 + i)));
        assert!(!limiter.try_launch(30_000));
        assert!(limiter.try_launch(61_000));

        let mut restarts = LogonNetRestartLimiter::default();
        assert!(restarts.start_allowed(0));
        for at in [1_000, 2_000, 3_000] {
            restarts.note_exit(500, at);
        }
        assert!(!restarts.start_allowed(4_000));
        assert!(restarts.start_allowed(63_000));
        restarts.note_exit(LOGON_NET_STABLE_AFTER_MS, 64_000);
        assert!(restarts.start_allowed(64_001));
    }

    #[test]
    fn audit_lines_carry_utc_ms_and_mark_their_source() {
        let entry = RemoteAuditEntry { at_ms: 5, event: RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: "gpv-rv1:AA".into(), permission: RemotePermission::Control, auto_approved: true, files: false } };
        assert_eq!(
            logon_net_audit_line(&entry),
            serde_json::json!({ "atUtcMs": 5, "kind": "sessionStarted", "name": "desk", "viewerId": "gpv-rv1:AA", "permission": "control", "autoApproved": true, "files": false, "logonScreen": true })
        );
        assert_eq!(
            logon_service_audit_line(7, &LogonServiceAuditEvent::ConsoleLocked { console_session: 3, method: "wtsDisconnectSession" }),
            serde_json::json!({ "atUtcMs": 7, "kind": "logonService", "event": "consoleLocked", "consoleSession": 3, "method": "wtsDisconnectSession" })
        );
        assert!(LogonServiceAuditEvent::HandoverFailed.is_warning());
        assert!(LogonServiceAuditEvent::HandoverFailed.event_log_text().contains("handoverFailed"));
    }

    #[test]
    fn small_state_files_round_trip_and_log_rotation_rule() {
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&encode_logon_handover_file(3, 9)).unwrap(), serde_json::json!({ "consoleSession": 3, "writtenAtUtcMs": 9 }));
        for original in [None, Some(0), Some(3)] {
            assert_eq!(parse_logon_sas_policy_file(&encode_logon_sas_policy_file(original)), Ok(original));
        }
        assert!(parse_logon_sas_policy_file(br#"{"originalValue":-1}"#).is_err());
        assert!(parse_logon_sas_policy_file(br#"{}"#).is_err());
        assert_eq!(logon_service_log_line(1, "a\r\nb"), "1 a  b\n");
        assert!(!log_file_needs_rotation(0, 10, 5));
        assert!(log_file_needs_rotation(4, 2, 5));
        assert!(!log_file_needs_rotation(3, 2, 5));
    }
}
