//! GUI ↔ 호스트 net 제어 메시지(설계서 §8.5 표의 첫 줄 · §9.2) — 자식 모드의 stdio 와 서비스 모드의 pipe·UDS 에
//! 같은 JSON 이 흐른다(`local_frame` 의 Json 프레임, 첫 프레임은 `Version`).
//!
//! 요청·응답·이벤트가 싣는 데이터 타입은 `src/lib/ipc.ts` 의 `RemoteHost*`·`RemoteAuditEntry` 와 JSON 모양이 같다 —
//! GUI 가 받은 것을 고치지 않고 프런트로 넘긴다. 다른 곳은 하나다: **net 은 문구를 만들지 않는다**(§9.5 — 서비스
//! 계정에는 UI 언어가 없다). 실패는 코드로 오르고 GUI 가 문구로 바꾼다.
//!
//! 무인(PIN·무인 플래그·키 교체·설치)은 M2 몫이라 여기 없고, 그래서 감출 값도 아직 없다. PIN 요청이 들어오면
//! `local_frame::GuiToViewerNetMessage::Pin` 처럼 `Redacted` 로 감싼다.

use serde::{Deserialize, Serialize};

use crate::wire::{RemoteConnectionPath, RemoteDisplayMode, RemotePermission, RemoteSessionEndReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteRelayState {
    NotConfigured,
    Connecting,
    Connected,
    Failed,
}

/// 호스트 승인 창의 응답.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteApprovalDecision {
    View,
    Control,
    Reject,
}

/// 이 PC 에 지금 들어와 있는 수신 세션(동시에 하나 — §5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostSession {
    pub session_id: String,
    pub viewer_id: String,
    /// 호스트 사용자가 붙인 이름이다 — 상대에게서 받지 않는다(§5.1).
    pub name: String,
    pub permission: RemotePermission,
    pub started_at_ms: u64,
    /// 직접/중계 판정 전이면 None.
    pub path: Option<RemoteConnectionPath>,
    /// 이 세션이 모니터 해상도를 바꿨다(원격 도입 설계서 §8-N) — 호스트 패널의 "해상도 바뀜: A → B". `from` 은 세션 전의 해상도라 두 번
    /// 바꿔도 처음 값이다. 바꾸지 않았으면 싣지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_mode: Option<RemoteHostDisplayModeChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostDisplayModeChange {
    pub from: RemoteDisplayMode,
    pub to: RemoteDisplayMode,
}

/// 미결 승인 요청(§5.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostApprovalRequest {
    pub request_id: String,
    pub viewer_id: String,
    pub name: String,
    pub want: RemotePermission,
    /// 그 기기의 `RemoteHostPeer.allow_control` — 꺼져 있으면 `Control` 응답을 받지 않는다.
    pub allow_control: bool,
    /// 이 기기에 제어를 허용한 적이 없다 — 승인 창이 [제어 허용]을 10초 묶는다.
    pub first_control_approval: bool,
    /// 이 시각이 지나면 net 이 스스로 거절한다(`wire::APPROVAL_TIMEOUT_MS`).
    pub expires_at_ms: u64,
}

/// 켜져 있는데 못 받는 사유. 릴레이 미설정은 여기 없다 — `RemoteHostStatus.relay` 가 말한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteHostListenFailure {
    /// UDP 소켓을 열지 못했다(§4.3 ①).
    EndpointBindFailed,
    /// 릴레이에 닿지 못했다(DNS·TLS·네트워크).
    RelayUnreachable,
    /// 릴레이가 이 PC 를 받아 주지 않는다 — allowlist 에 호스트 ID 가 없다(§4.5).
    RelayRefused,
    /// 상태 폴더(host.json·host.key)를 읽거나 쓰지 못했다.
    StateStoreUnusable,
}

/// 저장된 값이 아니라 지금 실제 상태(§9.4 — 설정의 스위치가 이것을 보인다).
///
/// `error` 자리만 프런트와 다르다: net 은 코드(`RemoteHostListenFailure`)를 싣고, GUI 가 `with_error_text` 로
/// 현재 UI 언어의 문구(`RemoteHostStatus<String>` = 프런트의 `RemoteHostStatus`)로 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostStatus<E = RemoteHostListenFailure> {
    /// `host.json` 의 enabled — 켬/끔의 정본.
    pub enabled: bool,
    pub listening: bool,
    pub relay: RemoteRelayState,
    pub public_address_known: bool,
    pub session: Option<RemoteHostSession>,
    /// 메인 창이 리로드되면 승인 이벤트를 놓쳐 승인 창이 사라진다 — 상태 조회만으로 되살릴 수 있게 같이 싣는다.
    pub pending_approval: Option<RemoteHostApprovalRequest>,
    pub error: Option<E>,
}

impl RemoteHostStatus<RemoteHostListenFailure> {
    pub fn with_error_text(self, text_of: impl FnOnce(RemoteHostListenFailure) -> String) -> RemoteHostStatus<String> {
        RemoteHostStatus {
            enabled: self.enabled,
            listening: self.listening,
            relay: self.relay,
            public_address_known: self.public_address_known,
            session: self.session,
            pending_approval: self.pending_approval,
            error: self.error.map(text_of),
        }
    }
}

