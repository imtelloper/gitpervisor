//! 로그온 화면 원격 접속을 켜고 끄는 승격 단계 `gitpervisor.exe --gpv-remote-logon-access`와, GUI 가 그것을 부르는 커맨드
//! (DOCS/remote-logon-screen-design.md §3.2 · §5.1 · §5.2 · P5 · P8).
//!
//! 서비스(SYSTEM)는 사용자가 쓸 수 있는 경로를 읽지 않는다(§3.2 T10) — 그래서 사용자가 켤 때 승격 단계가 호스트 키 · 대상 기기 · 릴레이를
//! `%ProgramData%\Gitpervisor\remote-logon\` 에 복사하고 서비스를 등록한다. 승격 단계에는 창 · 로그가 없다(builder 앞에서 끝난다) —
//! 결과는 종료 코드 하나이고 GUI 가 [`RemoteLogonAccessExit`] 로 읽어 문장으로 바꾼다.
//!
//! 인자 계약(전부 고정 모양 — [`parse_remote_logon_access_args`]):
//! - `--gpv-remote-logon-access enable <GUI PID> <endpointId> <ko|en>` — 사본을 쓰고, 서비스가 없으면 등록 · 이벤트 원본 등록 · 시작
//! - `--gpv-remote-logon-access refresh <GUI PID> <endpointId> <ko|en>` — 서비스가 있을 때만: 사본을 다시 쓰고 서비스 설정(경로 · 자동 시작 ·
//!   실패 동작 · 보안 설명자)을 다시 맞춘 뒤 시작하거나 "다시 읽기"(제어 코드 128). P8 의 DISABLED 복구도 이것이다
//! - `--gpv-remote-logon-access disable` — 서비스 정지 · 삭제 · 저장소 삭제 · 이벤트 원본 삭제
//!
//! `endpointId` 는 GUI 가 지금 받고 있는 호스트 net 의 주소에서 꺼내 넘긴다 — 메인 exe 에는 비밀키에서 공개키를 계산할 암호 라이브러리가
//! 없다. 틀린 값이 와도 서비스가 첫 `Acquire` 에서 어긋남을 보고 사본을 지운다(§3.3 2) — 줄이는 쪽으로만 틀린다.

// 순수 함수들은 Windows 승격 단계(platform)만 부른다 — 맥 L3 이 같은 계약을 쓸 때까지 그 밖에서는 테스트만 쓴다.
#![cfg_attr(not(windows), allow(dead_code))]

use gpv_remote_core::host_address::decode_endpoint_id;
use gpv_remote_core::host_config_file::HostConfigFile;
use gpv_remote_core::host_control_messages::RemoteHostPeer;
use gpv_remote_core::local_frame::{AGENT_LOGON_SERVICE_ARG, LOGON_SERVICE_NAME};
use gpv_remote_core::logon_store_config::{logon_store_peer, LogonStoreConfig};
use serde::{Deserialize, Serialize};

use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_remote_logon as text, Lang};

#[cfg(windows)]
#[path = "remote_logon_access_windows.rs"]
pub(crate) mod platform;

pub(crate) const REMOTE_LOGON_ACCESS_FLAG: &str = "--gpv-remote-logon-access";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteLogonAccessAction {
    Enable,
    Refresh,
    Disable,
}

