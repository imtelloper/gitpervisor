//! 로그온 화면 서비스의 임대 클라이언트와 "내리는 변경" 전파(DOCS/remote-logon-screen-design.md §3.3 · §4.4 · §4.5 · P6).
//!
//! 사용자 GUI 가 호스트 net 을 띄우기 **전에** 서비스에서 받기를 넘겨받는다(연결 = 임대) — 같은 호스트 키의 두 net 이 한 릴레이에서
//! 동시에 받지 않게. 임대를 쥐는 쪽은 `remote_host_link` 의 `HostNetChild` 다(net 자식과 같이 놓인다). 기기를 지우거나 끄는 변경은
//! 승격 없이 서비스 사본에 전한다 — 쥔 임대 → 잠깐 연 연결 → 회수 대기열 파일 순서로. 올리는 변경(켜기 · 기기 추가)은 이 길로 보내지
//! 않는다 — 승격 `refresh` 몫이다.
//!
//! Windows 밖은 임대가 없다(맥은 L2 에서 UDS). 디버그 빌드도 받지 않는다 — 서비스는 설치본만 등록하고(§5.3), 그래서 dev · e2e 앱이
//! 남의 파이프를 열 일이 없다.

#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpv_remote_core::host_address::decode_viewer_id;
use gpv_remote_core::host_config_file::HostConfigFile;
use gpv_remote_core::host_control_messages::RemoteHostAddress;
use gpv_remote_core::local_frame::{logon_relay_urls_hash, LogonLeaseReply, LogonLeaseRequest};
use gpv_remote_core::logon_revoke_request::LogonRevokeRequest;
use serde::Serialize;
use tauri::AppHandle;

use crate::error::IpcError;
use crate::remote_logon_access::remote_logon_peer_qualifies;

#[cfg(windows)]
#[path = "remote_logon_lease_windows.rs"]
pub(crate) mod platform;

#[cfg(windows)]
pub(crate) use platform::LogonLeaseConnection;
/// Windows 밖에는 임대 연결이 없다 — 값이 없는 타입이라 `LogonLease.connection` 은 언제나 None 이다.
#[cfg(not(windows))]
pub(crate) enum LogonLeaseConnection {}

/// GUI 의 대기 상한(§4.4) — 서비스의 양보 8초 + net 정리의 보고 3초 + 링크 닫힌 뒤 3초를 넘게.
pub(crate) const LOGON_LEASE_GRANT_TIMEOUT: Duration = Duration::from_secs(15);
/// `Status` · `RevokePeer` · `Disable` — 서비스가 곧바로 답한다.
pub(crate) const LOGON_LEASE_QUICK_REPLY_TIMEOUT: Duration = Duration::from_secs(3);
/// `SessionEnding` 의 답 — 앱이 로그오프 통지를 받고 끝나는 길이라 짧다. Windows 는 그 통지 뒤 약 5초면 앱을 끝내고, 그 안에 인계 요청과
/// net 의 `Bye` 까지 나가야 한다(잰 앱 정리 0.3 ~ 1.2초, remote-logon-screen §4.5 (1) 1).
pub(crate) const LOGON_LEASE_SESSION_ENDING_REPLY_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteLogonLeaseState {
    /// 임대를 받지 않는다 — Windows 밖 · 디버그 빌드 · 호스트 net 이 없다.
    None,
    /// 락 밖에서 임대를 기다리는 중(최대 15초).
    Starting,
    Held,
    /// 15초 안에 `Granted` 가 오지 않아 임대 없이 띄웠다. 연결은 쥐고 있다 — 서비스가 늦게라도 받기를 멈추면 그것이 임대가 된다.
    TimedOut,
    /// 파이프가 없다(오류 2) — 서비스가 없거나 돌지 않는다.
    ServiceMissing,
    /// 파이프가 거절했다(오류 5) — 이 PC 의 다른 사용자가 켠 사본이다. 키가 달라 충돌이 없다.
    NotOwner,
    /// 파이프 서버가 SCM 이 말하는 서비스 PID 가 아니다 — 남이 이름을 선점했다.
    ServerMismatch,
    Failed,
}

