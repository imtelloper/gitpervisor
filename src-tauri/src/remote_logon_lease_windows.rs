//! 임대 파이프 클라이언트 · 회수 대기열 쓰기 · 인계 뒤 잠금 — `remote_logon_lease` 의 Windows 몫(DOCS/remote-logon-screen-design.md §3.3 · §4.4 · §4.5).

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, parse_local_frame_prefix, LocalFrameKind, LogonLeaseReply,
    LogonLeaseRequest, LOCAL_FRAME_PREFIX_BYTES, LOGON_LEASE_PIPE_NAME,
};
use gpv_remote_core::logon_revoke_request::{encode_logon_revoke_request, LogonRevokeRequest};
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe};
use windows_sys::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSConnectState, WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
};
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

use super::{
    logon_acquire_endpoint_id, logon_acquire_request, logon_lease_grant, logon_lease_server_matches, logon_lease_session_place, logon_lease_state_for_open_error,
    logon_revoke_queue_file_name, LogonLease, LogonLeaseSessionPlace, RemoteLogonLeaseState, LOGON_LEASE_GRANT_TIMEOUT, LOGON_LEASE_QUICK_REPLY_TIMEOUT,
};
use crate::remote_logon_access::platform::{logon_service_process_id, logon_store_paths_for_this_pc};

/// 서비스와 같은 exe 묶음이다 — 판이 다르면 섞인 설치라 쓰지 않는다(local_frame 의 첫 프레임 규칙).
const REMOTE_APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 임대 메시지는 작다 — 서비스 쪽 상한(도우미 `LOGON_LEASE_FRAME_MAX_BYTES`)과 같은 크기로 받는 쪽도 끊는다.
const LOGON_LEASE_FRAME_MAX_BYTES: usize = 64 * 1024;
/// 동기 파이프 핸들에는 읽기 기한이 없다 — 남은 바이트를 엿보며 기다린다(겹친 I/O 를 쓰지 않으려고).
const LOGON_LEASE_POLL_INTERVAL: Duration = Duration::from_millis(20);
const LOGON_LOCK_WATCH_INTERVAL: Duration = Duration::from_secs(1);

/// 임대 파이프 연결 하나 — 요청과 답이 엄격히 번갈아 오간다(서비스는 답을 보낸 뒤에야 다음 요청을 읽는다).
pub(crate) struct LogonLeaseConnection {
    pipe: File,
    /// `Acquire` 가 기한을 넘겼다 — 서비스는 `Granted` 를 낸 뒤에야 다음 요청을 읽으므로, 다음 답 앞에 그것이 먼저 온다.
    granted_pending: bool,
    /// 프레임 중간에서 실패했다 — 요청과 답의 짝이 어긋났을 수 있어 이 연결로는 더 묻지 않는다. 임대로는 계속 쥔다.
    out_of_step: bool,
}

/// 파이프를 열지 못했거나 열었어도 믿지 못한다.
pub(crate) struct LogonLeaseRefusal {
    pub state: RemoteLogonLeaseState,
    pub detail: String,
}

fn refusal(state: RemoteLogonLeaseState, detail: String) -> LogonLeaseRefusal {
    LogonLeaseRefusal { state, detail }
}

