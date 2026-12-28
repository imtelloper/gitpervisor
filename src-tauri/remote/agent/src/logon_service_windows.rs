//! 로그온 화면 서비스 본체 `gitpervisor-remote-agent --logon-service`(DOCS/remote-logon-screen-design.md §4.1 · §4.3 · §4.4 · §8.2 P4).
//!
//! SCM 이 LocalSystem 으로 띄운다. 주 스레드(ServiceMain)가 상태를 혼자 갖고 사건을 하나씩 처리한다 — 세션 알림 · 저장소 다시 읽기 ·
//! 임대 파이프 · net 메시지 · net/도우미 종료 · 1초 틱. 사건마다 지금을 관찰해 `decide_logon_service` 로 판정하고 그 동작을 차례로 실행한다
//! (세션 알림은 입력이 아니라 "다시 판정" 신호다 — 순서는 OS마다 다르다, P0 4).
//!
//! 스레드: SCM 제어 처리기(사건만 보낸다) · 임대 파이프 서버 · net stdout 읽기 · net/도우미 stderr → 서비스 로그 · 도우미 기동(파이프 연결
//! 대기) · 도우미 종료 감시 · 도우미의 SAS 청함 이벤트 감시 · SendSAS. net 은 서비스의 kill-on-close 잡에, 도우미는 도우미마다 따로 만든 kill-on-close 잡에 든다(한 잡에는 한 세션의
//! 프로세스만 — VM 실측) — 서비스가 죽으면 핸들이 닫혀 같이 죽는다(P0 3).
//!
//! 이 파일은 띄우는 쪽만 한다 — `--logon-child` 도우미 쪽은 `logon_child_windows`(인자 계약은 core `AGENT_LOGON_CHILD_ARG`).

use std::fs::File;
use std::io::{self, BufRead, Write};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpv_remote_core::host_control_messages::{GuiToHostNetMessage, HostControlRequest, HostNetToGuiMessage, RemoteApprovalDecision, RemoteAuditEntry};
use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, logon_agent_pipe_names, logon_relay_urls_hash, LogonAgentPipeNames,
    LogonLeaseReply, LogonLeaseRequest, LogonNetToServiceMessage, LogonServiceToNetMessage, LOGON_AGENT_HOLD_MAX_MS, LOGON_LEASE_PIPE_NAME, LOGON_SERVICE_NAME,
};
use gpv_remote_core::redacted::Redacted;
use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{SE_ASSIGNPRIMARYTOKEN_NAME, SE_INCREASE_QUOTA_NAME, SE_TCB_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_QUERY};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW, SERVICE_ACCEPT_PRESHUTDOWN, SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_PRESHUTDOWN, SERVICE_CONTROL_SESSIONCHANGE, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, ResetEvent, SetEvent, TerminateProcess, WaitForSingleObject, INFINITE};

use crate::input_relay_windows::{
    create_manual_reset_event, enable_token_privileges, open_this_process_token, raise_secure_attention_sequence, secure_attention_is_due, system32_dir, this_process_runs_as_system, wide_nul,
    SasPolicyKey,
};
use crate::logon_revoke_reconcile::{
    apply_logon_revoke_requests, reconcile_logon_copy_with_snapshot, LogonAcquireSnapshot, LogonCopyReconcileOutcome, LogonRevokeOutcome,
};
use gpv_remote_core::logon_revoke_request::{parse_logon_revoke_request, LogonRevokeRequest};
use crate::logon_service_decision::{
    classify_logon_console_user, decide_logon_service, logon_agent_launch_waits, logon_console_lock_method, logon_held_agent_may_start, logon_owner_confirmed_reaches_net,
    logon_service_startup_actions, LogonConsoleLockMethod, LogonConsoleUser, LogonEndingConsole, LogonHandoverOutcome, LogonLeaseState, LogonServiceAction, LogonServiceByeReason, LogonServiceObservation, LogonServicePhase, LogonStoreState,
};
use crate::logon_service_plan::{
    encode_logon_handover_file, encode_logon_sas_policy_file, logon_agent_pipe_name, logon_bye_reason_on_wire, logon_secure_attention_refusal, logon_host_key_text, logon_lease_pipe_sddl, logon_net_audit_line, logon_service_audit_line,
    logon_service_exe_location_allowed, logon_service_log_line, parse_logon_sas_policy_file, LogonAgentLaunchLimiter, LogonNetRestartLimiter, LogonServiceAuditEvent, LOGON_AGENT_PIPE_SDDL,
    LOGON_GUI_EXE_FILE_NAME, LOGON_NET_EXE_FILE_NAME, LOGON_SERVICE_LOG_MAX_BYTES, LOGON_SMALL_STATE_FILE_MAX_BYTES,
};
use gpv_remote_core::logon_store_config::{encode_logon_store_config, logon_store_paths, parse_logon_store_config, LogonStoreConfig, LogonStorePaths};
use crate::logon_service_win32::{
    active_console_session, append_logon_store_log_line, create_logon_pipe_server, disconnect_logon_pipe_client, disconnect_session, launch_user_app_in_session, logon_pipe_client_session,
    observe_logon_store_directory, poke_logon_pipe, read_checked_logon_store_file, read_logon_json_frame, replace_logon_store_file, session_is_locked, session_user_token,
    spawn_logon_child, spawn_logon_net, terminate_stale_logon_children, token_user_sid, wait_for_logon_pipe_client, LogonEventLog, LogonPipeIo,
};
use gpv_remote_core::logon_store_check::{
    check_logon_store_directory, check_logon_store_file, logon_audit_log_sddl, LogonStoreDirectoryKind, LogonStoreFileKind, LogonStoreFileObservation, LOGON_NET_PROCESS_SDDL,
};

// 서비스 모드의 종료 코드 — 도우미의 다른 코드(0 · 2~7 · 40~65 · 101)와 겹치지 않는 자리. SCM 밖에서 띄웠을 때만 프로세스 종료 코드로 보인다.
pub(crate) const LOGON_SERVICE_EXIT_NOT_SYSTEM: i32 = 70;
const LOGON_SERVICE_EXIT_NOT_INSTALLED: i32 = 71;
const LOGON_SERVICE_EXIT_OWN_PATH_UNREADABLE: i32 = 72;
/// `StartServiceCtrlDispatcherW` 실패 — 대개 SCM 이 아니라 콘솔에서 띄웠다(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT 1063).
const LOGON_SERVICE_EXIT_DISPATCHER_FAILED: i32 = 73;
/// 서비스 상태의 `dwServiceSpecificExitCode` — 시작 준비(잡 · 이벤트 · 경로)를 못 했다.
const LOGON_SERVICE_SPECIFIC_SETUP_FAILED: u32 = 74;
const ERROR_SERVICE_SPECIFIC_ERROR: u32 = 1066;

/// 승격 단계가 저장소를 고친 뒤 보내는 사용자 정의 제어(§3.2 "서비스에 알림").
const SERVICE_CONTROL_RELOAD_LOGON_STORE: u32 = 128;
/// net 이 `LogonStopReceiving` · stdin EOF 뒤 스스로 끝나기를 기다리는 상한. 임대 양보 8초(§4.4) 안에 들어야 한다.
const LOGON_NET_STOP_WAIT_MS: u32 = 5_000;
const LOGON_NET_EOF_WAIT_AFTER_BYE_MS: u32 = 2_000;
/// 정지 처리 때 도우미가 정리(눌린 키 해제 · 잠금)를 끝내기를 기다리는 상한`[가정]`(§4.1).
const LOGON_CHILD_STOP_WAIT_MS: u32 = 5_000;
/// net 이 파이프 이름을 받은 뒤 붙기까지 — net 은 이름을 받으면 곧바로 연다.
const LOGON_AGENT_PIPE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 도우미가 `LockWorkStation` 으로 잠갔어야 할 시간 — 지나도 풀려 있으면 서비스가 `WTSDisconnectSession`(§4.5 잠금 방법).
const LOGON_HELPER_LOCK_GRACE: Duration = Duration::from_secs(6);
const LOGON_LEASE_FRAME_MAX_BYTES: usize = 64 * 1024;
const LOGON_NET_FRAME_MAX_BYTES: usize = 1024 * 1024;
const LOGON_SERVICE_TICK: Duration = Duration::from_secs(1);
const LOGON_SERVICE_STOP_WAIT_HINT_MS: u32 = 15_000;
const LOGON_CHILD_STDERR_LINE_MAX: usize = 2_048;

enum LogonServiceEvent {
    Recheck,
    ReloadStore,
    Stop,
    /// `client_session` = 붙은 GUI 의 Windows 세션 번호(못 읽었으면 그 까닭).
    LeaseConnected { client_session: Result<u32, String> },
    LeaseRequest { request: LogonLeaseRequest, reply: Sender<LogonLeaseReply> },
    LeaseDisconnected,
    NetToGui(HostNetToGuiMessage),
    NetToService(LogonNetToServiceMessage),
    NetExited { process_id: u32, why: String },
    AgentStarted { number: u32, process: OwnedHandle, process_id: u32, console_session: u32, stderr: File, job: OwnedHandle },
    AgentFailed { number: u32, error: String },
    AgentExited { process_id: u32 },
    /// 도우미가 SAS 청함 이벤트를 켰다(툴바 [Ctrl+Alt+Del]).
    SecureAttentionRequested,
}

static LOGON_SERVICE_EVENT_SENDER: Mutex<Option<Sender<LogonServiceEvent>>> = Mutex::new(None);
static LOGON_SERVICE_STATUS_HANDLE: AtomicUsize = AtomicUsize::new(0);
static LOGON_SERVICE_CHECKPOINT: AtomicU32 = AtomicU32::new(0);
static LOGON_SERVICE_APP_VERSION: Mutex<String> = Mutex::new(String::new());