/// 한 번도 켠 적 없는 호스트(host.json 없음)가 쓰는 릴레이 — 설치 직후 바로 받게 한다(2026-12-01 사용자 결정).
/// n0 공개 릴레이 중에서도 QAD(공인 주소 조회)에 답하는 곳이어야 다른 망 사이에 직결이 선다 — aps1 은 답하지 않아 늘 중계였다
/// (설계서 §12.2 M1d 실측). 자체 호스팅 릴레이를 정하면 여기만 바꾼다.
pub const DEFAULT_HOST_RELAY_URLS: &[&str] = &["https://use1-1.relay.n0.iroh.link"];

/// `host.json` 에서 사용자가 고치는 값. 켬/끔은 `RemoteHostStatus.enabled` 로 읽는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostConfig {
    pub relay_urls: Vec<String>,
    /// 제어 세션에 입력이 이만큼(분) 없으면 끊는다. 0 = 끔(기본). 옛 net 의 응답에는 없다 — 끔이다.
    #[serde(default)]
    pub idle_disconnect_minutes: u32,
    /// 옛 net 의 응답에는 없다 — 끔이다.
    #[serde(default)]
    pub port_mapping: bool,
}

/// 빠진 필드(None)는 "바꾸지 않음"이다. `relay_urls: Some(vec![])` 는 "릴레이를 지움".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostConfigPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_urls: Option<Vec<String>>,
    /// 늘리거나 끄는 것(0)은 권한을 올리는 변경이라 세션 잠금(§5.7 ①)에 걸린다. 줄이거나 처음 켜는 것은 언제나 된다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_disconnect_minutes: Option<u32>,
    /// 켜기는 권한을 올리는 변경이라 세션 잠금(§5.7 ①)에 걸린다 — 라우터에 바깥으로 열린 포트가 생긴다. 끄기는 언제나 된다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_mapping: Option<bool>,
}

/// 유휴 끊김 시간의 상한(하루). 이보다 큰 값은 저장할 때 이 값으로 줄인다.
pub const IDLE_DISCONNECT_MINUTES_MAX: u32 = 24 * 60;

/// 호스트 키나 릴레이 URL 이 아직 없으면 둘 다 None.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostAddress {
    /// `host_address::encode_host_address` 의 결과.
    pub address: Option<String>,
    /// 릴레이 설정에 넣는 `access.allowlist = [...]` 한 줄(이 PC + 등록한 기기 전부).
    pub allowlist_line: Option<String>,
}

/// 이 PC 에 접속을 요청할 수 있게 등록한 기기.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostPeer {
    /// 뷰어 ID 문자열(`gpv-rv1:…`) — 목록의 키.
    pub viewer_id: String,
    pub name: String,
    pub allow_control: bool,
    pub added_at_ms: u64,
    pub last_connected_at_ms: Option<u64>,
    /// 승인 없이 바로 접속(2026-12-01 결정, 설계서 §5.5) — `allow_control` 이 켜진 기기에서만 참일 수 있다.
    /// 기기 키만으로 세션이 서므로 PIN 무인 접속(M2)과는 별개다.
    #[serde(default)]
    pub auto_approve: bool,
    /// 로그아웃 상태 · 재부팅 직후의 로그온 화면에서도 접속(remote-logon-screen §3.3) — 기기마다 따로 켠다. 실제 효력은 승격 단계가
    /// 서비스의 사본에 넣은 뒤다. 저장할 때 `bind_logon_access_to_auto_approve` 를 거친다.
    #[serde(default)]
    pub logon_access: bool,
}

/// 로그온 화면에는 승인할 사람이 없고 로그온 뒤 사용자 net 이 승인 창 없이 이어받아야 하므로, 로그온 접속은 바로 접속(그리고 그 밑의
/// 제어 허용) 위에서만 켤 수 있고 둘 중 하나가 꺼지면 같이 꺼진다(remote-logon-screen §3.3).
pub fn bind_logon_access_to_auto_approve(logon_access: bool, allow_control: bool, auto_approve: bool) -> bool {
    logon_access && auto_approve && allow_control
}