/// 파이프를 열고 서버가 SCM 의 서비스인지 본 뒤 `Version` 을 맞춘다.
pub(crate) fn open_logon_lease_connection() -> Result<LogonLeaseConnection, LogonLeaseRefusal> {
    // 식별 수준까지만 — 파이프 서버가 이 사용자를 가장해 무엇을 하지 못하게(서비스가 아닌 서버일 수도 있다)
    let pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(LOGON_LEASE_PIPE_NAME)
        .map_err(|e| refusal(logon_lease_state_for_open_error(e.raw_os_error()), format!("open {LOGON_LEASE_PIPE_NAME}: {e}")))?;
    let mut server_pid = 0u32;
    // SAFETY: 방금 연 파이프 핸들 · 출력 변수.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server_pid) } == 0 {
        return Err(refusal(RemoteLogonLeaseState::Failed, format!("server process of {LOGON_LEASE_PIPE_NAME}: {}", io::Error::last_os_error())));
    }
    let service_pid = logon_service_process_id().map_err(|e| refusal(RemoteLogonLeaseState::Failed, e.to_string()))?;
    if !logon_lease_server_matches(server_pid, service_pid) {
        return Err(refusal(RemoteLogonLeaseState::ServerMismatch, format!("{LOGON_LEASE_PIPE_NAME} is served by pid {server_pid}, the service runs as {service_pid:?}")));
    }
    let mut connection = LogonLeaseConnection { pipe, granted_pending: false, out_of_step: false };
    let handshake = encode_local_version_frame(REMOTE_APP_VERSION)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        .and_then(|frame| connection.write_frame(&frame))
        .and_then(|()| connection.read_frame(Instant::now() + LOGON_LEASE_QUICK_REPLY_TIMEOUT))
        .and_then(|body| check_local_version(&body, REMOTE_APP_VERSION).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)));
    handshake.map_err(|e| refusal(RemoteLogonLeaseState::Failed, format!("{LOGON_LEASE_PIPE_NAME} version: {e}")))?;
    Ok(connection)
}

impl LogonLeaseConnection {
    fn write_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        self.pipe.write_all(frame)?;
        self.pipe.flush()
    }

    /// `buf` 를 채운다. 아무것도 읽기 전에 기한이 지나면 `TimedOut`, 읽던 중이면 `InvalidData`(짝이 어긋났다).
    fn read_exact_by(&mut self, buf: &mut [u8], deadline: Instant) -> io::Result<()> {
        let mut filled = 0;
        while filled < buf.len() {
            let mut available = 0u32;
            // SAFETY: 열린 파이프 핸들 — 버퍼 없이 남은 바이트 수만 묻는다.
            if unsafe { PeekNamedPipe(self.pipe.as_raw_handle(), std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut available, std::ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if available == 0 {
                if Instant::now() >= deadline {
                    let kind = if filled == 0 { io::ErrorKind::TimedOut } else { io::ErrorKind::InvalidData };
                    return Err(io::Error::new(kind, format!("{LOGON_LEASE_PIPE_NAME}: no reply in time ({filled} of {} bytes)", buf.len())));
                }
                std::thread::sleep(LOGON_LEASE_POLL_INTERVAL);
                continue;
            }
            let want = (buf.len() - filled).min(available as usize);
            let read = self.pipe.read(&mut buf[filled..filled + want])?;
            if read == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{LOGON_LEASE_PIPE_NAME} closed")));
            }
            filled += read;
        }
        Ok(())
    }

    fn read_frame(&mut self, deadline: Instant) -> io::Result<Vec<u8>> {
        let mut prefix = [0u8; LOCAL_FRAME_PREFIX_BYTES];
        self.read_exact_by(&mut prefix, deadline)?;
        let invalid = |what: String| io::Error::new(io::ErrorKind::InvalidData, format!("{LOGON_LEASE_PIPE_NAME}: {what}"));
        let (kind, body_len) = parse_local_frame_prefix(prefix).map_err(|e| invalid(e.to_string()))?;
        if kind != LocalFrameKind::Json || body_len > LOGON_LEASE_FRAME_MAX_BYTES {
            return Err(invalid(format!("unexpected frame ({kind:?}, {body_len} bytes)")));
        }
        let mut body = vec![0u8; body_len];
        self.read_exact_by(&mut body, deadline).map_err(|e| if e.kind() == io::ErrorKind::TimedOut { invalid(e.to_string()) } else { e })?;
        Ok(body)
    }

    fn read_reply(&mut self, deadline: Instant) -> io::Result<LogonLeaseReply> {
        let body = self.read_frame(deadline)?;
        decode_local_json_body(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{LOGON_LEASE_PIPE_NAME}: {e}")))
    }

    fn write_request(&mut self, request: &LogonLeaseRequest) -> io::Result<()> {
        let frame = encode_local_json_frame(request).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        self.write_frame(&frame)
    }

    /// `Acquire` 를 보내고 `Granted` 를 기다린다. Ok(None) = 15초 안에 답이 없었다 — 연결은 그대로 쥔다(§4.4 "넘으면 띄우고 경고").
    fn acquire(&mut self, request: &LogonLeaseRequest) -> io::Result<Option<LogonLeaseReply>> {
        let result = self.write_request(request).and_then(|()| self.read_reply(Instant::now() + LOGON_LEASE_GRANT_TIMEOUT));
        match result {
            Ok(reply) => Ok(Some(reply)),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                self.granted_pending = true;
                Ok(None)
            }
            Err(e) => {
                self.out_of_step = true;
                Err(e)
            }
        }
    }

    /// 요청 하나 · 답 하나. 실패하면 이 연결로는 더 묻지 않는다(늦게 온 답이 다음 요청의 답으로 읽히지 않게).
    pub(crate) fn exchange(&mut self, request: &LogonLeaseRequest, timeout: Duration) -> io::Result<LogonLeaseReply> {
        if self.out_of_step {
            return Err(io::Error::other(format!("{LOGON_LEASE_PIPE_NAME}: an earlier request failed midway — this connection only holds the lease now")));
        }
        let deadline = Instant::now() + timeout;
        let result = self.write_request(request).and_then(|()| {
            if self.granted_pending {
                let late = self.read_reply(deadline)?;
                if !matches!(late, LogonLeaseReply::Granted { .. }) {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{LOGON_LEASE_PIPE_NAME}: expected the late Granted, got {late:?}")));
                }
                // 늦게 온 인계 잠금은 걸지 않는다 — net 은 이미 그 전에 떴고, 그때 세션이 섰는지 이제는 모른다
                log::info!("[remote-logon] the service granted the lease late: {late:?}");
                self.granted_pending = false;
            }
            self.read_reply(deadline)
        });
        if result.is_err() {
            self.out_of_step = true;
        }
        result
    }
}