/// `--logon-service`. SYSTEM 이 아니거나 Program Files 밖의 exe 면 아무것도 하지 않고 끝난다(§5.3).
pub(crate) fn run_logon_service_mode(app_version: &str) -> i32 {
    if !this_process_runs_as_system() {
        return LOGON_SERVICE_EXIT_NOT_SYSTEM;
    }
    let Ok(own_exe) = std::env::current_exe() else { return LOGON_SERVICE_EXIT_OWN_PATH_UNREADABLE };
    // 시스템 환경 변수(HKLM) — SYSTEM 서비스의 환경은 SCM 이 만든다. 사용자 경로를 읽지 않는다는 원칙(§3.2)의 대상이 아니다
    let program_files: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    if !logon_service_exe_location_allowed(&own_exe, &program_files) {
        return LOGON_SERVICE_EXIT_NOT_INSTALLED;
    }
    *LOGON_SERVICE_APP_VERSION.lock().unwrap_or_else(|e| e.into_inner()) = app_version.to_string();
    let mut name = wide_nul(std::ffi::OsStr::new(LOGON_SERVICE_NAME));
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(logon_service_main) }, SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None }];
    // SAFETY: table 은 NULL 항목으로 끝나고 서비스가 끝날 때까지(이 호출이 돌아올 때까지) 산다.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return LOGON_SERVICE_EXIT_DISPATCHER_FAILED;
    }
    0
}

fn send_logon_service_event(event: LogonServiceEvent) {
    if let Some(sender) = LOGON_SERVICE_EVENT_SENDER.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        // 주 루프가 이미 끝났으면(정지 처리 뒤) 받을 곳이 없다 — 버린다
        let _loop_gone = sender.send(event);
    }
}

unsafe extern "system" fn logon_service_control_handler(control: u32, _event_type: u32, _event_data: *mut core::ffi::c_void, _context: *mut core::ffi::c_void) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_PRESHUTDOWN => {
            report_logon_service_status(SERVICE_STOP_PENDING, LOGON_SERVICE_STOP_WAIT_HINT_MS, NO_ERROR, 0);
            send_logon_service_event(LogonServiceEvent::Stop);
            NO_ERROR
        }
        // 세션 알림의 종류(CONSOLE_CONNECT · LOGON · LOCK …)는 보지 않는다 — 전부 "다시 판정"(§4.3 계기)
        SERVICE_CONTROL_SESSIONCHANGE => {
            send_logon_service_event(LogonServiceEvent::Recheck);
            NO_ERROR
        }
        SERVICE_CONTROL_RELOAD_LOGON_STORE => {
            send_logon_service_event(LogonServiceEvent::ReloadStore);
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

fn report_logon_service_status(state: u32, wait_hint_ms: u32, win32_exit_code: u32, specific_exit_code: u32) {
    let handle = LOGON_SERVICE_STATUS_HANDLE.load(Ordering::SeqCst) as SERVICE_STATUS_HANDLE;
    if handle.is_null() {
        return;
    }
    let pending = state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_PRESHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE } else { 0 },
        dwWin32ExitCode: win32_exit_code,
        dwServiceSpecificExitCode: specific_exit_code,
        dwCheckPoint: if pending { LOGON_SERVICE_CHECKPOINT.fetch_add(1, Ordering::SeqCst) + 1 } else { 0 },
        dwWaitHint: wait_hint_ms,
    };
    // SAFETY: RegisterServiceCtrlHandlerExW 가 준 핸들 · 채운 구조체. 실패는 SCM 이 이 서비스를 모른다는 뜻이라 할 일이 없다.
    unsafe { SetServiceStatus(handle, &status) };
}