/// 파이프를 열다 실패한 오류 번호 → 임대 상태(§4.4). 2 · 3 = 없음, 5 = 주인 아님, 그 밖(231 바쁨 등)은 실패.
pub(crate) fn logon_lease_state_for_open_error(raw_os_error: Option<i32>) -> RemoteLogonLeaseState {
    match raw_os_error {
        Some(2) | Some(3) => RemoteLogonLeaseState::ServiceMissing,
        Some(5) => RemoteLogonLeaseState::NotOwner,
        _ => RemoteLogonLeaseState::Failed,
    }
}

/// 파이프 서버의 PID 가 SCM 의 서비스 PID 와 같은가. 서비스가 없거나 돌지 않으면(PID 0) 누가 연 파이프든 믿지 않는다.
pub(crate) fn logon_lease_server_matches(server_pid: u32, service_pid: Option<u32>) -> bool {
    service_pid.is_some_and(|pid| pid != 0 && pid == server_pid)
}

/// 지금 사본에 들어가야 하는 기기의 뷰어 ID — 승격 단계의 사본 필터와 같은 함수다. 받기가 꺼져 있으면 없다 — 끄기는 로그온 화면까지
/// 끈다(§3.3), 그래서 net 이 상태 조회만 하려고 떠도 서비스 사본을 비우는 쪽으로만 맞춘다.
pub(crate) fn logon_peer_ids(host: &HostConfigFile) -> Vec<String> {
    if !host.enabled {
        return Vec::new();
    }
    host.peers.iter().filter(|record| remote_logon_peer_qualifies(&record.peer)).map(|record| record.peer.viewer_id.clone()).collect()
}

/// `Acquire` 의 `endpointId`. 메인 exe 는 키에서 공개키를 계산하지 못한다(ed25519 는 net 에만 있다) — 호스트 net 이 이번 실행에 알려 준 값이
/// 먼저고, 없으면 서비스 사본의 값(그 사본은 승격 단계가 이 사용자의 키로 만들었다 — 키가 바뀐 것은 net 이 뜬 뒤 주소와 대조해 잡는다),
/// 둘 다 없으면 None = 모름. 빈 값을 보내지 않는다 — 0.95.7 서비스는 빈 값을 "키가 바뀜"으로 읽어 사본을 지웠다.
pub(crate) fn logon_acquire_endpoint_id(known: Option<&str>, copy: Option<&str>) -> Option<String> {
    [known, copy].into_iter().flatten().map(str::trim).find(|endpoint| !endpoint.is_empty()).map(str::to_string)
}

pub(crate) fn logon_acquire_request(endpoint_id: Option<String>, host: &HostConfigFile) -> LogonLeaseRequest {
    LogonLeaseRequest::Acquire { endpoint_id, logon_peers: logon_peer_ids(host), relay_urls_hash: logon_relay_urls_hash(&host.relay_urls) }
}

/// 서비스가 받기를 넘기며 맡긴 잠금(§4.5 (1) 7 · 8) — 인계일 때만 켜져 온다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LogonLeaseGrant {
    /// net 이 뜨면 `LockNextSessionOnEnd` 를 보낸다.
    pub lock_next_session_on_end: bool,
    /// 이 안에 세션이 서지 않으면 GUI 가 `LockWorkStation`.
    pub lock_if_no_session_within: Option<Duration>,
}

/// `Acquire` 의 답. `Granted` 가 아니면 None — 요청 · 답이 어긋난 것이다.
pub(crate) fn logon_lease_grant(reply: &LogonLeaseReply) -> Option<LogonLeaseGrant> {
    match reply {
        LogonLeaseReply::Granted { lock_on_session_end, lock_if_no_session_within_ms } => Some(LogonLeaseGrant {
            lock_next_session_on_end: *lock_on_session_end,
            lock_if_no_session_within: lock_if_no_session_within_ms.map(Duration::from_millis),
        }),
        LogonLeaseReply::Status { .. } | LogonLeaseReply::Applied => None,
    }
}