fn log_lease_refusal(refusal: &LogonLeaseRefusal) {
    match refusal.state {
        // 대부분의 PC 가 여기다(로그온 접속을 켠 적 없음) — 경고가 아니다
        RemoteLogonLeaseState::ServiceMissing | RemoteLogonLeaseState::NotOwner => log::info!("[remote-logon] no lease ({:?}): {}", refusal.state, refusal.detail),
        _ => log::warn!("[remote-logon] no lease ({:?}): {}", refusal.state, refusal.detail),
    }
}

pub(crate) fn acquire_logon_lease_windows(app: &tauri::AppHandle, known_endpoint_id: Option<String>) -> LogonLease {
    let mut connection = match open_logon_lease_connection() {
        Ok(connection) => connection,
        Err(refusal) => {
            log_lease_refusal(&refusal);
            return LogonLease { state: refusal.state, grant: None, connection: None };
        }
    };
    // 연결을 연 뒤의 실패에도 연결은 쥔다 — 놓으면 서비스가 다시 받기 시작할 수 있다
    let held = |connection: LogonLeaseConnection, state: RemoteLogonLeaseState, grant| LogonLease { state, grant, connection: Some(Arc::new(Mutex::new(connection))) };
    let host = match crate::remote_host_link::read_host_config_file(app) {
        Ok(host) => host,
        Err(e) => {
            // 기기 집합을 모르면 빈 집합을 보낸다 — 서비스는 사본을 줄이기만 하니 접속을 넓히는 쪽으로는 틀리지 않는다
            log::warn!("[remote-logon] {e} — the lease snapshot carries no devices");
            Default::default()
        }
    };
    let copy_endpoint = match connection.exchange(&LogonLeaseRequest::Status, LOGON_LEASE_QUICK_REPLY_TIMEOUT) {
        Ok(LogonLeaseReply::Status { endpoint_id, .. }) => endpoint_id,
        Ok(other) => {
            log::warn!("[remote-logon] Status was answered with {other:?}");
            return held(connection, RemoteLogonLeaseState::Failed, None);
        }
        Err(e) => {
            log::warn!("[remote-logon] Status before Acquire failed: {e}");
            return held(connection, RemoteLogonLeaseState::Failed, None);
        }
    };
    let request = logon_acquire_request(logon_acquire_endpoint_id(known_endpoint_id.as_deref(), copy_endpoint.as_deref()), &host);
    match connection.acquire(&request) {
        Ok(Some(reply)) => match logon_lease_grant(&reply) {
            Some(grant) => {
                log::info!("[remote-logon] lease granted ({grant:?})");
                held(connection, RemoteLogonLeaseState::Held, Some(grant))
            }
            None => {
                log::warn!("[remote-logon] Acquire was answered with {reply:?}");
                held(connection, RemoteLogonLeaseState::Failed, None)
            }
        },
        Ok(None) => {
            log::warn!("[remote-logon] the service did not grant the lease within {}s — starting the host net anyway", LOGON_LEASE_GRANT_TIMEOUT.as_secs());
            held(connection, RemoteLogonLeaseState::TimedOut, None)
        }
        Err(e) => {
            log::warn!("[remote-logon] Acquire failed: {e}");
            held(connection, RemoteLogonLeaseState::Failed, None)
        }
    }
}