impl RemoteLogonAccessAction {
    fn arg(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Refresh => "refresh",
            Self::Disable => "disable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RemoteLogonAccessRequest {
    /// enable(`create_service`) · refresh.
    WriteCopy { create_service: bool, gui_pid: u32, endpoint_id: String, lang: Lang },
    Disable,
}

/// 승격 단계에 넘길 인자(깃발 포함). enable · refresh 에는 `owner` 가 있어야 한다.
pub(crate) fn remote_logon_access_args(action: RemoteLogonAccessAction, owner: Option<(u32, &str, Lang)>) -> Vec<String> {
    let mut args = vec![REMOTE_LOGON_ACCESS_FLAG.to_string(), action.arg().to_string()];
    if action != RemoteLogonAccessAction::Disable {
        if let Some((gui_pid, endpoint_id, lang)) = owner {
            args.extend([gui_pid.to_string(), endpoint_id.to_string(), lang.code().to_string()]);
        }
    }
    args
}

/// 깃발 뒤의 인자. 정확히 그 모양만 받는다 — 하나라도 어긋나면 None(종료 코드 [`RemoteLogonAccessExit::BadArguments`]).
pub(crate) fn parse_remote_logon_access_args(args: &[String]) -> Option<RemoteLogonAccessRequest> {
    let pid = |text: &str| (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse::<u32>().ok()).flatten().filter(|&pid| pid != 0);
    let lang = |text: &str| match text {
        "ko" => Some(Lang::Ko),
        "en" => Some(Lang::En),
        _ => None,
    };
    match args {
        [verb] if verb == "disable" => Some(RemoteLogonAccessRequest::Disable),
        [verb, gui_pid, endpoint_id, code] if verb == "enable" || verb == "refresh" => {
            decode_endpoint_id(endpoint_id).ok()?;
            Some(RemoteLogonAccessRequest::WriteCopy { create_service: verb == "enable", gui_pid: pid(gui_pid)?, endpoint_id: endpoint_id.clone(), lang: lang(code)? })
        }
        _ => None,
    }
}

/// 승격 단계의 종료 코드. 숫자는 GUI 와 승격 단계(같은 exe)의 계약이라 바꾸지 않는다 — 판이 섞여도(업데이트 직후) 뜻이 같게.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteLogonAccessExit {
    Done,
    NotElevated,
    AgentMissing,
    OutsideProgramFiles,
    BadArguments,
    OwnerUnverified,
    ProfileUnavailable,
    HostConfigUnreadable,
    HostKeyUnreadable,
    NoLogonPeers,
    DeclinedInDialog,
    StoreWriteFailed,
    StoreDeleteFailed,
    EventSourceFailed,
    ServiceManagerFailed,
    ServiceMissing,
    ServiceCreateFailed,
    ServiceConfigureFailed,
    ServiceStartFailed,
    ServiceStopFailed,
    ServiceDeleteFailed,
}

const REMOTE_LOGON_ACCESS_EXITS: [RemoteLogonAccessExit; 21] = {
    use RemoteLogonAccessExit::*;
    [
        Done, NotElevated, AgentMissing, OutsideProgramFiles, BadArguments, OwnerUnverified, ProfileUnavailable, HostConfigUnreadable, HostKeyUnreadable, NoLogonPeers,
        DeclinedInDialog, StoreWriteFailed, StoreDeleteFailed, EventSourceFailed, ServiceManagerFailed, ServiceMissing, ServiceCreateFailed, ServiceConfigureFailed,
        ServiceStartFailed, ServiceStopFailed, ServiceDeleteFailed,
    ]
};

impl RemoteLogonAccessExit {
    pub(crate) fn code(self) -> i32 {
        match self {
            Self::Done => 0,
            // 10 · 11 은 다른 승격 도우미(remote_input_task.rs)와 같은 뜻으로 맞췄다
            Self::NotElevated => 10,
            Self::AgentMissing => 11,
            Self::OutsideProgramFiles => 12,
            Self::BadArguments => 13,
            Self::OwnerUnverified => 20,
            Self::ProfileUnavailable => 21,
            Self::HostConfigUnreadable => 22,
            Self::HostKeyUnreadable => 23,
            Self::NoLogonPeers => 24,
            Self::DeclinedInDialog => 25,
            Self::StoreWriteFailed => 30,
            Self::StoreDeleteFailed => 31,
            Self::EventSourceFailed => 32,
            Self::ServiceManagerFailed => 40,
            Self::ServiceMissing => 41,
            Self::ServiceCreateFailed => 42,
            Self::ServiceConfigureFailed => 43,
            Self::ServiceStartFailed => 44,
            Self::ServiceStopFailed => 45,
            Self::ServiceDeleteFailed => 46,
        }
    }

    pub(crate) fn from_code(code: i64) -> Option<Self> {
        REMOTE_LOGON_ACCESS_EXITS.into_iter().find(|exit| i64::from(exit.code()) == code)
    }