/// 서비스 사본이 지금 설정과 다른 곳(§3.3 어긋남 표시). 올리는 쪽 차이(릴레이 · 빠진 기기)는 자동으로 맞추지 않는다 — UI 가 승격
/// [다시 맞추기]를 보인다. 키가 다르면 GUI 가 `Disable` 을 보낸다(net 이 뜬 뒤 — `check_logon_copy_endpoint`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLogonCopyDrift {
    /// 켜 둔 기기가 있는데 서비스에 쓸 사본이 없다 — 사본이 지워졌거나 저장소 검사에 걸렸다(서비스가 SYSTEM 으로 못 여는 대기열 등).
    /// 저장소 폴더는 있어서 `storePresent` 로는 안 보인다(VM 실측). [다시 맞추기]가 저장소를 고쳐 만든다.
    pub copy_missing: bool,
    pub endpoint_differs: bool,
    pub relay_differs: bool,
    /// 이 PC 에서 켜 둔 기기 중 사본에 없는 것.
    pub missing_peers: Vec<String>,
}

/// 서비스 `Status` 와 지금 설정을 비교한다. 사본이 없으면(`endpointId` 없음 — 없음 · 거절을 서비스가 가르지 않는다) 켜 둔 기기가 있을 때만
/// `copy_missing`, 없으면 None(맞출 것이 없다).
pub(crate) fn logon_copy_drift(reply: &LogonLeaseReply, known_endpoint: Option<&str>, host: &HostConfigFile) -> Option<RemoteLogonCopyDrift> {
    let LogonLeaseReply::Status { endpoint_id, relay_urls_hash, logon_peers, .. } = reply else { return None };
    let Some(copy_endpoint) = endpoint_id else {
        let missing_peers = logon_peer_ids(host);
        return (!missing_peers.is_empty()).then_some(RemoteLogonCopyDrift { copy_missing: true, endpoint_differs: false, relay_differs: false, missing_peers });
    };
    let in_copy = |viewer_id: &str| {
        let Ok(key) = decode_viewer_id(viewer_id) else { return false };
        logon_peers.iter().any(|candidate| decode_viewer_id(candidate).as_ref() == Ok(&key))
    };
    Some(RemoteLogonCopyDrift {
        copy_missing: false,
        endpoint_differs: known_endpoint.is_some_and(|known| known.trim() != copy_endpoint.trim()),
        relay_differs: relay_urls_hash.as_deref() != Some(logon_relay_urls_hash(&host.relay_urls).as_str()),
        missing_peers: logon_peer_ids(host).into_iter().filter(|viewer_id| !in_copy(viewer_id)).collect(),
    })
}

/// 이 GUI 가 사는 Windows 세션의 자리(§4.5 (5) · §9-Q12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogonLeaseSessionPlace {
    Console,
    /// 콘솔이 아닌 연결된 세션 — 활성 RDP(섀도 포함).
    ActiveRemote,
    /// 빠른 사용자 전환으로 비켜났거나 RDP 를 닫았다 — net 이 잡는 화면이 비어 있다.
    Disconnected,
    Unknown,
}

/// `WTS_CONNECTSTATE_CLASS` 의 활성(0) · 섀도(3) · 끊김(4).
const WTS_ACTIVE: i32 = 0;
const WTS_SHADOW: i32 = 3;
const WTS_DISCONNECTED: i32 = 4;

/// 콘솔 번호는 전환 중에 없을 수 있다(`0xFFFFFFFF` → None). 모르는 상태 값(연결 중 · 초기화 등)은 Unknown — 지금처럼 쥔다.
pub(crate) fn logon_lease_session_place(own_session: Option<u32>, console_session: Option<u32>, own_connect_state: Option<i32>) -> LogonLeaseSessionPlace {
    let Some(own) = own_session else { return LogonLeaseSessionPlace::Unknown };
    if console_session == Some(own) {
        return LogonLeaseSessionPlace::Console;
    }
    match own_connect_state {
        Some(WTS_ACTIVE | WTS_SHADOW) => LogonLeaseSessionPlace::ActiveRemote,
        Some(WTS_DISCONNECTED) => LogonLeaseSessionPlace::Disconnected,
        _ => LogonLeaseSessionPlace::Unknown,
    }
}

