//! 호스트의 정책 상태 기계(설계서 §5.2 접속 인증 · §5.7 권한을 올리는 변경 · §7.6 주입 전 검증).
//!
//! 여기에는 소켓도 파일도 없다 — 시각은 인자로 받고, 디스크·GUI·도우미에 할 일은 돌려주는 값으로 말한다.
//! 실제 연결을 다루는 쪽(`host_runtime` · `host_session`)은 판단을 전부 이 파일에 묻는다: 판단이 두 군데에 있으면
//! 테스트가 재는 쪽과 제품이 타는 쪽이 갈린다.
//!
//! 무인 접속(PIN · 선점)은 M2 몫이라 없다. 자식 모드의 상태에는 무인 플래그 자체가 없다(§5.3).

use gpv_remote_core::host_address::{decode_viewer_id, encode_viewer_id, validate_relay_url, validate_relay_urls, ENDPOINT_ID_BYTES};
use gpv_remote_core::host_control_messages::{
    bind_logon_access_to_auto_approve, HostControlFailure, HostControlFailureCode, HostControlReply, HostControlRequest, RemoteApprovalDecision, RemoteAuditEvent,
    RemoteHostApprovalRequest, RemoteHostPeer, RemoteHostDisplayModeChange, RemoteHostSession, IDLE_DISCONNECT_MINUTES_MAX,
};
use gpv_remote_core::peer_text::sanitize_peer_text;
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::{
    clipboard_text_is_sendable, remote_extra_view_is_valid, retain_injectable_input_events, RemoteConnectionPath, RemoteDeniedReason, RemoteInputEvent, RemotePermission, RemoteScreenProfile, RemoteSessionEndReason,
    ViewerToHostMessage, APPROVAL_TIMEOUT_MS, INPUT_EVENTS_PER_SECOND_MAX, SCREEN_FRAMES_IN_FLIGHT_MAX,
};

use gpv_remote_core::host_config_file::{HostConfigFile, HostPeerRecord};

pub type ViewerKey = [u8; ENDPOINT_ID_BYTES];

/// 제어 세션이 끝난 뒤에도 이만큼은 권한을 올리는 변경을 받지 않는다(§5.7 ① — 주입한 클릭으로 그 자리에서 설정을 바꾸는 것을 막는다).
pub const ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS: u64 = 10 * 60 * 1000;
pub const APPROVAL_COOLDOWN_AFTER_REJECT_MS: u64 = 30_000;
pub const APPROVAL_REJECT_STREAK_LEN: u32 = 3;
pub const APPROVAL_COOLDOWN_AFTER_REJECT_STREAK_MS: u64 = 10 * 60 * 1000;
pub const PEER_NAME_MAX_CHARS: usize = 64;
const PEER_NAME_FALLBACK_ID_TAIL_CHARS: usize = 12;
/// 기기(키) 하나가 동시에 쥘 수 있는 연결 수. 전체 한도만 있으면 등록 기기 하나가 그 자리를 다 채워 다른 기기를 밀어낸다.
/// 1 이 아닌 이유: 세션이 끝난 연결은 도우미 정리(보고가 늦으면 6초)까지 자리를 쥐고 있어서, 곧바로 다시 붙는 같은 기기가 거절되면
/// 뷰어는 그것을 "호스트가 이 기기를 모른다"로 읽는다.
pub const HOST_CONNECTIONS_PER_DEVICE_MAX: usize = 2;
/// 캡쳐를 다시 띄우는 최소 간격. 인코더가 떠서 첫 머리를 내기까지가 0.23~0.9초(M0)라 이보다 잦은 재시작은 화면을 내지
/// 못하고 캡쳐 자식만 만들었다 죽인다. 품질 사다리의 가장 짧은 간격(2초)보다는 짧다.
pub const HOST_CAPTURE_RESTART_MIN_INTERVAL_MS: u64 = 1_000;