    /// GUI 가 돌려줄 오류. Ok = 성공(0).
    pub(crate) fn into_result(self) -> Result<(), IpcError> {
        let (code, message) = match self {
            Self::Done => return Ok(()),
            Self::NotElevated => (ErrorCode::Io, text::remote_logon_access_not_elevated()),
            Self::AgentMissing => (ErrorCode::ToolNotFound, text::remote_logon_access_agent_missing()),
            Self::OutsideProgramFiles => (ErrorCode::ToolNotFound, text::remote_logon_access_outside_program_files()),
            Self::BadArguments => (ErrorCode::Io, text::remote_logon_access_bad_arguments()),
            Self::OwnerUnverified => (ErrorCode::Io, text::remote_logon_access_owner_unverified()),
            Self::ProfileUnavailable => (ErrorCode::Io, text::remote_logon_access_profile_unavailable()),
            Self::HostConfigUnreadable => (ErrorCode::Io, text::remote_logon_access_host_config_unreadable()),
            Self::HostKeyUnreadable => (ErrorCode::Io, text::remote_logon_access_host_key_unreadable()),
            Self::NoLogonPeers => (ErrorCode::NotFound, text::remote_logon_access_no_logon_peers()),
            Self::DeclinedInDialog => (ErrorCode::Cancelled, text::remote_logon_access_declined()),
            Self::StoreWriteFailed => (ErrorCode::Io, text::remote_logon_access_store_write_failed()),
            Self::StoreDeleteFailed => (ErrorCode::Io, text::remote_logon_access_store_delete_failed()),
            Self::EventSourceFailed => (ErrorCode::Io, text::remote_logon_access_event_source_failed()),
            Self::ServiceManagerFailed => (ErrorCode::Io, text::remote_logon_access_service_manager_failed()),
            Self::ServiceMissing => (ErrorCode::NotFound, text::remote_logon_access_service_missing()),
            Self::ServiceCreateFailed => (ErrorCode::Io, text::remote_logon_access_service_create_failed()),
            Self::ServiceConfigureFailed => (ErrorCode::Io, text::remote_logon_access_service_configure_failed()),
            Self::ServiceStartFailed => (ErrorCode::Io, text::remote_logon_access_service_start_failed()),
            Self::ServiceStopFailed => (ErrorCode::Io, text::remote_logon_access_service_stop_failed()),
            Self::ServiceDeleteFailed => (ErrorCode::Io, text::remote_logon_access_service_delete_failed()),
        };
        Err(IpcError::new(code, message))
    }
}

pub(crate) fn remote_logon_access_exit_result(code: i64) -> Result<(), IpcError> {
    match RemoteLogonAccessExit::from_code(code) {
        Some(exit) => exit.into_result(),
        None => Err(IpcError::new(ErrorCode::Io, text::remote_logon_access_unknown_exit(code))),
    }
}

/// 사본 · 임대 스냅숏(remote_logon_lease.rs)에 드는 기기 — 사용자가 기기마다 켠 것(§3.3 `logonAccess`). 켤 수 있는 조건(자동 승인 · 제어
/// 허용)이 풀린 기기는 `logonAccess` 가 남아 있어도 넣지 않는다.
pub(crate) fn remote_logon_peer_qualifies(peer: &RemoteHostPeer) -> bool {
    peer.logon_access && peer.auto_approve && peer.allow_control
}

/// 호스트 net 이 알려 준 주소 → 서비스 사본의 `endpointId` 모양. 메인 exe 는 키에서 공개키를 계산하지 못해 이 길뿐이다.
pub(crate) fn endpoint_id_of_host_address(address: Option<&str>) -> Option<String> {
    let decoded = gpv_remote_core::host_address::decode_host_address(address?).ok()?;
    Some(gpv_remote_core::host_address::encode_endpoint_id(&decoded.endpoint_id))
}