/// 접속 기록 한 줄. 디스크의 `audit.log` 형식이 아니라 GUI 로 올리는 모양이다(프런트 타입과 같게 `atMs` 가 평평하다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuditEntry {
    pub at_ms: u64,
    #[serde(flatten)]
    pub event: RemoteAuditEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RemoteAuditEvent {
    PeerAdded { name: String, viewer_id: String, allow_control: bool },
    PeerUpdated {
        name: String,
        viewer_id: String,
        allow_control: bool,
        #[serde(default)]
        auto_approve: bool,
    },
    PeerRemoved { name: String, viewer_id: String },
    /// 미등록 키의 접속 — 잡음으로 기록을 밀어내지 못하게 건수로 뭉친다(§5.7).
    UnknownKeyRefused { count: u32 },
    /// 등록된 기기인데 이 호스트가 보낼 화면 형식이 없어 `Hello` 에서 거절했다 — 자체 화면 코덱을 모르는 옛 뷰어가 H.264 인코더 없는 호스트에 왔다.
    PeerOutdatedRefused { name: String, viewer_id: String },
    SessionStarted {
        name: String,
        viewer_id: String,
        permission: RemotePermission,
        /// 승인 창 없이 기기의 `auto_approve` 로 섰다.
        #[serde(default)]
        auto_approved: bool,
        /// 이 세션에서 파일이 됐다(제어 권한 ∧ 뷰어가 청함 — 파일 전송 설계서 §6). 이 필드 전의 줄은 false 로 읽는다.
        #[serde(default)]
        files: bool,
    },
    SessionEnded {
        name: String,
        viewer_id: String,
        permission: RemotePermission,
        duration_ms: u64,
        reason: RemoteSessionEndReason,
        path: Option<RemoteConnectionPath>,
        /// 세션 끝 정리에서 도우미가 데스크톱을 잠갔고 잠긴 것을 확인했다("끝나면 잠그기", session-6). false 면 싣지 않는다 — 이 필드 전의 줄도
        /// false 로 읽힌다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        locked: bool,
    },
    /// 호스트가 세션 도중 보기 전용으로 낮췄다(session-7). 이 뒤의 `SessionEnded.permission` 은 `View` 다.
    SessionDowngraded { name: String, viewer_id: String },
    /// 세션이 모니터 해상도를 바꿨다(§8-N). 끝에 되돌리는 것은 따로 적지 않는다 — 세션 끝 정리의 몫이다.
    DisplayModeChanged { name: String, viewer_id: String, from: RemoteDisplayMode, to: RemoteDisplayMode },
    HostEnabled,
    HostDisabled,
    RelayChanged { relay_urls: Vec<String> },
    PortMappingChanged { enabled: bool },
}

/// §9.2 의 `remote_host_*` 커맨드와 1:1 이다(M1 몫).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum HostControlRequest {
    Status,
    ConfigGet,
    ConfigSet { patch: RemoteHostConfigPatch },
    Address,
    Peers,
    PeerAdd { viewer_id: String, name: String, allow_control: bool },
    PeerUpdate {
        viewer_id: String,
        name: String,
        allow_control: bool,
        /// `allow_control` 이 거짓이면 net 이 거짓으로 저장한다.
        #[serde(default)]
        auto_approve: bool,
        /// None = 그대로. 켜기는 올리는 변경이고 `bind_logon_access_to_auto_approve` 를 거친다(remote-logon-screen §3.3) — 바로 접속 ·
        /// 제어 허용이 꺼진 기기는 켜도 거짓으로 저장된다. 실제 효력은 승격 단계가 서비스 사본에 넣은 뒤다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logon_access: Option<bool>,
    },
    PeerRemove { viewer_id: String },
    SessionDecide {
        request_id: String,
        decision: RemoteApprovalDecision,
        /// 제어 승인과 함께 그 기기에 `auto_approve` 를 켠다. 따로 `PeerUpdate` 로 보내면 막 시작한 세션 때문에 Busy 에 걸린다.
        /// 보기 승인에는 켜지 않는다.
        #[serde(default)]
        remember: bool,
    },
    /// `session_id` 가 지금 세션과 다르면 아무것도 하지 않는다 — 늦은 클릭이 그 사이 새로 붙은 세션을 끊지 않게.
    SessionStop { session_id: String },
    /// 지금 세션을 보기 전용으로 낮춘다(session-7) — 내리는 변경이라 세션 잠금에 걸리지 않는다. `SessionStop` 처럼 id 가 다르거나
    /// 이미 보기 전용이면 아무것도 하지 않는다. 올리는 요청은 없다.
    SessionDowngrade { session_id: String },
    AuditTail { limit: u32 },
    /// 이 PC 가 로그오프 · 종료되는 중이다(remote-logon-screen §4.5 (1)) — 진행 중 세션에 `Bye { hostHandover }` 를 보내고 끝난다.
    /// 뷰어는 그 사유로만 스스로 다시 접속해 로그온 화면 서비스에 붙는다. 서비스에 임대를 쥔 GUI 만 보낸다.
    ExitForLogonHandover,
    /// 다음 세션(진행 중이면 그 세션) 하나를 "끝나면 잠금"으로 연다(remote-logon-screen §4.5 (1) 8) — 로그온 화면에서 넘겨받은 세션이
    /// 끝난 뒤 풀린 데스크톱이 빈자리에 남지 않게. 뷰어의 `LockOnEnd` 를 GUI 도 켤 수 있게 한 것이다.
    LockNextSessionOnEnd,
    #[serde(other)]
    Unknown,
}