unsafe extern "system" fn logon_service_main(_argc: u32, _argv: *mut windows_sys::core::PWSTR) {
    let (events_tx, events_rx) = mpsc::channel();
    *LOGON_SERVICE_EVENT_SENDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(events_tx.clone());
    let name = wide_nul(std::ffi::OsStr::new(LOGON_SERVICE_NAME));
    // SAFETY: 이름은 NUL 로 끝난다. 처리기는 정적 함수라 컨텍스트가 필요 없다.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(logon_service_control_handler), std::ptr::null()) };
    if handle.is_null() {
        return;
    }
    LOGON_SERVICE_STATUS_HANDLE.store(handle as usize, Ordering::SeqCst);
    report_logon_service_status(SERVICE_START_PENDING, 10_000, NO_ERROR, 0);
    let app_version = LOGON_SERVICE_APP_VERSION.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match LogonServiceRuntime::prepare(app_version, events_tx) {
        Ok(mut runtime) => {
            runtime.start();
            report_logon_service_status(SERVICE_RUNNING, 0, NO_ERROR, 0);
            runtime.run(events_rx);
            report_logon_service_status(SERVICE_STOPPED, 0, NO_ERROR, 0);
        }
        Err(error) => {
            // 서비스 로그 · 이벤트 로그를 열기 전일 수 있다 — 이벤트 로그만 한 번 더 시도한다
            if let Ok(event_log) = LogonEventLog::open(LOGON_SERVICE_NAME) {
                let _nowhere_else = event_log.report(&format!("Gitpervisor logon-screen service could not start: {error}"), true);
            }
            report_logon_service_status(SERVICE_STOPPED, 0, ERROR_SERVICE_SPECIFIC_ERROR, LOGON_SERVICE_SPECIFIC_SETUP_FAILED);
        }
    }
    *LOGON_SERVICE_EVENT_SENDER.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn utc_now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// 서비스 로그(`service.log`) · 감사(`audit.log`) · 이벤트 로그. 파일은 저장소 폴더가 검사를 통과했을 때만 쓴다 — 걸린 폴더는 남이 심은
/// 정션일 수 있다(SYSTEM 이 엉뚱한 곳에 쓰게 된다). 그때는 감사 사건만 이벤트 로그로 간다.
struct LogonServiceLog {
    service_log: PathBuf,
    audit_log: PathBuf,
    store_trusted: AtomicBool,
    owner_sid: Mutex<Option<String>>,
    event_log: Option<LogonEventLog>,
    write_lock: Mutex<()>,
}

impl LogonServiceLog {
    fn line(&self, message: &str) {
        if !self.store_trusted.load(Ordering::SeqCst) {
            return;
        }
        let _serialized = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        // 서비스 로그를 못 쓰면 남길 곳이 없다 — 감사 사건은 이벤트 로그에도 간다
        let _no_place_to_report = append_logon_store_log_line(&self.service_log, logon_service_log_line(utc_now_ms(), message).as_bytes(), None, LOGON_SERVICE_LOG_MAX_BYTES);
    }

    fn append_audit(&self, line: serde_json::Value) {
        if !self.store_trusted.load(Ordering::SeqCst) {
            return;
        }
        let sddl = self.owner_sid.lock().unwrap_or_else(|e| e.into_inner()).as_deref().and_then(logon_audit_log_sddl);
        let mut bytes = line.to_string().into_bytes();
        bytes.push(b'\n');
        let written = {
            let _serialized = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
            append_logon_store_log_line(&self.audit_log, &bytes, sddl.as_deref(), LOGON_SERVICE_LOG_MAX_BYTES)
        };
        if let Err(error) = written {
            self.line(&format!("audit line was not written: {error}"));
        }
    }

    fn audit(&self, event: LogonServiceAuditEvent) {
        self.line(&event.event_log_text());
        self.append_audit(logon_service_audit_line(utc_now_ms(), &event));
        match &self.event_log {
            Some(event_log) => {
                if let Err(error) = event_log.report(&event.event_log_text(), event.is_warning()) {
                    self.line(&format!("event log: {error}"));
                }
            }
            None => self.line("event log source is not open; the line above is in service.log only"),
        }
    }

    fn net_audit(&self, entry: &RemoteAuditEntry) {
        self.append_audit(logon_net_audit_line(entry));
    }
}

struct LogonRunningNet {
    process: OwnedHandle,
    process_id: u32,
    stdin: File,
    started_at: Instant,
    agent_launches: LogonAgentLaunchLimiter,
    next_request_id: u32,
}

struct LogonRunningChild {
    process: OwnedHandle,
    process_id: u32,
    console_session: u32,
    /// 이 도우미만 든 kill-on-close 잡 — 서비스가 죽으면 핸들이 닫혀 도우미 · 캡쳐 손자가 같이 끝난다. net 이 든 서비스 잡은 못 쓴다:
    /// 세션 0 프로세스가 든 잡에 콘솔 세션 프로세스를 넣으면 `AssignProcessToJobObject` 가 5 로 실패했다(VM 실측 — 한 잡 = 한 세션).
    _job: OwnedHandle,
}

struct LogonServiceRuntime {
    app_version: String,
    own_exe: PathBuf,
    exe_dir: PathBuf,
    system32: PathBuf,
    paths: LogonStorePaths,
    log: Arc<LogonServiceLog>,
    events_tx: Sender<LogonServiceEvent>,
    job: OwnedHandle,
    owner_confirmed_event: OwnedHandle,
    handed_over_event: OwnedHandle,
    sas_request_event: OwnedHandle,
    last_secure_attention: Option<Instant>,
    started: Instant,
    phase: LogonServicePhase,
    store_state: LogonStoreState,
    store_config: Option<LogonStoreConfig>,
    host_key: Option<String>,
    relay_mismatch: bool,
    lease_pipe_owner: Option<String>,
    lease_connected: bool,
    /// 임대 파이프에 붙은 GUI 의 Windows 세션 번호 — 그 GUI 가 `SessionEnding` 을 보내면 이 번호를 끝나는 콘솔로 적는다.
    lease_client_session: Option<u32>,
    /// 끝나는 콘솔(§4.3) — 콘솔이 다른 번호로 넘어가거나 주인 앱이 임대를 다시 쥐면(로그오프가 취소됐다) 지운다. 기한이 지나도 남긴다:
    /// 판정이 "끝난다고 했지만 기한을 넘긴 콘솔"을 표시 없는 콘솔과 가른다.
    ending_console: Option<LogonEndingConsole>,
    /// net 이 청했지만 아직 띄우지 않은 도우미의 요청 번호([`logon_agent_launch_waits`]). 그 뷰어 세션이 끝나거나 net 이 내려가면 지운다.
    held_agent_request: Option<u32>,
    lease: LogonLeaseState,
    pending_lease_reply: Option<Sender<LogonLeaseReply>>,
    net: Option<LogonRunningNet>,
    net_restarts: LogonNetRestartLimiter,
    viewer_session_active: bool,
    /// 관찰의 `logon_agent_session` — 도우미가 끝나도 지우지 않는다(뷰어 세션 시작 · net 기동 · 정지에서만 지운다)
    logon_agent_session: Option<u32>,
    last_bye_reason: Option<LogonServiceByeReason>,
    child: Option<LogonRunningChild>,
    owner_confirmed: bool,
    pending_lock_check: Option<(u32, Instant)>,
    stopping: bool,
    last_console_judgement: Option<(Option<u32>, LogonConsoleUser)>,
    last_observation_error: Option<String>,
}

impl LogonServiceRuntime {
    fn prepare(app_version: String, events_tx: Sender<LogonServiceEvent>) -> io::Result<Self> {
        let own_exe = std::env::current_exe()?;
        let exe_dir = own_exe.parent().map(Path::to_path_buf).ok_or_else(|| io::Error::other(format!("{} has no folder", own_exe.display())))?;
        let program_data = std::env::var_os("ProgramData").map(PathBuf::from).ok_or_else(|| io::Error::other("ProgramData is not set in the service environment"))?;
        let paths = logon_store_paths(&program_data);
        // 원본 등록은 승격 단계(P5) 몫이라 없을 수 있다 — 없으면 감사 사건은 service.log 에만 남는다(`LogonServiceLog::audit`)
        let event_log = LogonEventLog::open(LOGON_SERVICE_NAME);
        let log = Arc::new(LogonServiceLog {
            service_log: paths.service_log.clone(),
            audit_log: paths.audit_log.clone(),
            store_trusted: AtomicBool::new(false),
            owner_sid: Mutex::new(None),
            event_log: event_log.ok(),
            write_lock: Mutex::new(()),
        });
        // 이벤트 세 개는 도우미에 상속한다(§4.2) — 상속 표시는 기동 때 그 핸들에만 켠다
        let owner_confirmed_event = create_manual_reset_event().map_err(|e| io::Error::new(e.kind(), format!("owner-confirmed event: {e}")))?;
        let handed_over_event = create_manual_reset_event().map_err(|e| io::Error::new(e.kind(), format!("handed-over event: {e}")))?;
        let sas_request_event = create_manual_reset_event().map_err(|e| io::Error::new(e.kind(), format!("sas-request event: {e}")))?;
        Ok(Self {
            app_version,
            exe_dir,
            system32: system32_dir().map_err(|e| io::Error::new(e.kind(), format!("System32 folder: {e}")))?,
            paths,
            log,
            events_tx,
            job: crate::capture_supervisor::create_kill_on_close_job().map_err(|e| io::Error::new(e.kind(), format!("service job: {e}")))?,
            owner_confirmed_event,
            handed_over_event,
            sas_request_event,
            last_secure_attention: None,
            started: Instant::now(),
            phase: LogonServicePhase::Resting,
            store_state: LogonStoreState::Absent,
            store_config: None,
            host_key: None,
            relay_mismatch: false,
            lease_pipe_owner: None,
            lease_connected: false,
            lease_client_session: None,
            ending_console: None,
            held_agent_request: None,
            lease: LogonLeaseState::Free,
            pending_lease_reply: None,
            net: None,
            net_restarts: LogonNetRestartLimiter::default(),
            viewer_session_active: false,
            logon_agent_session: None,
            last_bye_reason: None,
            child: None,
            owner_confirmed: false,
            pending_lock_check: None,
            stopping: false,
            last_console_judgement: None,
            last_observation_error: None,
            own_exe,
        })
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn start(&mut self) {
        self.reload_logon_store();
        self.log.audit(LogonServiceAuditEvent::ServiceStarted { app_version: self.app_version.clone() });
        // SeTcb = 세션 토큰 · 세션 바꾸기, 나머지 둘 = 다른 토큰으로 프로세스 띄우기. LocalSystem 토큰에 있지만 꺼져 있을 수 있다
        match open_this_process_token(TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY) {
            Ok(token) => {
                if let Err(error) = enable_token_privileges(token.as_raw_handle(), &[SE_TCB_NAME, SE_ASSIGNPRIMARYTOKEN_NAME, SE_INCREASE_QUOTA_NAME]) {
                    self.log.line(&format!("privileges SeTcb/SeAssignPrimaryToken/SeIncreaseQuota could not be enabled: {error}"));
                }
            }
            Err(error) => self.log.line(&format!("service token could not be opened to enable privileges: {error}")),
        }
        // 시작 때 잔재 정리(§4.3 끝): 남은 콘솔 도우미 · SAS 정책 · handover.json
        match terminate_stale_logon_children(&self.own_exe) {
            Ok(terminated) if !terminated.is_empty() => self.log.line(&format!("terminated leftover --logon-child processes {terminated:?}")),
            Ok(_) => {}
            Err(error) => self.log.line(&format!("leftover --logon-child scan failed: {error}")),
        }
        self.restore_sas_policy_if_left_behind();
        match self.sas_request_event.try_clone() {
            Ok(event) => watch_sas_request_event(event, self.events_tx.clone(), Arc::clone(&self.log)),
            Err(error) => self.log.line(&format!("sas-request event cannot be watched, so Ctrl+Alt+Del from the viewer will not work: {error}")),
        }
        let handover_present = match read_checked_logon_store_file(&self.paths.handover, small_state_file_check) {
            Ok(present) => present.is_some(),
            Err(error) => {
                // 읽지 못했어도 남은 것은 있다 — 복구 판정은 "있음"으로 한다(잠그는 쪽)
                self.log.line(&format!("handover file: {error}"));
                true
            }
        };
        let observation = self.observe();
        for action in logon_service_startup_actions(handover_present, &observation) {
            self.execute(action);
        }
        self.decide_and_execute();
    }

    fn run(&mut self, events: Receiver<LogonServiceEvent>) {
        loop {
            match events.recv_timeout(LOGON_SERVICE_TICK) {
                Ok(event) => self.handle_event(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.stopping = true,
            }
            self.check_pending_lock();
            self.decide_and_execute();
            self.launch_held_logon_child();
            if self.stopping && self.net.is_none() {
                break;
            }
        }
        self.stop_logon_child();
        self.log.audit(LogonServiceAuditEvent::ServiceStopping);
    }

    fn handle_event(&mut self, event: LogonServiceEvent) {
        match event {
            LogonServiceEvent::Recheck => {}
            LogonServiceEvent::ReloadStore => self.reload_logon_store(),
            LogonServiceEvent::Stop => {
                self.stopping = true;
                report_logon_service_status(SERVICE_STOP_PENDING, LOGON_SERVICE_STOP_WAIT_HINT_MS, NO_ERROR, 0);
            }
            LogonServiceEvent::LeaseConnected { client_session } => {
                self.lease_connected = true;
                self.lease_client_session = match client_session {
                    Ok(session) => Some(session),
                    Err(error) => {
                        // 임대는 그대로 준다 — 잃는 것은 이 GUI 의 "세션이 끝난다" 알림뿐이다(끝나는 콘솔에 도우미를 띄우고, 직접 로그온한
                        // 세션이면 사용자가 사라진 뒤에야 받기를 시작하던 예전 길로 간다)
                        self.log.line(&format!("lease client: {error}"));
                        None
                    }
                };
            }
            LogonServiceEvent::LeaseDisconnected => {
                self.lease_connected = false;
                self.lease_client_session = None;
                self.lease = LogonLeaseState::Free;
                self.pending_lease_reply = None;
            }
            LogonServiceEvent::LeaseRequest { request, reply } => self.handle_lease_request(request, reply),
            LogonServiceEvent::NetToGui(message) => self.handle_net_to_gui(message),
            LogonServiceEvent::NetToService(message) => self.handle_net_to_service(message),
            LogonServiceEvent::NetExited { process_id, why } => {
                if self.net.as_ref().is_some_and(|net| net.process_id == process_id) {
                    self.log.line(&format!("net (pid {process_id}) closed its link: {why}"));
                    self.stop_logon_net();
                }
            }
            LogonServiceEvent::AgentStarted { number, process, process_id, console_session, stderr, job } => {
                self.log.audit(LogonServiceAuditEvent::AgentLaunched { console_session, number });
                self.logon_agent_session = Some(console_session);
                pump_child_stderr(stderr, format!("logon-child {process_id}"), Arc::clone(&self.log));
                match process.try_clone() {
                    Ok(watched) => {
                        let events = self.events_tx.clone();
                        std::thread::spawn(move || {
                            // SAFETY: 살아 있는 프로세스 핸들(복제본)을 끝날 때까지 기다린다.
                            unsafe { WaitForSingleObject(watched.as_raw_handle(), INFINITE) };
                            let _loop_gone = events.send(LogonServiceEvent::AgentExited { process_id });
                        });
                    }
                    Err(error) => self.log.line(&format!("logon-child {process_id} exit cannot be watched: {error}")),
                }
                if let Some(previous) = self.child.replace(LogonRunningChild { process, process_id, console_session, _job: job }) {
                    self.log.line(&format!("logon-child {} was still tracked when {process_id} started", previous.process_id));
                    // 잡을 바로 놓으면 정리(눌린 키 해제 · 잠금) 중인 옛 도우미가 죽는다 — 끝날 때까지 쥔다(서비스가 죽으면 같이 닫힌다)
                    std::thread::spawn(move || {
                        // SAFETY: 옛 도우미의 살아 있는 프로세스 핸들.
                        unsafe { WaitForSingleObject(previous.process.as_raw_handle(), INFINITE) };
                        drop(previous);
                    });
                }
            }
            LogonServiceEvent::AgentFailed { number, error } => self.log.audit(LogonServiceAuditEvent::AgentLaunchFailed { number, error }),
            LogonServiceEvent::AgentExited { process_id } => {
                if let Some(child) = self.child.take_if(|child| child.process_id == process_id) {
                    // 종료 코드는 진단용이다 — 세션 정리로 걷힌 도우미와 스스로 끝난 도우미를 실기 로그에서 가르려고 싣는다(판정에는 쓰지 않는다)
                    let mut exit_code = 0u32;
                    // SAFETY: 끝난 도우미의 살아 있는 프로세스 핸들(CreateProcessAsUserW 가 준 전체 권한).
                    let exit = if unsafe { GetExitCodeProcess(child.process.as_raw_handle(), &mut exit_code) } != 0 {
                        format!("exit code 0x{exit_code:08x}")
                    } else {
                        format!("exit code unreadable: {}", io::Error::last_os_error())
                    };
                    drop(child);
                    self.log.line(&format!("logon-child {process_id} ended ({exit})"));
                }
            }
            LogonServiceEvent::SecureAttentionRequested => self.raise_requested_secure_attention(),
        }
    }

    fn raise_requested_secure_attention(&mut self) {
        let now = Instant::now();
        if let Some(refusal) = logon_secure_attention_refusal(self.child.is_some(), self.viewer_session_active, secure_attention_is_due(self.last_secure_attention, now)) {
            self.log.line(&format!("a Ctrl+Alt+Del request from the logon child was ignored: {refusal}"));
            return;
        }
        self.last_secure_attention = Some(now);
        let (record, log) = (self.paths.sas_policy.clone(), Arc::clone(&self.log));
        // 주 루프가 레지스트리 · SendSAS 를 기다리지 않게 — 그동안 임대 양보 같은 기한 있는 사건이 밀린다
        let spawned = std::thread::Builder::new().name("gpv-logon-sas".into()).spawn(move || raise_logon_secure_attention_in_service(&record, &log));
        if let Err(error) = spawned {
            self.log.line(&format!("Ctrl+Alt+Del was not raised: its thread did not start: {error}"));
        }
    }

    // ---- 관찰 · 판정 · 실행 ----

    fn observe(&mut self) -> LogonServiceObservation {
        let owner_sid = self.store_config.as_ref().map(|config| config.owner_sid.clone()).unwrap_or_default();
        let mut console_session = active_console_session();
        let mut console_user = LogonConsoleUser::NoUser;
        if let Some(session) = console_session {
            let judged = session_user_token(session).and_then(|token| match token {
                None => Ok(LogonConsoleUser::NoUser),
                Some(token) => Ok(classify_logon_console_user(Some(&token_user_sid(&token)?), &owner_sid, session_is_locked(session)?)),
            });
            match judged {
                Ok(user) => {
                    console_user = user;
                    self.last_observation_error = None;
                }
                Err(error) => {
                    // 모르면 "콘솔 모름"으로 — 판정이 받지 않는 쪽으로 간다. 같은 오류는 한 번만 적는다(틱마다 관찰한다)
                    let text = error.to_string();
                    if self.last_observation_error.as_deref() != Some(text.as_str()) {
                        self.log.line(&format!("console session {session} could not be judged: {text}"));
                        self.last_observation_error = Some(text);
                    }
                    console_session = None;
                }
            }
        }
        if self.last_console_judgement != Some((console_session, console_user)) {
            self.last_console_judgement = Some((console_session, console_user));
            let judgement = match console_user {
                LogonConsoleUser::NoUser => "noUser",
                LogonConsoleUser::Owner { locked: true } => "ownerLocked",
                LogonConsoleUser::Owner { locked: false } => "ownerUnlocked",
                LogonConsoleUser::OtherUser { locked: true } => "otherUserLocked",
                LogonConsoleUser::OtherUser { locked: false } => "otherUserUnlocked",
            };
            self.log.audit(LogonServiceAuditEvent::ConsoleUserJudged { console_session, judgement });
        }
        if let (Some(ending), Some(console_session)) = (self.ending_console, console_session) {
            // 콘솔이 넘어갔다 = 그 세션의 로그오프가 끝났다. 번호는 다시 쓰일 수 있어 표시를 남겨 두지 않는다
            if console_session != ending.session {
                self.ending_console = None;
            }
        }
        LogonServiceObservation {
            store: if self.relay_mismatch { LogonStoreState::Rejected } else { self.store_state },
            lease_pipe_ready: self.lease_pipe_owner.is_some(),
            service_stopping: self.stopping,
            console_session,
            console_user,
            lease: self.lease,
            net_running: self.net.is_some(),
            viewer_session_active: self.viewer_session_active,
            logon_agent_session: self.logon_agent_session,
            agent_launch_held: self.held_agent_request.is_some(),
            ending_console: self.ending_console,
            locked_owner_session_receivable: true,
            now_ms: self.now_ms(),
        }
    }

    fn decide_and_execute(&mut self) {
        let observation = self.observe();
        let previous = self.phase;
        let decision = decide_logon_service(previous, &observation);
        for action in decision.actions {
            self.execute(action);
        }
        if let (false, LogonServicePhase::HandoverPending { console_session, viewer_released: true, .. }) =
            (matches!(previous, LogonServicePhase::HandoverPending { viewer_released: true, .. }), decision.next)
        {
            self.log.line(&format!(
                "handover: the agent is on session {:?}, not the console session {console_session} — viewer handed over before the owner app took the lease",
                observation.logon_agent_session
            ));
        }
        match decision.handover_outcome {
            Some(LogonHandoverOutcome::Succeeded) => self.log.audit(LogonServiceAuditEvent::HandoverSucceeded),
            Some(LogonHandoverOutcome::Failed) => self.log.audit(LogonServiceAuditEvent::HandoverFailed),
            None => {}
        }
        self.phase = decision.next;
        self.set_owner_confirmed(decision.owner_confirmed, observation.console_session);
    }

    /// 주인 확인 이벤트(§4.2)는 수준 값이다 — 판정마다 맞춘다. 켜질 때 net 에도 알린다(로그온 화면 상한의 15분 시계를 멈춘다, §4.6).
    fn set_owner_confirmed(&mut self, confirmed: bool, console_session: Option<u32>) {
        if confirmed == self.owner_confirmed {
            return;
        }
        // SAFETY: 이 런타임이 쥔 이벤트 핸들.
        let ok = unsafe { if confirmed { SetEvent(self.owner_confirmed_event.as_raw_handle()) } else { ResetEvent(self.owner_confirmed_event.as_raw_handle()) } };
        if ok == 0 {
            self.log.line(&format!("owner-confirmed event could not be set to {confirmed}: {}", io::Error::last_os_error()));
            return;
        }
        self.owner_confirmed = confirmed;
        if confirmed {
            if let Some(console_session) = console_session {
                self.log.audit(LogonServiceAuditEvent::OwnerConfirmed { console_session });
            }
            if logon_owner_confirmed_reaches_net(self.held_agent_request.is_some()) {
                self.write_to_net(encode_local_json_frame(&LogonServiceToNetMessage::LogonUserDesktopReached));
            }
        }
    }

    fn execute(&mut self, action: LogonServiceAction) {
        match action {
            LogonServiceAction::ApplyRevokeQueue => self.apply_logon_revoke_queue(),
            LogonServiceAction::StartNet => self.start_logon_net(),
            LogonServiceAction::StopNet => self.stop_logon_net(),
            LogonServiceAction::EndViewerSession(reason) => {
                // net 계약에는 "세션만 끝내라"가 없다 — `LogonStopReceiving` 은 Bye 뒤 net 이 끝난다. 받기를 이어 가야 하는 판정이면
                // 다음 판정이 net 을 다시 띄운다(net 죽음 = 다시 띄우기, 같은 빠른 실패 제한)
                self.last_bye_reason = Some(reason);
                self.write_to_net(encode_local_json_frame(&LogonServiceToNetMessage::LogonStopReceiving { reason: logon_bye_reason_on_wire(reason) }));
            }
            LogonServiceAction::SignalHandedOver => {
                // SAFETY: 이 런타임이 쥔 이벤트 핸들.
                if unsafe { SetEvent(self.handed_over_event.as_raw_handle()) } == 0 {
                    self.log.line(&format!("handed-over event could not be set: {}", io::Error::last_os_error()));
                }
            }
            LogonServiceAction::LockConsoleIfUnlocked { console_session } => {
                match logon_console_lock_method(self.child.as_ref().map(|child| child.console_session), console_session) {
                    // 도우미가 세션 정리에서 잠근다 — 끝난 뒤(또는 유예가 지나도) 풀려 있으면 서비스가 끊는다
                    LogonConsoleLockMethod::HelperLockWorkStation => self.pending_lock_check = Some((console_session, Instant::now() + LOGON_HELPER_LOCK_GRACE)),
                    LogonConsoleLockMethod::ServiceDisconnectSession => self.disconnect_console_session(console_session),
                }
            }
            LogonServiceAction::LaunchOwnerApp { console_session } => {
                // 이미 떠 있으면(끊긴 주인 세션 복귀) single-instance 가 같은 세션의 첫 창을 앞으로 올리고 끝난다(§4.5 (1) 6)
                let gui_exe = self.exe_dir.join(LOGON_GUI_EXE_FILE_NAME);
                match launch_user_app_in_session(console_session, &gui_exe) {
                    Ok(process_id) => self.log.line(&format!("started {} (pid {process_id}) in session {console_session}", gui_exe.display())),
                    Err(error) => self.log.line(&format!("{} could not start in session {console_session}: {error}", gui_exe.display())),
                }
            }
            LogonServiceAction::WriteHandoverFile { console_session, deadline_ms: _ } => {
                self.log.audit(LogonServiceAuditEvent::HandoverStarted { console_session });
                if let Err(error) = replace_logon_store_file(&self.paths.handover, &encode_logon_handover_file(console_session, utc_now_ms())) {
                    self.log.line(&format!("handover file: {error}"));
                }
            }
            LogonServiceAction::DeleteHandoverFile => remove_store_file_logged(&self.paths.handover, &self.log),
            LogonServiceAction::GrantLease { lock_on_session_end, lock_if_no_session_within_ms } => {
                self.lease = LogonLeaseState::Held;
                // 주인 앱이 돌아왔다 — 끝난다던 세션이 살아 있다(로그오프 취소). 다음 로그오프는 그 앱이 다시 알린다
                self.ending_console = None;
                self.log.audit(LogonServiceAuditEvent::LeaseGranted { lock_on_session_end });
                match self.pending_lease_reply.take() {
                    Some(reply) => {
                        if reply.send(LogonLeaseReply::Granted { lock_on_session_end, lock_if_no_session_within_ms }).is_err() {
                            self.log.line("lease client left before Granted was sent");
                        }
                    }
                    None => self.log.line("GrantLease without a waiting Acquire"),
                }
            }
        }
    }

    fn phase_console_session(&self) -> Option<u32> {
        match self.phase {
            LogonServicePhase::Receiving { console_session, .. } | LogonServicePhase::HandoverPending { console_session, .. } => Some(console_session),
            // 전환 중 — 옛 번호(곧 사라질 로그온 화면 세션일 수 있다)에 도우미를 띄우지 않는다
            LogonServicePhase::ConsoleUnknown { .. } => None,
            LogonServicePhase::Resting => active_console_session(),
        }
    }

    fn disconnect_console_session(&mut self, console_session: u32) {
        match disconnect_session(console_session) {
            Ok(()) => self.log.audit(LogonServiceAuditEvent::ConsoleLocked { console_session, method: "wtsDisconnectSession" }),
            Err(error) => self.log.line(&format!("console session {console_session} could not be locked: {error}")),
        }
    }

    fn check_pending_lock(&mut self) {
        let Some((console_session, deadline)) = self.pending_lock_check else { return };
        let helper_alive = self.child.as_ref().is_some_and(|child| child.console_session == console_session);
        if helper_alive && Instant::now() < deadline {
            return;
        }
        self.pending_lock_check = None;
        let has_user = matches!(session_user_token(console_session), Ok(Some(_)));
        match session_is_locked(console_session) {
            Ok(true) => self.log.audit(LogonServiceAuditEvent::ConsoleLocked { console_session, method: "lockWorkStation" }),
            Ok(false) if has_user => self.disconnect_console_session(console_session),
            Ok(false) => {}
            Err(error) => {
                self.log.line(&format!("lock state of session {console_session} is unknown ({error}) — disconnecting it"));
                self.disconnect_console_session(console_session);
            }
        }
    }

    // ---- 저장소 ----

    fn reload_logon_store(&mut self) {
        self.relay_mismatch = false;
        match self.read_logon_store() {
            Ok(Some((config, host_key))) => {
                *self.log.owner_sid.lock().unwrap_or_else(|e| e.into_inner()) = Some(config.owner_sid.clone());
                self.store_config = Some(config);
                self.host_key = Some(host_key);
                self.store_state = LogonStoreState::Ready;
                self.apply_logon_revoke_queue();
            }
            Ok(None) => {
                self.store_config = None;
                self.host_key = None;
                self.store_state = LogonStoreState::Absent;
            }
            Err((path, reason)) => {
                self.store_config = None;
                self.host_key = None;
                self.store_state = LogonStoreState::Rejected;
                self.log.audit(LogonServiceAuditEvent::StoreRejected { path: path.display().to_string(), reason });
            }
        }
        self.ensure_logon_lease_pipe();
    }

    /// Ok(None) = 저장소 · 구성이 없다(로그온 접속이 꺼져 있다).
    fn read_logon_store(&self) -> Result<Option<(LogonStoreConfig, String)>, (PathBuf, String)> {
        self.log.store_trusted.store(false, Ordering::SeqCst);
        for (path, kind) in [(&self.paths.parent, LogonStoreDirectoryKind::Parent), (&self.paths.store, LogonStoreDirectoryKind::Store)] {
            match observe_logon_store_directory(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err((path.clone(), error.to_string())),
                Ok(observed) => check_logon_store_directory(&observed, &kind).map_err(|rejection| (path.clone(), format!("{rejection:?}")))?,
            }
        }
        self.log.store_trusted.store(true, Ordering::SeqCst);
        let read = |path: &PathBuf, kind: LogonStoreFileKind| {
            read_checked_logon_store_file(path, |observed| check_logon_store_file(observed, kind).map_err(|rejection| format!("{rejection:?}"))).map_err(|error| (path.clone(), error.to_string()))
        };
        let Some(config_bytes) = read(&self.paths.config, LogonStoreFileKind::LogonJson)? else { return Ok(None) };
        let Some(key_bytes) = read(&self.paths.host_key, LogonStoreFileKind::HostKey)? else { return Ok(None) };
        let config = parse_logon_store_config(&config_bytes).map_err(|reason| (self.paths.config.clone(), reason))?;
        let host_key = logon_host_key_text(&key_bytes).map_err(|reason| (self.paths.host_key.clone(), reason))?;
        Ok(Some((config, host_key)))
    }

    /// 임대 파이프(§4.4) — 주인 SID 를 알아야 DACL 을 붙인다. 못 만들면 받지 않는다(쉼 + 감사).
    fn ensure_logon_lease_pipe(&mut self) {
        let Some(owner_sid) = self.store_config.as_ref().map(|config| config.owner_sid.clone()) else { return };
        match &self.lease_pipe_owner {
            Some(current) if current.eq_ignore_ascii_case(&owner_sid) => return,
            // ponytail: 서버 스레드는 프로세스 수명이라 주인이 바뀌면 DACL 을 갈 수 없다 — 받지 않고 기다린다. 주인을 바꾸는 승격 단계(P5)가 서비스를 다시 시작한다
            Some(current) => {
                self.log.line(&format!("logon store owner changed from {current} to {owner_sid}; the lease pipe keeps the old owner until the service restarts"));
                self.lease_pipe_owner = None;
                return;
            }
            None => {}
        }
        let Some(sddl) = logon_lease_pipe_sddl(&owner_sid) else { return };
        match create_logon_pipe_server(LOGON_LEASE_PIPE_NAME, &sddl) {
            Ok(pipe) => {
                let (app_version, events, log) = (self.app_version.clone(), self.events_tx.clone(), Arc::clone(&self.log));
                std::thread::spawn(move || serve_logon_lease_pipe(pipe, app_version, events, log));
                self.lease_pipe_owner = Some(owner_sid);
            }
            Err(error) => self.log.audit(LogonServiceAuditEvent::StoreRejected { path: LOGON_LEASE_PIPE_NAME.to_string(), reason: error.to_string() }),
        }
    }

    fn apply_logon_revoke_queue(&mut self) {
        let Some(owner_sid) = self.store_config.as_ref().map(|config| config.owner_sid.clone()) else { return };
        let queue = self.paths.revoke_queue.clone();
        match observe_logon_store_directory(&queue) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => return self.reject_logon_store(&queue, error.to_string()),
            Ok(observed) => {
                if let Err(rejection) = check_logon_store_directory(&observed, &LogonStoreDirectoryKind::RevokeQueue { owner_sid }) {
                    return self.reject_logon_store(&queue, format!("{rejection:?}"));
                }
            }
        }
        let entries = match std::fs::read_dir(&queue) {
            Ok(entries) => entries,
            Err(error) => return self.reject_logon_store(&queue, error.to_string()),
        };
        let mut requests = Vec::new();
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(error) => {
                    self.log.line(&format!("revoke queue {} entry could not be listed: {error}", queue.display()));
                    continue;
                }
            };
            let read = read_checked_logon_store_file(&path, |observed| check_logon_store_file(observed, LogonStoreFileKind::RevokeRequest).map_err(|rejection| format!("{rejection:?}")));
            match read.map(|bytes| bytes.map(|bytes| parse_logon_revoke_request(&bytes))) {
                Ok(Some(Ok(request))) => requests.push(request),
                Ok(Some(Err(error))) => self.log.line(&format!("revoke request {} refused: {error:?}", path.display())),
                Ok(None) => continue,
                Err(error) => self.log.line(&format!("revoke request refused: {error}")),
            }
            // 거절한 파일도 지운다 — 형식 밖의 것이 쌓이지 않게(logon_revoke_reconcile)
            remove_store_file_logged(&path, &self.log);
        }
        if let Some(config) = &self.store_config {
            if !requests.is_empty() {
                let outcome = apply_logon_revoke_requests(&config.peers, &requests);
                self.apply_logon_revoke_outcome(outcome, "revoke queue");
            }
        }
    }

    fn reject_logon_store(&mut self, path: &Path, reason: String) {
        self.store_state = LogonStoreState::Rejected;
        self.log.audit(LogonServiceAuditEvent::StoreRejected { path: path.display().to_string(), reason });
    }

    fn apply_logon_revoke_outcome(&mut self, outcome: LogonRevokeOutcome, source: &str) {
        match outcome {
            LogonRevokeOutcome::Disable => self.delete_logon_copy(&format!("{source}: disable")),
            LogonRevokeOutcome::Peers { kept_peers, removed_viewer_ids } => self.keep_logon_peers(kept_peers, removed_viewer_ids),
        }
    }

    fn keep_logon_peers(&mut self, kept_peers: Vec<gpv_remote_core::host_config_file::HostPeerRecord>, removed_viewer_ids: Vec<String>) {
        if removed_viewer_ids.is_empty() {
            return;
        }
        let Some(config) = self.store_config.as_mut() else { return };
        config.peers = kept_peers;
        let bytes = encode_logon_store_config(config);
        if let Err(error) = replace_logon_store_file(&self.paths.config, &bytes) {
            // 디스크에 못 남겨도 메모리 사본은 줄었다 — 다음 다시 읽기 전까지는 줄인 목록으로 받는다
            self.log.line(&format!("narrowed logon peers were not saved: {error}"));
        }
        self.log.audit(LogonServiceAuditEvent::RevokeApplied { removed_viewer_ids });
    }

    /// 사본(구성 · 키)을 지운다 — 감사 기록은 남긴다. 저장소 폴더 자체를 지우는 것은 승격 단계의 끄기(§5.1)다.
    fn delete_logon_copy(&mut self, why: &str) {
        remove_store_file_logged(&self.paths.config, &self.log);
        remove_store_file_logged(&self.paths.host_key, &self.log);
        self.store_config = None;
        self.host_key = None;
        self.store_state = LogonStoreState::Absent;
        self.log.audit(LogonServiceAuditEvent::LogonAccessDisabled { why: why.to_string() });
    }

    fn restore_sas_policy_if_left_behind(&mut self) {
        let path = self.paths.sas_policy.clone();
        let original = match read_checked_logon_store_file(&path, small_state_file_check) {
            Ok(None) => return,
            Ok(Some(bytes)) => parse_logon_sas_policy_file(&bytes),
            Err(error) => Err(error.to_string()),
        };
        // 정책 값을 되돌린 뒤에만 기록을 지운다 — 실패하면 다음 시작에 다시 시도한다(검토 L1)
        match original.and_then(|original| SasPolicyKey::open().and_then(|key| key.write(original)).map(|()| original)) {
            Ok(original) => {
                self.log.line(&format!("SoftwareSASGeneration restored to {original:?} from {}", path.display()));
                remove_store_file_logged(&path, &self.log);
            }
            Err(error) => self.log.line(&format!("SoftwareSASGeneration was not restored from {}: {error}", path.display())),
        }
    }

    // ---- 임대 ----

    fn handle_lease_request(&mut self, request: LogonLeaseRequest, reply: Sender<LogonLeaseReply>) {
        let immediate = match request {
            LogonLeaseRequest::Acquire { endpoint_id, logon_peers, relay_urls_hash } => {
                if let Some(config) = self.store_config.clone() {
                    let snapshot = LogonAcquireSnapshot { endpoint_id, logon_peers, relay_urls_hash };
                    match reconcile_logon_copy_with_snapshot(&config.endpoint_id, &logon_relay_urls_hash(&config.relay_urls), &config.peers, &snapshot) {
                        LogonCopyReconcileOutcome::DisableAndDeleteCopy => self.delete_logon_copy("the user's host key changed"),
                        LogonCopyReconcileOutcome::Reconciled { kept_peers, removed_viewer_ids, relay_mismatch } => {
                            self.keep_logon_peers(kept_peers, removed_viewer_ids);
                            if relay_mismatch && !self.relay_mismatch {
                                self.log.line("relay URLs of the logon copy differ from the user's settings — not receiving until the copy is re-applied");
                            }
                            self.relay_mismatch |= relay_mismatch;
                        }
                    }
                }
                // 답(`Granted`)은 판정이 받기를 멈춘 뒤 `GrantLease` 가 보낸다
                self.pending_lease_reply = Some(reply);
                self.lease = LogonLeaseState::Requested;
                return;
            }
            LogonLeaseRequest::Status => {
                let config = self.store_config.as_ref().filter(|_| self.store_state == LogonStoreState::Ready);
                LogonLeaseReply::Status {
                    endpoint_id: config.map(|config| config.endpoint_id.clone()),
                    relay_urls_hash: config.map(|config| logon_relay_urls_hash(&config.relay_urls)),
                    logon_peers: config.map(|config| config.peers.iter().map(|record| record.peer.viewer_id.clone()).collect()).unwrap_or_default(),
                    app_version: self.app_version.clone(),
                    receiving: self.net.is_some(),
                }
            }
            LogonLeaseRequest::RevokePeer { viewer_id } => {
                if let Some(config) = self.store_config.clone() {
                    let outcome = apply_logon_revoke_requests(&config.peers, &[LogonRevokeRequest::RevokePeer { viewer_id }]);
                    self.apply_logon_revoke_outcome(outcome, "lease pipe");
                }
                LogonLeaseReply::Applied
            }
            LogonLeaseRequest::Disable => {
                if self.store_config.is_some() {
                    self.delete_logon_copy("lease pipe: disable");
                }
                LogonLeaseReply::Applied
            }
            LogonLeaseRequest::SessionEnding => {
                match self.lease_client_session {
                    Some(session) => {
                        self.ending_console = Some(LogonEndingConsole { session, until_ms: self.now_ms() + LOGON_AGENT_HOLD_MAX_MS });
                        self.log.line(&format!("session {session} is ending (its owner app said so) — it is received even while its owner is still unlocked, and agents for it are held until the console moves on, for up to {LOGON_AGENT_HOLD_MAX_MS} ms"));
                    }
                    None => self.log.line("the lease client said its session is ending, but its session number is unknown — agents are not held"),
                }
                LogonLeaseReply::Applied
            }
        };
        if reply.send(immediate).is_err() {
            self.log.line("lease client left before its reply");
        }
    }

    // ---- net ----

    fn write_to_net(&mut self, frame: Result<Vec<u8>, gpv_remote_core::local_frame::LocalFrameError>) {
        let Some(net) = self.net.as_mut() else { return };
        let written = frame.map_err(|e| io::Error::other(e.to_string())).and_then(|frame| net.stdin.write_all(&frame));
        if let Err(error) = written {
            // net 이 이미 끝나는 중이면 stdin 이 닫혔다 — 종료는 stdout 읽기가 알린다
            self.log.line(&format!("net (pid {}) stdin: {error}", net.process_id));
        }
    }

    fn start_logon_net(&mut self) {
        if self.net.is_some() || self.stopping {
            return;
        }
        // 회수 대기열이 방금 사본을 지웠을 수 있다(`ApplyRevokeQueue` 가 앞에 온다)
        let (Some(config), Some(host_key), LogonStoreState::Ready) = (self.store_config.clone(), self.host_key.clone(), self.store_state) else { return };
        if !self.net_restarts.start_allowed(self.now_ms()) {
            return;
        }
        let net_exe = self.exe_dir.join(LOGON_NET_EXE_FILE_NAME);
        let spawned = match spawn_logon_net(&net_exe, &self.system32, LOGON_NET_PROCESS_SDDL, &self.job) {
            Ok(spawned) => spawned,
            Err(error) => {
                self.log.line(&format!("net {} could not start: {error}", net_exe.display()));
                let now = self.now_ms();
                self.net_restarts.note_exit(0, now);
                return;
            }
        };
        let process_id = spawned.process_id;
        pump_child_stderr(spawned.stderr, format!("net {process_id}"), Arc::clone(&self.log));
        let (app_version, events) = (self.app_version.clone(), self.events_tx.clone());
        let stdout = spawned.stdout;
        std::thread::spawn(move || read_logon_net_stdout(stdout, &app_version, process_id, &events));
        // SAFETY: 이 런타임이 쥔 이벤트 핸들 — 새 net 의 세션은 아직 인계되지 않았다.
        unsafe { ResetEvent(self.handed_over_event.as_raw_handle()) };
        self.net = Some(LogonRunningNet { process: spawned.process, process_id, stdin: spawned.stdin, started_at: Instant::now(), agent_launches: LogonAgentLaunchLimiter::default(), next_request_id: 1 });
        self.viewer_session_active = false;
        self.logon_agent_session = None;
        self.held_agent_request = None;
        self.last_bye_reason = None;
        let version = encode_local_version_frame(&self.app_version).map_err(|e| e.to_string());
        let bootstrap = LogonServiceToNetMessage::LogonBootstrap { host_secret_key: Redacted::new(host_key), relay_urls: config.relay_urls.clone(), peers: config.peers.clone() };
        match version {
            Ok(frame) => {
                if let Some(net) = self.net.as_mut() {
                    if let Err(error) = net.stdin.write_all(&frame) {
                        self.log.line(&format!("net (pid {process_id}) did not take the Version frame: {error}"));
                    }
                }
            }
            Err(error) => self.log.line(&format!("Version frame: {error}")),
        }
        self.write_to_net(encode_local_json_frame(&bootstrap));
        if let Some(console_session) = self.phase_console_session() {
            self.log.audit(LogonServiceAuditEvent::ReceivingStarted { console_session });
        }
    }

    fn stop_logon_net(&mut self) {
        let Some(net) = self.net.take() else { return };
        // `LogonStopReceiving` 을 방금 보냈으면 net 이 Bye 를 보내고 스스로 끝나기를 stdin 을 연 채 먼저 기다린다 — 바로 닫으면 링크 닫힘이
        // Bye 보다 먼저 처리될 수 있다. 그다음 stdin EOF(= GUI 자리의 서비스가 떠났다)로 끝내고, 그래도 남으면 끝낸다
        let process = net.process.as_raw_handle();
        // SAFETY: 이 런타임이 쥔 프로세스 핸들.
        let bye_sent = self.last_bye_reason.is_some();
        let ended_after_bye = bye_sent && unsafe { WaitForSingleObject(process, LOGON_NET_STOP_WAIT_MS) } == WAIT_OBJECT_0;
        drop(net.stdin);
        // 두 기다림의 합이 임대 양보 기한(8초, §4.4) 안에 들게
        let eof_wait_ms = if bye_sent { LOGON_NET_EOF_WAIT_AFTER_BYE_MS } else { LOGON_NET_STOP_WAIT_MS };
        // SAFETY: 같은 핸들.
        if !ended_after_bye && unsafe { WaitForSingleObject(process, eof_wait_ms) } != WAIT_OBJECT_0 {
            self.log.line(&format!("net (pid {}) did not end after Bye/EOF — terminating it", net.process_id));
            // SAFETY: 같은 핸들. 실패하면 잡이 서비스 종료 때 거둔다.
            if unsafe { TerminateProcess(net.process.as_raw_handle(), 1) } == 0 {
                self.log.line(&format!("net (pid {}) could not be terminated: {}", net.process_id, io::Error::last_os_error()));
            }
        }
        let lived = net.started_at.elapsed().as_millis() as u64;
        let now = self.now_ms();
        self.net_restarts.note_exit(lived, now);
        self.viewer_session_active = false;
        self.logon_agent_session = None;
        self.held_agent_request = None;
        let reason = self.last_bye_reason.take().map(|reason| match reason {
            LogonServiceByeReason::HostHandover => "hostHandover",
            LogonServiceByeReason::ConsoleUserChanged => "consoleUserChanged",
            LogonServiceByeReason::HostDisabled => "hostDisabled",
            LogonServiceByeReason::HostShutdown => "hostShutdown",
        });
        self.log.audit(LogonServiceAuditEvent::ReceivingStopped { reason });
    }

    fn handle_net_to_gui(&mut self, message: HostNetToGuiMessage) {
        match message {
            HostNetToGuiMessage::SessionChanged { session } => self.set_viewer_session_active(session.is_some()),
            HostNetToGuiMessage::StatusChanged { status } => self.set_viewer_session_active(status.session.is_some()),
            // 허용 기기만 든 구성에 auto_approve 라 승인 요청은 오면 안 된다 — 오면 바로 거절한다(§4.1 4)
            HostNetToGuiMessage::ApprovalChanged { request: Some(request) } => {
                self.log.line(&format!("net asked to approve {} ({}) — rejecting", request.name, request.viewer_id));
                let Some(net) = self.net.as_mut() else { return };
                let id = net.next_request_id;
                net.next_request_id += 1;
                let decision = GuiToHostNetMessage { id, request: HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::Reject, remember: false } };
                self.write_to_net(encode_local_json_frame(&decision));
            }
            HostNetToGuiMessage::ApprovalChanged { request: None } | HostNetToGuiMessage::Response { .. } | HostNetToGuiMessage::Unknown => {}
        }
    }

    fn set_viewer_session_active(&mut self, active: bool) {
        // 새 세션의 도우미는 세션이 선 뒤에 뜬다(net 이 세션 시작에서 청한다) — 지난 세션의 도우미 세션을 들고 가지 않는다
        if active && !self.viewer_session_active {
            self.logon_agent_session = None;
        }
        if !active {
            // 쥐고 있던 요청의 세션이 끝났다(뷰어가 떠났다) — net 은 그 답을 더 기다리지 않는다
            self.held_agent_request = None;
        }
        self.viewer_session_active = active;
    }

    fn handle_net_to_service(&mut self, message: LogonNetToServiceMessage) {
        match message {
            LogonNetToServiceMessage::LogonAuditLine { entry } => self.log.net_audit(&entry),
            LogonNetToServiceMessage::LogonLaunchAgent { number } => {
                let launch_console = self.phase_console_session();
                if !self.logon_agent_may_start_now() || logon_agent_launch_waits(launch_console, self.ending_console, self.now_ms()) {
                    // 답을 미룬다 — 주 루프가 판정마다 다시 본다(`launch_held_logon_child`). 실기에서 쥔 시간을 이 줄과 "held agent" 줄의 차로 잰다
                    self.log.line(&format!("agent {number} is held: console session {launch_console:?} is ending or changing"));
                    if let Some(previous) = self.held_agent_request.replace(number) {
                        self.log.line(&format!("agent {previous} was still held when agent {number} was asked for"));
                    }
                } else {
                    self.answer_logon_agent_request(number);
                }
            }
        }
    }

    /// 마지막 판정이 본 콘솔이 도우미가 떠도 되는 화면인가([`logon_held_agent_may_start`]). 아직 판정한 적이 없으면 띄우지 않는다.
    fn logon_agent_may_start_now(&self) -> bool {
        self.last_console_judgement.is_some_and(|(_, console_user)| logon_held_agent_may_start(self.phase, console_user))
    }

    fn answer_logon_agent_request(&mut self, number: u32) {
        let pipe = self.prepare_logon_child(number);
        self.write_to_net(encode_local_json_frame(&LogonServiceToNetMessage::LogonAgentPipe { number, pipe }));
    }

    /// 쥐고 있던 도우미 요청을 띄울 수 있게 됐으면(새 콘솔이 섰다 · 기한이 지났다) 띄운다. 판정 뒤에 부른다 — 판정이 콘솔 번호 바뀜을 먼저
    /// 받아들여야 새 번호에 띄운다.
    fn launch_held_logon_child(&mut self) {
        let Some(number) = self.held_agent_request else { return };
        let launch_console = self.phase_console_session();
        if !self.logon_agent_may_start_now() || logon_agent_launch_waits(launch_console, self.ending_console, self.now_ms()) {
            return;
        }
        self.held_agent_request = None;
        self.log.line(&format!("held agent {number} starts on console session {launch_console:?}"));
        self.answer_logon_agent_request(number);
    }

    /// 도우미 파이프를 만들고 연결 대기 · 기동은 뒤 스레드에 맡긴다(§4.1 ②ⓑ~ⓕ). 돌려주는 것 = net 에 답할 파이프 이름.
    fn prepare_logon_child(&mut self, number: u32) -> Option<String> {
        let now = self.now_ms();
        let Some(console_session) = self.phase_console_session() else {
            self.log.audit(LogonServiceAuditEvent::AgentLaunchFailed { number, error: "console session is unknown".into() });
            return None;
        };
        let net = self.net.as_mut()?;
        if !net.agent_launches.try_launch(now) {
            self.log.audit(LogonServiceAuditEvent::AgentLaunchFailed { number, error: "agent launch limit reached".into() });
            return None;
        }
        let net_process_id = net.process_id;
        let name = logon_agent_pipe_name(std::process::id(), number);
        let names = logon_agent_pipe_names(&name);
        let handles = (|| {
            Ok::<_, io::Error>((
                [create_logon_pipe_server(&names.to_agent, LOGON_AGENT_PIPE_SDDL)?, create_logon_pipe_server(&names.from_agent, LOGON_AGENT_PIPE_SDDL)?],
                self.owner_confirmed_event.try_clone()?,
                self.handed_over_event.try_clone()?,
                self.sas_request_event.try_clone()?,
                crate::capture_supervisor::create_kill_on_close_job().map_err(|e| io::Error::new(e.kind(), format!("logon child job: {e}")))?,
            ))
        })();
        let (pipes, owner_event, handed_event, sas_event, job) = match handles {
            Ok(handles) => handles,
            Err(error) => {
                self.log.audit(LogonServiceAuditEvent::AgentLaunchFailed { number, error: error.to_string() });
                return None;
            }
        };
        let (own_exe, system32, events) = (self.own_exe.clone(), self.system32.clone(), self.events_tx.clone());
        std::thread::spawn(move || {
            let event = match connect_and_spawn_logon_child(&names, pipes, net_process_id, &own_exe, &system32, console_session, [&owner_event, &handed_event, &sas_event], &job) {
                Ok((process, process_id, stderr)) => LogonServiceEvent::AgentStarted { number, process, process_id, console_session, stderr, job },
                Err(error) => LogonServiceEvent::AgentFailed { number, error: error.to_string() },
            };
            let _loop_gone = events.send(event);
        });
        Some(name)
    }

    fn stop_logon_child(&mut self) {
        let Some(child) = self.child.take() else { return };
        // 도우미의 stdin 은 net 이 쥔 파이프의 반대쪽이다 — net 이 끝나면 EOF 로 정리를 시작한다. 정리를 기다린 뒤 남으면 끝낸다
        // SAFETY: 이 런타임이 쥔 프로세스 핸들.
        if unsafe { WaitForSingleObject(child.process.as_raw_handle(), LOGON_CHILD_STOP_WAIT_MS) } != WAIT_OBJECT_0 {
            self.log.line(&format!("logon-child {} did not end within {LOGON_CHILD_STOP_WAIT_MS} ms — terminating it", child.process_id));
            // SAFETY: 같은 핸들. 실패해도 잡이 서비스와 같이 거둔다.
            unsafe { TerminateProcess(child.process.as_raw_handle(), 1) };
        }
    }
}