pub(crate) fn propagate_logon_revoke_windows(request: &LogonRevokeRequest) {
    let lease_request = match request {
        LogonRevokeRequest::RevokePeer { viewer_id } => LogonLeaseRequest::RevokePeer { viewer_id: viewer_id.clone() },
        LogonRevokeRequest::Disable => LogonLeaseRequest::Disable,
    };
    // ① 쥔 임대
    if let Some(connection) = crate::remote_host_link::host_net_logon_lease().connection_for_requests() {
        match connection.lock().unwrap_or_else(|e| e.into_inner()).exchange(&lease_request, LOGON_LEASE_QUICK_REPLY_TIMEOUT) {
            Ok(LogonLeaseReply::Applied) => {
                log::info!("[remote-logon] {lease_request:?} applied over the held lease");
                return;
            }
            Ok(other) => log::warn!("[remote-logon] {lease_request:?} was answered with {other:?}"),
            Err(e) => log::warn!("[remote-logon] {lease_request:?} over the held lease failed: {e}"),
        }
    }
    match logon_service_process_id() {
        // 서비스가 없으면 사본을 읽는 쪽이 없다 — 다음 켜기가 host.json 에서 새로 쓴다
        Ok(None) => return,
        Ok(Some(_)) => {}
        Err(e) => log::warn!("[remote-logon] service state unknown, revoke goes to the queue: {e}"),
    }
    // ② 잠깐 연 연결 — 임대를 쥐지 않은 실행(net 이 서비스보다 먼저 떴다 등)
    match open_logon_lease_connection() {
        Ok(mut connection) => match connection.exchange(&lease_request, LOGON_LEASE_QUICK_REPLY_TIMEOUT) {
            Ok(LogonLeaseReply::Applied) => {
                log::info!("[remote-logon] {lease_request:?} applied");
                return;
            }
            Ok(other) => log::warn!("[remote-logon] {lease_request:?} was answered with {other:?}"),
            Err(e) => log::warn!("[remote-logon] {lease_request:?} failed: {e}"),
        },
        // 다른 사용자의 사본이다 — 이 사용자의 회수와 상관없다(그 폴더에 쓸 권한도 없다)
        Err(refusal) if refusal.state == RemoteLogonLeaseState::NotOwner => return,
        Err(refusal) => log_lease_refusal(&refusal),
    }
    // ③ 회수 대기열 — 서비스가 시작 · 다시 읽기 · 받기 직전에 읽는다
    match write_logon_revoke_queue_file(request) {
        Ok(path) => log::info!("[remote-logon] {request:?} left in {}", path.display()),
        Err(e) => log::warn!("[remote-logon] {request:?} could not reach the service: {e}"),
    }
}