/// GUI → 호스트 net. `id` 를 요청 타입 밖에 둔 이유: net 이 모르는 요청(`Unknown`)에도 id 가 남아
/// `Unsupported` 로 답할 수 있다 — 조용히 무시하면 GUI 는 응답 없는 화면이 된다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuiToHostNetMessage {
    pub id: u32,
    pub request: HostControlRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum HostControlReply {
    /// 돌려줄 값이 없는 요청(`ConfigSet` · `PeerRemove` · `SessionDecide` · `SessionStop` · `SessionDowngrade`).
    Done,
    Status { status: RemoteHostStatus },
    Config { config: RemoteHostConfig },
    Address { address: RemoteHostAddress },
    Peers { peers: Vec<RemoteHostPeer> },
    /// `PeerAdd` · `PeerUpdate` 가 저장한 항목.
    Peer { peer: RemoteHostPeer },
    /// 최신이 먼저.
    Audit { entries: Vec<RemoteAuditEntry> },
    #[serde(other)]
    Unknown,
}

/// 요청이 거절된 사유. 이름을 메인 크레이트의 `ErrorCode`(`src-tauri/src/error.rs`)와 맞췄다 — GUI 가 같은 이름으로
/// 옮긴다. 둘만 이름이 다르다: `InvalidRelayUrl` → `InvalidUrl`, `InvalidViewerId` 는 대응하는 코드가 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostControlFailureCode {
    /// 그 기기·승인 요청이 (이제) 없다.
    NotFound,
    /// 이미 등록된 뷰어 ID.
    AlreadyExists,
    /// 권한을 올리는 변경이 세션 잠금에 걸렸다(§5.7 ① — 수신 세션 중 + 제어 세션이 끝난 뒤 10분).
    Busy,
    /// 관리자 채널로만 받는 명령(서비스 모드, §5.7 ②) · 제어를 꺼 둔 기기에 대한 `Control` 승인.
    PermissionDenied,
    /// net 이 모르는 요청 · 이 실행 모드에 없는 기능.
    Unsupported,
    InvalidViewerId,
    InvalidRelayUrl,
    /// 상태 폴더(host.json·host.key·audit.log)를 읽거나 쓰지 못했다.
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostControlFailure {
    pub code: HostControlFailureCode,
    /// 무엇에 대한 실패인가 — 뷰어 ID · 승인 요청 id · 릴레이 URL · 파일 이름. 문구가 아니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// 호스트 net → GUI. 응답은 요청의 `id` 를 그대로 돌려주고, 이벤트에는 id 가 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum HostNetToGuiMessage {
    Response { id: u32, result: Result<HostControlReply, HostControlFailure> },
    /// 미결 승인 요청이 생겼다. 사라지면(응답·시간 초과·상대가 끊음) None.
    ApprovalChanged { request: Option<RemoteHostApprovalRequest> },
    /// 세션이 시작됐다. 끝나면 None — 종료 사유는 접속 기록(`RemoteAuditEvent::SessionEnded`)에 남는다.
    SessionChanged { session: Option<RemoteHostSession> },
    StatusChanged { status: RemoteHostStatus },
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_frame::{decode_local_json_body, encode_local_json_frame, LOCAL_FRAME_PREFIX_BYTES};

    fn json_of<T: Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap()
    }

    fn desk_peer() -> RemoteHostPeer {
        RemoteHostPeer { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true, added_at_ms: 1_700_000_000_000, last_connected_at_ms: None, auto_approve: false, logon_access: false }
    }

    fn desk_approval() -> RemoteHostApprovalRequest {
        RemoteHostApprovalRequest {
            request_id: "r1".into(),
            viewer_id: "gpv-rv1:AA".into(),
            name: "desk".into(),
            want: RemotePermission::Control,
            allow_control: true,
            first_control_approval: true,
            expires_at_ms: 1_700_000_060_000,
        }
    }

    fn idle_status() -> RemoteHostStatus {
        RemoteHostStatus {
            enabled: true,
            listening: false,
            relay: RemoteRelayState::Failed,
            public_address_known: false,
            session: None,
            pending_approval: None,
            error: Some(RemoteHostListenFailure::RelayRefused),
        }
    }

    // 아래 문자열은 `src/lib/ipc.ts` 의 타입이 기대하는 JSON 이다 — 필드를 바꾸면 TS 타입도 같이 바꾼다.
    #[test]
    fn host_data_types_keep_the_json_shape_of_the_ipc_ts_types() {
        let session = RemoteHostSession {
            session_id: "s1".into(),
            viewer_id: "gpv-rv1:AA".into(),
            name: "desk".into(),
            permission: RemotePermission::View,
            started_at_ms: 1_700_000_000_000,
            path: Some(RemoteConnectionPath::Direct),
            display_mode: None,
        };
        let status = RemoteHostStatus { listening: true, relay: RemoteRelayState::Connected, session: Some(session), pending_approval: Some(desk_approval()), error: None, ..idle_status() };
        let status_json = concat!(
            r#"{"enabled":true,"listening":true,"relay":"connected","publicAddressKnown":false,"#,
            r#""session":{"sessionId":"s1","viewerId":"gpv-rv1:AA","name":"desk","permission":"view","startedAtMs":1700000000000,"path":"direct"},"#,
            r#""pendingApproval":{"requestId":"r1","viewerId":"gpv-rv1:AA","name":"desk","want":"control","allowControl":true,"firstControlApproval":true,"expiresAtMs":1700000060000},"#,
            r#""error":null}"#
        );
        assert_eq!(json_of(&status), status_json);
        assert_eq!(serde_json::from_str::<RemoteHostStatus>(status_json).unwrap(), status);

        // null 필드는 빠지지 않고 null 로 나간다 — 프런트 타입이 `| null` 이지 `?` 가 아니다
        assert_eq!(
            json_of(&idle_status()),
            r#"{"enabled":true,"listening":false,"relay":"failed","publicAddressKnown":false,"session":null,"pendingApproval":null,"error":"relayRefused"}"#
        );
        // GUI 가 코드를 문구로 바꾸면 프런트의 `error: string | null` 이 된다
        let for_ui = idle_status().with_error_text(|failure| format!("text for {failure:?}"));
        assert!(json_of(&for_ui).ends_with(r#""pendingApproval":null,"error":"text for RelayRefused"}"#));

        let resized = RemoteHostDisplayModeChange { from: RemoteDisplayMode { width: 1024, height: 768 }, to: RemoteDisplayMode { width: 1600, height: 900 } };
        let resized_session = RemoteHostSession { session_id: "s1".into(), viewer_id: "v".into(), name: "desk".into(), permission: RemotePermission::Control, started_at_ms: 1, path: None, display_mode: Some(resized) };
        let resized_json = r#"{"sessionId":"s1","viewerId":"v","name":"desk","permission":"control","startedAtMs":1,"path":null,"displayMode":{"from":{"width":1024,"height":768},"to":{"width":1600,"height":900}}}"#;
        assert_eq!(json_of(&resized_session), resized_json);
        assert_eq!(serde_json::from_str::<RemoteHostSession>(resized_json).unwrap(), resized_session);

        assert_eq!(json_of(&desk_peer()), r#"{"viewerId":"gpv-rv1:AA","name":"desk","allowControl":true,"addedAtMs":1700000000000,"lastConnectedAtMs":null,"autoApprove":false,"logonAccess":false}"#);
        // 옛 host.json · 옛 net 이 올린 항목에는 autoApprove 가 없다 — 꺼짐이다
        let old_peer: RemoteHostPeer = serde_json::from_str(r#"{"viewerId":"gpv-rv1:AA","name":"desk","allowControl":true,"addedAtMs":1700000000000,"lastConnectedAtMs":null}"#).unwrap();
        assert_eq!(old_peer, desk_peer());
        assert_eq!(json_of(&RemoteHostAddress { address: None, allowlist_line: None }), r#"{"address":null,"allowlistLine":null}"#);
        assert_eq!(json_of(&RemoteHostConfig { relay_urls: vec!["https://relay.example".into()], idle_disconnect_minutes: 15, port_mapping: true }), r#"{"relayUrls":["https://relay.example"],"idleDisconnectMinutes":15,"portMapping":true}"#);
        assert_eq!(json_of(&[RemoteApprovalDecision::View, RemoteApprovalDecision::Control, RemoteApprovalDecision::Reject]), r#"["view","control","reject"]"#);
        assert_eq!(
            json_of(&[RemoteRelayState::NotConfigured, RemoteRelayState::Connecting, RemoteRelayState::Connected, RemoteRelayState::Failed]),
            r#"["notConfigured","connecting","connected","failed"]"#
        );
    }

    #[test]
    fn audit_entries_are_flat_with_a_kind_tag() {
        let entries = [
            (
                RemoteAuditEvent::PeerAdded { name: "desk".into(), viewer_id: "gpv-rv1:AA".into(), allow_control: false },
                r#"{"atMs":5,"kind":"peerAdded","name":"desk","viewerId":"gpv-rv1:AA","allowControl":false}"#,
            ),
            (
                RemoteAuditEvent::PeerUpdated { name: "desk".into(), viewer_id: "gpv-rv1:AA".into(), allow_control: true, auto_approve: true },
                r#"{"atMs":5,"kind":"peerUpdated","name":"desk","viewerId":"gpv-rv1:AA","allowControl":true,"autoApprove":true}"#,
            ),
            (RemoteAuditEvent::PeerRemoved { name: "desk".into(), viewer_id: "gpv-rv1:AA".into() }, r#"{"atMs":5,"kind":"peerRemoved","name":"desk","viewerId":"gpv-rv1:AA"}"#),
            (RemoteAuditEvent::UnknownKeyRefused { count: 12 }, r#"{"atMs":5,"kind":"unknownKeyRefused","count":12}"#),
            (
                RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: "gpv-rv1:AA".into(), permission: RemotePermission::Control, auto_approved: true, files: true },
                r#"{"atMs":5,"kind":"sessionStarted","name":"desk","viewerId":"gpv-rv1:AA","permission":"control","autoApproved":true,"files":true}"#,
            ),
            (
                RemoteAuditEvent::SessionEnded {
                    name: "desk".into(),
                    viewer_id: "gpv-rv1:AA".into(),
                    permission: RemotePermission::View,
                    duration_ms: 61_000,
                    reason: RemoteSessionEndReason::CaptureFailed,
                    path: None,
                    locked: false,
                },
                r#"{"atMs":5,"kind":"sessionEnded","name":"desk","viewerId":"gpv-rv1:AA","permission":"view","durationMs":61000,"reason":"captureFailed","path":null}"#,
            ),
            // 끝날 때 잠갔으면 싣는다(session-6) — 이 필드 전의 줄은 위처럼 없어서 false 로 읽힌다
            (
                RemoteAuditEvent::SessionEnded {
                    name: "desk".into(),
                    viewer_id: "gpv-rv1:AA".into(),
                    permission: RemotePermission::Control,
                    duration_ms: 1_000,
                    reason: RemoteSessionEndReason::ConnectionLost,
                    path: None,
                    locked: true,
                },
                r#"{"atMs":5,"kind":"sessionEnded","name":"desk","viewerId":"gpv-rv1:AA","permission":"control","durationMs":1000,"reason":"connectionLost","path":null,"locked":true}"#,
            ),
            (
                RemoteAuditEvent::SessionDowngraded { name: "desk".into(), viewer_id: "gpv-rv1:AA".into() },
                r#"{"atMs":5,"kind":"sessionDowngraded","name":"desk","viewerId":"gpv-rv1:AA"}"#,
            ),
            (
                RemoteAuditEvent::PeerOutdatedRefused { name: "desk".into(), viewer_id: "gpv-rv1:AA".into() },
                r#"{"atMs":5,"kind":"peerOutdatedRefused","name":"desk","viewerId":"gpv-rv1:AA"}"#,
            ),
            (
                RemoteAuditEvent::DisplayModeChanged {
                    name: "desk".into(),
                    viewer_id: "gpv-rv1:AA".into(),
                    from: RemoteDisplayMode { width: 1024, height: 768 },
                    to: RemoteDisplayMode { width: 1600, height: 900 },
                },
                r#"{"atMs":5,"kind":"displayModeChanged","name":"desk","viewerId":"gpv-rv1:AA","from":{"width":1024,"height":768},"to":{"width":1600,"height":900}}"#,
            ),
            (RemoteAuditEvent::HostEnabled, r#"{"atMs":5,"kind":"hostEnabled"}"#),
            (RemoteAuditEvent::HostDisabled, r#"{"atMs":5,"kind":"hostDisabled"}"#),
            (RemoteAuditEvent::RelayChanged { relay_urls: vec![] }, r#"{"atMs":5,"kind":"relayChanged","relayUrls":[]}"#),
        ];
        for (event, json) in entries {
            let entry = RemoteAuditEntry { at_ms: 5, event };
            assert_eq!(json_of(&entry), json);
            assert_eq!(serde_json::from_str::<RemoteAuditEntry>(json).unwrap(), entry);
        }
        // 이 필드들이 생기기 전에 적힌 audit.log 줄도 읽힌다 — 자동 승인 · 바로 접속은 꺼짐으로
        let old_started: RemoteAuditEntry = serde_json::from_str(r#"{"atMs":5,"kind":"sessionStarted","name":"desk","viewerId":"gpv-rv1:AA","permission":"view"}"#).unwrap();
        assert_eq!(old_started.event, RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: "gpv-rv1:AA".into(), permission: RemotePermission::View, auto_approved: false, files: false });
        let old_updated: RemoteAuditEntry = serde_json::from_str(r#"{"atMs":5,"kind":"peerUpdated","name":"desk","viewerId":"gpv-rv1:AA","allowControl":true}"#).unwrap();
        assert_eq!(old_updated.event, RemoteAuditEvent::PeerUpdated { name: "desk".into(), viewer_id: "gpv-rv1:AA".into(), allow_control: true, auto_approve: false });
    }

    #[test]
    fn config_patch_fields_left_out_mean_unchanged() {
        assert_eq!(serde_json::from_str::<RemoteHostConfigPatch>("{}").unwrap(), RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: None });
        assert_eq!(serde_json::from_str::<RemoteHostConfigPatch>(r#"{"enabled":false}"#).unwrap(), RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(false), relay_urls: None });
        // 빈 목록은 "바꾸지 않음"이 아니라 "지움"이다
        let clear_relays: RemoteHostConfigPatch = serde_json::from_str(r#"{"relayUrls":[]}"#).unwrap();
        assert_eq!(clear_relays, RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(vec![]) });
        assert_eq!(json_of(&clear_relays), r#"{"relayUrls":[]}"#);
        assert_eq!(json_of(&RemoteHostConfigPatch::default()), "{}");
        // 유휴 끊김 — 0 은 "바꾸지 않음"이 아니라 "끔"이다
        let idle_off: RemoteHostConfigPatch = serde_json::from_str(r#"{"idleDisconnectMinutes":0}"#).unwrap();
        assert_eq!(idle_off, RemoteHostConfigPatch { idle_disconnect_minutes: Some(0), ..RemoteHostConfigPatch::default() });
        // 이 필드 전의 net 이 돌려준 설정은 끔으로 읽는다
        assert_eq!(serde_json::from_str::<RemoteHostConfig>(r#"{"relayUrls":[]}"#).unwrap(), RemoteHostConfig { relay_urls: vec![], idle_disconnect_minutes: 0, port_mapping: false });
    }

    #[test]
    fn every_host_request_round_trips_under_its_type_tag() {
        let requests = [
            (HostControlRequest::Status, "Status"),
            (HostControlRequest::ConfigGet, "ConfigGet"),
            (HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(true), relay_urls: None } }, "ConfigSet"),
            (HostControlRequest::Address, "Address"),
            (HostControlRequest::Peers, "Peers"),
            (HostControlRequest::PeerAdd { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true }, "PeerAdd"),
            (HostControlRequest::PeerUpdate { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true, auto_approve: true, logon_access: None }, "PeerUpdate"),
            (HostControlRequest::PeerUpdate { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true, auto_approve: true, logon_access: Some(true) }, "PeerUpdate"),
            (HostControlRequest::PeerRemove { viewer_id: "gpv-rv1:AA".into() }, "PeerRemove"),
            (HostControlRequest::SessionDecide { request_id: "r1".into(), decision: RemoteApprovalDecision::Reject, remember: false }, "SessionDecide"),
            (HostControlRequest::SessionStop { session_id: "s1".into() }, "SessionStop"),
            (HostControlRequest::SessionDowngrade { session_id: "s1".into() }, "SessionDowngrade"),
            (HostControlRequest::AuditTail { limit: 50 }, "AuditTail"),
            (HostControlRequest::ExitForLogonHandover, "ExitForLogonHandover"),
            (HostControlRequest::LockNextSessionOnEnd, "LockNextSessionOnEnd"),
        ];
        for (id, (request, type_tag)) in requests.into_iter().enumerate() {
            let message = GuiToHostNetMessage { id: id as u32, request };
            let frame = encode_local_json_frame(&message).unwrap();
            let body = &frame[LOCAL_FRAME_PREFIX_BYTES..];
            let value: serde_json::Value = serde_json::from_slice(body).unwrap();
            assert_eq!(value["request"]["type"], type_tag);
            assert_eq!(decode_local_json_body::<GuiToHostNetMessage>(body), Ok(message));
        }
        // 인자 키는 Tauri 커맨드의 인자(`ipc.remoteHost*`)와 같은 camelCase 다
        let decide = GuiToHostNetMessage { id: 9, request: HostControlRequest::SessionDecide { request_id: "r1".into(), decision: RemoteApprovalDecision::Control, remember: true } };
        assert_eq!(json_of(&decide), r#"{"id":9,"request":{"type":"SessionDecide","requestId":"r1","decision":"control","remember":true}}"#);
        // 새 필드가 빠진 요청(옛 GUI)은 기억하지 않음 · 바로 접속 끔이다
        let old_decide: GuiToHostNetMessage = serde_json::from_str(r#"{"id":9,"request":{"type":"SessionDecide","requestId":"r1","decision":"control"}}"#).unwrap();
        assert_eq!(old_decide.request, HostControlRequest::SessionDecide { request_id: "r1".into(), decision: RemoteApprovalDecision::Control, remember: false });
        let old_update: GuiToHostNetMessage = serde_json::from_str(r#"{"id":9,"request":{"type":"PeerUpdate","viewerId":"gpv-rv1:AA","name":"desk","allowControl":true}}"#).unwrap();
        assert_eq!(old_update.request, HostControlRequest::PeerUpdate { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true, auto_approve: false, logon_access: None });
        // 로그온 접속을 건드리지 않는 수정(None)은 그 키를 싣지 않는다 — 이 필드 전의 net 이 읽는 모양 그대로다
        let keep = GuiToHostNetMessage { id: 9, request: HostControlRequest::PeerUpdate { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true, auto_approve: true, logon_access: None } };
        assert_eq!(json_of(&keep), r#"{"id":9,"request":{"type":"PeerUpdate","viewerId":"gpv-rv1:AA","name":"desk","allowControl":true,"autoApprove":true}}"#);
        let patch = GuiToHostNetMessage { id: 10, request: HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(vec![]) } } };
        assert_eq!(json_of(&patch), r#"{"id":10,"request":{"type":"ConfigSet","patch":{"relayUrls":[]}}}"#);
    }

    #[test]
    fn responses_carry_the_request_id_and_events_carry_none() {
        let request = GuiToHostNetMessage { id: 7, request: HostControlRequest::PeerAdd { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true } };
        let response = HostNetToGuiMessage::Response { id: request.id, result: Ok(HostControlReply::Peer { peer: desk_peer() }) };
        let response_json = json_of(&response);
        assert_eq!(
            response_json,
            r#"{"type":"Response","id":7,"result":{"Ok":{"type":"Peer","peer":{"viewerId":"gpv-rv1:AA","name":"desk","allowControl":true,"addedAtMs":1700000000000,"lastConnectedAtMs":null,"autoApprove":false,"logonAccess":false}}}}"#
        );
        match serde_json::from_str::<HostNetToGuiMessage>(&response_json).unwrap() {
            HostNetToGuiMessage::Response { id, result } => {
                assert_eq!(id, request.id);
                assert_eq!(result, Ok(HostControlReply::Peer { peer: desk_peer() }));
            }
            other => panic!("expected a Response, got {other:?}"),
        }

        let refused = HostNetToGuiMessage::Response { id: 8, result: Err(HostControlFailure { code: HostControlFailureCode::Busy, target: None }) };
        assert_eq!(json_of(&refused), r#"{"type":"Response","id":8,"result":{"Err":{"code":"busy"}}}"#);
        let missing = HostNetToGuiMessage::Response { id: 9, result: Err(HostControlFailure { code: HostControlFailureCode::NotFound, target: Some("gpv-rv1:AA".into()) }) };
        assert_eq!(json_of(&missing), r#"{"type":"Response","id":9,"result":{"Err":{"code":"notFound","target":"gpv-rv1:AA"}}}"#);
        assert_eq!(serde_json::from_str::<HostNetToGuiMessage>(&json_of(&missing)).unwrap(), missing);
        assert_eq!(json_of(&HostNetToGuiMessage::Response { id: 10, result: Ok(HostControlReply::Done) }), r#"{"type":"Response","id":10,"result":{"Ok":{"type":"Done"}}}"#);

        let events = [
            (HostNetToGuiMessage::ApprovalChanged { request: None }, r#"{"type":"ApprovalChanged","request":null}"#.to_string()),
            (HostNetToGuiMessage::ApprovalChanged { request: Some(desk_approval()) }, format!(r#"{{"type":"ApprovalChanged","request":{}}}"#, json_of(&desk_approval()))),
            (HostNetToGuiMessage::SessionChanged { session: None }, r#"{"type":"SessionChanged","session":null}"#.to_string()),
            (HostNetToGuiMessage::StatusChanged { status: idle_status() }, format!(r#"{{"type":"StatusChanged","status":{}}}"#, json_of(&idle_status()))),
        ];
        for (event, json) in events {
            assert_eq!(json_of(&event), json);
            assert!(!json.contains(r#""id""#));
            assert_eq!(serde_json::from_str::<HostNetToGuiMessage>(&json).unwrap(), event);
        }
    }

    #[test]
    fn logon_access_rides_the_peer_and_needs_auto_approve_and_control() {
        let logon_peer = RemoteHostPeer { auto_approve: true, logon_access: true, ..desk_peer() };
        let json = json_of(&logon_peer);
        assert!(json.ends_with(r#""autoApprove":true,"logonAccess":true}"#), "{json}");
        assert_eq!(serde_json::from_str::<RemoteHostPeer>(&json).unwrap(), logon_peer);
        assert!(bind_logon_access_to_auto_approve(true, true, true));
        // 바로 접속이나 제어 허용 중 하나라도 끄면 같이 꺼진다
        for (allow_control, auto_approve) in [(true, false), (false, true), (false, false)] {
            assert!(!bind_logon_access_to_auto_approve(true, allow_control, auto_approve), "allow_control={allow_control} auto_approve={auto_approve}");
        }
        // 켜지 않은 것을 켜지는 않는다
        assert!(!bind_logon_access_to_auto_approve(false, true, true));
        // 이 요청 전의 net 은 모르는 요청으로 읽어 Unsupported 로 답한다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum RequestBeforeHandover {
            Status,
            #[serde(other)]
            Unknown,
        }
        assert_eq!(serde_json::from_str::<RequestBeforeHandover>(&json_of(&HostControlRequest::ExitForLogonHandover)).unwrap(), RequestBeforeHandover::Unknown);
    }

    #[test]
    fn unknown_message_types_are_tolerated() {
        // 모르는 요청도 id 는 읽힌다 — net 이 Unsupported 로 답할 수 있다
        let future_request: GuiToHostNetMessage = serde_json::from_str(r#"{"id":3,"request":{"type":"PinSet","pin":"1234567"}}"#).unwrap();
        assert_eq!(future_request, GuiToHostNetMessage { id: 3, request: HostControlRequest::Unknown });
        let future_event: HostNetToGuiMessage = serde_json::from_str(r#"{"type":"UnattendedChanged","installed":true}"#).unwrap();
        assert_eq!(future_event, HostNetToGuiMessage::Unknown);
        let future_reply: HostNetToGuiMessage = serde_json::from_str(r#"{"type":"Response","id":4,"result":{"Ok":{"type":"PinState","set":true}}}"#).unwrap();
        assert_eq!(future_reply, HostNetToGuiMessage::Response { id: 4, result: Ok(HostControlReply::Unknown) });
    }
}