/// handover.json · sas-policy.json — 서비스가 쓴 작은 파일. 저장소 파일과 같은 규칙(리파스 · 일반 파일 · 링크 1개) + 4KiB.
fn small_state_file_check(observed: &LogonStoreFileObservation) -> Result<(), String> {
    if observed.is_reparse_point || !observed.is_regular_file || observed.hard_link_count != 1 || observed.size_bytes > LOGON_SMALL_STATE_FILE_MAX_BYTES {
        return Err(format!("{observed:?}"));
    }
    Ok(())
}

fn remove_store_file_logged(path: &Path, log: &LogonServiceLog) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => log.line(&format!("{} could not be removed: {error}", path.display())),
    }
}

/// net 이 이름을 받고 두 파이프(방향마다 하나 — 동기 핸들 하나를 stdin · stdout 으로 같이 쓰면 읽기 대기가 쓰기를 멈춘다)에 붙기를 기다린다 —
/// 붙은 클라이언트가 둘 다 자기 net 자식이어야 한다(§4.1 ②ⓔ, LS 에 연결을 열어 준 대가). 그다음 서버 쪽 핸들을 도우미 stdin · stdout 으로
/// 물려 콘솔 세션에 띄운다. 서비스의 핸들 사본은 이 함수가 끝나며 닫힌다.
#[allow(clippy::too_many_arguments)]
fn connect_and_spawn_logon_child(
    names: &LogonAgentPipeNames,
    pipes: [OwnedHandle; 2],
    net_process_id: u32,
    own_exe: &Path,
    system32: &Path,
    console_session: u32,
    events: [&OwnedHandle; 3],
    job: &OwnedHandle,
) -> io::Result<(OwnedHandle, u32, File)> {
    let deadline = Instant::now() + LOGON_AGENT_PIPE_CONNECT_TIMEOUT;
    for (pipe, name) in pipes.iter().zip([&names.to_agent, &names.from_agent]) {
        wait_for_net_on_logon_agent_pipe(name, pipe, net_process_id, deadline)?;
    }
    spawn_logon_child(own_exe, system32, console_session, [&pipes[0], &pipes[1]], events, job)
}