/// §9-Q12(2026-12-10 기본값 — 사용자 확인 전): 끊긴 세션이면 임대를 놓고 net 을 내린다 — 그 net 은 빈 화면만 보내니 콘솔 로그온 화면을
/// 서비스가 받는 편이 낫다. 활성 RDP · 콘솔 · 모름은 쥔다.
pub(crate) fn logon_lease_parks_in(place: LogonLeaseSessionPlace) -> bool {
    place == LogonLeaseSessionPlace::Disconnected
}

/// GUI 에는 WTS 세션 알림이 없다(창 메시지 루프가 tao 몫이다) — 몇 초마다 자기 세션을 본다. 놓을 때의 공백은 이 주기 + net 정리 2초다.
const LOGON_LEASE_SESSION_POLL_INTERVAL: Duration = Duration::from_secs(3);
static LOGON_LEASE_SESSION_WATCH: std::sync::Once = std::sync::Once::new();

/// 임대를 처음 쥔 순간 한 번 띄운다 — 서비스가 없는 대부분의 PC 에서는 돌지 않는다. 앱 종료 정리가 지나가면 끝난다.
fn watch_logon_lease_session_once(app: &AppHandle) {
    #[cfg(windows)]
    {
        let app = app.clone();
        LOGON_LEASE_SESSION_WATCH.call_once(move || {
            std::thread::spawn(move || loop {
                std::thread::sleep(LOGON_LEASE_SESSION_POLL_INTERVAL);
                let place = platform::current_logon_lease_session_place();
                if !crate::remote_host_link::follow_logon_lease_session(&app, logon_lease_parks_in(place), place) {
                    return;
                }
            });
        });
    }
    #[cfg(not(windows))]
    let _ = app;
}

/// 회수 대기열 파일 이름 — 시각 + 난수. 파일 하나 = 요청 하나라 같은 ms 에 둘을 써도 겹치지 않아야 한다(create_new).
pub(crate) fn logon_revoke_queue_file_name(unix_ms: u128, nonce: &str) -> String {
    format!("{unix_ms:013}-{nonce}.json")
}

/// 임대 한 개. `HostNetChild` 가 net 자식과 같이 쥐고, 놓으면(마지막 사본이 드롭되면) 파이프가 닫혀 서비스가 다시 판정한다.
#[derive(Clone)]
pub(crate) struct LogonLease {
    pub state: RemoteLogonLeaseState,
    pub grant: Option<LogonLeaseGrant>,
    pub connection: Option<Arc<Mutex<LogonLeaseConnection>>>,
}

impl LogonLease {
    pub(crate) fn none() -> Self {
        Self { state: RemoteLogonLeaseState::None, grant: None, connection: None }
    }

    /// 요청을 보낼 수 있는 연결 — 임대를 쥐었을 때만. 기한을 넘긴 연결은 늦은 `Granted` 가 앞에 끼어 있어 쓰지 않는다.
    pub(crate) fn connection_for_requests(&self) -> Option<Arc<Mutex<LogonLeaseConnection>>> {
        self.connection.clone().filter(|_| self.state == RemoteLogonLeaseState::Held)
    }
}

/// 호스트 net 이 이번 실행에 알려 준 자기 주소의 `endpointId`(`remote_host_address`) — `Acquire` 스냅숏과 키 바뀜 대조에 쓴다.
static KNOWN_HOST_ENDPOINT_ID: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn note_host_address(address: &RemoteHostAddress) {
    if let Some(endpoint_id) = crate::remote_logon_access::endpoint_id_of_host_address(address.address.as_deref()) {
        *KNOWN_HOST_ENDPOINT_ID.lock().unwrap_or_else(|e| e.into_inner()) = Some(endpoint_id);
    }
}

