//! `gitpervisor-remote-agent --logon-child`(DOCS/remote-logon-screen-design.md §4.1 ② · §4.2 · §4.5 · §8.2 P5) — 로그온 화면 서비스가 콘솔
//! 세션에 SYSTEM 으로 띄운 도우미. 세션 루프는 `--child` 와 같다(`serve_net_link`). 다른 것:
//!
//! - stdin · stdout = 서비스가 만든 두 도우미 파이프(방향마다 하나, core `logon_agent_pipe_names`)의 서버 쪽 핸들(net 이 클라이언트). 핸들이
//!   둘이라 stdin 을 블로킹으로 읽어도 다른 스레드의 stdout 쓰기가 멈추지 않는다(동기 핸들 하나면 파일 객체 잠금이 줄 세운다 — `RelayPipeShared`).
//! - Winlogon 한정(§4.2): 기본 데스크톱은 서비스의 주인 확인 이벤트가 켜진 뒤에만 — 세션 가드의 `LogonChildGate` 가 입력을 버리고 뷰어에
//!   `handingOver` 를 알리며, 캡쳐 감독은 `start_logon_capture_child` 로 판정한 데스크톱에만 캡쳐 자식을 띄운다.
//! - 캡쳐 자식은 중계 없이 이 SYSTEM 프로세스가 입력 데스크톱에 직접 띄운다(검토 I5). 주입은 입력 데스크톱을 따라간다(P0 6).
//! - SAS 는 세션 0 자식(`raise_secure_attention_in_session_zero` — 콘솔 세션 SYSTEM 의 SendSAS 는 무시된다, D-7 8).
//! - 잠금 규칙은 인계 성공만 예외(`logon_child_locks_at_session_end`). 클립보드 · 해상도 바꾸기는 하지 않는다.
//!
//! 이 프로세스와 캡쳐 손자는 서비스의 kill-on-close 잡 안이다(P0 3) — 서비스가 죽으면 같이 죽는다. 정상 끝은 stdin EOF → 세션 정리.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Instant;

use gpv_remote_core::logon_store_config::logon_store_paths;
use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_FAILED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};
use windows_sys::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

use crate::desktop_backend::{DesktopBackend, WindowsDesktop};
use crate::input_relay_windows::{
    input_desktop_name_if_known, pipe_server_is_this_agent, raise_secure_attention_in_session_zero, secure_attention_is_due, start_capture_child_as_system_on, this_process_runs_as_system,
    this_process_session_id, RelayedCaptureChild, SasPolicyKey,
};
use crate::logon_child::{logon_child_desktop_reach, logon_child_start_refusal, LogonChildDesktopReach, LogonChildGate, LogonChildStartFacts};
use crate::logon_service_plan::{encode_logon_sas_policy_file, parse_logon_child_args, wts_session_flags_locked};
use crate::{post_panics_to_agent_loop, serve_net_link, NetFrameWriter, NetInputBacklog, AGENT_EXIT_BAD_ARGS, AGENT_EXIT_STARTUP_FAILED};

/// 시작 조건(`logon_child_start_refusal`)에 걸렸다 — 도우미 · 서비스의 다른 종료 코드(0 · 2~7 · 40~65 · 70~74 · 101)와 겹치지 않는 자리.
pub(crate) const LOGON_CHILD_EXIT_START_REFUSED: i32 = 75;

/// 서비스가 물려준 두 수동 리셋 이벤트(서비스 → 도우미 한 방향 — net 을 거치지 않아 net 이 뚫려도 위조하지 못한다). 설정된 것 = 이 프로세스가
/// `--logon-child` 다 — 캡쳐 감독(다른 스레드)이 이것으로 직접 SYSTEM 경로를 고른다.
struct LogonChildEvents {
    owner_confirmed: OwnedHandle,
    handed_over: OwnedHandle,
}

static LOGON_CHILD_EVENTS: OnceLock<LogonChildEvents> = OnceLock::new();

/// 이 프로세스가 `--logon-child` 다 — 캡쳐 자식은 중계 없이 이 프로세스가 SYSTEM 으로 직접 띄운다.
pub(crate) fn logon_child_captures_directly() -> bool {
    LOGON_CHILD_EVENTS.get().is_some()
}