fn wait_for_net_on_logon_agent_pipe(name: &str, pipe: &OwnedHandle, net_process_id: u32, deadline: Instant) -> io::Result<()> {
    let raw = pipe.as_raw_handle() as usize;
    let (connected_tx, connected_rx) = mpsc::channel();
    let waiter_name = name.to_string();
    let waiter = std::thread::spawn(move || {
        let _caller_gone = connected_tx.send(wait_for_logon_pipe_client(raw as windows_sys::Win32::Foundation::HANDLE, &waiter_name));
    });
    let connected = match connected_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result,
        Err(_) => {
            // 기다리는 ConnectNamedPipe 를 풀어 준다 — 서비스 자신이 붙으니 아래 PID 대조가 실패로 끝낸다
            poke_logon_pipe(name);
            connected_rx.recv().map_err(|_| io::Error::other(format!("{name}: client wait ended without a result")))?
        }
    };
    if waiter.join().is_err() {
        return Err(io::Error::other(format!("{name}: client wait panicked")));
    }
    let client = connected?;
    if client != net_process_id {
        if let Err(error) = disconnect_logon_pipe_client(pipe.as_raw_handle(), name) {
            return Err(io::Error::other(format!("{name}: client pid {client} is not net {net_process_id} (and {error})")));
        }
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{name}: client pid {client} is not net {net_process_id} (or nobody connected within {LOGON_AGENT_PIPE_CONNECT_TIMEOUT:?})")));
    }
    Ok(())
}