fn known_host_endpoint_id() -> Option<String> {
    KNOWN_HOST_ENDPOINT_ID.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// net 을 띄우기 전에 부른다(락 밖 — 최대 15초). 실패해도 net 은 띄운다(§4.4) — 이유는 상태와 로그에 남는다.
pub(crate) fn acquire_logon_lease(app: &AppHandle) -> LogonLease {
    #[cfg(windows)]
    if !cfg!(debug_assertions) {
        return platform::acquire_logon_lease_windows(app, known_host_endpoint_id());
    }
    let _ = app;
    LogonLease::none()
}

/// 내리는 변경을 서비스 사본에 전한다(§3.3 H3) — 호스트 net 이 저장한 **뒤에** 부른다. 실패해도 부른 커맨드는 성공이다: net 에는
/// 이미 저장됐고, 사본은 다음 `Acquire` 스냅숏이 다시 줄인다. 이유는 로그에 남는다.
pub(crate) fn propagate_logon_revoke(request: LogonRevokeRequest) {
    #[cfg(windows)]
    if !cfg!(debug_assertions) {
        platform::propagate_logon_revoke_windows(&request);
    }
    #[cfg(not(windows))]
    let _ = request;
}

/// 고치기 전 host.json 에서 그 기기가 로그온 접속을 켜 두었는가. 읽지 못하면 켜 둔 것으로 본다 — 회수를 한 번 더 보내는 쪽으로만 틀린다.
pub(crate) fn host_peer_had_logon_access(app: &AppHandle, viewer_id: &str) -> bool {
    let Ok(key) = decode_viewer_id(viewer_id) else { return true };
    match crate::remote_host_link::read_host_config_file(app) {
        Ok(host) => host.peer_index_of_key(&key).is_some_and(|index| host.peers[index].peer.logon_access),
        Err(e) => {
            log::warn!("[remote-logon] {e} — treating {viewer_id} as a logon access device");
            true
        }
    }
}

/// 설정 › 원격의 "로그아웃 상태에서도 접속" 줄이 2초마다 묻는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLogonLeaseForUi {
    pub state: RemoteLogonLeaseState,
    /// 임대를 쥐었을 때만 — 그때만 서비스에 물을 연결이 있다.
    pub copy_drift: Option<RemoteLogonCopyDrift>,
}

/// 조회만 한다 — 사본을 고치지 않는다(키가 바뀐 사본의 `Disable` 은 net 이 뜰 때 `remote_host_link` 가 보낸다).
#[tauri::command(async)]
pub fn remote_host_logon_lease(app: AppHandle) -> Result<RemoteLogonLeaseForUi, IpcError> {
    let lease = crate::remote_host_link::host_net_logon_lease();
    let copy_drift = lease.connection_for_requests().and_then(|connection| {
        let host = match crate::remote_host_link::read_host_config_file(&app) {
            Ok(host) => host,
            Err(e) => {
                log::warn!("[remote-logon] copy drift not checked: {e}");
                return None;
            }
        };
        let reply = exchange_on_lease(&connection, &LogonLeaseRequest::Status)?;
        logon_copy_drift(&reply, known_host_endpoint_id().as_deref(), &host)
    });
    Ok(RemoteLogonLeaseForUi { state: lease.state, copy_drift })
}