/// 사용자에게는 이 폴더에 파일 추가 권한만 있다(§3.2) — 덮어쓰기 · 이름 바꾸기 없이 새 파일 하나를 한 번에 쓴다.
fn write_logon_revoke_queue_file(request: &LogonRevokeRequest) -> io::Result<PathBuf> {
    let queue = logon_store_paths_for_this_pc()?.revoke_queue;
    // 이름은 겹치지만 않으면 된다 — 시계가 1970 이전이어도 난수가 가른다
    let unix_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_millis()).unwrap_or(0);
    let path = queue.join(logon_revoke_queue_file_name(unix_ms, &uuid::Uuid::new_v4().simple().to_string()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    file.write_all(encode_logon_revoke_request(request).as_bytes()).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    Ok(path)
}

/// 이 프로세스의 세션 · 콘솔 세션 · 이 세션의 연결 상태(§9-Q12). 조회 실패는 debug 로만 — 몇 초마다 돌아 경고로 남기면 로그를 덮고,
/// 모름은 임대를 쥐는 쪽(지금 동작)으로 읽힌다.
pub(crate) fn current_logon_lease_session_place() -> LogonLeaseSessionPlace {
    let mut own = 0u32;
    // SAFETY: 출력 하나를 쓰는 조회.
    let own_session = if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut own) } != 0 {
        Some(own)
    } else {
        log::debug!("[remote-logon] ProcessIdToSessionId: {}", io::Error::last_os_error());
        None
    };
    // SAFETY: 인자 없는 조회. 전환 중에는 0xFFFFFFFF 다.
    let console = unsafe { WTSGetActiveConsoleSessionId() };
    let console_session = (console != 0xFFFF_FFFF).then_some(console);
    let mut buffer: windows_sys::core::PWSTR = std::ptr::null_mut();
    let mut bytes = 0u32;
    // SAFETY: 성공하면 WTS_CONNECTSTATE_CLASS(i32) 하나를 담은 버퍼를 준다 — 읽은 뒤 WTSFreeMemory 로 한 번 놓는다.
    let state = unsafe {
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSConnectState, &mut buffer, &mut bytes) == 0 {
            log::debug!("[remote-logon] WTSConnectState: {}", io::Error::last_os_error());
            None
        } else {
            let state = (!buffer.is_null() && bytes as usize >= std::mem::size_of::<i32>()).then(|| *(buffer as *const i32));
            WTSFreeMemory(buffer.cast());
            state
        }
    };
    logon_lease_session_place(own_session, console_session, state)
}

/// 인계받은 net 에 `limit` 안에 세션이 서지 않으면 이 사용자 세션을 잠근다(§4.5 (1) 8) — 원격이 로그온한 데스크톱이 빈자리에 풀린 채
/// 남지 않게. 사용자 프로세스라 `LockWorkStation` 이 된다.
pub(crate) fn lock_unless_a_session_starts_within(limit: Duration) {
    std::thread::spawn(move || {
        let started = Instant::now();
        while started.elapsed() < limit {
            if crate::remote_host_link::remote_host_session_now().is_some() {
                log::info!("[remote-logon] a session started after the handover — no lock");
                return;
            }
            std::thread::sleep(LOGON_LOCK_WATCH_INTERVAL);
        }
        if crate::remote_host_link::remote_host_session_now().is_some() {
            return;
        }
        // SAFETY: 인자 없는 호출.
        if unsafe { LockWorkStation() } == 0 {
            log::warn!("[remote-logon] no session within {}s after the handover, and LockWorkStation failed: {}", limit.as_secs(), io::Error::last_os_error());
        } else {
            log::warn!("[remote-logon] no session within {}s after the handover — locked this workstation", limit.as_secs());
        }
    });
}