fn read_logon_net_stdout(mut stdout: File, app_version: &str, process_id: u32, events: &Sender<LogonServiceEvent>) {
    let why = (|| -> io::Result<String> {
        let Some(first) = read_logon_json_frame(&mut stdout, LOGON_NET_FRAME_MAX_BYTES)? else { return Ok("stdout closed before Version".into()) };
        // 같은 exe 묶음이라 판이 다르면 섞인 설치다 — 그 net 은 쓰지 않는다(§4.7)
        check_local_version(&first, app_version).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        while let Some(body) = read_logon_json_frame(&mut stdout, LOGON_NET_FRAME_MAX_BYTES)? {
            // 서비스 메시지를 먼저 본다 — GUI 계약 독자는 그것을 `Unknown` 으로 삼킨다
            let event = match decode_local_json_body::<LogonNetToServiceMessage>(&body) {
                Ok(message) => LogonServiceEvent::NetToService(message),
                Err(_) => LogonServiceEvent::NetToGui(decode_local_json_body::<HostNetToGuiMessage>(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?),
            };
            if events.send(event).is_err() {
                return Ok("service loop ended".into());
            }
        }
        Ok("stdout closed".into())
    })();
    let why = why.unwrap_or_else(|error| error.to_string());
    let _loop_gone = events.send(LogonServiceEvent::NetExited { process_id, why });
}

/// 도우미의 SAS 청함(수동 리셋 이벤트)을 주 루프의 사건으로 바꾼다. 서비스가 끝날 때까지 돈다.
fn watch_sas_request_event(event: OwnedHandle, events: Sender<LogonServiceEvent>, log: Arc<LogonServiceLog>) {
    std::thread::spawn(move || loop {
        // SAFETY: 이 스레드가 쥔 이벤트 핸들(복제본).
        if unsafe { WaitForSingleObject(event.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
            log.line(&format!("sas-request event wait failed, so Ctrl+Alt+Del from the viewer no longer works: {}", io::Error::last_os_error()));
            return;
        }
        // 끈 뒤에 알린다 — 그 사이 켜진 청함은 이 한 번에 합쳐진다(어차피 1초에 한 번만 부른다). 끄지 못하면 이 루프가 헛돈다
        // SAFETY: 같은 핸들.
        if unsafe { ResetEvent(event.as_raw_handle()) } == 0 {
            log.line(&format!("sas-request event could not be reset, so Ctrl+Alt+Del from the viewer no longer works: {}", io::Error::last_os_error()));
            return;
        }
        if events.send(LogonServiceEvent::SecureAttentionRequested).is_err() {
            return;
        }
    });
}

/// 툴바 [Ctrl+Alt+Del] — 이 서비스(LocalSystem · 세션 0)가 `SendSAS` 를 직접 부른다. 도우미는 서비스의 kill-on-close 잡 안이라 세션 0 자식
/// (`--input-relay-sas`)을 띄우면 `Access is denied`(0.95.14 Server 2022 실기 — 잡 안의 프로세스는 다른 세션에 자식을 만들지 못한다), 콘솔
/// 세션 SYSTEM 의 SendSAS 는 무시된다(D-7 8). 정책 값을 되돌리기 전에 서비스가 죽으면 `SoftwareSASGeneration` 이 열린 채 남는다 — 원래 값을
/// `sas-policy.json` 에 먼저 적어 두면 다음 시작에 되돌린다(검토 L1).
fn raise_logon_secure_attention_in_service(record: &Path, log: &LogonServiceLog) {
    // 앞의 SAS 가 남긴 기록이 있으면 그 값이 진짜 원래 값이다 — 덮지도 지우지도 않는다
    let recorded_now = std::fs::symlink_metadata(record).is_err()
        && match SasPolicyKey::open().and_then(|key| key.read()).and_then(|original| replace_logon_store_file(record, &encode_logon_sas_policy_file(original)).map_err(|e| e.to_string())) {
            Ok(()) => true,
            Err(problem) => {
                // 기록 없이도 낸다 — 남는 위험은 정책을 되돌리기 전에 서비스가 죽는 경우뿐이다
                log.line(&format!("the SoftwareSASGeneration policy was not recorded before Ctrl+Alt+Del: {problem}"));
                false
            }
        };
    match raise_secure_attention_sequence() {
        Ok(detail) => {
            log.line(&format!("Ctrl+Alt+Del: SendSAS was called by the logon service ({detail})"));
            if recorded_now {
                remove_store_file_logged(record, log);
            }
        }
        // 기록은 남긴다 — 정책을 되돌렸는지 모른다. 원래 값으로 되돌리는 것은 같은 값이면 아무 일도 아니다
        Err((_exit_code, problem)) => log.line(&format!("Ctrl+Alt+Del was not raised: {problem}")),
    }
}

/// 자식의 stderr 를 줄 단위로 서비스 로그에 옮긴다 — 실기에서 net · 도우미가 왜 끝났는지 보려고. 자식이 끝나 파이프가 닫히면 끝난다.
fn pump_child_stderr(stderr: File, label: String, log: Arc<LogonServiceLog>) {
    std::thread::spawn(move || {
        for line in io::BufReader::new(stderr).split(b'\n') {
            let Ok(line) = line else { break };
            let text = String::from_utf8_lossy(&line[..line.len().min(LOGON_CHILD_STDERR_LINE_MAX)]).trim_end().to_string();
            log.line(&format!("{label}: {text}"));
        }
    });
}

/// 임대 파이프 서버(§4.4). 연결 하나 = 임대 하나 — 인스턴스가 1개라 다른 클라이언트는 그동안 붙지 못한다. 요청 · 답이 엄격히 번갈아
/// 오므로(GUI 는 답을 받고 다음 요청을 보낸다) 동기 핸들 하나로 읽고 쓴다.
fn serve_logon_lease_pipe(pipe: OwnedHandle, app_version: String, events: Sender<LogonServiceEvent>, log: Arc<LogonServiceLog>) {
    let raw = pipe.as_raw_handle();
    loop {
        if let Err(error) = wait_for_logon_pipe_client(raw, LOGON_LEASE_PIPE_NAME) {
            log.line(&format!("lease pipe: {error}"));
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let mut io = LogonPipeIo(raw);
        let served = serve_logon_lease_client(&mut io, &app_version, &events);
        if let Err(error) = served {
            log.line(&format!("lease client: {error}"));
        }
        if events.send(LogonServiceEvent::LeaseDisconnected).is_err() {
            return;
        }
        if let Err(error) = disconnect_logon_pipe_client(raw, LOGON_LEASE_PIPE_NAME) {
            log.line(&format!("lease pipe: {error}"));
        }
    }
}

fn serve_logon_lease_client(io: &mut LogonPipeIo, app_version: &str, events: &Sender<LogonServiceEvent>) -> io::Result<()> {
    let invalid = |e: gpv_remote_core::local_frame::LocalFrameError| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
    io.write_all(&encode_local_version_frame(app_version).map_err(invalid)?)?;
    let Some(first) = read_logon_json_frame(io, LOGON_LEASE_FRAME_MAX_BYTES)? else { return Ok(()) };
    check_local_version(&first, app_version).map_err(invalid)?;
    let client_session = logon_pipe_client_session(io.0, LOGON_LEASE_PIPE_NAME).map_err(|error| error.to_string());
    if events.send(LogonServiceEvent::LeaseConnected { client_session }).is_err() {
        return Ok(());
    }
    while let Some(body) = read_logon_json_frame(io, LOGON_LEASE_FRAME_MAX_BYTES)? {
        let request: LogonLeaseRequest = decode_local_json_body(&body).map_err(invalid)?;
        let (reply_tx, reply_rx) = mpsc::channel();
        if events.send(LogonServiceEvent::LeaseRequest { request, reply: reply_tx }).is_err() {
            return Ok(());
        }
        // 주 루프가 답 없이 놓으면(연결이 끊긴 것으로 본 경우) 이 연결을 끝낸다
        let Ok(reply) = reply_rx.recv() else { return Ok(()) };
        io.write_all(&encode_local_json_frame(&reply).map_err(invalid)?)?;
    }
    Ok(())
}