/// 못 읽으면(WAIT_FAILED) 꺼진 것으로 본다 — 주인 확인은 안 됨, 인계는 실패(잠근다) 쪽이다.
fn event_is_set(event: &OwnedHandle) -> bool {
    // SAFETY: 이 프로세스가 쥔 이벤트 핸들 — 기다리지 않고 상태만 본다.
    unsafe { WaitForSingleObject(event.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

fn owner_confirmed_now() -> bool {
    LOGON_CHILD_EVENTS.get().is_some_and(|events| event_is_set(&events.owner_confirmed))
}

fn logon_child_desktop_reach_now() -> LogonChildDesktopReach {
    logon_child_desktop_reach(input_desktop_name_if_known().as_deref(), owner_confirmed_now())
}

/// 캡쳐 감독의 직접 SYSTEM 경로. 판정한 데스크톱 이름 그대로 띄운다 — Winlogon 에 띄운 캡쳐는 입력이 Default 로 넘어가면 프레임을 내지 못하고
/// 끝난다(`system_capture_desktop_was_left` · ACCESS_LOST). Err = 지금은 띄우지 않는다(보류 · 실패) — 감독이 잠시 뒤 다시 본다.
pub(crate) fn start_logon_capture_child(args: &[String]) -> Result<RelayedCaptureChild, String> {
    let desktop = input_desktop_name_if_known();
    match logon_child_desktop_reach(desktop.as_deref(), owner_confirmed_now()) {
        LogonChildDesktopReach::HeldForOwner => Err(format!("the input desktop {desktop:?} belongs to a user the logon service has not confirmed as the owner")),
        LogonChildDesktopReach::Allowed => start_capture_child_as_system_on(desktop.as_deref(), args),
    }
}

/// 이 세션에 로그온한 사용자가 있고 잠기지 않았다. 못 재면 참 — 사용자 없는 로그온 화면에서 `LockWorkStation` 은 할 일이 없을 뿐이고, 풀린
/// 데스크톱을 두고 가는 쪽이 더 나쁘다.
fn this_session_has_an_unlocked_user() -> bool {
    let (mut buffer, mut bytes) = (std::ptr::null_mut(), 0u32);
    // SAFETY: 성공하면 WTSINFOEXW 하나를 담은 버퍼를 준다 — 크기를 보고 읽은 뒤 WTSFreeMemory 로 한 번 놓는다.
    unsafe {
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut bytes) == 0 {
            agent_log!("whether a user is logged on to this session could not be read ({}); locking at the end to be safe", io::Error::last_os_error());
            return true;
        }
        let info = &*(buffer as *const WTSINFOEXW);
        let unlocked_user = if bytes as usize >= std::mem::size_of::<WTSINFOEXW>() && info.Level == 1 {
            let level1 = &info.Data.WTSInfoExLevel1;
            level1.UserName[0] != 0 && !wts_session_flags_locked(level1.SessionFlags)
        } else {
            true
        };
        WTSFreeMemory(buffer.cast());
        unlocked_user
    }
}

static LAST_LOGON_SECURE_ATTENTION: Mutex<Option<Instant>> = Mutex::new(None);

/// 툴바 [Ctrl+Alt+Del]. 세션 0 자식이 끝나기를(최대 5초) 주 루프가 기다리지 않게 따로 돈다. 그 자식이 정책 값을 되돌리기 전에 죽으면
/// `SoftwareSASGeneration` 이 열린 채 남는다 — 원래 값을 `sas-policy.json` 에 먼저 적어 두면 서비스가 다음 시작에 되돌린다(검토 L1).
pub(crate) fn raise_logon_secure_attention() {
    {
        let mut last = LAST_LOGON_SECURE_ATTENTION.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if !secure_attention_is_due(*last, now) {
            agent_log!("a Ctrl+Alt+Del request came within a second of the previous one and was ignored");
            return;
        }
        *last = Some(now);
    }
    let spawned = std::thread::Builder::new().name("gpv-logon-sas".into()).spawn(|| {
        let recorded = record_sas_policy_before_secure_attention();
        let path = match &recorded {
            Ok(path) => path.clone(),
            Err(problem) => {
                // 기록 없이도 낸다 — 남는 위험은 자식이 정책을 되돌리기 전에 죽는 경우뿐이다
                agent_log!("the SoftwareSASGeneration policy was not recorded before Ctrl+Alt+Del: {problem}");
                None
            }
        };
        match raise_secure_attention_in_session_zero() {
            Ok(detail) => {
                agent_log!("Ctrl+Alt+Del: SendSAS was called ({detail})");
                if let Some(path) = path {
                    remove_sas_policy_record(&path);
                }
            }
            // 기록은 남긴다 — 정책을 되돌렸는지 모른다. 원래 값으로 되돌리는 것은 같은 값이면 아무 일도 아니다
            Err(problem) => agent_log!("Ctrl+Alt+Del was not raised: {problem}"),
        }
    });
    if let Err(error) = spawned {
        agent_log!("Ctrl+Alt+Del was not raised: its thread did not start: {error}");
    }
}

/// Ok(Some(경로)) = 이번에 적었다(성공하면 지운다). Ok(None) = 앞의 SAS 가 남긴 기록이 이미 있다 — 그 값이 진짜 원래 값이라 덮지도 지우지도 않는다.
fn record_sas_policy_before_secure_attention() -> Result<Option<std::path::PathBuf>, String> {
    // 서비스 환경(SYSTEM)을 물려받았다 — 서비스가 읽는 저장소와 같은 곳이다
    let program_data = std::env::var_os("ProgramData").ok_or("ProgramData is not set")?;
    let path = logon_store_paths(Path::new(&program_data)).sas_policy;
    if std::fs::symlink_metadata(&path).is_ok() {
        return Ok(None);
    }
    let original = SasPolicyKey::open()?.read()?;
    crate::logon_service_win32::replace_logon_store_file(&path, &encode_logon_sas_policy_file(original)).map_err(|error| error.to_string())?;
    Ok(Some(path))
}

fn remove_sas_policy_record(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            agent_log!("{} could not be removed after Ctrl+Alt+Del: {error}", path.display());
        }
    }
}