/// 접속이 어디로 들어왔나. 릴레이가 붙여 준 보낸 쪽 ID 는 핸드셰이크 **전에** 알 수 있는 유일한 신원이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostIncomingOrigin {
    ViaRelay(ViewerKey),
    /// IP 로 곧바로 온 첫 패킷. 등록된 뷰어는 릴레이 URL 만 알아서 늘 릴레이로 온다.
    DirectAddress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPreHandshakeVerdict {
    Handshake,
    /// 릴레이 경유 미등록 키 — 거절 응답은 릴레이로만 간다.
    Refuse,
    /// 등록된 기기지만 이미 `HOST_CONNECTIONS_PER_DEVICE_MAX` 개를 쥐고 있다.
    RefuseOverDeviceLimit,
    /// 포트 스캔에는 답하지 않는다.
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostHelloOutcome {
    /// 핸드셰이크 뒤의 정본 검사에서 걸렸다 — 메시지 0개로 끊는다.
    NotPaired,
    Denied(RemoteDeniedReason),
    AskGui(RemoteHostApprovalRequest),
    /// 승인 없이 바로 접속하는 기기(`RemoteHostPeer.auto_approve`) — 승인 창 없이 세션이 이미 섰다.
    AutoGranted(RemoteHostSession),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostApprovalOutcome {
    Rejected { conn_serial: u64 },
    /// `remembered`: 이 승인으로 그 기기의 `auto_approve` 가 새로 켜졌다.
    Granted { conn_serial: u64, session: RemoteHostSession, remembered: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostConnectionEnd {
    Untracked,
    ApprovalWithdrawn,
    SessionEnded(RemoteHostSession),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostLiveConnection {
    AwaitingApproval { conn_serial: u64 },
    InSession { conn_serial: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostEndpointChange {
    Keep,
    Open,
    Close,
    /// 릴레이 목록이 바뀌었다 — 닫고 새 맵으로 다시 연다.
    Rebind,
}

/// 설정을 바꾸는 요청의 계획. 디스크에 쓰는 데 성공한 뒤에야 `commit_config` 로 반영한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPlannedChange {
    pub config: HostConfigFile,
    pub audit: Vec<RemoteAuditEvent>,
    pub reply: HostControlReply,
    /// 이 변경으로 끊어야 하는 기기(뷰어 ID)와 사유.
    pub disconnects: Option<(String, RemoteSessionEndReason)>,
    pub endpoint: HostEndpointChange,
}

struct HostPendingApproval {
    conn_serial: u64,
    request: RemoteHostApprovalRequest,
}

struct HostLiveSession {
    conn_serial: u64,
    info: RemoteHostSession,
    /// 제어로 승인된 세션 — 도중에 보기 전용으로 낮춰도(`info.permission` 이 `View`) 끝난 뒤 10분 잠금은 남는다.
    started_with_control: bool,
}

struct HostApprovalCooldown {
    viewer_id: String,
    consecutive_rejections: u32,
    until_ms: u64,
}

pub struct HostPolicy {
    config: HostConfigFile,
    gui_attached: bool,
    pending: Option<HostPendingApproval>,
    session: Option<HostLiveSession>,
    control_session_ended_at_ms: Option<u64>,
    approval_cooldowns: Vec<HostApprovalCooldown>,
    /// 요청·세션 id 앞에 붙는다 — net 이 다시 떠도 옛 id 와 겹치지 않아, GUI 의 늦은 클릭이 새 세션에 닿지 않는다.
    id_epoch_ms: u64,
    issued_ids: u64,
}

fn host_control_failure(code: HostControlFailureCode, target: Option<&str>) -> HostControlFailure {
    HostControlFailure { code, target: target.map(str::to_string) }
}

impl HostPolicy {
    pub fn new(config: HostConfigFile, gui_attached: bool, now_ms: u64) -> Self {
        Self { config, gui_attached, pending: None, session: None, control_session_ended_at_ms: None, approval_cooldowns: Vec::new(), id_epoch_ms: now_ms, issued_ids: 0 }
    }

    pub fn config(&self) -> &HostConfigFile {
        &self.config
    }

    pub fn commit_config(&mut self, config: HostConfigFile) {
        self.approval_cooldowns.retain(|cooldown| config.peers.iter().any(|record| record.peer.viewer_id == cooldown.viewer_id));
        self.config = config;
    }

    pub fn set_gui_attached(&mut self, attached: bool) {
        self.gui_attached = attached;
    }

    pub fn session(&self) -> Option<&RemoteHostSession> {
        self.session.as_ref().map(|live| &live.info)
    }

    pub fn pending_approval(&self) -> Option<&RemoteHostApprovalRequest> {
        self.pending.as_ref().map(|pending| &pending.request)
    }

    pub fn peers(&self) -> Vec<RemoteHostPeer> {
        self.config.peers.iter().map(|record| record.peer.clone()).collect()
    }

    /// 핸드셰이크를 시작해도 되는가(M0 N6). 핸드셰이크 뒤에 끊으면 그 사이 호스트의 후보 주소가 미등록 키에게 나가고
    /// (20/20), 그 키가 부른 주소로 호스트가 UDP 를 쏜다(10/10) — 그래서 릴레이가 붙인 ID 로 먼저 거른다.
    /// 릴레이가 ID 를 사칭해 붙이면 핸드셰이크까지는 간다. 그 뒤는 `on_hello` 의 정본 검사가 막는다.
    /// `open_connections_of_device` 는 그 키가 지금 쥔 연결 수(핸드셰이크 중 · Hello 대기 · 승인 대기 · 세션을 다 센다).
    pub fn pre_handshake_verdict(&self, origin: HostIncomingOrigin, open_connections_of_device: usize) -> HostPreHandshakeVerdict {
        match origin {
            HostIncomingOrigin::ViaRelay(viewer) if self.config.peer_index_of_key(&viewer).is_none() => HostPreHandshakeVerdict::Refuse,
            HostIncomingOrigin::ViaRelay(_) if open_connections_of_device >= HOST_CONNECTIONS_PER_DEVICE_MAX => HostPreHandshakeVerdict::RefuseOverDeviceLimit,
            HostIncomingOrigin::ViaRelay(_) => HostPreHandshakeVerdict::Handshake,
            HostIncomingOrigin::DirectAddress => HostPreHandshakeVerdict::Ignore,
        }
    }

    fn next_id(&mut self, kind: char) -> String {
        self.issued_ids += 1;
        format!("{kind}{:x}-{}", self.id_epoch_ms, self.issued_ids)
    }

    /// `viewer` 는 TLS 가 인증한 상대(`conn.remote_id()`)다. 유예는 없다 — 방금 끊긴 기기도 승인부터 다시 받는다(§5.2).
    /// 예외는 호스트가 "승인 없이 바로 접속"을 켠 기기뿐이고, 그 기기도 아래 거절 규칙(세션 중 · GUI 없음 · 거절 뒤 대기)을 먼저 지난다.
    /// `viewer_can_be_served` = 이 호스트가 그 뷰어가 풀 수 있는 화면 형식을 하나라도 낸다(`host_can_serve_viewer`).
    pub fn on_hello(&mut self, conn_serial: u64, viewer: &ViewerKey, want: RemotePermission, viewer_can_be_served: bool, now_ms: u64) -> HostHelloOutcome {
        let Some(index) = self.config.peer_index_of_key(viewer) else { return HostHelloOutcome::NotPaired };
        // 등록 확인 뒤다 — 낯선 키에는 이 호스트가 무엇을 낼 수 있는지 알리지 않는다. 승인 창 앞이다 — 세워 봐야 화면이 오지 않는 세션이다
        if !viewer_can_be_served {
            return HostHelloOutcome::Denied(RemoteDeniedReason::PeerOutdated);
        }
        if self.session.is_some() || self.pending.is_some() {
            return HostHelloOutcome::Denied(RemoteDeniedReason::Busy);
        }
        if !self.gui_attached {
            return HostHelloOutcome::Denied(RemoteDeniedReason::NoUi);
        }
        let record = self.config.peers[index].clone();
        if self.approval_cooldowns.iter().any(|cooldown| cooldown.viewer_id == record.peer.viewer_id && now_ms < cooldown.until_ms) {
            return HostHelloOutcome::Denied(RemoteDeniedReason::Rejected);
        }
        // 청한 권한 그대로다 — 보기만 청했으면 보기. allow_control 은 저장 때 이미 묶였지만 손으로 고친 host.json 에도 기대지 않는다
        if record.peer.auto_approve && record.peer.allow_control {
            return HostHelloOutcome::AutoGranted(self.start_session(conn_serial, index, want, now_ms));
        }
        let request = RemoteHostApprovalRequest {
            request_id: self.next_id('a'),
            viewer_id: record.peer.viewer_id,
            name: record.peer.name,
            want,
            allow_control: record.peer.allow_control,
            first_control_approval: !record.control_granted_before,
            expires_at_ms: now_ms + APPROVAL_TIMEOUT_MS,
        };
        self.pending = Some(HostPendingApproval { conn_serial, request: request.clone() });
        HostHelloOutcome::AskGui(request)
    }

    pub fn on_gui_decision(&mut self, request_id: &str, decision: RemoteApprovalDecision, remember: bool, now_ms: u64) -> Result<HostApprovalOutcome, HostControlFailure> {
        let not_found = || host_control_failure(HostControlFailureCode::NotFound, Some(request_id));
        let pending = self.pending.as_ref().filter(|pending| pending.request.request_id == request_id).ok_or_else(not_found)?;
        let (conn_serial, viewer_id, want) = (pending.conn_serial, pending.request.viewer_id.clone(), pending.request.want);
        if decision == RemoteApprovalDecision::Reject {
            self.pending = None;
            self.note_approval_refused(&viewer_id, now_ms);
            return Ok(HostApprovalOutcome::Rejected { conn_serial });
        }
        // 그 사이 기기가 지워졌으면 승인할 대상이 없다
        let index = self.config.peers.iter().position(|record| record.peer.viewer_id == viewer_id).ok_or_else(not_found)?;
        let record = &mut self.config.peers[index];
        if decision == RemoteApprovalDecision::Control && !record.peer.allow_control {
            return Err(host_control_failure(HostControlFailureCode::PermissionDenied, Some(&viewer_id)));
        }
        // 뷰어가 보기만 청했으면 제어를 눌러도 보기다 — 청하지 않은 권한을 얹지 않는다
        let permission = if decision == RemoteApprovalDecision::Control && want == RemotePermission::Control { RemotePermission::Control } else { RemotePermission::View };
        // 세션 잠금(Busy)을 거치지 않는다: 사람이 승인 창에서 한 결정이고, 승인 대기 동안의 입력은 주입되지 않는다(T14)
        let remembered = remember && permission == RemotePermission::Control && !record.peer.auto_approve;
        record.peer.auto_approve |= remembered;
        self.pending = None;
        let session = self.start_session(conn_serial, index, permission, now_ms);
        Ok(HostApprovalOutcome::Granted { conn_serial, session, remembered })
    }

    fn start_session(&mut self, conn_serial: u64, peer_index: usize, permission: RemotePermission, now_ms: u64) -> RemoteHostSession {
        let record = &mut self.config.peers[peer_index];
        record.peer.last_connected_at_ms = Some(now_ms);
        record.control_granted_before |= permission == RemotePermission::Control;
        let (viewer_id, name) = (record.peer.viewer_id.clone(), record.peer.name.clone());
        self.approval_cooldowns.retain(|cooldown| cooldown.viewer_id != viewer_id);
        let session = RemoteHostSession { session_id: self.next_id('s'), viewer_id, name, permission, started_at_ms: now_ms, path: None, display_mode: None };
        self.session = Some(HostLiveSession { conn_serial, info: session.clone(), started_with_control: permission == RemotePermission::Control });
        session
    }

    /// 60초 안에 응답이 없었다. 돌려주는 것은 거절을 알릴 연결.
    pub fn on_approval_expired(&mut self, request_id: &str, now_ms: u64) -> Option<u64> {
        let pending = self.pending.take_if(|pending| pending.request.request_id == request_id)?;
        self.note_approval_refused(&pending.request.viewer_id, now_ms);
        Some(pending.conn_serial)
    }

    /// 승인 창을 반복해서 띄우는 것을 막는다(§5.7 시도 제한): 거절 뒤 30초, 연속 3회면 10분.
    fn note_approval_refused(&mut self, viewer_id: &str, now_ms: u64) {
        let index = self.approval_cooldowns.iter().position(|cooldown| cooldown.viewer_id == viewer_id).unwrap_or_else(|| {
            self.approval_cooldowns.push(HostApprovalCooldown { viewer_id: viewer_id.to_string(), consecutive_rejections: 0, until_ms: 0 });
            self.approval_cooldowns.len() - 1
        });
        let cooldown = &mut self.approval_cooldowns[index];
        cooldown.consecutive_rejections += 1;
        let wait_ms = if cooldown.consecutive_rejections >= APPROVAL_REJECT_STREAK_LEN { APPROVAL_COOLDOWN_AFTER_REJECT_STREAK_MS } else { APPROVAL_COOLDOWN_AFTER_REJECT_MS };
        cooldown.until_ms = now_ms + wait_ms;
    }

    /// 연결이 사라졌다(뷰어가 떠남 · 끊김 · 우리가 끊음). 제어 세션이었으면 여기서부터 10분 잠금이 시작된다.
    pub fn on_connection_gone(&mut self, conn_serial: u64, now_ms: u64) -> HostConnectionEnd {
        if let Some(pending) = self.pending.take_if(|pending| pending.conn_serial == conn_serial) {
            // 철회도 거절처럼 센다 — 아니면 붙고 끊기를 되풀이해 승인 창과 알림을 횟수 제한 없이 다시 띄울 수 있다
            self.note_approval_refused(&pending.request.viewer_id, now_ms);
            return HostConnectionEnd::ApprovalWithdrawn;
        }
        let Some(live) = self.session.take_if(|live| live.conn_serial == conn_serial) else { return HostConnectionEnd::Untracked };
        if live.started_with_control {
            self.control_session_ended_at_ms = Some(now_ms);
        }
        HostConnectionEnd::SessionEnded(live.info)
    }

    pub fn live_connection_of_viewer(&self, viewer_id: &str) -> Option<HostLiveConnection> {
        if let Some(pending) = self.pending.as_ref().filter(|pending| pending.request.viewer_id == viewer_id) {
            return Some(HostLiveConnection::AwaitingApproval { conn_serial: pending.conn_serial });
        }
        let live = self.session.as_ref().filter(|live| live.info.viewer_id == viewer_id)?;
        Some(HostLiveConnection::InSession { conn_serial: live.conn_serial })
    }

    pub fn live_connections(&self) -> Vec<HostLiveConnection> {
        let pending = self.pending.as_ref().map(|pending| HostLiveConnection::AwaitingApproval { conn_serial: pending.conn_serial });
        let session = self.session.as_ref().map(|live| HostLiveConnection::InSession { conn_serial: live.conn_serial });
        pending.into_iter().chain(session).collect()
    }

    /// 경로가 바뀌었으면 갱신된 세션을 돌려준다.
    /// 지금 세션을 보기 전용으로 낮춘다(session-7, §5.7 내리는 변경 — 잠금을 보지 않는다). id 가 다르거나(늦은 클릭) 이미 보기
    /// 전용이면 None. 돌려주는 것은 그 연결과 갱신된 세션 — 실제로 입력 · 클립보드 · 파일을 막는 것은 그 연결 태스크다.
    pub fn downgrade_session(&mut self, session_id: &str) -> Option<(u64, RemoteHostSession)> {
        let live = self.session.as_mut().filter(|live| live.info.session_id == session_id && live.info.permission == RemotePermission::Control)?;
        live.info.permission = RemotePermission::View;
        Some((live.conn_serial, live.info.clone()))
    }

    pub fn note_session_path(&mut self, conn_serial: u64, path: RemoteConnectionPath) -> Option<RemoteHostSession> {
        let live = self.session.as_mut().filter(|live| live.conn_serial == conn_serial && live.info.path != Some(path))?;
        live.info.path = Some(path);
        Some(live.info.clone())
    }

    /// 세션이 해상도를 바꿨다(§8-N) — 호스트 패널의 "해상도 바뀜" 줄. 그 연결의 세션이 아니면 None.
    pub fn note_session_display_mode(&mut self, conn_serial: u64, change: RemoteHostDisplayModeChange) -> Option<RemoteHostSession> {
        let live = self.session.as_mut().filter(|live| live.conn_serial == conn_serial)?;
        live.info.display_mode = Some(change);
        Some(live.info.clone())
    }

    /// 수신 세션이 있는 동안 + 제어 세션이 끝난 뒤 10분. 승인을 기다리는 접속은 세션으로 치지 않는다 — 그 상대는 아직 아무것도 못 한다.
    pub fn elevating_changes_locked(&self, now_ms: u64) -> bool {
        self.session.is_some() || self.control_session_ended_at_ms.is_some_and(|ended| now_ms.saturating_sub(ended) < ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS)
    }

    /// 설정을 바꾸는 네 요청(`ConfigSet` · `PeerAdd` · `PeerUpdate` · `PeerRemove`)의 판정.
    /// 올리는 변경 = 수신 켜기 · 릴레이 목록 변경 · 포트 매핑 켜기 · 기기 추가 · 제어 허용이나 바로 접속을 켜는 수정. 내리는 변경은 언제나 된다.
    pub fn plan_config_request(&self, request: &HostControlRequest, now_ms: u64) -> Result<HostPlannedChange, HostControlFailure> {
        let busy_if_locked = |elevating: bool| if elevating && self.elevating_changes_locked(now_ms) { Err(host_control_failure(HostControlFailureCode::Busy, None)) } else { Ok(()) };
        let mut config = self.config.clone();
        let change = |config: HostConfigFile, audit: Vec<RemoteAuditEvent>, reply: HostControlReply| HostPlannedChange {
            config,
            audit,
            reply,
            disconnects: None,
            endpoint: HostEndpointChange::Keep,
        };
        match request {
            HostControlRequest::ConfigSet { patch } => {
                let turning_on = patch.enabled == Some(true) && !config.enabled;
                let turning_off = patch.enabled == Some(false) && config.enabled;
                let new_relay_urls = patch.relay_urls.as_ref().filter(|urls| **urls != config.relay_urls);
                if let Some(urls) = &patch.relay_urls {
                    if let Some(bad) = urls.iter().find(|url| validate_relay_url(url).is_err()) {
                        return Err(host_control_failure(HostControlFailureCode::InvalidRelayUrl, Some(bad)));
                    }
                    validate_relay_urls(urls).map_err(|_| host_control_failure(HostControlFailureCode::InvalidRelayUrl, None))?;
                }
                let new_idle_minutes = patch.idle_disconnect_minutes.map(|minutes| minutes.min(IDLE_DISCONNECT_MINUTES_MAX));
                let loosens_idle = new_idle_minutes.is_some_and(|minutes| idle_disconnect_loosened(config.idle_disconnect_minutes, minutes));
                let new_port_mapping = patch.port_mapping.filter(|on| *on != config.port_mapping);
                busy_if_locked(turning_on || new_relay_urls.is_some() || loosens_idle || new_port_mapping == Some(true))?;
                if let Some(minutes) = new_idle_minutes {
                    config.idle_disconnect_minutes = minutes;
                }
                let mut audit = Vec::new();
                if let Some(urls) = new_relay_urls {
                    config.relay_urls = urls.clone();
                    audit.push(RemoteAuditEvent::RelayChanged { relay_urls: urls.clone() });
                }
                if let Some(on) = new_port_mapping {
                    config.port_mapping = on;
                    audit.push(RemoteAuditEvent::PortMappingChanged { enabled: on });
                }
                if turning_on || turning_off {
                    config.enabled = turning_on;
                    audit.push(if turning_on { RemoteAuditEvent::HostEnabled } else { RemoteAuditEvent::HostDisabled });
                }
                // 포트 매핑은 엔드포인트를 열 때 정해진다(iroh 에 실행 중 바꾸는 API 가 없다) — 바뀌면 다시 연다
                let endpoint = match (turning_on, turning_off, (new_relay_urls.is_some() || new_port_mapping.is_some()) && config.enabled) {
                    (true, _, _) => HostEndpointChange::Open,
                    (_, true, _) => HostEndpointChange::Close,
                    (_, _, true) => HostEndpointChange::Rebind,
                    _ => HostEndpointChange::Keep,
                };
                Ok(HostPlannedChange { endpoint, ..change(config, audit, HostControlReply::Done) })
            }
            HostControlRequest::PeerAdd { viewer_id, name, allow_control } => {
                busy_if_locked(true)?;
                let key = decode_viewer_id(viewer_id).map_err(|_| host_control_failure(HostControlFailureCode::InvalidViewerId, Some(viewer_id)))?;
                let viewer_id = encode_viewer_id(&key);
                if config.peer_index_of_key(&key).is_some() {
                    return Err(host_control_failure(HostControlFailureCode::AlreadyExists, Some(&viewer_id)));
                }
                let peer = RemoteHostPeer { name: host_peer_name(name, &viewer_id), viewer_id, allow_control: *allow_control, added_at_ms: now_ms, last_connected_at_ms: None, auto_approve: false, logon_access: false };
                config.peers.push(HostPeerRecord { peer: peer.clone(), control_granted_before: false });
                let audit = vec![RemoteAuditEvent::PeerAdded { name: peer.name.clone(), viewer_id: peer.viewer_id.clone(), allow_control: peer.allow_control }];
                Ok(change(config, audit, HostControlReply::Peer { peer }))
            }
            HostControlRequest::PeerUpdate { viewer_id, name, allow_control, auto_approve, logon_access } => {
                let index = self.peer_index_of_viewer_id(viewer_id)?;
                let record = &mut config.peers[index];
                // 바로 접속은 제어 허용 위에서만 뜻이 있다 — 제어를 끄면 같이 꺼진다
                let auto_approve = *auto_approve && *allow_control;
                let logon_access = bind_logon_access_to_auto_approve(logon_access.unwrap_or(record.peer.logon_access), *allow_control, auto_approve);
                busy_if_locked(
                    (*allow_control && !record.peer.allow_control) || (auto_approve && !record.peer.auto_approve) || (logon_access && !record.peer.logon_access),
                )?;
                let revokes_control = record.peer.allow_control && !*allow_control;
                record.peer.name = host_peer_name(name, &record.peer.viewer_id);
                record.peer.allow_control = *allow_control;
                // 끄는 것은 다음 접속부터다 — 진행 중인 세션은 승인받은 그대로 둔다
                record.peer.auto_approve = auto_approve;
                record.peer.logon_access = logon_access;
                let peer = record.peer.clone();
                // 제어를 거둔 기기가 지금 제어 중이면 그 세션은 끊는다 — 다시 붙으면 보기만 승인할 수 있다
                let in_control_session = self.session.as_ref().is_some_and(|live| live.info.viewer_id == peer.viewer_id && live.info.permission == RemotePermission::Control);
                let disconnects = (revokes_control && in_control_session).then(|| (peer.viewer_id.clone(), RemoteSessionEndReason::HostStopped));
                let audit = vec![RemoteAuditEvent::PeerUpdated { name: peer.name.clone(), viewer_id: peer.viewer_id.clone(), allow_control: peer.allow_control, auto_approve: peer.auto_approve }];
                Ok(HostPlannedChange { disconnects, ..change(config, audit, HostControlReply::Peer { peer }) })
            }
            HostControlRequest::PeerRemove { viewer_id } => {
                let index = self.peer_index_of_viewer_id(viewer_id)?;
                let removed = config.peers.remove(index).peer;
                let audit = vec![RemoteAuditEvent::PeerRemoved { name: removed.name, viewer_id: removed.viewer_id.clone() }];
                Ok(HostPlannedChange { disconnects: Some((removed.viewer_id, RemoteSessionEndReason::PeerRemoved)), ..change(config, audit, HostControlReply::Done) })
            }
            _ => Err(host_control_failure(HostControlFailureCode::Unsupported, None)),
        }
    }

    fn peer_index_of_viewer_id(&self, viewer_id: &str) -> Result<usize, HostControlFailure> {
        decode_viewer_id(viewer_id)
            .ok()
            .and_then(|key| self.config.peer_index_of_key(&key))
            .ok_or_else(|| host_control_failure(HostControlFailureCode::NotFound, Some(viewer_id)))
    }
}

/// 승인 창·기록에 뜨는 이름은 호스트 사용자가 붙인 이 라벨뿐이다(§5.1). 비어 있으면 ID 끝 12자로 대신한다.
fn host_peer_name(given: &str, viewer_id: &str) -> String {
    let name = sanitize_peer_text(given.trim(), PEER_NAME_MAX_CHARS);
    if !name.is_empty() {
        return name;
    }
    viewer_id.chars().skip(viewer_id.chars().count().saturating_sub(PEER_NAME_FALLBACK_ID_TAIL_CHARS)).collect()
}

/// 유휴 끊김을 늘리거나 끄는가(0 = 끔) — 방치된 제어 세션이 더 오래 열려 있게 되는 쪽이라 권한을 올리는 변경으로 친다.
/// 줄이는 것 · 꺼져 있던 것을 켜는 것은 내리는 변경이다.
fn idle_disconnect_loosened(old_minutes: u32, new_minutes: u32) -> bool {
    old_minutes != 0 && (new_minutes == 0 || new_minutes > old_minutes)
}

/// 제어 세션의 마지막 입력 뒤 `limit_minutes` 분이 지났는가. 0 = 끔. 시각은 세션 시작부터의 ms(세션 루프의 시계)다.
pub fn idle_deadline_passed(last_input_ms: u64, now_ms: u64, limit_minutes: u32) -> bool {
    limit_minutes != 0 && now_ms.saturating_sub(last_input_ms) >= u64::from(limit_minutes) * 60_000
}

/// 연결 하나가 §5.2 의 어디에 있나. 입력을 도우미로 넘길지는 이것 하나로 정한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostConnectionStage {
    /// 호스트의 승인 창이 떠 있다 — 이 동안의 입력은 전부 버린다(T14: 주입한 클릭이 동의 창을 누르지 못하게).
    AwaitingApproval,
    InSession { permission: RemotePermission },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostViewerMessageAction {
    Ignore,
    /// 검증을 지난 입력. `dropped` 는 걸러 낸 개수 — 내용은 세지 않는다. `view` = 포인터 좌표의 기준 화면(0 = 주 화면, `ViewInput`).
    Inject { events: Vec<RemoteInputEvent>, dropped: usize, view: u8 },
    InputDiscarded { count: usize },
    ReleaseAll,
    VideoAck { run_id: u32, last_ts_ms: u32, decode_queue: u32 },
    Pause,
    Resume,
    /// 뷰어 툴바가 고른 모니터(§6.8). 목록에 있는 번호인지는 세션 루프가 본다 — 여기는 목록을 모른다.
    SelectDisplay { display_id: u32 },
    ReplyPong { nonce: u32 },
    ViewerLeft,
    /// 도우미가 호스트 클립보드에 넣을 뷰어의 텍스트(§7.7) — 제어 세션 · 상한 안인 것.
    ApplyClipboard { text: Redacted<String> },
    /// 받지 않은 클립보드 텍스트 — 내용 대신 길이만 센다(§11.6).
    ClipboardDiscarded { bytes: usize },
    /// 뷰어의 [잠그기](원격 도입 설계서 §8-K) — 제어 세션의 것. 3초 간격은 세션 루프가 본다(`host_lock_request_due`).
    LockHost,
    /// 뷰어의 "끝나면 잠그기" 토글 — 제어 세션의 것.
    LockOnEnd { on: bool },
    /// 뷰어가 고른 해상도(원격 도입 설계서 §8-N) — 제어 세션의 것. 3초 간격 · 목록에 있는 번호인지는 세션 루프가, 그 모니터의 모드
    /// 목록에 있는 값인지는 도우미가 본다.
    SetDisplayMode { display_id: u32, width: u32, height: u32 },
    /// 뷰어가 바꾼 커서 선택(원격 도입 설계서 §10-P) — 제어 세션의 것. `on` = 영상에 커서를 그린다.
    VideoCursor { on: bool },
    /// 모니터 고르기 카드의 축소 화면 — 세션(보기 전용 포함)의 것. 3초 간격은 세션 루프가 본다(`host_display_thumbnails_request_due`).
    DisplayThumbnails,
    /// 모니터를 새 창으로(보조 화면) — 세션(보기 전용 포함)의 것. 번호 범위 · 목록에 있는 모니터인지 · 다른 화면과 겹치는지는 세션 루프가 본다.
    OpenView { view: u8, display_id: u32 },
    CloseView { view: u8 },
    /// 자체 화면 코덱 실행의 다음 장 요청 — 지금 실행의 것인지 · 몇 장까지 넘길지는 세션 루프가 `host_screen_request_to_forward` 로 본다.
    /// `view` = 0(주 화면 · `ScreenRequest`) 또는 1..=`REMOTE_EXTRA_VIEWS_MAX`(`ViewScreenRequest`).
    ScreenRequest { view: u8, run_id: u32, drawn: u32, up_to: u32, viewer_ms: u32 },
    /// 자체 화면 코덱 실행의 초기화 장 요청 — 간격은 세션 루프가 그 화면 중계의 `HostScreenResetGate` 로 본다.
    ScreenReset { view: u8, run_id: u32 },
    /// `on` 이면 H.264 로 보낸다(옛 뷰어의 [동영상 모드] · 새 뷰어의 실패 안전망). `screen_profile` = 새 [화면] 단계(없으면 그대로).
    VideoMode { on: bool, screen_profile: Option<RemoteScreenProfile> },
}

/// 축소 화면 요청을 따르는 최소 간격 — 모니터마다 캡쳐 자식을 띄우는 일이라 뷰어가 폭주시키지 못하게.
pub const HOST_DISPLAY_THUMBNAILS_MIN_INTERVAL_MS: u64 = 3_000;

pub fn host_display_thumbnails_request_due(last_request_ms: Option<u64>, now_ms: u64) -> bool {
    last_request_ms.is_none_or(|last| now_ms.saturating_sub(last) >= HOST_DISPLAY_THUMBNAILS_MIN_INTERVAL_MS)
}

/// 뷰어의 해상도 바꾸기를 따르는 최소 간격 — 모니터가 깜빡이며 모드를 오가는 것을 뷰어가 폭주시키지 못하게.
pub const HOST_DISPLAY_MODE_MIN_INTERVAL_MS: u64 = 3_000;

pub fn host_display_mode_request_due(last_change_ms: Option<u64>, now_ms: u64) -> bool {
    last_change_ms.is_none_or(|last| now_ms.saturating_sub(last) >= HOST_DISPLAY_MODE_MIN_INTERVAL_MS)
}

/// 뷰어의 [잠그기]를 따르는 최소 간격 — 그 사이의 것은 버린다(잠그기를 폭주시켜 잠금 해제 화면을 계속 덮지 못하게).
pub const HOST_LOCK_MIN_INTERVAL_MS: u64 = 3_000;

/// 이 [잠그기]를 따를 때인가. `last_lock_ms` = 이 세션에서 마지막으로 따른 세션 시각(없으면 None).
pub fn host_lock_request_due(last_lock_ms: Option<u64>, now_ms: u64) -> bool {
    last_lock_ms.is_none_or(|last| now_ms.saturating_sub(last) >= HOST_LOCK_MIN_INTERVAL_MS)
}

/// 초당 이벤트 상한(§7.6). 넘는 것은 버리고 센다 — 폭주 중에도 [끊기]와 `ReleaseAll` 은 먹어야 한다.
#[derive(Debug, Default)]
pub struct HostInputRateWindow {
    window_started_ms: u64,
    events_in_window: u32,
}

impl HostInputRateWindow {
    fn admit(&mut self, now_ms: u64, wanted: usize) -> usize {
        if now_ms.saturating_sub(self.window_started_ms) >= 1_000 {
            self.window_started_ms = now_ms;
            self.events_in_window = 0;
        }
        let admitted = wanted.min(INPUT_EVENTS_PER_SECOND_MAX.saturating_sub(self.events_in_window) as usize);
        self.events_in_window += admitted as u32;
        admitted
    }
}

/// 캡쳐를 (다시) 띄우라는 요청을 `HOST_CAPTURE_RESTART_MIN_INTERVAL_MS` 에 한 번으로 줄인다. 요청은 셋이다 — 뷰어의 `Resume` ·
/// 품질 단 변경 · 송신 대기 참. 멈춤은 늘 곧바로 하고 시작만 미룬다: `Resume` 을 버리면 디코더 복구의 Pause → Resume 이
/// 간격 안에 겹쳤을 때 화면이 멈춘 채 남는다.
#[derive(Debug, Default)]
pub struct HostCaptureRestartGate {
    start_wanted: bool,
    last_start_ms: Option<u64>,
}

impl HostCaptureRestartGate {
    pub fn want_start(&mut self) {
        self.start_wanted = true;
    }

    /// 뷰어의 `Pause` — 미뤄 둔 시작도 거둔다.
    pub fn cancel_start(&mut self) {
        self.start_wanted = false;
    }

    /// true 면 지금 `CaptureStart` 를 보낸다.
    pub fn take_due_start(&mut self, now_ms: u64) -> bool {
        let due = self.start_wanted && self.last_start_ms.is_none_or(|last| now_ms.saturating_sub(last) >= HOST_CAPTURE_RESTART_MIN_INTERVAL_MS);
        if due {
            self.start_wanted = false;
            self.last_start_ms = Some(now_ms);
        }
        due
    }
}

fn route_viewer_input(view: u8, events: Vec<RemoteInputEvent>, may_control: bool, input_rate: &mut HostInputRateWindow, now_ms: u64) -> HostViewerMessageAction {
    let received = events.len();
    if !may_control {
        return HostViewerMessageAction::InputDiscarded { count: received };
    }
    let (mut events, _) = retain_injectable_input_events(events);
    events.truncate(input_rate.admit(now_ms, events.len()));
    if events.is_empty() {
        return HostViewerMessageAction::InputDiscarded { count: received };
    }
    HostViewerMessageAction::Inject { dropped: received - events.len(), events, view }
}

/// 자체 화면 코덱 실행의 `ScreenReset` 을 따르는 최소 간격. 초기화 장은 화면 전체라 뷰어가 연달아 보내면 그만큼이 그대로 대역이 된다.
pub const HOST_SCREEN_RESET_MIN_INTERVAL_MS: u64 = 1_000;

/// `ScreenReset` 을 `HOST_SCREEN_RESET_MIN_INTERVAL_MS` 에 한 번으로 줄인다. 간격 안에 온 것은 버리지 않고 간격이 찬 뒤 한 번 따른다 —
/// 버리면 디코더 복구가 [새로 고침]과 겹쳤을 때 뷰어가 초기화 장을 영영 받지 못하고 모든 장을 버리며 멈춘다.
///
/// 넘긴 초기화 장을 뷰어가 아직 그리지 않았으면 그 사이의 요청은 따르지 않는다(걸러도 그 장이 요청을 채운다) — 4K · 2Mbps 에서는 초기화 장
/// 하나가 10초 걸려 닿는데 뷰어는 5초마다 다시 청해, 따르면 화면 전체 장이 한두 장 더 길을 막는다. 영영 막히지 않는다: 그 장은 QUIC
/// 스트림으로 빠짐없이 닿고, 뷰어는 풀지 못한 장 · 버린 장도 그린 수에 넣은 **뒤에** 다시 청한다(창이 초기화를 장 요청 커맨드가 끝난 뒤에
/// 보낸다 — 두 커맨드는 앱의 다른 스레드라 그대로는 순서가 없다). 실행이 끝나면 비운다.
#[derive(Debug, Default)]
pub struct HostScreenResetGate {
    wanted: bool,
    last_ms: Option<u64>,
    /// 이 실행에서 마지막으로 뷰어에 넘긴 초기화 장이 실행의 몇 번째 장인가(1부터).
    reset_frame_in_flight: Option<u32>,
}

impl HostScreenResetGate {
    /// 뷰어의 요청 하나. `drawn` = 뷰어가 이 실행에서 그렸다고(버린 것 포함) 알린 장 수. false = 걸렀다 — 넘긴 초기화 장이 아직 그려지지 않았다.
    pub fn want(&mut self, drawn: u32) -> bool {
        if self.reset_frame_waits(drawn) {
            return false;
        }
        self.wanted = true;
        true
    }

    /// 이 실행의 `frame` 번째 장으로 초기화 장(첫 장 · 요청에 답한 장 · 상한을 넘어 다시 부호화한 장)을 뷰어에 넘겼다.
    pub fn reset_frame_forwarded(&mut self, frame: u32) {
        self.reset_frame_in_flight = Some(frame);
    }

    /// 실행이 끝났거나 새 실행 — 새 실행의 첫 장이 초기화 장이다.
    pub fn cancel(&mut self) {
        self.wanted = false;
        self.reset_frame_in_flight = None;
    }

    fn reset_frame_waits(&self, drawn: u32) -> bool {
        self.reset_frame_in_flight.is_some_and(|frame| drawn < frame)
    }

    fn due_at(&self) -> Option<u64> {
        self.wanted.then(|| self.last_ms.map_or(0, |last| last + HOST_SCREEN_RESET_MIN_INTERVAL_MS))
    }

    /// true 면 지금 도우미에 `ScreenReset` 을 보낸다. 미뤄 둔 사이에 초기화 장이 나갔으면 그 장이 요청을 채운다 — 따르지 않고 거둔다.
    pub fn take_due(&mut self, now_ms: u64, drawn: u32) -> bool {
        if self.wanted && self.reset_frame_waits(drawn) {
            self.wanted = false;
            return false;
        }
        let due = self.due_at().is_some_and(|at| now_ms >= at);
        if due {
            self.wanted = false;
            self.last_ms = Some(now_ms);
        }
        due
    }

    /// 밀린 요청이 있으면 그것을 따를 때까지 남은 시간.
    pub fn wait_ms(&self, now_ms: u64) -> Option<u64> {
        self.due_at().map(|at| at.saturating_sub(now_ms))
    }
}

/// 뷰어의 `ScreenReset` 을 어떻게 했나 — 로그 한 줄(`[screen-codec] host reset-…`). 뷰어 쪽 사건 줄과 맞대어 "청한 초기화가 실제로 나갔나"를 센다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostScreenResetOutcome {
    /// 도우미에 넘겼다(밀렸던 것을 간격이 찬 뒤 넘긴 것도).
    Followed,
    /// 간격(`HOST_SCREEN_RESET_MIN_INTERVAL_MS`) 안이라 미뤘다 — 찬 뒤 한 번 따른다.
    Deferred,
    /// 걸렀다 — 이 실행에서 넘긴 초기화 장을 뷰어가 아직 그리지 않았다(그 장이 이 요청을 채운다).
    Skipped,
    /// 지난 실행 · H.264 실행의 것이라 버렸다.
    Ignored,
}

/// 실행 하나에 이만큼만 쓴다 — 고장 난 뷰어가 5초마다 다시 청해도 로그가 줄을 서지 않게(로그 쓰기가 영상 경로를 멈춘 적이 있다).
pub const HOST_SCREEN_RESET_LOG_LINES_PER_RUN: u32 = 6;

/// `logged` = 이 실행에서 이미 쓴 줄 수. 상한을 넘으면 None, 마지막 줄에는 그 뒤로 안 쓴다고 적는다.
pub fn host_screen_reset_log_line(outcome: HostScreenResetOutcome, view: u8, run_id: u32, frames_forwarded: u32, logged: u32) -> Option<String> {
    if logged >= HOST_SCREEN_RESET_LOG_LINES_PER_RUN {
        return None;
    }
    let outcome = match outcome {
        HostScreenResetOutcome::Followed => "followed",
        HostScreenResetOutcome::Deferred => "deferred",
        HostScreenResetOutcome::Skipped => "skipped",
        HostScreenResetOutcome::Ignored => "ignored",
    };
    let last = if logged + 1 == HOST_SCREEN_RESET_LOG_LINES_PER_RUN { " (no more reset lines for this run)" } else { "" };
    Some(format!("[screen-codec] host reset-{outcome} view={view} run={run_id} after-frames={frames_forwarded}{last}"))
}

/// 뷰어의 `ScreenRequest` 를 도우미에 넘길 값(계약 §1-3). `last` = 이 실행에서 마지막으로 넘긴 `(drawn, up_to)`, `forwarded` = 이 실행에서
/// 뷰어로 넘긴 장 수. 뷰어는 믿지 않는다: 넘긴 것보다 많이 그렸다고 하지 못하고, 걸린 장은 `SCREEN_FRAMES_IN_FLIGHT_MAX` 를 넘지 못한다.
/// 두 값은 줄어들지 않는다(늦게 온 옛 요청 · 창이 줄어든 요청은 지난 값을 남긴다). None = 넘길 것이 없다(바뀐 것이 없다).
pub fn host_screen_request_to_forward(last: (u32, u32), forwarded: u32, drawn: u32, up_to: u32) -> Option<(u32, u32)> {
    let drawn = drawn.min(forwarded).max(last.0);
    let up_to = up_to.min(forwarded.saturating_add(SCREEN_FRAMES_IN_FLIGHT_MAX)).max(last.1);
    ((drawn, up_to) != last).then_some((drawn, up_to))
}

/// 뷰어가 제어 스트림으로 보낸 메시지 하나를 어떻게 다룰지. 승인 전이든 세션 중이든 이 함수를 지난다.
pub fn route_viewer_message(stage: HostConnectionStage, message: ViewerToHostMessage, input_rate: &mut HostInputRateWindow, now_ms: u64) -> HostViewerMessageAction {
    let in_session = matches!(stage, HostConnectionStage::InSession { .. });
    let may_control = stage == HostConnectionStage::InSession { permission: RemotePermission::Control };
    match message {
        ViewerToHostMessage::Input { events } => route_viewer_input(0, events.into_inner(), may_control, input_rate, now_ms),
        // 보조 화면 창의 입력도 같은 권한 · 같은 초당 상한이다 — 창을 나눠 상한을 늘리지 못한다
        ViewerToHostMessage::ViewInput { view, events } => route_viewer_input(view, events.into_inner(), may_control, input_rate, now_ms),
        ViewerToHostMessage::OpenView { view, display_id } if in_session => HostViewerMessageAction::OpenView { view, display_id },
        ViewerToHostMessage::CloseView { view } if in_session => HostViewerMessageAction::CloseView { view },
        ViewerToHostMessage::ReleaseAll if may_control => HostViewerMessageAction::ReleaseAll,
        ViewerToHostMessage::VideoAck { run_id, last_ts_ms, decode_queue } if in_session => HostViewerMessageAction::VideoAck { run_id, last_ts_ms, decode_queue },
        ViewerToHostMessage::Pause if in_session => HostViewerMessageAction::Pause,
        ViewerToHostMessage::Resume if in_session => HostViewerMessageAction::Resume,
        // 보기 전용 세션도 모니터는 고른다 — 입력이 아니라 무엇을 볼지다
        ViewerToHostMessage::SelectDisplay { display_id } if in_session => HostViewerMessageAction::SelectDisplay { display_id },
        ViewerToHostMessage::Ping { nonce } => HostViewerMessageAction::ReplyPong { nonce },
        ViewerToHostMessage::Bye { .. } => HostViewerMessageAction::ViewerLeft,
        // 보기 전용 세션 · 승인 전에는 어느 방향도 동기화하지 않는다. 상한은 받는 쪽에서 다시 본다 — 보내는 쪽(뷰어)은 믿지 않는다
        ViewerToHostMessage::ClipboardText { text } => {
            if may_control && clipboard_text_is_sendable(text.expose()) {
                HostViewerMessageAction::ApplyClipboard { text }
            } else {
                HostViewerMessageAction::ClipboardDiscarded { bytes: text.expose().len() }
            }
        }
        // 보기 전용 세션(보기 전용으로 낮춘 세션 포함)의 뷰어가 남의 PC 를 잠그지 못한다 — 승인 전 · 보기 전용이면 아래 Ignore 로 간다
        ViewerToHostMessage::LockHost if may_control => HostViewerMessageAction::LockHost,
        ViewerToHostMessage::LockOnEnd { on } if may_control => HostViewerMessageAction::LockOnEnd { on },
        // 해상도도 같다 — 낮춘 세션은 바꾸지 못한다(이미 바꾼 것은 세션이 끝날 때 도우미가 되돌린다)
        ViewerToHostMessage::SetDisplayMode { display_id, width, height } if may_control => HostViewerMessageAction::SetDisplayMode { display_id, width, height },
        // 보기 전용 세션(낮춘 세션 포함)은 뷰어 포인터를 쓰지 않으니 영상의 커서가 유일한 커서다 — 숨기지 못한다
        ViewerToHostMessage::VideoCursor { on } if may_control => HostViewerMessageAction::VideoCursor { on },
        // 보기 전용 세션도 받는다 — 모니터 고르기와 같다(무엇을 볼지이고, 그 화면들은 이미 볼 수 있다)
        ViewerToHostMessage::DisplayThumbnails if in_session => HostViewerMessageAction::DisplayThumbnails,
        // 자체 화면 코덱 · 동영상 모드는 무엇을 어떻게 볼지다 — 보기 전용 세션도 따른다
        ViewerToHostMessage::ScreenRequest { run_id, drawn, up_to, viewer_ms } if in_session => HostViewerMessageAction::ScreenRequest { view: 0, run_id, drawn, up_to, viewer_ms },
        ViewerToHostMessage::ScreenReset { run_id } if in_session => HostViewerMessageAction::ScreenReset { view: 0, run_id },
        ViewerToHostMessage::ViewScreenRequest { view, run_id, drawn, up_to, viewer_ms } if in_session && remote_extra_view_is_valid(view) => {
            HostViewerMessageAction::ScreenRequest { view, run_id, drawn, up_to, viewer_ms }
        }
        ViewerToHostMessage::ViewScreenReset { view, run_id } if in_session && remote_extra_view_is_valid(view) => HostViewerMessageAction::ScreenReset { view, run_id },
        ViewerToHostMessage::VideoMode { on, screen_profile } if in_session => HostViewerMessageAction::VideoMode { on, screen_profile },
        // 두 번째 Hello · Pin(M2) · 승인 전의 SelectDisplay · Pong · 보기 전용 세션의 잠그기 · 모르는 type
        _ => HostViewerMessageAction::Ignore,
    }
}

/// 이 세션에서 파일 스트림을 받는가(DOCS/remote-file-transfer-design.md R-K1 · FT1 · FT2) — 제어 세션이고 뷰어가 청했을 때만.
/// 사용자 결정(2026-12-03, RustDesk 방식): 기기별 토글 · 승인 창 체크가 없다. 제어 권한이 마우스 · 키보드로 이미 할 수 있는 일이라
/// 새 권한이 아니고, 보기 전용 세션이 파일로 권한을 넓히지 못하게 하는 것이 이 판정의 몫이다.
/// 로그온 화면(`logon_screen` — net `--logon-mode`)은 언제나 거짓이다(remote-logon-screen §4.6): 누구의 파일인지 정할 사용자가 없고,
/// 그 net 은 SYSTEM 이 쥔 서비스 아래에서 돈다.
pub fn host_session_allows_files(permission: RemotePermission, viewer_wants_files: bool, logon_screen: bool) -> bool {
    permission == RemotePermission::Control && viewer_wants_files && !logon_screen
}

/// 이 세션의 영상에 커서를 그리는가(원격 도입 설계서 §10-P) — 제어 세션의 뷰어가 숨김을 청했을 때만 그리지 않는다. 보기 전용 세션은
/// 뷰어 포인터를 쓰지 않으니 영상의 커서가 유일한 커서다 — 이 판정이 깨지면 보기 전용 화면에서 커서만 말없이 사라진다.
pub fn host_session_draws_video_cursor(permission: RemotePermission, viewer_hides: bool) -> bool {
    permission != RemotePermission::Control || !viewer_hides
}

/// 도우미가 보낸 호스트 클립보드 텍스트를 뷰어에 넘길 것인가(§7.7) — 제어 세션이고 상한 안일 때만. 도우미도 같은 것을 보지만
/// 뷰어로 나가는 마지막 관문은 여기다.
pub fn host_clipboard_text_for_viewer(permission: RemotePermission, text: Redacted<String>) -> Result<Redacted<String>, usize> {
    if permission == RemotePermission::Control && clipboard_text_is_sendable(text.expose()) {
        Ok(text)
    } else {
        Err(text.expose().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_control_messages::RemoteHostConfigPatch;
    use gpv_remote_core::redacted::Redacted;
    use gpv_remote_core::wire::{INPUT_EVENTS_PER_BATCH_MAX, REMOTE_EXTRA_VIEWS_MAX};

    const DESK: ViewerKey = [1u8; ENDPOINT_ID_BYTES];
    const LAPTOP: ViewerKey = [2u8; ENDPOINT_ID_BYTES];
    const STRANGER: ViewerKey = [9u8; ENDPOINT_ID_BYTES];
    const T0: u64 = 1_700_000_000_000;

    fn record(key: &ViewerKey, name: &str, allow_control: bool) -> HostPeerRecord {
        HostPeerRecord {
            peer: RemoteHostPeer { viewer_id: encode_viewer_id(key), name: name.into(), allow_control, added_at_ms: T0 - 1_000, last_connected_at_ms: None, auto_approve: false, logon_access: false },
            control_granted_before: false,
        }
    }

    /// 켜져 있고 기기 둘: desk(제어 허용) · laptop(보기만).
    fn policy_with_two_peers() -> HostPolicy {
        let config = HostConfigFile { enabled: true, relay_urls: vec!["https://relay.example.com".into()], peers: vec![record(&DESK, "desk", true), record(&LAPTOP, "laptop", false)], idle_disconnect_minutes: 0, port_mapping: false };
        HostPolicy::new(config, true, T0)
    }

    fn ask(policy: &mut HostPolicy, conn_serial: u64, viewer: &ViewerKey, want: RemotePermission, now_ms: u64) -> RemoteHostApprovalRequest {
        match policy.on_hello(conn_serial, viewer, want, true, now_ms) {
            HostHelloOutcome::AskGui(request) => request,
            other => panic!("expected an approval request, got {other:?}"),
        }
    }

    /// desk 가 붙어 `decision` 으로 승인받은 세션.
    fn start_desk_session(policy: &mut HostPolicy, conn_serial: u64, decision: RemoteApprovalDecision, now_ms: u64) -> RemoteHostSession {
        let request = ask(policy, conn_serial, &DESK, RemotePermission::Control, now_ms);
        match policy.on_gui_decision(&request.request_id, decision, false, now_ms).unwrap() {
            HostApprovalOutcome::Granted { session, .. } => session,
            other => panic!("expected a grant, got {other:?}"),
        }
    }

    fn key_input(count: usize) -> ViewerToHostMessage {
        ViewerToHostMessage::Input { events: Redacted::new(vec![RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false }; count]) }
    }

    fn last_connected(policy: &HostPolicy, key: &ViewerKey) -> Option<u64> {
        policy.config().peers[policy.config().peer_index_of_key(key).unwrap()].peer.last_connected_at_ms
    }

    #[test]
    fn files_are_allowed_only_in_a_control_session_whose_viewer_asked_for_them() {
        assert!(host_session_allows_files(RemotePermission::Control, true, false));
        assert!(!host_session_allows_files(RemotePermission::Control, false, false), "옛 뷰어 · 파일을 청하지 않은 뷰어");
        assert!(!host_session_allows_files(RemotePermission::View, true, false), "보기 전용 세션은 파일로 권한을 넓히지 못한다");
        assert!(!host_session_allows_files(RemotePermission::View, false, false));
        assert!(!host_session_allows_files(RemotePermission::Control, true, true), "로그온 화면에는 파일이 없다");
    }

    #[test]
    fn unknown_keys_are_dropped_before_the_handshake_and_never_reach_the_gui() {
        let mut policy = policy_with_two_peers();
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::ViaRelay(DESK), 0), HostPreHandshakeVerdict::Handshake);
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::ViaRelay(STRANGER), 0), HostPreHandshakeVerdict::Refuse);
        // 등록된 기기라도 IP 로 곧바로 온 첫 패킷에는 답하지 않는다
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::DirectAddress, 0), HostPreHandshakeVerdict::Ignore);

        // 릴레이가 ID 를 사칭해 핸드셰이크까지 갔어도 정본 검사에서 걸린다 — 승인 요청이 생기지 않는다
        assert_eq!(policy.on_hello(1, &STRANGER, RemotePermission::Control, true, T0), HostHelloOutcome::NotPaired);
        assert!(policy.pending_approval().is_none() && policy.session().is_none());

        // 기기를 지우면 그 순간부터 미등록 키다
        let plan = policy.plan_config_request(&HostControlRequest::PeerRemove { viewer_id: encode_viewer_id(&DESK) }, T0).unwrap();
        policy.commit_config(plan.config);
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::ViaRelay(DESK), 0), HostPreHandshakeVerdict::Refuse);
        assert_eq!(policy.on_hello(2, &DESK, RemotePermission::View, true, T0), HostHelloOutcome::NotPaired);
    }

    #[test]
    fn a_registered_viewer_this_host_cannot_serve_is_refused_as_outdated_before_any_approval() {
        let mut policy = policy_with_two_peers();
        // 낯선 키는 능력과 상관없이 NotPaired 다 — 이 호스트가 무엇을 못 내는지 알리지 않는다
        assert_eq!(policy.on_hello(1, &STRANGER, RemotePermission::Control, false, T0), HostHelloOutcome::NotPaired);
        assert_eq!(policy.on_hello(2, &DESK, RemotePermission::Control, false, T0), HostHelloOutcome::Denied(RemoteDeniedReason::PeerOutdated));
        assert!(policy.pending_approval().is_none() && policy.session().is_none());
        // 사람이 거절한 것이 아니다 — 거절 뒤 대기에 들지 않아 섬길 수 있는 다음 접속은 곧바로 승인 창으로 간다
        assert!(matches!(policy.on_hello(3, &DESK, RemotePermission::Control, true, T0 + 1), HostHelloOutcome::AskGui(_)));
    }

    #[test]
    fn one_device_cannot_take_every_connection_slot() {
        let policy = policy_with_two_peers();
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::ViaRelay(DESK), HOST_CONNECTIONS_PER_DEVICE_MAX - 1), HostPreHandshakeVerdict::Handshake);
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::ViaRelay(DESK), HOST_CONNECTIONS_PER_DEVICE_MAX), HostPreHandshakeVerdict::RefuseOverDeviceLimit);
        // 그동안 다른 기기는 들어온다
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::ViaRelay(LAPTOP), 0), HostPreHandshakeVerdict::Handshake);
        // 미등록 키는 몇 개를 쥐었다고 하든 미등록 키다(건수가 "한도 초과"로 새지 않는다)
        assert_eq!(policy.pre_handshake_verdict(HostIncomingOrigin::ViaRelay(STRANGER), HOST_CONNECTIONS_PER_DEVICE_MAX), HostPreHandshakeVerdict::Refuse);
    }

    #[test]
    fn capture_restart_requests_start_the_capture_at_most_once_per_interval() {
        let mut gate = HostCaptureRestartGate::default();
        assert!(!gate.take_due_start(T0), "청하지 않은 시작은 없다");
        let flood = |gate: &mut HostCaptureRestartGate| (0..100).for_each(|_| gate.want_start());
        flood(&mut gate);
        // 세션의 첫 시작은 기다리지 않는다
        assert!(gate.take_due_start(T0));
        assert!(!gate.take_due_start(T0), "요청 100개가 시작 하나다");
        flood(&mut gate);
        assert!(!gate.take_due_start(T0 + HOST_CAPTURE_RESTART_MIN_INTERVAL_MS - 1));
        // 미룬 요청은 버려지지 않고 간격이 차면 나간다
        assert!(gate.take_due_start(T0 + HOST_CAPTURE_RESTART_MIN_INTERVAL_MS));
        // Pause 는 미뤄 둔 시작을 거둔다
        gate.want_start();
        gate.cancel_start();
        assert!(!gate.take_due_start(T0 + 5 * HOST_CAPTURE_RESTART_MIN_INTERVAL_MS));
    }

    #[test]
    fn approval_goes_to_the_gui_and_last_connected_moves_only_on_a_grant() {
        let mut policy = policy_with_two_peers();
        let request = ask(&mut policy, 1, &DESK, RemotePermission::Control, T0);
        assert_eq!((request.name.as_str(), request.want, request.allow_control, request.first_control_approval), ("desk", RemotePermission::Control, true, true));
        assert_eq!(request.expires_at_ms, T0 + APPROVAL_TIMEOUT_MS);
        assert_eq!(policy.pending_approval(), Some(&request));
        // 요청만으로는 세션도 접속 시각도 생기지 않는다
        assert!(policy.session().is_none());
        assert_eq!(last_connected(&policy, &DESK), None);
        // 동시에 하나: 승인 대기 중에 온 다른 접속(같은 기기 포함)은 busy
        assert_eq!(policy.on_hello(2, &LAPTOP, RemotePermission::View, true, T0), HostHelloOutcome::Denied(RemoteDeniedReason::Busy));
        assert_eq!(policy.on_hello(3, &DESK, RemotePermission::View, true, T0), HostHelloOutcome::Denied(RemoteDeniedReason::Busy));

        // 거절 · 시간 초과 · 뷰어가 기다리다 떠남 — 어느 것도 접속 시각을 남기지 않는다
        assert_eq!(policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Reject, false, T0 + 1), Ok(HostApprovalOutcome::Rejected { conn_serial: 1 }));
        let request = ask(&mut policy, 4, &LAPTOP, RemotePermission::View, T0 + 2);
        assert_eq!(policy.on_approval_expired(&request.request_id, T0 + 2 + APPROVAL_TIMEOUT_MS), Some(4));
        assert_eq!(policy.on_approval_expired(&request.request_id, T0 + 2 + APPROVAL_TIMEOUT_MS), None);
        let later = T0 + APPROVAL_COOLDOWN_AFTER_REJECT_STREAK_MS;
        ask(&mut policy, 5, &DESK, RemotePermission::Control, later);
        assert_eq!(policy.on_connection_gone(5, later), HostConnectionEnd::ApprovalWithdrawn);
        assert!(policy.pending_approval().is_none());
        assert_eq!((last_connected(&policy, &DESK), last_connected(&policy, &LAPTOP)), (None, None));

        // 승인이 통과한 순간에만 찍힌다(철회 뒤의 대기가 지난 다음)
        let granted_at = later + APPROVAL_COOLDOWN_AFTER_REJECT_MS;
        let session = start_desk_session(&mut policy, 6, RemoteApprovalDecision::Control, granted_at);
        assert_eq!((session.permission, session.started_at_ms, session.path), (RemotePermission::Control, granted_at, None));
        assert_eq!(policy.session(), Some(&session));
        assert_eq!(last_connected(&policy, &DESK), Some(granted_at));
        // 늦은 클릭: 이미 처리된 요청 id 는 없는 것이다
        assert_eq!(policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::View, false, granted_at + 1).unwrap_err().code, HostControlFailureCode::NotFound);
    }

    #[test]
    fn control_is_granted_only_to_devices_allowed_to_control_and_only_when_asked() {
        let mut policy = policy_with_two_peers();
        // laptop 은 제어를 꺼 둔 기기 — 제어 승인은 거절되고 요청은 그대로 남는다(보기로 다시 누를 수 있다)
        let request = ask(&mut policy, 1, &LAPTOP, RemotePermission::Control, T0);
        assert!(!request.allow_control);
        let refused = policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Control, false, T0).unwrap_err();
        assert_eq!((refused.code, refused.target), (HostControlFailureCode::PermissionDenied, Some(request.viewer_id.clone())));
        assert_eq!(policy.pending_approval(), Some(&request));
        let Ok(HostApprovalOutcome::Granted { session, .. }) = policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::View, false, T0) else { panic!("보기 승인이 통과해야 한다") };
        assert_eq!(session.permission, RemotePermission::View);
        policy.on_connection_gone(1, T0 + 1);

        // 보기만 청한 접속에 제어를 눌러도 보기다
        let request = ask(&mut policy, 2, &DESK, RemotePermission::View, T0 + 2);
        let Ok(HostApprovalOutcome::Granted { session, .. }) = policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Control, false, T0 + 2) else { panic!("승인이 통과해야 한다") };
        assert_eq!(session.permission, RemotePermission::View);
        policy.on_connection_gone(2, T0 + 3);

        // 제어를 한 번 허용하고 나면 "첫 제어 승인"이 아니다
        assert!(ask(&mut policy, 3, &DESK, RemotePermission::Control, T0 + 4).first_control_approval);
        policy.on_connection_gone(3, T0 + 4);
        // 철회 뒤의 대기가 지나야 다시 물을 수 있다
        let after_wait = T0 + 4 + APPROVAL_COOLDOWN_AFTER_REJECT_MS;
        start_desk_session(&mut policy, 4, RemoteApprovalDecision::Control, after_wait);
        policy.on_connection_gone(4, after_wait + 1);
        assert!(!ask(&mut policy, 5, &DESK, RemotePermission::Control, after_wait + 2).first_control_approval);
    }

    #[test]
    fn reconnecting_after_a_drop_starts_from_approval_again() {
        let mut policy = policy_with_two_peers();
        let first = start_desk_session(&mut policy, 1, RemoteApprovalDecision::Control, T0);
        // 세션이 있는 동안에는 같은 기기의 새 접속도 busy 다(유인 기기는 밀어내지 못한다)
        assert_eq!(policy.on_hello(2, &DESK, RemotePermission::Control, true, T0 + 1), HostHelloOutcome::Denied(RemoteDeniedReason::Busy));
        assert_eq!(policy.on_connection_gone(1, T0 + 2), HostConnectionEnd::SessionEnded(first.clone()));
        assert_eq!(policy.on_connection_gone(1, T0 + 2), HostConnectionEnd::Untracked);

        // 1초 뒤에 다시 붙어도 유예는 없다 — 세션이 아니라 새 승인 요청이 생긴다
        let again = ask(&mut policy, 3, &DESK, RemotePermission::Control, T0 + 1_000);
        assert!(policy.session().is_none());
        let second = match policy.on_gui_decision(&again.request_id, RemoteApprovalDecision::Control, false, T0 + 1_001).unwrap() {
            HostApprovalOutcome::Granted { session, .. } => session,
            other => panic!("expected a grant, got {other:?}"),
        };
        assert_ne!(second.session_id, first.session_id);
    }

    #[test]
    fn without_a_gui_requests_are_denied_and_repeated_rejections_back_off() {
        let mut policy = policy_with_two_peers();
        policy.set_gui_attached(false);
        assert_eq!(policy.on_hello(1, &DESK, RemotePermission::View, true, T0), HostHelloOutcome::Denied(RemoteDeniedReason::NoUi));
        assert!(policy.pending_approval().is_none());
        policy.set_gui_attached(true);

        let mut now = T0;
        for rejection in 1..=APPROVAL_REJECT_STREAK_LEN {
            let request = ask(&mut policy, u64::from(rejection), &DESK, RemotePermission::Control, now);
            policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Reject, false, now).unwrap();
            let wait = if rejection < APPROVAL_REJECT_STREAK_LEN { APPROVAL_COOLDOWN_AFTER_REJECT_MS } else { APPROVAL_COOLDOWN_AFTER_REJECT_STREAK_MS };
            // 기다리는 동안에는 승인 창을 다시 띄우지 않는다. 다른 기기는 상관없다
            assert_eq!(policy.on_hello(90, &DESK, RemotePermission::Control, true, now + wait - 1), HostHelloOutcome::Denied(RemoteDeniedReason::Rejected));
            assert!(policy.pending_approval().is_none());
            now += wait;
        }
        let request = ask(&mut policy, 50, &LAPTOP, RemotePermission::View, T0);
        policy.on_connection_gone(50, T0);
        assert_eq!(request.name, "laptop");
        // 승인이 통과하면 연속 계수가 지워진다: 다음 거절은 다시 30초다
        start_desk_session(&mut policy, 60, RemoteApprovalDecision::View, now);
        policy.on_connection_gone(60, now + 1);
        let request = ask(&mut policy, 61, &DESK, RemotePermission::Control, now + 2);
        policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Reject, false, now + 2).unwrap();
        assert!(matches!(policy.on_hello(62, &DESK, RemotePermission::Control, true, now + 2 + APPROVAL_COOLDOWN_AFTER_REJECT_MS), HostHelloOutcome::AskGui(_)));
    }

    #[test]
    fn a_withdrawn_approval_request_backs_off_like_a_rejection() {
        let mut policy = policy_with_two_peers();
        ask(&mut policy, 1, &DESK, RemotePermission::View, T0);
        assert_eq!(policy.on_connection_gone(1, T0 + 1), HostConnectionEnd::ApprovalWithdrawn);
        // 스스로 끊고 곧바로 다시 붙어도 승인 창은 다시 뜨지 않는다 — 사람이 [거절]을 누르기 전에 철회해도 같다
        assert_eq!(policy.on_hello(2, &DESK, RemotePermission::View, true, T0 + 2), HostHelloOutcome::Denied(RemoteDeniedReason::Rejected));
        assert_eq!(policy.on_hello(2, &DESK, RemotePermission::View, true, T0 + APPROVAL_COOLDOWN_AFTER_REJECT_MS), HostHelloOutcome::Denied(RemoteDeniedReason::Rejected));
        assert!(policy.pending_approval().is_none());
        // 다른 기기는 상관없다
        ask(&mut policy, 3, &LAPTOP, RemotePermission::View, T0 + 2);
        policy.on_connection_gone(3, T0 + 3);

        // 철회도 연속 계수에 든다: 세 번째부터는 10분
        let mut now = T0 + 1 + APPROVAL_COOLDOWN_AFTER_REJECT_MS;
        for _ in 1..APPROVAL_REJECT_STREAK_LEN {
            ask(&mut policy, 4, &DESK, RemotePermission::View, now);
            policy.on_connection_gone(4, now);
            now += APPROVAL_COOLDOWN_AFTER_REJECT_MS;
        }
        assert_eq!(policy.on_hello(5, &DESK, RemotePermission::View, true, now), HostHelloOutcome::Denied(RemoteDeniedReason::Rejected));
        ask(&mut policy, 6, &DESK, RemotePermission::View, now - APPROVAL_COOLDOWN_AFTER_REJECT_MS + APPROVAL_COOLDOWN_AFTER_REJECT_STREAK_MS);
    }

    fn elevating_requests() -> Vec<HostControlRequest> {
        vec![
            HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(vec!["https://other.example.com".into()]) } },
            HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(vec![]) } },
            HostControlRequest::PeerAdd { viewer_id: encode_viewer_id(&STRANGER), name: "new".into(), allow_control: false },
            HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&LAPTOP), name: "laptop".into(), allow_control: true, auto_approve: false, logon_access: None },
            HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control: true, auto_approve: true, logon_access: None },
        ]
    }

    fn lowering_requests() -> Vec<HostControlRequest> {
        vec![
            HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(false), relay_urls: None } },
            // 이미 켜져 있고 릴레이도 그대로 — 바뀌는 것이 없다
            HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(true), relay_urls: Some(vec!["https://relay.example.com".into()]) } },
            HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "renamed".into(), allow_control: false, auto_approve: false, logon_access: None },
            HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&LAPTOP), name: "renamed".into(), allow_control: false, auto_approve: false, logon_access: None },
            // 제어를 끄는 수정에 실린 바로 접속은 켜지지 않는다 — 올리는 변경이 아니다
            HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control: false, auto_approve: true, logon_access: None },
            HostControlRequest::PeerRemove { viewer_id: encode_viewer_id(&DESK) },
            HostControlRequest::PeerRemove { viewer_id: encode_viewer_id(&LAPTOP) },
        ]
    }

    #[test]
    fn elevating_changes_are_busy_during_a_session_and_for_ten_minutes_after_a_control_session() {
        let mut policy = policy_with_two_peers();
        let assert_all = |policy: &HostPolicy, now_ms: u64, elevating_passes: bool| {
            for request in elevating_requests() {
                let planned = policy.plan_config_request(&request, now_ms);
                if elevating_passes {
                    assert!(planned.is_ok(), "{request:?} → {planned:?}");
                } else {
                    assert_eq!(planned.unwrap_err().code, HostControlFailureCode::Busy, "{request:?}");
                }
            }
            // 내리는 변경은 언제나 된다
            for request in lowering_requests() {
                assert!(policy.plan_config_request(&request, now_ms).is_ok(), "{request:?}");
            }
        };
        assert_all(&policy, T0, true);
        // 승인을 기다리는 접속은 세션이 아니다
        let request = ask(&mut policy, 1, &DESK, RemotePermission::Control, T0);
        assert_all(&policy, T0, true);

        policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Control, false, T0).unwrap();
        assert_all(&policy, T0 + 60_000, false);
        let ended = T0 + 120_000;
        policy.on_connection_gone(1, ended);
        assert_all(&policy, ended, false);
        assert_all(&policy, ended + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS - 1, false);
        assert_all(&policy, ended + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS, true);
    }

    #[test]
    fn turning_reception_off_always_works_and_turning_it_back_on_is_an_elevating_change() {
        let mut policy = policy_with_two_peers();
        let set_enabled = |enabled: bool| HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(enabled), relay_urls: None } };
        start_desk_session(&mut policy, 1, RemoteApprovalDecision::Control, T0);
        // 세션 중에도 끌 수 있다
        let off = policy.plan_config_request(&set_enabled(false), T0 + 1).unwrap();
        assert_eq!((off.endpoint, off.audit.clone(), off.config.enabled), (HostEndpointChange::Close, vec![RemoteAuditEvent::HostDisabled], false));
        policy.commit_config(off.config);
        // 끈 것을 그 세션이(또는 그 세션이 심어 둔 것이) 다시 켜지는 못한다
        assert_eq!(policy.plan_config_request(&set_enabled(true), T0 + 2).unwrap_err().code, HostControlFailureCode::Busy);
        policy.on_connection_gone(1, T0 + 3);
        assert_eq!(policy.plan_config_request(&set_enabled(true), T0 + 3 + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS - 1).unwrap_err().code, HostControlFailureCode::Busy);
        let on = policy.plan_config_request(&set_enabled(true), T0 + 3 + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS).unwrap();
        assert_eq!((on.endpoint, on.audit, on.config.enabled), (HostEndpointChange::Open, vec![RemoteAuditEvent::HostEnabled], true));
    }

    #[test]
    fn a_view_only_session_locks_while_it_lasts_but_leaves_no_ten_minute_lock() {
        let mut policy = policy_with_two_peers();
        start_desk_session(&mut policy, 1, RemoteApprovalDecision::View, T0);
        assert!(policy.elevating_changes_locked(T0 + 1));
        policy.on_connection_gone(1, T0 + 2);
        assert!(!policy.elevating_changes_locked(T0 + 2));
    }

    #[test]
    fn a_control_session_can_be_lowered_to_view_once_and_still_leaves_the_ten_minute_lock() {
        let mut policy = policy_with_two_peers();
        let session = start_desk_session(&mut policy, 1, RemoteApprovalDecision::Control, T0);
        // 늦은 클릭(다른 id)은 아무것도 바꾸지 않는다
        assert_eq!(policy.downgrade_session("s-other"), None);
        assert_eq!(policy.session().unwrap().permission, RemotePermission::Control);
        let (conn_serial, lowered) = policy.downgrade_session(&session.session_id).unwrap();
        assert_eq!((conn_serial, lowered.permission), (1, RemotePermission::View));
        assert_eq!(policy.session(), Some(&lowered));
        // 이미 보기 전용이면 다시 낮출 것이 없다
        assert_eq!(policy.downgrade_session(&session.session_id), None);
        // 낮춰도 제어 세션이었다 — 끝난 뒤 잠금이 남는다(낮춘 순간이 아니라 끝난 때부터)
        policy.on_connection_gone(1, T0 + 2);
        assert!(policy.elevating_changes_locked(T0 + 2 + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS - 1));
        assert!(!policy.elevating_changes_locked(T0 + 2 + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS));

        // 보기 전용으로 승인된 세션은 낮출 것이 없다
        let view = start_desk_session(&mut policy, 2, RemoteApprovalDecision::View, T0 + 3);
        assert_eq!(policy.downgrade_session(&view.session_id), None);
    }

    #[test]
    fn idle_disconnect_can_be_tightened_during_a_session_but_not_loosened() {
        let mut policy = policy_with_two_peers();
        let set_idle = |minutes: u32| HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: Some(minutes), ..RemoteHostConfigPatch::default() } };
        // 꺼져 있던 것을 켜는 것은 세션 중에도 된다 — 상한보다 큰 값은 상한으로 저장한다
        start_desk_session(&mut policy, 1, RemoteApprovalDecision::Control, T0);
        let on = policy.plan_config_request(&set_idle(u32::MAX), T0 + 1).unwrap();
        assert_eq!((on.config.idle_disconnect_minutes, on.endpoint, on.audit.len()), (IDLE_DISCONNECT_MINUTES_MAX, HostEndpointChange::Keep, 0));
        policy.commit_config(policy.plan_config_request(&set_idle(15), T0 + 1).unwrap().config);
        // 줄이기 · 같은 값은 된다, 늘리기 · 끄기는 세션 잠금에 걸린다
        assert_eq!(policy.plan_config_request(&set_idle(5), T0 + 2).unwrap().config.idle_disconnect_minutes, 5);
        assert!(policy.plan_config_request(&set_idle(15), T0 + 2).is_ok());
        for loosened in [0, 16, 60] {
            assert_eq!(policy.plan_config_request(&set_idle(loosened), T0 + 2).unwrap_err().code, HostControlFailureCode::Busy, "{loosened}");
        }
        // 다른 필드만 바꾸는 요청은 유휴 값을 건드리지 않는다
        let turn_off = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { enabled: Some(false), ..RemoteHostConfigPatch::default() } };
        assert_eq!(policy.plan_config_request(&turn_off, T0 + 2).unwrap().config.idle_disconnect_minutes, 15);
        policy.on_connection_gone(1, T0 + 3);
        assert_eq!(policy.plan_config_request(&set_idle(0), T0 + 3 + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS).unwrap().config.idle_disconnect_minutes, 0);
    }

    #[test]
    fn port_mapping_rebinds_the_endpoint_and_turning_it_on_is_an_elevating_change() {
        let mut policy = policy_with_two_peers();
        let set_mapping = |on: bool| HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { port_mapping: Some(on), ..RemoteHostConfigPatch::default() } };
        let on = policy.plan_config_request(&set_mapping(true), T0).unwrap();
        assert_eq!((on.endpoint, on.audit.clone(), on.config.port_mapping), (HostEndpointChange::Rebind, vec![RemoteAuditEvent::PortMappingChanged { enabled: true }], true));
        policy.commit_config(on.config);
        // 같은 값은 아무것도 하지 않는다 — 엔드포인트를 다시 열지 않는다
        let same = policy.plan_config_request(&set_mapping(true), T0).unwrap();
        assert_eq!((same.endpoint, same.audit.len()), (HostEndpointChange::Keep, 0));
        // 세션 중에도 끌 수는 있지만 켤 수는 없다
        start_desk_session(&mut policy, 1, RemoteApprovalDecision::Control, T0 + 1);
        let off = policy.plan_config_request(&set_mapping(false), T0 + 2).unwrap();
        assert_eq!((off.endpoint, off.config.port_mapping), (HostEndpointChange::Rebind, false));
        policy.commit_config(off.config);
        assert_eq!(policy.plan_config_request(&set_mapping(true), T0 + 2).unwrap_err().code, HostControlFailureCode::Busy);
        // 받기가 꺼져 있으면 값만 저장하고 열지 않는다
        policy.on_connection_gone(1, T0 + 3);
        let later = T0 + 3 + ELEVATION_LOCK_AFTER_CONTROL_SESSION_MS;
        policy.commit_config(policy.plan_config_request(&HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { enabled: Some(false), ..RemoteHostConfigPatch::default() } }, later).unwrap().config);
        let stored = policy.plan_config_request(&set_mapping(true), later).unwrap();
        assert_eq!((stored.endpoint, stored.config.port_mapping), (HostEndpointChange::Keep, true));
    }

    #[test]
    fn idle_deadline_counts_minutes_from_the_last_input_and_zero_means_off() {
        assert!(!idle_deadline_passed(0, u64::MAX, 0));
        assert!(!idle_deadline_passed(1_000, 1_000 + 15 * 60_000 - 1, 15));
        assert!(idle_deadline_passed(1_000, 1_000 + 15 * 60_000, 15));
        // 시계가 뒤로 가도(마지막 입력이 지금보다 뒤) 끊지 않는다
        assert!(!idle_deadline_passed(5_000, 1_000, 1));
        // 상한 · 극단 값에서 넘치지 않는다
        assert!(!idle_deadline_passed(0, u64::from(u32::MAX) * 60_000 - 1, u32::MAX));
    }

    #[test]
    fn config_requests_validate_their_arguments_and_report_what_to_disconnect() {
        let mut policy = policy_with_two_peers();
        let plan = |policy: &HostPolicy, request: HostControlRequest| policy.plan_config_request(&request, T0 + 7);
        let failure = |policy: &HostPolicy, request: HostControlRequest| plan(policy, request).unwrap_err();

        let bad_relay = failure(&policy, HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(vec!["http://relay.example.com".into()]) } });
        assert_eq!((bad_relay.code, bad_relay.target.as_deref()), (HostControlFailureCode::InvalidRelayUrl, Some("http://relay.example.com")));
        let three = (0..3).map(|n| format!("https://r{n}.example.com")).collect();
        assert_eq!(failure(&policy, HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(three) } }).code, HostControlFailureCode::InvalidRelayUrl);
        let rebind = plan(&policy, HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(vec![]) } }).unwrap();
        assert_eq!((rebind.endpoint, rebind.audit), (HostEndpointChange::Rebind, vec![RemoteAuditEvent::RelayChanged { relay_urls: vec![] }]));

        // 붙여 넣을 때 딸려 온 공백은 떼고, 같은 키는 한 번만
        let desk_id = encode_viewer_id(&DESK);
        assert_eq!(failure(&policy, HostControlRequest::PeerAdd { viewer_id: format!(" {desk_id}\n"), name: "again".into(), allow_control: true }).code, HostControlFailureCode::AlreadyExists);
        assert_eq!(failure(&policy, HostControlRequest::PeerAdd { viewer_id: "gpv-rh1:AAAA".into(), name: "x".into(), allow_control: true }).code, HostControlFailureCode::InvalidViewerId);
        let added = plan(&policy, HostControlRequest::PeerAdd { viewer_id: format!("{}\r\n", encode_viewer_id(&STRANGER)), name: "  tab\u{202E}let\n".into(), allow_control: false }).unwrap();
        let HostControlReply::Peer { peer } = &added.reply else { panic!("PeerAdd 는 저장한 항목을 돌려준다") };
        assert_eq!((peer.viewer_id.as_str(), peer.name.as_str(), peer.added_at_ms, peer.last_connected_at_ms), (encode_viewer_id(&STRANGER).as_str(), "tablet", T0 + 7, None));
        assert_eq!(added.config.peers.len(), 3);
        // 이름이 비면 ID 끝 12자
        let unnamed = plan(&policy, HostControlRequest::PeerAdd { viewer_id: encode_viewer_id(&STRANGER), name: " \n".into(), allow_control: false }).unwrap();
        assert_eq!(unnamed.config.peers[2].peer.name, encode_viewer_id(&STRANGER)[8 + 43 - 12..]);

        assert_eq!(failure(&policy, HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&STRANGER), name: "x".into(), allow_control: false, auto_approve: false, logon_access: None }).code, HostControlFailureCode::NotFound);
        assert_eq!(failure(&policy, HostControlRequest::PeerRemove { viewer_id: "garbage".into() }).code, HostControlFailureCode::NotFound);
        assert_eq!(failure(&policy, HostControlRequest::Status).code, HostControlFailureCode::Unsupported);

        // 진행 중 세션의 기기를 지우면 그 세션을 끊으라고 말한다. 제어를 거둬도 그렇다
        start_desk_session(&mut policy, 1, RemoteApprovalDecision::Control, T0);
        assert_eq!(policy.live_connection_of_viewer(&desk_id), Some(HostLiveConnection::InSession { conn_serial: 1 }));
        let removed = plan(&policy, HostControlRequest::PeerRemove { viewer_id: desk_id.clone() }).unwrap();
        assert_eq!(removed.disconnects, Some((desk_id.clone(), RemoteSessionEndReason::PeerRemoved)));
        assert_eq!(removed.audit, vec![RemoteAuditEvent::PeerRemoved { name: "desk".into(), viewer_id: desk_id.clone() }]);
        let revoked = plan(&policy, HostControlRequest::PeerUpdate { viewer_id: desk_id.clone(), name: "desk".into(), allow_control: false, auto_approve: false, logon_access: None }).unwrap();
        assert_eq!(revoked.disconnects, Some((desk_id.clone(), RemoteSessionEndReason::HostStopped)));
        let renamed = plan(&policy, HostControlRequest::PeerUpdate { viewer_id: desk_id, name: "desk 2".into(), allow_control: true, auto_approve: false, logon_access: None }).unwrap();
        assert_eq!(renamed.disconnects, None);
        // 계획만으로는 아무것도 바뀌지 않는다
        assert_eq!(policy.config().peers.len(), 2);
    }

    fn auto_approve_of(policy: &HostPolicy, key: &ViewerKey) -> bool {
        policy.config().peers[policy.config().peer_index_of_key(key).unwrap()].peer.auto_approve
    }

    fn set_desk_auto_approve(policy: &mut HostPolicy, allow_control: bool, auto_approve: bool, now_ms: u64) -> HostPlannedChange {
        let request = HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control, auto_approve, logon_access: None };
        let plan = policy.plan_config_request(&request, now_ms).unwrap();
        policy.commit_config(plan.config.clone());
        plan
    }

    #[test]
    fn an_auto_approve_device_gets_its_session_without_an_approval_request() {
        let mut policy = policy_with_two_peers();
        let plan = set_desk_auto_approve(&mut policy, true, true, T0);
        assert_eq!(plan.audit, vec![RemoteAuditEvent::PeerUpdated { name: "desk".into(), viewer_id: encode_viewer_id(&DESK), allow_control: true, auto_approve: true }]);

        // 청한 권한 그대로 곧바로 세션이다 — 승인 요청이 생기지 않는다
        let HostHelloOutcome::AutoGranted(session) = policy.on_hello(1, &DESK, RemotePermission::Control, true, T0 + 1) else { panic!("바로 접속 기기는 승인 없이 세션이어야 한다") };
        assert_eq!((session.permission, session.started_at_ms, session.name.as_str()), (RemotePermission::Control, T0 + 1, "desk"));
        assert!(policy.pending_approval().is_none());
        assert_eq!(policy.session(), Some(&session));
        assert_eq!(last_connected(&policy, &DESK), Some(T0 + 1));
        assert_eq!(policy.live_connection_of_viewer(&session.viewer_id), Some(HostLiveConnection::InSession { conn_serial: 1 }));
        // 제어 세션이라 세션 잠금도 그대로 걸린다
        assert!(policy.elevating_changes_locked(T0 + 2));
        assert_eq!(policy.on_connection_gone(1, T0 + 3), HostConnectionEnd::SessionEnded(session));

        // 보기만 청하면 보기다
        let HostHelloOutcome::AutoGranted(session) = policy.on_hello(2, &DESK, RemotePermission::View, true, T0 + 4) else { panic!("보기 요청도 바로 접속이어야 한다") };
        assert_eq!(session.permission, RemotePermission::View);
        policy.on_connection_gone(2, T0 + 5);

        // 일반 기기는 그대로 승인 창으로 간다
        let request = ask(&mut policy, 3, &LAPTOP, RemotePermission::View, T0 + 6);
        assert_eq!(policy.pending_approval(), Some(&request));
        assert!(policy.session().is_none());
    }

    #[test]
    fn turning_off_auto_approve_or_control_turns_off_logon_access() {
        let logon_access_of = |policy: &HostPolicy| policy.config().peers[policy.config().peer_index_of_key(&DESK).unwrap()].peer.logon_access;
        let mut policy = policy_with_two_peers();
        set_desk_auto_approve(&mut policy, true, true, T0);
        // 켜는 것은 승격 단계의 몫이라 요청이 없다 — host.json 에 켜진 상태에서 시작한다
        let mut config = policy.config().clone();
        config.peers[0].peer.logon_access = true;
        policy.commit_config(config.clone());
        // 둘 다 켠 채로 다시 저장하면 그대로다
        set_desk_auto_approve(&mut policy, true, true, T0 + 1);
        assert!(logon_access_of(&policy));
        set_desk_auto_approve(&mut policy, true, false, T0 + 2);
        assert!(!logon_access_of(&policy));
        policy.commit_config(config);
        set_desk_auto_approve(&mut policy, false, true, T0 + 3);
        assert!(!logon_access_of(&policy));
    }

    #[test]
    fn logon_access_is_turned_on_only_above_auto_approve_and_is_an_elevating_change() {
        let logon_access_of = |policy: &HostPolicy| policy.config().peers[policy.config().peer_index_of_key(&DESK).unwrap()].peer.logon_access;
        let update = |allow_control: bool, auto_approve: bool, logon_access: Option<bool>| HostControlRequest::PeerUpdate {
            viewer_id: encode_viewer_id(&DESK),
            name: "desk".into(),
            allow_control,
            auto_approve,
            logon_access,
        };
        let mut policy = policy_with_two_peers();
        // 바로 접속이 꺼진 기기는 켜도 거짓으로 저장된다
        let plan = policy.plan_config_request(&update(true, false, Some(true)), T0).unwrap();
        assert!(!plan.config.peers[0].peer.logon_access);
        let plan = policy.plan_config_request(&update(true, true, Some(true)), T0).unwrap();
        assert!(plan.config.peers[0].peer.logon_access);
        policy.commit_config(plan.config);
        // None 은 그대로 둔다 — 이름 바꾸기가 스위치를 건드리지 않는다
        let plan = policy.plan_config_request(&update(true, true, None), T0 + 1).unwrap();
        policy.commit_config(plan.config);
        assert!(logon_access_of(&policy));
        // 세션 중에는 켜기만 막히고 끄기는 된다
        let HostHelloOutcome::AutoGranted(_) = policy.on_hello(1, &DESK, RemotePermission::Control, true, T0 + 2) else { panic!("바로 접속 기기는 승인 없이 선다") };
        let plan = policy.plan_config_request(&update(true, true, Some(false)), T0 + 3).unwrap();
        policy.commit_config(plan.config);
        assert!(!logon_access_of(&policy));
        assert_eq!(policy.plan_config_request(&update(true, true, Some(true)), T0 + 4).unwrap_err().code, HostControlFailureCode::Busy);
    }

    #[test]
    fn auto_approve_still_passes_the_refusal_rules_first() {
        let mut policy = policy_with_two_peers();
        set_desk_auto_approve(&mut policy, true, true, T0);
        // 다른 세션 중 · 승인 대기 중이면 바로 접속 기기도 busy
        let laptop = ask(&mut policy, 1, &LAPTOP, RemotePermission::View, T0);
        assert_eq!(policy.on_hello(2, &DESK, RemotePermission::Control, true, T0), HostHelloOutcome::Denied(RemoteDeniedReason::Busy));
        policy.on_gui_decision(&laptop.request_id, RemoteApprovalDecision::View, false, T0).unwrap();
        assert_eq!(policy.on_hello(3, &DESK, RemotePermission::Control, true, T0 + 1), HostHelloOutcome::Denied(RemoteDeniedReason::Busy));
        assert_eq!(policy.session().map(|session| session.name.as_str()), Some("laptop"));
        policy.on_connection_gone(1, T0 + 2);
        // GUI 가 없으면 거절이다
        policy.set_gui_attached(false);
        assert_eq!(policy.on_hello(4, &DESK, RemotePermission::Control, true, T0 + 3), HostHelloOutcome::Denied(RemoteDeniedReason::NoUi));
        policy.set_gui_attached(true);
        // 손으로 고친 host.json 이 제어를 끈 채 바로 접속만 켜 두었어도 승인 창으로 간다
        let mut config = policy.config().clone();
        config.peers[0].peer.allow_control = false;
        config.peers[0].peer.auto_approve = true;
        policy.commit_config(config);
        assert!(matches!(policy.on_hello(5, &DESK, RemotePermission::View, true, T0 + 4), HostHelloOutcome::AskGui(_)));
        // 그 요청을 철회하면 거절 뒤 대기에 든다 — 바로 접속으로 되돌려도 대기가 먼저다
        policy.on_connection_gone(5, T0 + 5);
        set_desk_auto_approve(&mut policy, true, true, T0 + 6);
        assert_eq!(policy.on_hello(6, &DESK, RemotePermission::View, true, T0 + 6), HostHelloOutcome::Denied(RemoteDeniedReason::Rejected));
        assert!(matches!(policy.on_hello(7, &DESK, RemotePermission::View, true, T0 + 5 + APPROVAL_COOLDOWN_AFTER_REJECT_MS), HostHelloOutcome::AutoGranted(_)));
    }

    #[test]
    fn remembering_a_control_approval_makes_the_next_request_automatic() {
        let mut policy = policy_with_two_peers();
        // 보기 승인에 실린 기억은 아무것도 켜지 않는다
        let request = ask(&mut policy, 1, &DESK, RemotePermission::Control, T0);
        let Ok(HostApprovalOutcome::Granted { remembered, .. }) = policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::View, true, T0) else { panic!("보기 승인이 통과해야 한다") };
        assert!(!remembered && !auto_approve_of(&policy, &DESK));
        policy.on_connection_gone(1, T0 + 1);
        // 보기만 청한 접속에 [제어 허용]을 눌러도 보기라 켜지 않는다
        let request = ask(&mut policy, 2, &DESK, RemotePermission::View, T0 + 2);
        let Ok(HostApprovalOutcome::Granted { remembered, .. }) = policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Control, true, T0 + 2) else { panic!("승인이 통과해야 한다") };
        assert!(!remembered && !auto_approve_of(&policy, &DESK));
        policy.on_connection_gone(2, T0 + 3);

        // 제어 승인과 같이 켠다 — 막 세션이 섰어도(세션 잠금 중이어도) 같은 요청이라 걸리지 않는다
        let request = ask(&mut policy, 3, &DESK, RemotePermission::Control, T0 + 4);
        let Ok(HostApprovalOutcome::Granted { session, remembered, .. }) = policy.on_gui_decision(&request.request_id, RemoteApprovalDecision::Control, true, T0 + 4) else { panic!("제어 승인이 통과해야 한다") };
        assert_eq!(session.permission, RemotePermission::Control);
        assert!(remembered && auto_approve_of(&policy, &DESK));
        // 따로 보낸 PeerUpdate 였다면 이 세션 때문에 Busy 였다
        let separate = HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&LAPTOP), name: "laptop".into(), allow_control: true, auto_approve: true, logon_access: None };
        assert_eq!(policy.plan_config_request(&separate, T0 + 5).unwrap_err().code, HostControlFailureCode::Busy);
        policy.on_connection_gone(3, T0 + 6);

        // 다음 요청은 승인 창 없이 선다
        assert!(matches!(policy.on_hello(4, &DESK, RemotePermission::Control, true, T0 + 7), HostHelloOutcome::AutoGranted(_)));
        assert!(policy.pending_approval().is_none());
    }

    #[test]
    fn turning_control_off_turns_auto_approve_off_and_turning_it_off_never_disconnects() {
        let mut policy = policy_with_two_peers();
        set_desk_auto_approve(&mut policy, true, true, T0);
        assert!(auto_approve_of(&policy, &DESK));
        // 제어를 끄면 바로 접속도 같이 꺼진다
        let plan = set_desk_auto_approve(&mut policy, false, true, T0 + 1);
        assert!(!auto_approve_of(&policy, &DESK) && !policy.config().peers[0].peer.allow_control);
        assert_eq!(plan.audit, vec![RemoteAuditEvent::PeerUpdated { name: "desk".into(), viewer_id: encode_viewer_id(&DESK), allow_control: false, auto_approve: false }]);
        assert!(matches!(policy.on_hello(1, &DESK, RemotePermission::View, true, T0 + 2), HostHelloOutcome::AskGui(_)));
        policy.on_connection_gone(1, T0 + 3);

        // 바로 접속을 끄는 것은 세션 중에도 되고 그 세션을 끊지 않는다 — 다음 접속부터다
        let after_wait = T0 + 3 + APPROVAL_COOLDOWN_AFTER_REJECT_MS;
        set_desk_auto_approve(&mut policy, true, true, after_wait);
        let HostHelloOutcome::AutoGranted(session) = policy.on_hello(2, &DESK, RemotePermission::Control, true, after_wait) else { panic!("바로 접속이어야 한다") };
        let off = set_desk_auto_approve(&mut policy, true, false, after_wait + 1);
        assert_eq!(off.disconnects, None);
        assert_eq!(policy.session(), Some(&session));
        // 다시 켜는 것은 올리는 변경이라 세션 중에는 Busy
        let on = HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control: true, auto_approve: true, logon_access: None };
        assert_eq!(policy.plan_config_request(&on, after_wait + 2).unwrap_err().code, HostControlFailureCode::Busy);
        policy.on_connection_gone(2, after_wait + 3);
        assert!(matches!(policy.on_hello(3, &DESK, RemotePermission::Control, true, after_wait + 4), HostHelloOutcome::AskGui(_)));
    }

    #[test]
    fn input_reaches_the_agent_only_in_an_approved_control_session() {
        let mut rate = HostInputRateWindow::default();
        let control = HostConnectionStage::InSession { permission: RemotePermission::Control };
        let view = HostConnectionStage::InSession { permission: RemotePermission::View };

        // 승인 창이 떠 있는 동안 · 보기 전용 세션: 전부 버린다. 눌린 키가 없으니 ReleaseAll 도 넘길 것이 없다
        for stage in [HostConnectionStage::AwaitingApproval, view] {
            assert_eq!(route_viewer_message(stage, key_input(3), &mut rate, T0), HostViewerMessageAction::InputDiscarded { count: 3 });
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::ReleaseAll, &mut rate, T0), HostViewerMessageAction::Ignore);
        }
        // 승인 전에는 영상 제어도 받지 않는다
        for message in [ViewerToHostMessage::Pause, ViewerToHostMessage::Resume, ViewerToHostMessage::VideoAck { run_id: 1, last_ts_ms: 2, decode_queue: 3 }] {
            assert_eq!(route_viewer_message(HostConnectionStage::AwaitingApproval, message, &mut rate, T0), HostViewerMessageAction::Ignore);
        }
        assert_eq!(route_viewer_message(view, ViewerToHostMessage::Pause, &mut rate, T0), HostViewerMessageAction::Pause);
        assert_eq!(
            route_viewer_message(view, ViewerToHostMessage::VideoAck { run_id: 1, last_ts_ms: 2, decode_queue: 3 }, &mut rate, T0),
            HostViewerMessageAction::VideoAck { run_id: 1, last_ts_ms: 2, decode_queue: 3 }
        );

        // 제어 세션: 검증을 지난 것만 넘어간다
        let mixed = ViewerToHostMessage::Input {
            events: Redacted::new(vec![
                RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false },
                RemoteInputEvent::Key { code: "NotAKey".into(), down: true, repeat: false },
                RemoteInputEvent::Button { n: 7, down: true },
                RemoteInputEvent::Move { x: 65535, y: 0 },
                RemoteInputEvent::Unknown,
            ]),
        };
        let HostViewerMessageAction::Inject { events, dropped, view: 0 } = route_viewer_message(control, mixed, &mut rate, T0) else { panic!("제어 세션의 입력은 주입돼야 한다") };
        assert!(events == vec![RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false }, RemoteInputEvent::Move { x: 65535, y: 0 }]);
        assert_eq!(dropped, 3);
        assert_eq!(route_viewer_message(control, ViewerToHostMessage::ReleaseAll, &mut rate, T0), HostViewerMessageAction::ReleaseAll);

        // 어느 단계에서든: 떠남 · 핑 · 모르는 것
        for stage in [HostConnectionStage::AwaitingApproval, view, control] {
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::Bye { reason: RemoteSessionEndReason::ViewerLeft }, &mut rate, T0), HostViewerMessageAction::ViewerLeft);
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::Ping { nonce: 5 }, &mut rate, T0), HostViewerMessageAction::ReplyPong { nonce: 5 });
            for ignored in [ViewerToHostMessage::Unknown, ViewerToHostMessage::Pin { pin: Redacted::new("1234567".into()) }] {
                assert_eq!(route_viewer_message(stage, ignored, &mut rate, T0), HostViewerMessageAction::Ignore);
            }
        }

        // 모니터 고르기: 세션 중이면 보기 전용이어도, 승인 전에는 버린다
        for stage in [view, control] {
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::SelectDisplay { display_id: 1 }, &mut rate, T0), HostViewerMessageAction::SelectDisplay { display_id: 1 });
        }
        assert_eq!(route_viewer_message(HostConnectionStage::AwaitingApproval, ViewerToHostMessage::SelectDisplay { display_id: 1 }, &mut rate, T0), HostViewerMessageAction::Ignore);

        // 축소 화면도 같다 — 승인 전에는 화면을 한 장도 내주지 않는다
        for stage in [view, control] {
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::DisplayThumbnails, &mut rate, T0), HostViewerMessageAction::DisplayThumbnails);
        }
        assert_eq!(route_viewer_message(HostConnectionStage::AwaitingApproval, ViewerToHostMessage::DisplayThumbnails, &mut rate, T0), HostViewerMessageAction::Ignore);
        assert!(host_display_thumbnails_request_due(None, T0));
        assert!(!host_display_thumbnails_request_due(Some(T0), T0 + HOST_DISPLAY_THUMBNAILS_MIN_INTERVAL_MS - 1));
        assert!(host_display_thumbnails_request_due(Some(T0), T0 + HOST_DISPLAY_THUMBNAILS_MIN_INTERVAL_MS));

        // 보조 화면(모니터를 새 창으로): 열고 닫기는 세션 중이면 보기 전용이어도, 그 창의 입력은 제어 세션만 — 주 화면과 같은 상한을 쓴다
        for stage in [view, control] {
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::OpenView { view: 1, display_id: 2 }, &mut rate, T0), HostViewerMessageAction::OpenView { view: 1, display_id: 2 });
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::CloseView { view: 1 }, &mut rate, T0), HostViewerMessageAction::CloseView { view: 1 });
        }
        assert_eq!(route_viewer_message(HostConnectionStage::AwaitingApproval, ViewerToHostMessage::OpenView { view: 1, display_id: 2 }, &mut rate, T0), HostViewerMessageAction::Ignore);
        let view_move = || ViewerToHostMessage::ViewInput { view: 2, events: Redacted::new(vec![RemoteInputEvent::Move { x: 1, y: 1 }]) };
        assert_eq!(route_viewer_message(view, view_move(), &mut rate, T0 + 5_000), HostViewerMessageAction::InputDiscarded { count: 1 });
        assert!(matches!(route_viewer_message(control, view_move(), &mut rate, T0 + 5_000), HostViewerMessageAction::Inject { view: 2, dropped: 0, .. }));
    }

    #[test]
    fn only_a_control_session_can_lock_the_host_and_lock_now_is_throttled() {
        let mut rate = HostInputRateWindow::default();
        let control = HostConnectionStage::InSession { permission: RemotePermission::Control };
        let view = HostConnectionStage::InSession { permission: RemotePermission::View };
        assert_eq!(route_viewer_message(control, ViewerToHostMessage::LockHost, &mut rate, T0), HostViewerMessageAction::LockHost);
        assert_eq!(route_viewer_message(control, ViewerToHostMessage::LockOnEnd { on: true }, &mut rate, T0), HostViewerMessageAction::LockOnEnd { on: true });
        assert_eq!(route_viewer_message(control, ViewerToHostMessage::LockOnEnd { on: false }, &mut rate, T0), HostViewerMessageAction::LockOnEnd { on: false });
        // 보기 전용 세션(낮춘 세션은 이 단계로 온다) · 승인 전에는 둘 다 버린다
        for stage in [view, HostConnectionStage::AwaitingApproval] {
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::LockHost, &mut rate, T0), HostViewerMessageAction::Ignore);
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::LockOnEnd { on: true }, &mut rate, T0), HostViewerMessageAction::Ignore);
        }
        // 지금 잠그기는 3초에 한 번
        assert!(host_lock_request_due(None, 0));
        assert!(!host_lock_request_due(Some(1_000), 1_000 + HOST_LOCK_MIN_INTERVAL_MS - 1));
        assert!(host_lock_request_due(Some(1_000), 1_000 + HOST_LOCK_MIN_INTERVAL_MS));
    }

    #[test]
    fn only_a_control_session_can_change_the_display_mode_and_only_every_three_seconds() {
        let mut rate = HostInputRateWindow::default();
        let request = || ViewerToHostMessage::SetDisplayMode { display_id: 1, width: 1600, height: 900 };
        let control = HostConnectionStage::InSession { permission: RemotePermission::Control };
        assert_eq!(route_viewer_message(control, request(), &mut rate, T0), HostViewerMessageAction::SetDisplayMode { display_id: 1, width: 1600, height: 900 });
        for stage in [HostConnectionStage::InSession { permission: RemotePermission::View }, HostConnectionStage::AwaitingApproval] {
            assert_eq!(route_viewer_message(stage, request(), &mut rate, T0), HostViewerMessageAction::Ignore);
        }
        assert!(host_display_mode_request_due(None, 0));
        assert!(!host_display_mode_request_due(Some(1_000), 1_000 + HOST_DISPLAY_MODE_MIN_INTERVAL_MS - 1));
        assert!(host_display_mode_request_due(Some(1_000), 1_000 + HOST_DISPLAY_MODE_MIN_INTERVAL_MS));
    }

    #[test]
    fn only_a_control_session_can_hide_the_cursor_in_the_video() {
        let mut rate = HostInputRateWindow::default();
        let control = HostConnectionStage::InSession { permission: RemotePermission::Control };
        for on in [false, true] {
            assert_eq!(route_viewer_message(control, ViewerToHostMessage::VideoCursor { on }, &mut rate, T0), HostViewerMessageAction::VideoCursor { on });
        }
        // 보기 전용 세션(낮춘 세션은 이 단계로 온다) · 승인 전에는 버린다
        for stage in [HostConnectionStage::InSession { permission: RemotePermission::View }, HostConnectionStage::AwaitingApproval] {
            assert_eq!(route_viewer_message(stage, ViewerToHostMessage::VideoCursor { on: false }, &mut rate, T0), HostViewerMessageAction::Ignore);
        }
        assert!(!host_session_draws_video_cursor(RemotePermission::Control, true));
        assert!(host_session_draws_video_cursor(RemotePermission::Control, false));
        assert!(host_session_draws_video_cursor(RemotePermission::View, true), "a view-only session always draws the cursor");
        assert!(host_session_draws_video_cursor(RemotePermission::View, false));
    }

    #[test]
    fn screen_codec_messages_reach_any_session_but_not_one_awaiting_approval() {
        let mut rate = HostInputRateWindow::default();
        let messages = [
            (ViewerToHostMessage::ScreenRequest { run_id: 2, drawn: 1, up_to: 3, viewer_ms: 5 }, HostViewerMessageAction::ScreenRequest { view: 0, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 5 }),
            (ViewerToHostMessage::ScreenReset { run_id: 2 }, HostViewerMessageAction::ScreenReset { view: 0, run_id: 2 }),
            (ViewerToHostMessage::ViewScreenRequest { view: 1, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 5 }, HostViewerMessageAction::ScreenRequest { view: 1, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 5 }),
            (ViewerToHostMessage::ViewScreenReset { view: 3, run_id: 2 }, HostViewerMessageAction::ScreenReset { view: 3, run_id: 2 }),
            (ViewerToHostMessage::VideoMode { on: true, screen_profile: None }, HostViewerMessageAction::VideoMode { on: true, screen_profile: None }),
            (
                ViewerToHostMessage::VideoMode { on: false, screen_profile: Some(RemoteScreenProfile::VideoSmooth) },
                HostViewerMessageAction::VideoMode { on: false, screen_profile: Some(RemoteScreenProfile::VideoSmooth) },
            ),
        ];
        for (message, action) in messages {
            for permission in [RemotePermission::Control, RemotePermission::View] {
                assert_eq!(route_viewer_message(HostConnectionStage::InSession { permission }, message.clone(), &mut rate, T0), action, "{permission:?}");
            }
            assert_eq!(route_viewer_message(HostConnectionStage::AwaitingApproval, message, &mut rate, T0), HostViewerMessageAction::Ignore);
        }
    }

    #[test]
    fn extra_view_screen_pulls_route_only_in_session_and_within_range() {
        let mut rate = HostInputRateWindow::default();
        let session = HostConnectionStage::InSession { permission: RemotePermission::View };
        // 0 은 주 화면의 메시지(`ScreenRequest`)로만 온다 — 보조 화면판으로 주 화면을 당기지 못한다
        for view in [0, REMOTE_EXTRA_VIEWS_MAX + 1, u8::MAX] {
            let request = ViewerToHostMessage::ViewScreenRequest { view, run_id: 1, drawn: 1, up_to: 2, viewer_ms: 0 };
            assert_eq!(route_viewer_message(session, request, &mut rate, T0), HostViewerMessageAction::Ignore, "{view}");
            assert_eq!(route_viewer_message(session, ViewerToHostMessage::ViewScreenReset { view, run_id: 1 }, &mut rate, T0), HostViewerMessageAction::Ignore, "{view}");
        }
        let request = ViewerToHostMessage::ViewScreenRequest { view: REMOTE_EXTRA_VIEWS_MAX, run_id: 1, drawn: 1, up_to: 2, viewer_ms: 0 };
        assert_eq!(route_viewer_message(session, request, &mut rate, T0), HostViewerMessageAction::ScreenRequest { view: REMOTE_EXTRA_VIEWS_MAX, run_id: 1, drawn: 1, up_to: 2, viewer_ms: 0 });
    }

    #[test]
    fn screen_requests_are_clipped_to_what_was_sent_and_never_move_back() {
        let request = host_screen_request_to_forward;
        // 넘긴 것은 3장 — 10장을 그렸다고 해도 3, 100장까지 청해도 3 + 8
        assert_eq!(request((0, 0), 3, 10, 100), Some((3, 3 + SCREEN_FRAMES_IN_FLIGHT_MAX)));
        // 늦게 온 옛 요청 · 같은 요청은 넘기지 않는다
        assert_eq!(request((3, 11), 3, 1, 4), None);
        assert_eq!(request((3, 11), 3, 3, 11), None);
        // 그린 수만 늘고 창이 줄었다 — 그린 수는 넘기고 청한 끝은 지난 값을 남긴다
        assert_eq!(request((3, 11), 6, 5, 7), Some((5, 11)));
        // 넘긴 장이 늘면 그만큼 더 청할 수 있다
        assert_eq!(request((5, 11), 6, 6, u32::MAX), Some((6, 6 + SCREEN_FRAMES_IN_FLIGHT_MAX)));
        assert_eq!(request((0, 0), u32::MAX, u32::MAX, u32::MAX), Some((u32::MAX, u32::MAX)));
    }

    #[test]
    fn screen_resets_are_followed_once_per_interval_and_a_late_one_is_not_lost() {
        let mut gate = HostScreenResetGate::default();
        assert!(!gate.take_due(T0, 0) && gate.wait_ms(T0).is_none(), "청하지 않은 초기화는 없다");
        (0..10).for_each(|_| assert!(gate.want(0)));
        assert_eq!(gate.wait_ms(T0), Some(0));
        assert!(gate.take_due(T0, 0));
        assert!(!gate.take_due(T0, 0), "요청 열 개가 초기화 하나다");
        gate.want(0);
        assert_eq!(gate.wait_ms(T0 + 400), Some(HOST_SCREEN_RESET_MIN_INTERVAL_MS - 400));
        assert!(!gate.take_due(T0 + HOST_SCREEN_RESET_MIN_INTERVAL_MS - 1, 0));
        assert!(gate.take_due(T0 + HOST_SCREEN_RESET_MIN_INTERVAL_MS, 0));
        // 새 실행은 초기화 장으로 시작한다 — 밀린 요청을 거둔다
        gate.want(0);
        gate.cancel();
        assert!(!gate.take_due(T0 + 10 * HOST_SCREEN_RESET_MIN_INTERVAL_MS, 0) && gate.wait_ms(T0).is_none());
    }

    #[test]
    fn a_screen_reset_is_skipped_while_the_reset_frame_already_sent_is_not_drawn() {
        let later = T0 + 10 * HOST_SCREEN_RESET_MIN_INTERVAL_MS;
        let mut gate = HostScreenResetGate::default();
        // 실행의 첫 장(초기화 장)을 넘겼다 — 뷰어가 그 장을 그리기 전의 요청은 걸러지고 밀리지도 않는다
        gate.reset_frame_forwarded(1);
        assert!(!gate.want(0));
        assert!(gate.wait_ms(T0).is_none() && !gate.take_due(later, 0));
        // 그 장을 그렸다(풀지 못해 버린 것도 그린 수에 든다 — 뷰어가 그 장에서 실패해도 다음 요청은 통한다)
        assert!(gate.want(1));
        assert!(gate.take_due(T0, 1));
        // 요청에 답한 초기화 장이 8번째로 나갔다 — 4K · 2Mbps 의 5초 재청구는 그 장이 닿을 때까지 걸러진다
        gate.reset_frame_forwarded(8);
        assert!(!gate.want(5) && !gate.want(7));
        assert!(gate.want(8) && gate.take_due(later, 8));
        // 간격에 밀려 있던 요청 사이에 초기화 장이 나갔다 — 그 장이 요청을 채운다(따르지 않고 거둔다)
        assert!(gate.want(8));
        gate.reset_frame_forwarded(12);
        assert!(!gate.take_due(later + HOST_SCREEN_RESET_MIN_INTERVAL_MS, 9));
        assert!(gate.wait_ms(later).is_none(), "satisfied request stays queued");
        // 그 장이 뷰어에 닿지 못한 채 실행이 끝났다 — 새 실행에서는 걸러지지 않는다(번호가 1 부터 다시 센다)
        gate.cancel();
        assert!(gate.want(0) && gate.take_due(later + 2 * HOST_SCREEN_RESET_MIN_INTERVAL_MS, 0));
    }

    #[test]
    fn each_screen_reset_decision_is_one_tagged_line_and_only_the_first_few_of_a_run_are_logged() {
        assert_eq!(
            host_screen_reset_log_line(HostScreenResetOutcome::Followed, 0, 4, 120, 0).as_deref(),
            Some("[screen-codec] host reset-followed view=0 run=4 after-frames=120")
        );
        assert_eq!(
            host_screen_reset_log_line(HostScreenResetOutcome::Deferred, 2, 4, 0, 1).as_deref(),
            Some("[screen-codec] host reset-deferred view=2 run=4 after-frames=0")
        );
        assert_eq!(
            host_screen_reset_log_line(HostScreenResetOutcome::Skipped, 0, 4, 9, 2).as_deref(),
            Some("[screen-codec] host reset-skipped view=0 run=4 after-frames=9")
        );
        assert_eq!(
            host_screen_reset_log_line(HostScreenResetOutcome::Ignored, 0, 3, 7, HOST_SCREEN_RESET_LOG_LINES_PER_RUN - 1).as_deref(),
            Some("[screen-codec] host reset-ignored view=0 run=3 after-frames=7 (no more reset lines for this run)")
        );
        assert_eq!(host_screen_reset_log_line(HostScreenResetOutcome::Followed, 0, 4, 120, HOST_SCREEN_RESET_LOG_LINES_PER_RUN), None);
    }

    #[test]
    fn clipboard_text_crosses_only_a_control_session_and_only_within_the_limit() {
        use gpv_remote_core::wire::CLIPBOARD_TEXT_MAX_BYTES;
        let mut rate = HostInputRateWindow::default();
        let control = HostConnectionStage::InSession { permission: RemotePermission::Control };
        let view = HostConnectionStage::InSession { permission: RemotePermission::View };
        let clipboard = |text: &str| ViewerToHostMessage::ClipboardText { text: Redacted::new(text.to_string()) };

        assert_eq!(route_viewer_message(control, clipboard("copied"), &mut rate, T0), HostViewerMessageAction::ApplyClipboard { text: Redacted::new("copied".into()) });
        // 보기 전용 세션 · 승인 창이 떠 있는 동안에는 버린다
        for stage in [view, HostConnectionStage::AwaitingApproval] {
            assert_eq!(route_viewer_message(stage, clipboard("copied"), &mut rate, T0), HostViewerMessageAction::ClipboardDiscarded { bytes: 6 });
        }
        // 상한을 넘거나 빈 것은 제어 세션이어도 버린다
        let over = "a".repeat(CLIPBOARD_TEXT_MAX_BYTES + 1);
        assert_eq!(route_viewer_message(control, clipboard(&over), &mut rate, T0), HostViewerMessageAction::ClipboardDiscarded { bytes: CLIPBOARD_TEXT_MAX_BYTES + 1 });
        assert_eq!(route_viewer_message(control, clipboard(""), &mut rate, T0), HostViewerMessageAction::ClipboardDiscarded { bytes: 0 });
        // 버린 텍스트가 Debug 로 새지 않는다
        assert!(!format!("{:?}", route_viewer_message(control, clipboard("hunter2"), &mut rate, T0)).contains("hunter2"));

        // 호스트 → 뷰어도 같은 관문이다
        assert_eq!(host_clipboard_text_for_viewer(RemotePermission::Control, Redacted::new("host".into())), Ok(Redacted::new("host".into())));
        assert_eq!(host_clipboard_text_for_viewer(RemotePermission::View, Redacted::new("host".into())), Err(4));
        assert_eq!(host_clipboard_text_for_viewer(RemotePermission::Control, Redacted::new(over)), Err(CLIPBOARD_TEXT_MAX_BYTES + 1));
    }

    #[test]
    fn input_floods_are_cut_at_the_per_second_limit_but_release_all_still_passes() {
        let mut rate = HostInputRateWindow::default();
        let control = HostConnectionStage::InSession { permission: RemotePermission::Control };
        let mut injected = 0;
        for _ in 0..10 {
            match route_viewer_message(control, key_input(INPUT_EVENTS_PER_BATCH_MAX), &mut rate, T0 + 10) {
                HostViewerMessageAction::Inject { events, .. } => injected += events.len(),
                HostViewerMessageAction::InputDiscarded { count } => assert_eq!(count, INPUT_EVENTS_PER_BATCH_MAX),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(injected, INPUT_EVENTS_PER_SECOND_MAX as usize);
        assert_eq!(route_viewer_message(control, ViewerToHostMessage::ReleaseAll, &mut rate, T0 + 10), HostViewerMessageAction::ReleaseAll);
        // 묶음 하나는 256개까지만
        assert!(matches!(route_viewer_message(control, key_input(INPUT_EVENTS_PER_BATCH_MAX + 50), &mut rate, T0 + 1_010), HostViewerMessageAction::Inject { events, dropped: 50, .. } if events.len() == INPUT_EVENTS_PER_BATCH_MAX));
        // 1초가 지나면 다시 받는다
        assert!(matches!(route_viewer_message(control, key_input(1), &mut rate, T0 + 2_010), HostViewerMessageAction::Inject { dropped: 0, .. }));
    }
}