pub(crate) fn remote_logon_store_config_from_host(host: &HostConfigFile, owner_sid: &str, endpoint_id: &str, enabled_at_utc: String) -> LogonStoreConfig {
    LogonStoreConfig {
        owner_sid: owner_sid.to_string(),
        relay_urls: host.relay_urls.clone(),
        peers: host
            .peers
            .iter()
            .filter(|record| remote_logon_peer_qualifies(&record.peer))
            .map(|record| logon_store_peer(&record.peer.viewer_id, &record.peer.name))
            .collect(),
        endpoint_id: endpoint_id.to_string(),
        enabled_at_utc: Some(enabled_at_utc),
        app_version: Some(env!("CARGO_PKG_VERSION").to_string()),
    }
}

/// 확인 창 본문(§3.2): 고정 문구 · 기기 목록(이름 · ID 끝 12자) · 주인이 바뀌면 그 안내.
pub(crate) fn remote_logon_confirm_text(config: &LogonStoreConfig, owner_changes: bool) -> String {
    let mut body = format!("{}\n", text::remote_logon_confirm_intro());
    for record in &config.peers {
        let id = &record.peer.viewer_id;
        let tail: String = id.chars().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
        body.push_str(&format!("\n  • {} (…{tail})", record.peer.name));
    }
    if owner_changes {
        body.push_str(&format!("\n\n{}", text::remote_logon_confirm_owner_change()));
    }
    body.push_str(&format!("\n\n{}", text::remote_logon_confirm_question()));
    body
}

/// 서비스 binPath — 따옴표로 감싼 절대 경로 + 서비스 인자 하나(§5.1 — 공백 경로의 따옴표 빠짐이 T10 부류).
pub(crate) fn remote_logon_service_binary_path(agent_exe: &str) -> String {
    format!("\"{agent_exe}\" {AGENT_LOGON_SERVICE_ARG}")
}

/// 서비스 실패 동작(§5.1) — 승격 단계가 API 로 걸고, 설치 훅 POSTINSTALL 이 PREINSTALL 에서 비운 것을 `sc failure` 로 되돌린다. 둘이 어긋나면
/// 업데이트 한 번에 재시작 간격이 조용히 바뀐다 — 훅 단언이 이 값으로 지킨다.
pub(crate) const REMOTE_LOGON_FAILURE_RESTART_DELAYS_MS: [u32; 3] = [5_000, 30_000, 60_000];
pub(crate) const REMOTE_LOGON_FAILURE_RESET_SECS: u32 = 24 * 60 * 60;

/// 서비스가 `RegisterEventSourceW(LOGON_SERVICE_NAME)` 로 쓰는 Application 로그 원본의 등록 키. 설치 훅의 제거 단계가 같은 키를 지운다.
pub(crate) fn remote_logon_event_source_key() -> String {
    format!(r"SYSTEM\CurrentControlSet\Services\EventLog\Application\{LOGON_SERVICE_NAME}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteLogonServiceState {
    Stopped,
    StartPending,
    StopPending,
    Running,
    ContinuePending,
    PausePending,
    Paused,
}

/// `SERVICE_STATUS.dwCurrentState`(1 ~ 7). 모르는 값은 None.
pub(crate) fn remote_logon_service_state(raw: u32) -> Option<RemoteLogonServiceState> {
    use RemoteLogonServiceState::*;
    Some(match raw {
        1 => Stopped,
        2 => StartPending,
        3 => StopPending,
        4 => Running,
        5 => ContinuePending,
        6 => PausePending,
        7 => Paused,
        _ => return None,
    })
}

/// `remote_logon_access_status` — 일반 권한으로 읽을 수 있는 것만: 서비스(조회 권한은 IU 에 남겨 둔다) · 저장소 폴더 존재(부모가 BU 에
/// 목록을 준다 — 안의 파일은 못 본다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLogonAccessStatus {
    pub service_installed: bool,
    pub service_state: Option<RemoteLogonServiceState>,
    /// 시작 유형이 DISABLED — 업데이트 설치가 POSTINSTALL 전에 끝났을 때(§5.2). GUI 가 "다시 켜기"(refresh)를 보인다(P8).
    pub start_disabled: bool,
    pub store_present: bool,
}