/// 핸들 값이 기다릴 수 있는 객체인가(이벤트 인자의 모양 검사 — 인자는 서비스가 준다).
fn handle_is_waitable(handle: usize) -> bool {
    // SAFETY: 상태만 본다 — 잘못된 값이면 WAIT_FAILED 를 줄 뿐이다.
    handle != 0 && unsafe { WaitForSingleObject(handle as HANDLE, 0) } != WAIT_FAILED
}

/// `--logon-child --owner-confirmed-event <핸들> --handed-over-event <핸들>`.
pub(crate) fn run_logon_child_mode(app_version: &str, args: &[String]) -> i32 {
    let Some(handles) = parse_logon_child_args(args) else {
        agent_log!("{} takes exactly {} <handle> {} <handle>", args[0], gpv_remote_core::local_frame::AGENT_LOGON_CHILD_OWNER_CONFIRMED_EVENT_ARG, gpv_remote_core::local_frame::AGENT_LOGON_CHILD_HANDED_OVER_EVENT_ARG);
        return AGENT_EXIT_BAD_ARGS;
    };
    let (pipe_in, pipe_out) = (io::stdin().as_raw_handle(), io::stdout().as_raw_handle());
    let own_exe = std::env::current_exe();
    // SAFETY: GetFileType 은 아무 값이나 받아 모르면 FILE_TYPE_UNKNOWN 을 준다.
    let is_service_pipe = |pipe: HANDLE| unsafe { GetFileType(pipe) } == FILE_TYPE_PIPE && own_exe.as_ref().is_ok_and(|exe| pipe_server_is_this_agent(pipe, exe, Some(0)));
    let facts = LogonChildStartFacts {
        runs_as_system: this_process_runs_as_system(),
        session_id: this_process_session_id().ok(),
        stdio_are_service_pipes: is_service_pipe(pipe_in) && is_service_pipe(pipe_out),
        events_usable: handle_is_waitable(handles.owner_confirmed_event) && handle_is_waitable(handles.handed_over_event),
    };
    if let Some(refusal) = logon_child_start_refusal(&facts) {
        agent_log!("the logon child does not start: {refusal}");
        return LOGON_CHILD_EXIT_START_REFUSED;
    }
    // 검사를 지난 뒤에만 넘겨받는다 — 쥔 적 없는 핸들을 닫지 않게.
    // SAFETY: 서비스가 이 프로세스에 물려준 이벤트 핸들(위에서 기다릴 수 있는 객체임을 봤다) — 이제 이 프로세스가 닫는다.
    let events = unsafe { LogonChildEvents { owner_confirmed: OwnedHandle::from_raw_handle(handles.owner_confirmed_event as HANDLE), handed_over: OwnedHandle::from_raw_handle(handles.handed_over_event as HANDLE) } };
    // 서비스가 물려주려고 켠 상속 표시를 끈다 — 캡쳐 · SAS 자식에게 net 과의 파이프 · 서비스 이벤트가 새지 않게(물려줄 목록을 따로 정하지만 한 겹 더).
    for (handle, what) in [(pipe_in, "agent stdin pipe"), (pipe_out, "agent stdout pipe"), (events.owner_confirmed.as_raw_handle(), "owner-confirmed event"), (events.handed_over.as_raw_handle(), "handed-over event")] {
        // SAFETY: 이 프로세스가 쥔 살아 있는 핸들.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            agent_log!("the logon child does not start: the {what} could not be made non-inheritable: {}", io::Error::last_os_error());
            return AGENT_EXIT_STARTUP_FAILED;
        }
    }
    if LOGON_CHILD_EVENTS.set(events).is_err() {
        agent_log!("the logon child does not start: it was already started in this process");
        return AGENT_EXIT_STARTUP_FAILED;
    }

    let (loop_events, incoming) = mpsc::channel();
    let backlog = Arc::new(NetInputBacklog::default());
    let backend = DesktopBackend::Windows(WindowsDesktop::for_logon_child());
    post_panics_to_agent_loop(loop_events.clone());
    let capture_program = own_exe.inspect_err(|error| agent_log!("this agent's own path could not be read, so `--capture` children cannot start: {error}")).ok();
    let gate = LogonChildGate {
        desktop_reach: Box::new(logon_child_desktop_reach_now),
        handed_over: Box::new(|| LOGON_CHILD_EVENTS.get().is_some_and(|events| event_is_set(&events.handed_over))),
        user_desktop_unlocked: Box::new(this_session_has_an_unlocked_user),
        holding: false,
    };
    serve_net_link(app_version, io::stdin(), NetFrameWriter::new(Box::new(io::stdout())), backend, capture_program, loop_events, incoming, backlog, Some(gate))
}