/// 쥔 연결로 요청 하나. 실패는 로그로 — 부르는 쪽은 None 을 "알 수 없음"으로 다룬다.
fn exchange_on_lease(connection: &Mutex<LogonLeaseConnection>, request: &LogonLeaseRequest) -> Option<LogonLeaseReply> {
    #[cfg(windows)]
    {
        match connection.lock().unwrap_or_else(|e| e.into_inner()).exchange(request, LOGON_LEASE_QUICK_REPLY_TIMEOUT) {
            Ok(reply) => Some(reply),
            Err(e) => {
                log::warn!("[remote-logon] lease request {request:?} failed: {e}");
                None
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (connection, request);
        None
    }
}

/// 이 Windows 세션이 끝난다고 서비스에 알린다(remote-logon-screen §4.3 끝나는 콘솔) — 임대를 쥔 연결로만. 못 알려도 끝나는 길은 그대로
/// 간다: 서비스가 끝나는 세션에 도우미를 띄우고 뷰어가 그 화면에 붙었다 넘어오던 예전 길이다.
pub(crate) fn announce_session_ending(lease: &LogonLease) {
    #[cfg(windows)]
    {
        let Some(connection) = lease.connection_for_requests() else { return };
        // 연결을 기다리지 않는다 — 다른 요청(설정 화면의 상태 조회 등)이 쓰는 중이면 그 답 기한(3초)만큼 인계 요청이 밀린다
        let mut connection = match connection.try_lock() {
            Ok(connection) => connection,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                log::warn!("[remote-logon] the lease connection is busy — the logon service is not told that this session is ending");
                return;
            }
        };
        match connection.exchange(&LogonLeaseRequest::SessionEnding, LOGON_LEASE_SESSION_ENDING_REPLY_TIMEOUT) {
            Ok(LogonLeaseReply::Applied) => log::info!("[remote-logon] told the logon service that this Windows session is ending"),
            Ok(reply) => log::warn!("[remote-logon] the logon service answered SessionEnding with {reply:?}"),
            Err(e) => log::warn!("[remote-logon] the logon service was not told that this session is ending: {e}"),
        }
    }
    #[cfg(not(windows))]
    let _ = lease;
}

/// net 이 막 떴다 — 서비스가 맡긴 잠금을 걸고, 사본의 키가 이 net 의 키와 다르면 사본을 끈다(§3.3 2 · §4.5 (1) 8). 링크 락을 쥔 채
/// 부르지 않는다(호스트 net 에 요청을 보낸다) — 따로 도는 스레드에서.
pub(crate) fn after_host_net_started_with_lease(app: AppHandle, lease: LogonLease) {
    if lease.state == RemoteLogonLeaseState::Held {
        watch_logon_lease_session_once(&app);
    }
    if let Some(grant) = lease.grant {
        if grant.lock_next_session_on_end {
            match crate::remote_host_link::host_net_request(&app, gpv_remote_core::host_control_messages::HostControlRequest::LockNextSessionOnEnd) {
                Ok(Ok(_)) => log::info!("[remote-logon] the next session will lock on end (handed over from the logon screen)"),
                Ok(Err(failure)) => log::warn!("[remote-logon] host net refused LockNextSessionOnEnd: {failure:?}"),
                Err(e) => log::warn!("[remote-logon] LockNextSessionOnEnd not sent: {e}"),
            }
        }
        #[cfg(windows)]
        if let Some(limit) = grant.lock_if_no_session_within {
            platform::lock_unless_a_session_starts_within(limit);
        }
    }
    let Some(connection) = lease.connection_for_requests() else { return };
    let known = match crate::commands::remote_host_address(app) {
        // 그 커맨드가 `note_host_address` 를 거친다
        Ok(_) => known_host_endpoint_id(),
        Err(e) => {
            log::warn!("[remote-logon] host address unknown — the logon copy key is not checked: {e}");
            None
        }
    };
    let Some(known) = known else { return };
    let Some(LogonLeaseReply::Status { endpoint_id: Some(copy_endpoint), .. }) = exchange_on_lease(&connection, &LogonLeaseRequest::Status) else { return };
    if copy_endpoint.trim() != known.trim() {
        log::warn!("[remote-logon] the logon copy holds another host key ({copy_endpoint}) than this host ({known}) — turning logon access off");
        match exchange_on_lease(&connection, &LogonLeaseRequest::Disable) {
            Some(LogonLeaseReply::Applied) => {}
            other => log::warn!("[remote-logon] Disable after a host key change was not applied: {other:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_address::{encode_viewer_id, ENDPOINT_ID_BYTES};
    use gpv_remote_core::host_config_file::HostPeerRecord;
    use gpv_remote_core::host_control_messages::RemoteHostPeer;

    fn viewer(byte: u8) -> String {
        encode_viewer_id(&[byte; ENDPOINT_ID_BYTES])
    }

    fn host(peers: &[(u8, bool, bool, bool)]) -> HostConfigFile {
        HostConfigFile {
            enabled: true,
            relay_urls: vec!["https://relay.example".into()],
            peers: peers
                .iter()
                .map(|&(byte, allow_control, auto_approve, logon_access)| HostPeerRecord {
                    peer: RemoteHostPeer { viewer_id: viewer(byte), name: format!("pc-{byte}"), allow_control, added_at_ms: 1, last_connected_at_ms: None, auto_approve, logon_access },
                    control_granted_before: true,
                })
                .collect(),
            idle_disconnect_minutes: 0,
            port_mapping: false,
        }
    }

    #[test]
    fn open_errors_and_server_pid_decide_the_lease_state() {
        assert_eq!(logon_lease_state_for_open_error(Some(2)), RemoteLogonLeaseState::ServiceMissing);
        assert_eq!(logon_lease_state_for_open_error(Some(3)), RemoteLogonLeaseState::ServiceMissing);
        assert_eq!(logon_lease_state_for_open_error(Some(5)), RemoteLogonLeaseState::NotOwner);
        // 231 = 다른 클라이언트가 인스턴스를 쥐고 있다 — 서비스가 없는 것도 주인이 아닌 것도 아니다
        assert_eq!(logon_lease_state_for_open_error(Some(231)), RemoteLogonLeaseState::Failed);
        assert_eq!(logon_lease_state_for_open_error(None), RemoteLogonLeaseState::Failed);
        assert!(logon_lease_server_matches(40, Some(40)));
        assert!(!logon_lease_server_matches(41, Some(40)));
        assert!(!logon_lease_server_matches(0, Some(0)), "돌지 않는 서비스(PID 0)의 이름으로 연 파이프는 남의 것이다");
        assert!(!logon_lease_server_matches(40, None));
        assert_eq!(serde_json::to_string(&RemoteLogonLeaseState::ServerMismatch).unwrap(), r#""serverMismatch""#);
    }

    #[test]
    fn the_acquire_snapshot_carries_only_qualifying_devices_and_prefers_the_known_key() {
        let host = host(&[(1, true, true, true), (2, true, true, false), (3, true, false, true), (4, false, false, true)]);
        let LogonLeaseRequest::Acquire { endpoint_id, logon_peers, relay_urls_hash } = logon_acquire_request(logon_acquire_endpoint_id(Some("KNOWN"), Some("COPY")), &host) else {
            panic!("Acquire 여야 한다")
        };
        assert_eq!(endpoint_id.as_deref(), Some("KNOWN"));
        assert_eq!(logon_peers, [viewer(1)], "바로 접속 · 제어 허용이 풀린 기기는 logonAccess 가 남아 있어도 빠진다");
        assert_eq!(relay_urls_hash, logon_relay_urls_hash(&host.relay_urls));
        assert_eq!(logon_acquire_endpoint_id(None, Some("COPY")).as_deref(), Some("COPY"));
        assert_eq!(logon_acquire_endpoint_id(None, None), None, "모르면 빈 값이 아니라 없음을 보낸다");
        assert_eq!(logon_acquire_endpoint_id(Some(" "), None), None);
        let receiving_off = HostConfigFile { enabled: false, ..host };
        assert!(logon_peer_ids(&receiving_off).is_empty(), "받기를 끈 동안의 스냅숏은 사본을 비운다");
    }

    #[test]
    fn granted_carries_the_handover_locks_and_anything_else_is_out_of_step() {
        assert_eq!(
            logon_lease_grant(&LogonLeaseReply::Granted { lock_on_session_end: true, lock_if_no_session_within_ms: Some(20_000) }),
            Some(LogonLeaseGrant { lock_next_session_on_end: true, lock_if_no_session_within: Some(Duration::from_secs(20)) })
        );
        assert_eq!(
            logon_lease_grant(&LogonLeaseReply::Granted { lock_on_session_end: false, lock_if_no_session_within_ms: None }),
            Some(LogonLeaseGrant { lock_next_session_on_end: false, lock_if_no_session_within: None })
        );
        assert_eq!(logon_lease_grant(&LogonLeaseReply::Applied), None);
        let status = LogonLeaseReply::Status { endpoint_id: None, relay_urls_hash: None, logon_peers: vec![], app_version: "0".into(), receiving: false };
        assert_eq!(logon_lease_grant(&status), None);
    }

    #[test]
    fn copy_drift_reports_key_relay_and_missing_devices() {
        let host = host(&[(1, true, true, true), (2, true, true, true)]);
        let status = |endpoint: Option<&str>, relay: Option<String>, peers: Vec<String>| LogonLeaseReply::Status {
            endpoint_id: endpoint.map(str::to_string),
            relay_urls_hash: relay,
            logon_peers: peers,
            app_version: "0.24.0".into(),
            receiving: false,
        };
        let same_relay = Some(logon_relay_urls_hash(&host.relay_urls));
        let in_step = logon_copy_drift(&status(Some("EP"), same_relay.clone(), vec![viewer(2), viewer(1)]), Some("EP"), &host).unwrap();
        assert_eq!(in_step, RemoteLogonCopyDrift { copy_missing: false, endpoint_differs: false, relay_differs: false, missing_peers: vec![] });
        let drift = logon_copy_drift(&status(Some("OLD"), Some("other".into()), vec![viewer(1), viewer(9)]), Some("EP"), &host).unwrap();
        assert_eq!(drift, RemoteLogonCopyDrift { copy_missing: false, endpoint_differs: true, relay_differs: true, missing_peers: vec![viewer(2)] });
        // net 이 아직 주소를 알려 주지 않았으면 키는 비교하지 않는다
        assert!(!logon_copy_drift(&status(Some("OLD"), same_relay.clone(), vec![]), None, &host).unwrap().endpoint_differs);
        // 사본이 없거나 저장소가 거절됐다(서비스는 둘 다 endpointId 없음) — 켜 둔 기기가 있으면 [다시 맞추기]로 안내한다(VM: 대기열 DACL 에 SY 가 없어
        // 서비스가 사본을 거절했는데 설정 화면에는 아무 안내가 없었다)
        assert_eq!(
            logon_copy_drift(&status(None, None, vec![]), Some("EP"), &host),
            Some(RemoteLogonCopyDrift { copy_missing: true, endpoint_differs: false, relay_differs: false, missing_peers: vec![viewer(1), viewer(2)] })
        );
        assert_eq!(logon_copy_drift(&status(None, None, vec![]), Some("EP"), &HostConfigFile { enabled: false, ..host.clone() }), None, "받기를 껐으면 사본이 없는 것이 맞다");
        assert_eq!(logon_copy_drift(&LogonLeaseReply::Applied, Some("EP"), &host), None);
        assert_eq!(
            serde_json::to_string(&in_step).unwrap(),
            r#"{"copyMissing":false,"endpointDiffers":false,"relayDiffers":false,"missingPeers":[]}"#,
            "프런트 RemoteLogonCopyDrift 와 같은 키"
        );
    }

    /// §9-Q12 — 끊긴 비콘솔 세션만 놓는다. 콘솔 번호를 모르는 전환 순간에도 끊김이면 놓는다(그 세션은 어쨌든 콘솔이 아니다).
    #[test]
    fn only_a_disconnected_non_console_session_parks_the_lease() {
        use LogonLeaseSessionPlace::*;
        let rows = [
            ((Some(1), Some(1), Some(WTS_ACTIVE)), Console),
            // 콘솔 세션이면 상태 값과 상관없이 콘솔이다
            ((Some(1), Some(1), Some(WTS_DISCONNECTED)), Console),
            ((Some(2), Some(1), Some(WTS_ACTIVE)), ActiveRemote),
            ((Some(2), Some(1), Some(WTS_SHADOW)), ActiveRemote),
            ((Some(2), Some(1), Some(WTS_DISCONNECTED)), Disconnected),
            ((Some(2), None, Some(WTS_DISCONNECTED)), Disconnected),
            ((Some(2), Some(1), Some(1)), Unknown),
            ((Some(2), Some(1), None), Unknown),
            ((None, Some(1), Some(WTS_DISCONNECTED)), Unknown),
        ];
        for ((own, console, state), place) in rows {
            assert_eq!(logon_lease_session_place(own, console, state), place, "{own:?} {console:?} {state:?}");
            assert_eq!(logon_lease_parks_in(place), place == Disconnected, "{place:?}");
        }
    }

    #[test]
    fn revoke_queue_file_names_sort_by_time_and_do_not_collide() {
        let a = logon_revoke_queue_file_name(1_765_000_000_000, "aa");
        let b = logon_revoke_queue_file_name(1_765_000_000_000, "bb");
        assert_ne!(a, b);
        assert_eq!(a, "1765000000000-aa.json");
        assert!(logon_revoke_queue_file_name(5, "x") < logon_revoke_queue_file_name(1_765_000_000_000, "x"));
    }
}