#[tauri::command(async)]
pub fn remote_logon_access_status() -> Result<RemoteLogonAccessStatus, IpcError> {
    #[cfg(windows)]
    return platform::query_remote_logon_access_status().map_err(|e| IpcError::new(ErrorCode::Io, text::remote_logon_access_status_failed(&e)));
    #[cfg(not(windows))]
    Err(IpcError::new(ErrorCode::ToolNotFound, text::remote_logon_access_unsupported_os()))
}

/// 켜기 · 다시 적용 · 끄기 — UAC 한 번 + 승격 단계의 확인 창. 상태를 바꾸므로 TS 쪽은 `callMutating`.
#[tauri::command(async)]
pub async fn remote_logon_access_set(app: tauri::AppHandle, action: RemoteLogonAccessAction) -> Result<(), IpcError> {
    #[cfg(windows)]
    return set_remote_logon_access_windows(app, action).await;
    #[cfg(not(windows))]
    {
        let _ = (app, action);
        Err(IpcError::new(ErrorCode::ToolNotFound, text::remote_logon_access_unsupported_os()))
    }
}

#[cfg(windows)]
async fn set_remote_logon_access_windows(app: tauri::AppHandle, action: RemoteLogonAccessAction) -> Result<(), IpcError> {
    use crate::pc_care::elevate::{run_elevated_for_exit_code, ElevatedProgram};
    // dev 빌드 · 옮긴 설치는 서비스를 등록하지 않는다(§5.3) — 승격 단계도 같은 검사로 거절하지만, UAC 를 띄우기 전에 막는다
    if cfg!(debug_assertions) || crate::update_elevated_helper::current_exe_if_under_program_files().is_none() {
        return RemoteLogonAccessExit::OutsideProgramFiles.into_result();
    }
    let endpoint_id = match action {
        RemoteLogonAccessAction::Disable => None,
        RemoteLogonAccessAction::Enable | RemoteLogonAccessAction::Refresh => {
            // 호스트 net 왕복은 최대 20초를 기다린다 — 비동기 실행기를 잡지 않게
            let address_app = app.clone();
            let address = tokio::task::spawn_blocking(move || crate::commands::remote_host_address(address_app))
                .await
                .map_err(|e| IpcError::new(ErrorCode::Io, text::remote_logon_access_status_failed(&e)))??;
            Some(endpoint_id_of_host_address(address.address.as_deref()).ok_or_else(|| IpcError::new(ErrorCode::NotFound, text::remote_logon_access_address_unknown()))?)
        }
    };
    let owner = endpoint_id.as_deref().map(|endpoint_id| (std::process::id(), endpoint_id, crate::i18n::lang()));
    // 첫 인자(깃발)는 ElevatedProgram 이 아니라 여기서 붙인다 — 승격 단계가 args_os().nth(1) 로 깃발을 본다
    let code = run_elevated_for_exit_code(ElevatedProgram::RemoteLogonAccess, &remote_logon_access_args(action, owner)).await?;
    remote_logon_access_exit_result(i64::from(code))?;
    // 켠 뒤에는 지금 떠 있는 net 도 임대를 쥔다 — 안 그러면 앱을 다시 켤 때까지 인계 · 어긋남 표시가 없다(§4.4). 끄면 서비스가 사라졌으니 놓는다
    match action {
        RemoteLogonAccessAction::Disable => crate::remote_host_link::release_logon_lease(),
        RemoteLogonAccessAction::Enable | RemoteLogonAccessAction::Refresh => {
            tokio::task::spawn_blocking(move || crate::remote_host_link::adopt_logon_lease_for_running_host_net(&app))
                .await
                .map_err(|e| IpcError::new(ErrorCode::Io, text::remote_logon_access_status_failed(&e)))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_address::{encode_endpoint_id, encode_viewer_id, ENDPOINT_ID_BYTES};
    use gpv_remote_core::host_config_file::HostPeerRecord;
    use gpv_remote_core::host_control_messages::RemoteHostPeer;
    use gpv_remote_core::logon_store_config::parse_logon_store_config;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn remote_logon_access_args_round_trip_and_reject_everything_else() {
        let endpoint = encode_endpoint_id(&[3; ENDPOINT_ID_BYTES]);
        for (action, create_service) in [(RemoteLogonAccessAction::Enable, true), (RemoteLogonAccessAction::Refresh, false)] {
            let args = remote_logon_access_args(action, Some((4242, &endpoint, Lang::En)));
            assert_eq!(args[0], REMOTE_LOGON_ACCESS_FLAG);
            assert_eq!(
                parse_remote_logon_access_args(&args[1..]),
                Some(RemoteLogonAccessRequest::WriteCopy { create_service, gui_pid: 4242, endpoint_id: endpoint.clone(), lang: Lang::En })
            );
        }
        let disable = remote_logon_access_args(RemoteLogonAccessAction::Disable, Some((1, &endpoint, Lang::Ko)));
        assert_eq!(disable, strings(&[REMOTE_LOGON_ACCESS_FLAG, "disable"]), "끄기에는 주인 인자가 붙지 않는다");
        assert_eq!(parse_remote_logon_access_args(&disable[1..]), Some(RemoteLogonAccessRequest::Disable));
        for bad in [
            vec![],
            strings(&["disable", "1"]),
            strings(&["enable", "1", &endpoint]),
            strings(&["enable", "0", &endpoint, "ko"]),
            strings(&["enable", "-1", &endpoint, "ko"]),
            strings(&["enable", "+1", &endpoint, "ko"]),
            strings(&["enable", "99999999999", &endpoint, "ko"]),
            strings(&["enable", "1", "not-a-key", "ko"]),
            strings(&["enable", "1", &endpoint, "jp"]),
            strings(&["Enable", "1", &endpoint, "ko"]),
            strings(&["enable", "1", &endpoint, "ko", "extra"]),
        ] {
            assert_eq!(parse_remote_logon_access_args(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn remote_logon_access_exit_codes_are_unique_and_round_trip() {
        let mut seen = std::collections::BTreeSet::new();
        for exit in REMOTE_LOGON_ACCESS_EXITS {
            assert!(seen.insert(exit.code()), "{exit:?} 의 코드 {} 가 겹친다", exit.code());
            assert_eq!(RemoteLogonAccessExit::from_code(i64::from(exit.code())), Some(exit));
            assert_eq!(exit.into_result().is_ok(), exit == RemoteLogonAccessExit::Done);
        }
        // 패닉(101) · 강제 종료(1) 처럼 이 표에 없는 코드는 알 수 없는 실패로 읽는다
        for unknown in [1, 101, -1, 0xC000_0005] {
            assert_eq!(RemoteLogonAccessExit::from_code(unknown), None);
            assert!(remote_logon_access_exit_result(unknown).is_err());
        }
        assert_eq!(RemoteLogonAccessExit::DeclinedInDialog.into_result().unwrap_err().code, ErrorCode::Cancelled);
    }

    fn host_peer(byte: u8, name: &str, allow_control: bool, auto_approve: bool, logon_access: bool) -> HostPeerRecord {
        HostPeerRecord {
            peer: RemoteHostPeer { viewer_id: encode_viewer_id(&[byte; ENDPOINT_ID_BYTES]), name: name.into(), allow_control, added_at_ms: 9, last_connected_at_ms: Some(3), auto_approve, logon_access },
            control_granted_before: false,
        }
    }

    #[test]
    fn remote_logon_copy_takes_only_logon_access_peers_and_reads_back_in_service_form() {
        let host = HostConfigFile {
            enabled: true,
            relay_urls: vec!["https://relay.example".into()],
            peers: vec![
                host_peer(1, "desk", true, true, true),
                host_peer(2, "no-logon", true, true, false),
                host_peer(3, "approval-needed", true, false, true),
                host_peer(4, "view-only", false, false, true),
            ],
            idle_disconnect_minutes: 0,
            port_mapping: false,
        };
        let endpoint = encode_endpoint_id(&[7; ENDPOINT_ID_BYTES]);
        let config = remote_logon_store_config_from_host(&host, "S-1-5-21-1-2-3-1001", &endpoint, "2026-12-09T00:00:00Z".into());
        assert_eq!(config.peers.iter().map(|record| record.peer.name.as_str()).collect::<Vec<_>>(), ["desk"]);
        assert_eq!(config.relay_urls, ["https://relay.example"]);
        assert_eq!(config.app_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        // 서비스(도우미 크레이트)가 읽는 모양과 같다 — 같은 core 함수로 쓰고 읽는다
        let bytes = gpv_remote_core::logon_store_config::encode_logon_store_config(&config);
        assert_eq!(parse_logon_store_config(&bytes), Ok(config));
    }

    #[test]
    fn remote_logon_confirm_text_lists_devices_with_id_tail_and_owner_change() {
        let host = HostConfigFile { peers: vec![host_peer(1, "desk", true, true, true)], ..HostConfigFile::default() };
        let config = remote_logon_store_config_from_host(&host, "S-1-5-21-1-1001", &encode_endpoint_id(&[7; ENDPOINT_ID_BYTES]), String::new());
        let viewer_id = &config.peers[0].peer.viewer_id;
        let tail = &viewer_id[viewer_id.len() - 12..];
        let text = remote_logon_confirm_text(&config, false);
        assert!(text.starts_with(text::remote_logon_confirm_intro()));
        assert!(text.contains(&format!("desk (…{tail})")), "{text}");
        assert!(!text.contains(viewer_id.as_str()), "ID 는 끝 12자만 보인다");
        assert!(!text.contains(text::remote_logon_confirm_owner_change()));
        assert!(remote_logon_confirm_text(&config, true).contains(text::remote_logon_confirm_owner_change()));
    }

    #[test]
    fn remote_logon_service_binary_path_quotes_the_exe_and_passes_one_argument() {
        assert_eq!(
            remote_logon_service_binary_path(r"C:\Program Files\Gitpervisor\gitpervisor-remote-agent.exe"),
            r#""C:\Program Files\Gitpervisor\gitpervisor-remote-agent.exe" --logon-service"#
        );
        assert_eq!(remote_logon_event_source_key(), r"SYSTEM\CurrentControlSet\Services\EventLog\Application\GitpervisorRemoteLogon");
        assert_eq!(remote_logon_service_state(4), Some(RemoteLogonServiceState::Running));
        assert_eq!(remote_logon_service_state(1), Some(RemoteLogonServiceState::Stopped));
        assert_eq!(remote_logon_service_state(0), None);
        assert_eq!(remote_logon_service_state(8), None);
    }

    /// 설치 훅(§5.2 · 검토 I7 · I8) — 서비스 이름 · 이벤트 원본 키가 이 파일과 같고, 파일 교체 전(PREINSTALL)에는 옛 exe 를 부르지 않으며
    /// 서비스는 `$SYSDIR\sc.exe` 로만 다룬다. 훅은 NSIS 라 컴파일러가 못 본다 — 소스로 지킨다.
    #[test]
    fn remote_logon_installer_hooks_stop_the_service_without_the_old_exe() {
        let hooks = include_str!("../windows/installer-hooks.nsh");
        let macro_body = |name: &str| {
            let start = hooks.find(&format!("!macro {name}\n")).or_else(|| hooks.find(&format!("!macro {name}\r\n"))).unwrap_or_else(|| panic!("{name} 가 없다"));
            let end = start + hooks[start..].find("!macroend").unwrap_or_else(|| panic!("{name} 의 !macroend"));
            &hooks[start..end]
        };
        let stop = macro_body("GPV_STOP_REMOTE_LOGON_SERVICE");
        let preinstall = macro_body("NSIS_HOOK_PREINSTALL");
        let postinstall = macro_body("NSIS_HOOK_POSTINSTALL");
        let preuninstall = macro_body("NSIS_HOOK_PREUNINSTALL");
        assert!(preinstall.contains("!insertmacro GPV_STOP_REMOTE_LOGON_SERVICE"));
        assert!(preuninstall.contains("!insertmacro GPV_STOP_REMOTE_LOGON_SERVICE"));
        for (name, body) in [("GPV_STOP_REMOTE_LOGON_SERVICE", stop), ("NSIS_HOOK_PREINSTALL", preinstall)] {
            assert!(!body.contains(REMOTE_LOGON_ACCESS_FLAG), "{name} 가 옛 판 exe 에 새 깃발을 준다(검토 I7)");
            for line in body.lines().filter(|line| line.contains("Exec")) {
                assert!(!line.contains("MAINBINARYNAME") && !line.contains("gitpervisor.exe"), "{name} 가 옛 판 exe 를 부른다(검토 I7): {line}");
            }
        }
        // 존재는 레지스트리, 정지 전 DISABLED · 실패 동작 끔(I8), 그 다음 정지
        let service_key = format!(r#"ReadRegStr $R6 HKLM "SYSTEM\CurrentControlSet\Services\{LOGON_SERVICE_NAME}""#);
        assert!(stop.contains(&service_key), "서비스 존재를 레지스트리로 확인하지 않는다");
        let disabled = stop.find(&format!(r#""$SYSDIR\sc.exe" config {LOGON_SERVICE_NAME} start= disabled"#)).expect("DISABLED");
        let no_failure = stop.find(&format!(r#""$SYSDIR\sc.exe" failure {LOGON_SERVICE_NAME} reset= 0 actions= """#)).expect("실패 동작 끔");
        let stopping = stop.find(&format!(r#""$SYSDIR\sc.exe" stop {LOGON_SERVICE_NAME}"#)).expect("정지");
        assert!(disabled < stopping && no_failure < stopping, "정지 전에 시작 유형 · 실패 동작을 꺼야 한다(I8)");
        for body in [stop, postinstall, preuninstall] {
            for line in body.lines().filter(|line| line.contains("sc.exe")) {
                assert!(line.contains(r#""$SYSDIR\sc.exe""#), "sc.exe 는 $SYSDIR 절대 경로로만: {line}");
            }
        }
        assert!(postinstall.contains(&format!(r#""$SYSDIR\sc.exe" config {LOGON_SERVICE_NAME} start= auto"#)));
        assert!(postinstall.contains(&format!(r#""$SYSDIR\sc.exe" start {LOGON_SERVICE_NAME}"#)));
        // P8 — PREINSTALL 이 비운 실패 동작을 승격 단계와 같은 값으로 되돌리고, 되살리기는 PREINSTALL 이 서비스를 본 때만 한다(없던 서비스를
        // 켜거나 만들지 않는다). 새 exe(POSTINSTALL)라 메인 exe 를 불러도 되지만 서비스는 sc.exe 로만 다룬다
        let actions = REMOTE_LOGON_FAILURE_RESTART_DELAYS_MS.map(|delay| format!("restart/{delay}")).join("/");
        let restore_failure = format!(r#""$SYSDIR\sc.exe" failure {LOGON_SERVICE_NAME} reset= {REMOTE_LOGON_FAILURE_RESET_SECS} actions= {actions}"#);
        assert!(postinstall.contains(&restore_failure), "POSTINSTALL 이 실패 동작을 {restore_failure:?} 로 되돌리지 않는다");
        let guard = postinstall.find("${If} $GpvRemoteLogonServiceExisted = 1").expect("POSTINSTALL 의 서비스 되살리기는 PREINSTALL 이 본 서비스에만");
        let guard_end = guard + postinstall[guard..].find("${EndIf}").expect("되살리기 블록의 ${EndIf}");
        for line in postinstall.lines().filter(|line| line.contains(LOGON_SERVICE_NAME)) {
            let at = postinstall.find(line).unwrap();
            assert!(at > guard && at < guard_end, "POSTINSTALL 의 서비스 줄이 존재 확인 블록 밖에 있다: {line}");
        }
        assert!(preuninstall.contains(&format!(r#""$SYSDIR\sc.exe" delete {LOGON_SERVICE_NAME}"#)));
        assert!(preuninstall.contains(&format!(r#"DeleteRegKey HKLM "{}""#, remote_logon_event_source_key())));
        assert!(preuninstall.contains(r#"RMDir /r "$APPDATA\Gitpervisor\remote-logon""#));
    }
}
