//! 권한 입력 중계(설계서 부록 D-6): 중간 무결성 도우미 대신 승격 창에도 입력을 넣는 SYSTEM 프로세스와 도우미 쪽 연결.
//!
//! 도우미는 UIPI 때문에 자기보다 높은 무결성 수준의 창(관리자 권한 창)에 `SendInput` 을 넣지 못한다. 그래서 세션은 그대로 도우미가
//! 갖고, 입력만 같은 세션의 SYSTEM 프로세스가 대신 넣는다:
//!
//! 1. 도우미(`ElevatedInputRelayLink::request`)가 SYSTEM 만 접속할 수 있는 파이프를 세션 이름으로 만들고 예약 작업
//!    "Gitpervisor Remote Input" 의 실행을 요청한다(`schtasks /Run` — 작업의 보안 설명자가 대화형 사용자에게 실행을 준다).
//! 2. 작업이 세션 0 에 SYSTEM 으로 띄운 런처(`--input-relay-launcher`)가 세션마다 그 파이프를 열어 보고, 서버가 같은 실행 파일인지
//!    확인한 뒤 그 세션에 자기 토큰으로 중계(`--input-relay <핸들>`)를 띄워 파이프 핸들을 물려준다.
//! 3. 중계는 파이프에서 INPUT 프레임을 읽어 `SendInput` 으로 넣는다. 파이프가 닫히면(도우미가 세션을 끝내거나 죽으면) 끝난다.
//!
//! 판 2(부록 D-7)부터는 보안 데스크톱(UAC 확인 창 · 잠금 화면의 암호 입력 = Winlogon)에도 닿는다: 중계는 주입 직전마다 입력 데스크톱을
//! 따라가고, 도우미가 청하면 캡쳐 자식(같은 실행 파일의 `--capture`)을 SYSTEM 으로 **지금의 입력 데스크톱에** 띄워 그 출력을 도우미가
//! 만든 파이프로 보낸다. 데스크톱이 바뀌어 캡쳐가 끝나면 도우미의 감독 루프가 다시 청하고, 중계는 새 데스크톱에 띄운다.
//!
//! 뷰어 툴바의 [Ctrl+Alt+Del](SAS)도 중계를 거친다 — `SendSAS` 는 중간 무결성 도우미가 부를 수 없고, 사용자 세션의 SYSTEM 중계가 불러도
//! 조용히 무시된다(VM 실측). 도우미가 제어 프레임 하나로 청하면 중계가 같은 실행 파일을 세션 0 에 SYSTEM 으로 `--input-relay-sas` 로
//! 잠깐 띄우고(`raise_secure_attention_in_session_zero`), 그 자식이 `SoftwareSASGeneration` 정책을 잠깐 서비스 허용으로 열어 `SendSAS(FALSE)`
//! 를 부른 뒤 되돌린다(`raise_secure_attention_sequence`). 결과는 자식의 종료 코드로만 돌아온다.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use gpv_remote_core::local_frame::{AGENT_INPUT_RELAY_ARG, AGENT_INPUT_RELAY_LAUNCHER_ARG, AGENT_INPUT_RELAY_SAS_ARG, REMOTE_INPUT_TASK_NAME};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, FreeLibrary, GetLastError, LocalFree, SetHandleInformation, BOOL, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NOT_ALL_ASSIGNED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LUID, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, DuplicateTokenEx, LookupPrivilegeValueW, SecurityImpersonation, SetTokenInformation, TokenPrimary, TokenSessionId, LUID_AND_ATTRIBUTES, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, SE_ASSIGNPRIMARYTOKEN_NAME, SE_INCREASE_QUOTA_NAME, SE_PRIVILEGE_ENABLED, SE_TCB_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_ALL_ACCESS, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileType, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_TYPE_PIPE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD,
};
use windows_sys::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSEnumerateSessionsW, WTSFreeMemory, WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW};
use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop, SetThreadDesktop, HDESK};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, GetNamedPipeServerSessionId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateProcessAsUserW, CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetCurrentProcessId, GetExitCodeProcess, GetProcessId,
    InitializeProcThreadAttributeList, OpenProcess, OpenProcessToken, ResumeThread, SetEvent, TerminateProcess, UpdateProcThreadAttribute, WaitForMultipleObjects,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_DUP_HANDLE, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, MOUSEINPUT};

use crate::control_reach_windows::{image_path_of_process_id, this_process_integrity_rid, SYSTEM_INTEGRITY_RID};
use crate::inject_windows::{InjectionDropLog, WindowsSendInputOutcome};
use crate::native_capture::{parse_native_capture_args, NATIVE_CAPTURE_ARG};
use crate::screen_saver_windows::{input_desktop_name, this_thread_desktop_name, InputDesktopName};

/// 중계가 연결 직후 쓰는 인사 바이트 = 프레임 형식의 판. 판 2 = 입력 데스크톱 따라가기 + 캡쳐 시작 제어 프레임(부록 D-7). 판도
/// 바이트도 아닌 것이 오면 중계가 아닌 무엇이 붙은 것이다.
const RELAY_PROTOCOL_VERSION: u8 = 2;
/// 입력만 받는 판(부록 D-6). 도우미와 중계는 같은 실행 파일이라 보통은 오지 않는다 — 오면 입력만 맡긴다.
const RELAY_PROTOCOL_VERSION_INPUT_ONLY: u8 = 1;
/// 개수 바이트 0 = 제어 프레임 `[0][u8 종류]…`.
const RELAY_CONTROL_FRAME: u8 = 0;
/// `[0][1][u32 실행 번호 LE][u16 인자 길이 LE][인자 UTF-8, 인자 사이 NUL]`.
const RELAY_CONTROL_START_CAPTURE: u8 = 1;
/// `[0][2]` = SAS(툴바 Ctrl+Alt+Del)를 내라, 몸통 없음. 판을 올리지 않는다 — 중계는 늘 도우미와 같은 실행 파일이라(파이프 서버의 경로를
/// 대조한다) 판 2 인데 이 종류를 모르는 중계는 없다. 판 1 중계는 모르는 종류로 끊으므로 도우미가 판 2 일 때만 보낸다.
const RELAY_CONTROL_SECURE_ATTENTION: u8 = 2;
/// 중계가 SAS 를 내는 최소 간격 — 버튼 연타나 망가진 도우미가 SAS 를 쏟아내도 보안 화면이 한 번만 뜨게.
const SECURE_ATTENTION_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// 캡쳐 시작 프레임 인자의 상한 — 실제 인자는 100바이트 안팎이다.
const RELAY_CAPTURE_ARGS_MAX_BYTES: usize = 4 * 1024;
/// 도우미가 캡쳐 시작의 답을 기다리는 시간. 넘으면 그 한 번은 이 사용자 토큰으로 띄운다.
const RELAY_CAPTURE_REPLY_TIMEOUT: Duration = Duration::from_secs(3);
/// 중계 → 도우미 방향 "사유 한 줄" 채널에서 캡쳐 시작의 답을 가르는 머리.
const RELAY_CAPTURE_REPLY_PREFIX: &str = "capture ";
/// 입력 데스크톱을 못 따라간 사유를 되쓰는 간격(RustDesk 와 같다 — 주입마다 적으면 도우미 로그가 그것으로 찬다).
const RELAY_DESKTOP_FOLLOW_REPORT_INTERVAL: Duration = Duration::from_secs(3);
/// 죽인 SYSTEM 캡쳐 자식이 끝나기를 기다리는 상한 — 감독 스레드가 여기서 멎으면 세션 정리가 늦는다.
const RELAYED_CAPTURE_EXIT_WAIT_MS: u32 = 1_000;
/// 프레임 하나에 실을 INPUT 의 상한 — 개수가 1바이트에 실린다.
const RELAY_FRAME_INPUTS_MAX: usize = 64;
const INPUT_BYTES: usize = std::mem::size_of::<INPUT>();
/// 중계가 읽지 않아 쓰기가 이만큼 막히면 중계를 버리고 도우미가 직접 넣는다 — 주 스레드가 세션째 멈추지 않게.
const RELAY_SEND_TIMEOUT_MS: u32 = 2_000;
/// 앞 세션의 중계가 옛 파이프를 아직 쥐고 있으면 같은 이름의 첫 인스턴스를 만들 수 없다 — 중계는 EOF 를 보는 즉시 끝나므로 잠깐만 기다린다.
const RELAY_PIPE_CREATE_RETRY: Duration = Duration::from_millis(25);
const RELAY_PIPE_CREATE_ATTEMPTS: u32 = 20;
/// 중계가 되쓰는 사유 한 줄의 상한(넘으면 잘라서 적는다).
const RELAY_REPORT_LINE_MAX_BYTES: usize = 1_024;

// 런처 · 중계에는 stderr 가 없다 — 실패 종류는 종료 코드로만 남는다(작업 스케줄러의 "마지막 실행 결과").
// 도우미의 다른 종료 코드(0 · 2~7 · 101)와 겹치지 않는 자리다.
pub(crate) const INPUT_RELAY_EXIT_NOT_SYSTEM: i32 = 40;
const INPUT_RELAY_EXIT_OWN_PATH_UNREADABLE: i32 = 41;
const INPUT_RELAY_EXIT_TOKEN_UNAVAILABLE: i32 = 42;
const INPUT_RELAY_EXIT_PRIVILEGE_MISSING: i32 = 43;
const INPUT_RELAY_EXIT_SESSIONS_UNREADABLE: i32 = 44;
const INPUT_RELAY_EXIT_LAUNCH_FAILED: i32 = 45;
const INPUT_RELAY_EXIT_SYSTEM_DIR_UNREADABLE: i32 = 46;
const INPUT_RELAY_EXIT_NOT_A_PIPE: i32 = 50;
const INPUT_RELAY_EXIT_SERVER_MISMATCH: i32 = 51;
const INPUT_RELAY_EXIT_PROTOCOL_VIOLATION: i32 = 52;
const INPUT_RELAY_EXIT_WRITE_FAILED: i32 = 53;
const INPUT_RELAY_EXIT_PIPE_INHERITANCE_UNCHANGED: i32 = 54;
// SAS 자식(`--input-relay-sas`)의 결과 — 중계가 사유 한 줄로 바꾼다(`secure_attention_child_outcome`).
const INPUT_RELAY_EXIT_SAS_NOT_SESSION_ZERO: i32 = 60;
const INPUT_RELAY_EXIT_SAS_POLICY_UNOPENABLE: i32 = 61;
const INPUT_RELAY_EXIT_SAS_POLICY_UNREADABLE: i32 = 62;
const INPUT_RELAY_EXIT_SAS_POLICY_UNWRITABLE: i32 = 63;
const INPUT_RELAY_EXIT_SAS_POLICY_NOT_RESTORED: i32 = 64;
const INPUT_RELAY_EXIT_SAS_DLL_FAILED: i32 = 65;
/// 중계가 SAS 자식을 기다리는 상한 — 레지스트리 두 번과 SendSAS 뿐이라 보통 100ms 안에 끝난다. 그동안 중계는 입력 프레임을 읽지 않는다.
const SECURE_ATTENTION_CHILD_WAIT_MS: u32 = 5_000;

fn elevated_input_relay_pipe_name(session_id: u32) -> String {
    format!(r"\\.\pipe\gitpervisor-remote-input-relay-{session_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelayCaptureStream {
    /// gsc 자식만(`capture_args_take_screen_requests`) — 뷰어의 장 요청이 도우미에서 자식으로 간다.
    Stdin,
    Stdout,
    Stderr,
}

/// SYSTEM 캡쳐 자식의 stdin · stdout · stderr 파이프. 도우미가 만들고 중계가 연다 — 이름은 양쪽이 각자 계산한다(중계는 이름을 받지 않는다).
fn relay_capture_pipe_name(session_id: u32, agent_process_id: u32, run: u32, stream: RelayCaptureStream) -> String {
    let suffix = match stream {
        RelayCaptureStream::Stdin => "in",
        RelayCaptureStream::Stdout => "out",
        RelayCaptureStream::Stderr => "err",
    };
    format!(r"\\.\pipe\gitpervisor-remote-capture-{session_id}-{agent_process_id}-{run}-{suffix}")
}

/// 캡쳐 자식의 `STARTUPINFO.lpDesktop`. 입력 데스크톱 이름을 못 읽었으면 기본 데스크톱이다.
fn relay_capture_desktop_path(input_desktop: Option<&str>) -> String {
    format!(r"winsta0\{}", input_desktop.filter(|name| !name.is_empty()).unwrap_or("default"))
}

/// 중계 스레드를 입력 데스크톱으로 옮길까. 입력 데스크톱 이름을 모르면 옮기지 않는다(옮길 곳을 모른다).
fn relay_thread_should_follow_input_desktop(thread_desktop: Option<&str>, input_desktop: Option<&str>) -> bool {
    match (thread_desktop, input_desktop) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(thread), Some(input)) => !thread.eq_ignore_ascii_case(input),
    }
}

pub(crate) fn input_desktop_name_if_known() -> Option<String> {
    match input_desktop_name() {
        InputDesktopName::Named(name) => Some(name),
        InputDesktopName::Unopenable | InputDesktopName::Unnamed => None,
    }
}

pub(crate) fn wide_nul(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputRelayMode {
    Launcher,
    Relay { pipe_handle: usize },
    SecureAttention,
}

/// 정확히 그 모양일 때만 이 모드다 — 다른 인자와 섞이면 None 이고, 일반 인자 파싱이 모르는 인자로 끝낸다.
pub(crate) fn input_relay_mode_of_args(args: &[String]) -> Option<InputRelayMode> {
    match args {
        [only] if only == AGENT_INPUT_RELAY_LAUNCHER_ARG => Some(InputRelayMode::Launcher),
        [only] if only == AGENT_INPUT_RELAY_SAS_ARG => Some(InputRelayMode::SecureAttention),
        [mode, handle] if mode == AGENT_INPUT_RELAY_ARG && !handle.is_empty() && handle.bytes().all(|b| b.is_ascii_digit()) => {
            handle.parse().ok().map(|pipe_handle| InputRelayMode::Relay { pipe_handle })
        }
        _ => None,
    }
}

/// 두 모드는 "승격 토큰이면 거부"의 예외이고 거꾸로 SYSTEM 이 아니면 아무것도 하지 않는다 — 일반 사용자가 이 인자로 띄워 봐야
/// 얻는 것이 없게. 읽지 못한 토큰도 거부한다.
fn integrity_rid_allows_input_relay(own_integrity_rid: &io::Result<u32>) -> bool {
    matches!(own_integrity_rid, Ok(rid) if *rid >= SYSTEM_INTEGRITY_RID)
}

/// 이 프로세스가 SYSTEM 토큰으로 돈다 — 중계 · 런처, 그리고 중계가 띄운 캡쳐 자식(`capture_dxgi_windows`, 부록 D-7).
pub(crate) fn this_process_runs_as_system() -> bool {
    integrity_rid_allows_input_relay(&this_process_integrity_rid())
}

pub(crate) fn run_input_relay_mode(mode: InputRelayMode) -> i32 {
    if !this_process_runs_as_system() {
        return INPUT_RELAY_EXIT_NOT_SYSTEM;
    }
    match mode {
        InputRelayMode::Launcher => run_input_relay_launcher(),
        InputRelayMode::Relay { pipe_handle } => run_input_relay(pipe_handle as HANDLE),
        InputRelayMode::SecureAttention => run_secure_attention_in_session_zero(),
    }
}

/// 같은 실행 파일인가. 대소문자만 접는다 — 둘 다 API 가 준 전체 경로다.
pub(crate) fn same_image_path(a: &Path, b: &Path) -> bool {
    matches!((a.to_str(), b.to_str()), (Some(a), Some(b)) if a.to_lowercase() == b.to_lowercase())
}

/// 파이프 서버가 이 실행 파일(설치 폴더의 도우미)의 그 세션 프로세스인가. 같은 사용자 권한의 다른 프로그램이 이름을 먼저 차지해
/// SYSTEM 런처 · 중계를 붙잡는 것을 막는다 — 문턱일 뿐 완전한 경계는 아니다(부록 D-6).
pub(crate) fn pipe_server_is_this_agent(pipe: HANDLE, own_exe: &Path, expected_session: Option<u32>) -> bool {
    let Ok(server_process_id) = named_pipe_server_process_id(pipe) else { return false };
    if !image_path_of_process_id(server_process_id).is_ok_and(|image| same_image_path(&image, own_exe)) {
        return false;
    }
    let Some(expected_session) = expected_session else { return true };
    // 세션은 서버 PID 로 묻지 않고 파이프에 묻는다 — 그 PID 가 그새 끝나 다른 세션의 프로세스에 다시 쓰였으면 엉뚱한 프로세스를 확인하게 된다.
    named_pipe_server_session_id(pipe).is_ok_and(|server_session| server_session == expected_session)
}

fn named_pipe_server_process_id(pipe: HANDLE) -> io::Result<u32> {
    let mut server_process_id = 0u32;
    // SAFETY: pipe 는 호출자가 쥔 열린 핸들이다(파이프가 아니면 실패한다).
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut server_process_id) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(server_process_id)
}

fn named_pipe_server_session_id(pipe: HANDLE) -> io::Result<u32> {
    let mut server_session = 0u32;
    // SAFETY: pipe 는 호출자가 쥔 열린 핸들이다(파이프가 아니면 실패한다).
    if unsafe { GetNamedPipeServerSessionId(pipe, &mut server_session) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(server_session)
}

pub(crate) fn system32_dir() -> io::Result<PathBuf> {
    let mut buffer = [0u16; 260];
    // SAFETY: 버퍼 길이를 같이 넘긴다.
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(String::from_utf16(&buffer[..len]).map_err(io::Error::other)?))
}

pub(crate) fn this_process_session_id() -> io::Result<u32> {
    let mut session_id = 0u32;
    // SAFETY: 출력 하나를 쓰는 조회.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(session_id)
}

// ---- 프레임: [u8 개수(1..=64)][개수 × size_of::<INPUT>() 바이트] ----

fn put_bytes(frame: &mut [u8], at: usize, value: &[u8]) {
    frame[at..at + value.len()].copy_from_slice(value);
}

/// INPUT 을 메모리 모양 그대로의 바이트로. 필드를 하나씩 옮긴다 — 구조체를 통째로 바이트로 읽으면 채움(padding) 바이트를 읽게 된다.
fn relay_input_bytes(input: &INPUT) -> [u8; INPUT_BYTES] {
    use std::mem::offset_of;
    let mut bytes = [0u8; INPUT_BYTES];
    let union_at = offset_of!(INPUT, Anonymous);
    put_bytes(&mut bytes, offset_of!(INPUT, r#type), &input.r#type.to_ne_bytes());
    match input.r#type {
        INPUT_KEYBOARD => {
            // SAFETY: type 이 KEYBOARD 인 INPUT 의 ki 다.
            let ki = unsafe { input.Anonymous.ki };
            put_bytes(&mut bytes, union_at + offset_of!(KEYBDINPUT, wVk), &ki.wVk.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(KEYBDINPUT, wScan), &ki.wScan.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(KEYBDINPUT, dwFlags), &ki.dwFlags.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(KEYBDINPUT, time), &ki.time.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(KEYBDINPUT, dwExtraInfo), &ki.dwExtraInfo.to_ne_bytes());
        }
        INPUT_MOUSE => {
            // SAFETY: type 이 MOUSE 인 INPUT 의 mi 다.
            let mi = unsafe { input.Anonymous.mi };
            put_bytes(&mut bytes, union_at + offset_of!(MOUSEINPUT, dx), &mi.dx.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(MOUSEINPUT, dy), &mi.dy.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(MOUSEINPUT, mouseData), &mi.mouseData.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(MOUSEINPUT, dwFlags), &mi.dwFlags.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(MOUSEINPUT, time), &mi.time.to_ne_bytes());
            put_bytes(&mut bytes, union_at + offset_of!(MOUSEINPUT, dwExtraInfo), &mi.dwExtraInfo.to_ne_bytes());
        }
        // 그 밖의 종류(하드웨어 입력)는 type 만 싣는다 — 중계가 프레임째 거부한다.
        _ => {}
    }
    bytes
}

fn encode_relay_frames(inputs: &[INPUT]) -> Vec<u8> {
    let mut frames = Vec::with_capacity(inputs.len() * INPUT_BYTES + inputs.len().div_ceil(RELAY_FRAME_INPUTS_MAX));
    for chunk in inputs.chunks(RELAY_FRAME_INPUTS_MAX) {
        frames.push(chunk.len() as u8);
        for input in chunk {
            frames.extend_from_slice(&relay_input_bytes(input));
        }
    }
    frames
}

fn encode_relay_capture_start_frame(run: u32, args: &[String]) -> Result<Vec<u8>, String> {
    if let Some(arg) = args.iter().find(|arg| arg.contains('\0')) {
        return Err(format!("capture argument {arg:?} contains a NUL"));
    }
    let joined = args.join("\0");
    if joined.len() > RELAY_CAPTURE_ARGS_MAX_BYTES {
        return Err(format!("the capture arguments take {} bytes ({RELAY_CAPTURE_ARGS_MAX_BYTES} allowed)", joined.len()));
    }
    let mut frame = vec![RELAY_CONTROL_FRAME, RELAY_CONTROL_START_CAPTURE];
    frame.extend_from_slice(&run.to_le_bytes());
    frame.extend_from_slice(&(joined.len() as u16).to_le_bytes());
    frame.extend_from_slice(joined.as_bytes());
    Ok(frame)
}

enum RelayFrame {
    Inputs(Vec<INPUT>),
    StartCapture { run: u32, args: Vec<String> },
    SecureAttention,
}

fn relay_link_closed_or(error: io::Error) -> Result<Option<RelayFrame>, String> {
    match error.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe => Ok(None),
        _ => Err(format!("reading from the agent failed: {error}")),
    }
}

/// Ok(None) = 프레임 경계에서든 중간에서든 링크가 닫혔다. Err = 규칙을 어긴 프레임 · 읽기 실패 — 연결을 끊는다.
fn read_relay_frame(link: &mut impl Read) -> Result<Option<RelayFrame>, String> {
    let mut count = [0u8; 1];
    if let Err(error) = link.read_exact(&mut count) {
        return relay_link_closed_or(error);
    }
    if count[0] == RELAY_CONTROL_FRAME {
        return read_relay_control_frame(link);
    }
    let count = usize::from(count[0]);
    if count > RELAY_FRAME_INPUTS_MAX {
        return Err(format!("a frame announced {count} inputs (1..={RELAY_FRAME_INPUTS_MAX} allowed)"));
    }
    let mut body = vec![0u8; count * INPUT_BYTES];
    if let Err(error) = link.read_exact(&mut body) {
        return relay_link_closed_or(error);
    }
    let mut inputs = Vec::with_capacity(count);
    for raw in body.chunks_exact(INPUT_BYTES) {
        // SAFETY: INPUT 은 정수 필드뿐인 repr(C) 다 — 어떤 바이트열도 올바른 값이다. 0 으로 채운 뒤 바이트를 덮는다.
        let input = unsafe {
            let mut input: INPUT = std::mem::zeroed();
            std::ptr::copy_nonoverlapping(raw.as_ptr(), (&mut input as *mut INPUT).cast::<u8>(), INPUT_BYTES);
            input
        };
        if input.r#type != INPUT_MOUSE && input.r#type != INPUT_KEYBOARD {
            return Err(format!("a frame carried an input of type {}", input.r#type));
        }
        inputs.push(input);
    }
    Ok(Some(RelayFrame::Inputs(inputs)))
}

fn read_relay_control_frame(link: &mut impl Read) -> Result<Option<RelayFrame>, String> {
    let mut kind = [0u8; 1];
    if let Err(error) = link.read_exact(&mut kind) {
        return relay_link_closed_or(error);
    }
    if kind[0] == RELAY_CONTROL_SECURE_ATTENTION {
        return Ok(Some(RelayFrame::SecureAttention));
    }
    if kind[0] != RELAY_CONTROL_START_CAPTURE {
        return Err(format!("a control frame of unknown kind {}", kind[0]));
    }
    let mut head = [0u8; 6];
    if let Err(error) = link.read_exact(&mut head) {
        return relay_link_closed_or(error);
    }
    let run = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let args_len = usize::from(u16::from_le_bytes([head[4], head[5]]));
    if args_len > RELAY_CAPTURE_ARGS_MAX_BYTES {
        return Err(format!("a capture start announced {args_len} bytes of arguments ({RELAY_CAPTURE_ARGS_MAX_BYTES} allowed)"));
    }
    let mut body = vec![0u8; args_len];
    if let Err(error) = link.read_exact(&mut body) {
        return relay_link_closed_or(error);
    }
    let text = String::from_utf8(body).map_err(|_| "the capture start arguments are not UTF-8".to_string())?;
    Ok(Some(RelayFrame::StartCapture { run, args: text.split('\0').map(str::to_string).collect() }))
}

fn relay_capture_reply_line(run: u32, outcome: &Result<usize, String>) -> String {
    match outcome {
        Ok(process_handle) => format!("{RELAY_CAPTURE_REPLY_PREFIX}{run} started {process_handle}\n"),
        Err(reason) => format!("{RELAY_CAPTURE_REPLY_PREFIX}{run} refused {}\n", reason.replace(['\r', '\n'], " ")),
    }
}

/// None = 캡쳐 시작의 답이 아니다(사유 로그 줄). Ok = 도우미 프로세스 안의 SYSTEM 캡쳐 자식 핸들 값.
fn parse_relay_capture_reply(line: &str) -> Option<(u32, Result<usize, String>)> {
    let (run, rest) = line.strip_prefix(RELAY_CAPTURE_REPLY_PREFIX)?.split_once(' ')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(run) {
        return None;
    }
    let run = run.parse().ok()?;
    if let Some(handle) = rest.strip_prefix("started ") {
        return if digits(handle) { handle.parse().ok().map(|handle| (run, Ok(handle))) } else { None };
    }
    Some((run, Err(rest.strip_prefix("refused ")?.to_string())))
}

/// 캡쳐 자식으로 띄워도 되는 인자인가 — 이 실행 파일의 캡쳐 모드가 받는 모양이고, 그 정규형(`to_child_args`)이어야 한다. 중계는 이
/// 인자를 명령줄에 그대로 이어 붙이므로 정규형만 받아 공백 · 따옴표가 낄 틈을 없앤다. 보안 경계다.
fn relay_capture_args_refusal(args: &[String]) -> Option<String> {
    let Some((mode, rest)) = args.split_first() else { return Some("no capture arguments".to_string()) };
    if mode != NATIVE_CAPTURE_ARG {
        return Some(format!("the first argument is {mode:?}, not {NATIVE_CAPTURE_ARG}"));
    }
    match parse_native_capture_args(rest) {
        Err(problem) => Some(format!("the capture arguments were refused: {problem}")),
        Ok(parsed) if parsed.to_child_args() != args => Some("the capture arguments are not in their canonical form".to_string()),
        Ok(_) => None,
    }
}

#[derive(Debug)]
enum InputRelayEnd {
    LinkClosed,
    ProtocolViolation(String),
    WriteFailed,
}

/// 중계의 본체: 인사 바이트를 쓰고 프레임을 하나씩 처리한다. 입력 프레임은 `follow_input_desktop` 뒤 `insert` 로 넣고, 덜 넣은 것은 사유 한
/// 줄로 되쓴다(처음은 바로, 그 뒤는 간격마다 합계 — 도우미의 `InjectionDropLog` 와 같은 규칙). 캡쳐 시작은 `start_capture` 의 결과를 답
/// 한 줄로 되쓴다. SAS 는 간격(`SECURE_ATTENTION_MIN_INTERVAL`) 안에 한 번만 `raise_secure_attention` 을 부르고 결과를 사유 한 줄로 되쓴다. 되쓰기는 전부 이 스레드에서 한다 — 동기 핸들에 다른 스레드가 쓰면 이 스레드의 읽기에 막힌다(부록 D-6).
/// 테스트는 실제 `SendInput` · 프로세스 대신 기록하는 함수로 돈다.
fn serve_elevated_input_relay(
    link: &mut (impl Read + Write),
    mut follow_input_desktop: impl FnMut() -> Option<String>,
    mut insert: impl FnMut(&[INPUT]) -> WindowsSendInputOutcome,
    mut start_capture: impl FnMut(u32, &[String]) -> Result<usize, String>,
    mut raise_secure_attention: impl FnMut() -> Result<String, String>,
) -> InputRelayEnd {
    if link.write_all(&[RELAY_PROTOCOL_VERSION]).and_then(|()| link.flush()).is_err() {
        return InputRelayEnd::WriteFailed;
    }
    let mut dropped = InjectionDropLog::default();
    let mut last_secure_attention = None;
    loop {
        let reply = match read_relay_frame(link) {
            Ok(Some(RelayFrame::Inputs(inputs))) => {
                let mut reply = follow_input_desktop().map(|problem| format!("{problem}\n")).unwrap_or_default();
                let outcome = insert(&inputs);
                if let Some(report) = dropped.count(0, inputs.len().saturating_sub(outcome.inserted), outcome.os_error, Instant::now()) {
                    reply.push_str(&format!("{report}\n"));
                }
                reply
            }
            Ok(Some(RelayFrame::StartCapture { run, args })) => relay_capture_reply_line(run, &start_capture(run, &args)),
            Ok(Some(RelayFrame::SecureAttention)) => {
                let now = Instant::now();
                if secure_attention_is_due(last_secure_attention, now) {
                    last_secure_attention = Some(now);
                    secure_attention_reply_line(&raise_secure_attention())
                } else {
                    format!("a Ctrl+Alt+Del request came within {} ms of the previous one and was ignored\n", SECURE_ATTENTION_MIN_INTERVAL.as_millis())
                }
            }
            Ok(None) => return InputRelayEnd::LinkClosed,
            Err(problem) => return InputRelayEnd::ProtocolViolation(problem),
        };
        if !reply.is_empty() && link.write_all(reply.as_bytes()).and_then(|()| link.flush()).is_err() {
            return InputRelayEnd::WriteFailed;
        }
    }
}

// ---- 중계(사용자 세션 안의 SYSTEM 프로세스) ----

fn run_input_relay(pipe: HANDLE) -> i32 {
    // 파이프가 아닌 핸들(잘못된 값 · 다른 종류)은 닫지도 않고 끝난다 — 쥔 적 없는 핸들일 수 있다.
    // SAFETY: GetFileType 은 아무 값이나 받아 모르면 FILE_TYPE_UNKNOWN 을 준다.
    if unsafe { GetFileType(pipe) } != FILE_TYPE_PIPE {
        return INPUT_RELAY_EXIT_NOT_A_PIPE;
    }
    // SAFETY: 런처가 이 프로세스에 물려준 파이프 핸들이다 — 이제부터 이 프로세스가 닫는다.
    let pipe = unsafe { OwnedHandle::from_raw_handle(pipe) };
    // 런처가 물려주려고 켠 상속 표시를 끈다 — 이 중계가 띄우는 캡쳐 자식에게 입력 파이프가 새면 그 자식이 SYSTEM 입력을 넣을 수 있다.
    // SAFETY: 살아 있는 핸들.
    if unsafe { SetHandleInformation(pipe.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
        return INPUT_RELAY_EXIT_PIPE_INHERITANCE_UNCHANGED;
    }
    let Ok(own_exe) = std::env::current_exe() else { return INPUT_RELAY_EXIT_OWN_PATH_UNREADABLE };
    let session_id = this_process_session_id().ok();
    if !pipe_server_is_this_agent(pipe.as_raw_handle(), &own_exe, session_id) {
        return INPUT_RELAY_EXIT_SERVER_MISMATCH;
    }
    let Ok(agent_process_id) = named_pipe_server_process_id(pipe.as_raw_handle()) else { return INPUT_RELAY_EXIT_SERVER_MISMATCH };
    // 도우미와 같은 좌표계 — 절대 좌표 이동이 가상 데스크톱의 물리 픽셀로 풀리게.
    crate::displays_windows::declare_per_monitor_dpi_awareness();
    let mut follower = RelayInputDesktopFollower::default();
    let mut captures = RelayCaptureLauncher { own_exe, session_id, agent_process_id, job: None };
    let mut link = File::from(pipe);
    match serve_elevated_input_relay(
        &mut link,
        || follower.follow(),
        crate::inject_windows::send_win32_inputs_to_windows,
        |run, args| captures.start(run, args),
        raise_secure_attention_in_session_zero,
    ) {
        InputRelayEnd::LinkClosed => 0,
        InputRelayEnd::ProtocolViolation(problem) => {
            // 끊기 전에 이유를 도우미 로그로 넘긴다 — 이 프로세스에는 적을 곳이 없다. 못 써도(도우미가 이미 끊었으면) 끝나는 것은 같다.
            let _ = link.write_all(format!("refused a frame and disconnected: {problem}\n").as_bytes());
            INPUT_RELAY_EXIT_PROTOCOL_VIOLATION
        }
        InputRelayEnd::WriteFailed => INPUT_RELAY_EXIT_WRITE_FAILED,
    }
}

/// 중계 스레드를 입력 데스크톱(Default ↔ Winlogon)에 붙여 둔다 — 다른 데스크톱에 붙은 스레드의 `SendInput` 은 입력 데스크톱에 닿지 않는다.
///
/// 이 스레드는 창 · 훅을 만들지 않는다(파이프 읽기 · `SendInput` · DPI 선언뿐이다). 창이나 훅이 있는 스레드에서는 `SetThreadDesktop` 이
/// 실패하므로, 중계에 창 · 훅을 다는 코드가 생기면 그것은 다른 스레드에 둬야 한다.
#[derive(Default)]
pub(crate) struct RelayInputDesktopFollower {
    /// 이 중계가 열어 지금 붙어 있는 데스크톱. None = 런처가 준 처음 데스크톱(`winsta0\default`)에 붙어 있다 — 그 핸들은 닫지 않는다.
    attached: Option<HDESK>,
    last_report: Option<Instant>,
}

impl RelayInputDesktopFollower {
    /// 주입 직전마다 부른다. 돌려주는 것은 도우미에 되쓸 사유 한 줄(간격마다 하나).
    pub(crate) fn follow(&mut self) -> Option<String> {
        let input = input_desktop_name_if_known();
        if !relay_thread_should_follow_input_desktop(this_thread_desktop_name().as_deref(), input.as_deref()) {
            return None;
        }
        // SAFETY: 이 프로세스(SYSTEM)의 창 스테이션에서 입력 데스크톱을 연다. 성공하면 이 구조체가 닫는다.
        let desktop = unsafe { OpenInputDesktop(0, 0, GENERIC_ALL) };
        if desktop.is_null() {
            return self.report(format!("the input desktop {input:?} could not be opened: {}", io::Error::last_os_error()));
        }
        // SAFETY: 방금 연 데스크톱. 실패하면 이 스레드는 앞 데스크톱에 그대로 있다.
        if unsafe { SetThreadDesktop(desktop) } == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: 이 스레드가 붙지 않은, 방금 연 핸들.
            unsafe { CloseDesktop(desktop) };
            return self.report(format!("this thread could not move to the input desktop {input:?}: {error}"));
        }
        if let Some(previous) = self.attached.replace(desktop) {
            // SAFETY: 이 스레드는 이제 새 데스크톱에 붙었다 — 앞 것은 이 중계가 연 핸들이라 닫아도 된다.
            unsafe { CloseDesktop(previous) };
        }
        None
    }

    fn report(&mut self, problem: String) -> Option<String> {
        let now = Instant::now();
        if self.last_report.is_some_and(|last| now.saturating_duration_since(last) < RELAY_DESKTOP_FOLLOW_REPORT_INTERVAL) {
            return None;
        }
        self.last_report = Some(now);
        Some(format!("the input desktop could not be followed, so input goes to the desktop this relay is on: {problem}"))
    }
}

/// 중계가 SYSTEM 캡쳐 자식을 띄우는 데 쓰는 것. 자식은 `job`(kill-on-close)에 든다 — 중계가 끝나면(입력 파이프가 닫히면) 같이 죽는다.
struct RelayCaptureLauncher {
    own_exe: PathBuf,
    session_id: Option<u32>,
    /// 입력 파이프의 서버 = 이 중계를 부른 도우미.
    agent_process_id: u32,
    job: Option<OwnedHandle>,
}

impl RelayCaptureLauncher {
    /// Ok = 도우미 프로세스 안에 만든 자식 프로세스 핸들 값(SYNCHRONIZE · 조회 · 종료 권한만).
    fn start(&mut self, run: u32, args: &[String]) -> Result<usize, String> {
        if let Some(refusal) = relay_capture_args_refusal(args) {
            return Err(refusal);
        }
        let session_id = self.session_id.ok_or("this relay's Windows session could not be read")?;
        let agent_process_id = self.agent_process_id;
        let system32 = system32_dir().map_err(|error| format!("the System32 folder could not be read: {error}"))?;
        let job = match &mut self.job {
            Some(job) => job,
            empty => empty.insert(crate::capture_supervisor::create_kill_on_close_job().map_err(|error| format!("the capture job object could not be created: {error}"))?),
        };
        let open = |stream, access| {
            let name = relay_capture_pipe_name(session_id, agent_process_id, run, stream);
            open_relay_capture_pipe(&name, access, agent_process_id, session_id).map_err(|error| format!("pipe {name} could not be opened: {error}"))
        };
        let (stdout, stderr) = (open(RelayCaptureStream::Stdout, GENERIC_WRITE)?, open(RelayCaptureStream::Stderr, GENERIC_WRITE)?);
        let stdin = if crate::native_capture::capture_args_take_screen_requests(args) { Some(open(RelayCaptureStream::Stdin, GENERIC_READ)?) } else { None };
        let desktop = relay_capture_desktop_path(input_desktop_name_if_known().as_deref());
        let (process, thread) = create_suspended_relay_capture_child(&self.own_exe, args, &system32, &desktop, stdin.as_ref(), &stdout, &stderr)
            .map_err(|error| format!("{} could not be started on {desktop}: {error}", self.own_exe.display()))?;
        // 파이프의 이 중계 쪽 사본은 이제 자식만 쓴다 — 쥐고 있으면 자식이 끝나도 도우미가 끝(EOF)을 보지 못하고, 도우미가 stdin 을 닫아도
        // 자식이 끝(EOF)을 보지 못한다.
        drop((stdin, stdout, stderr));
        let stop_child = |problem: String| {
            // SAFETY: 이 중계가 만든 자식의 핸들. 이미 끝났으면 실패하는데, 어느 쪽이든 내린 것과 같다.
            unsafe { TerminateProcess(process.as_raw_handle(), 1) };
            problem
        };
        // SAFETY: 둘 다 살아 있는 핸들 — 자식은 아직 멈춰 있어 잡에 들기 전에 손자를 만들 수 없다.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } == 0 {
            return Err(stop_child(format!("the capture child could not be put in the job object: {}", io::Error::last_os_error())));
        }
        // SAFETY: CreateProcessW 가 준 첫 스레드 핸들.
        if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
            return Err(stop_child(format!("the capture child could not be resumed: {}", io::Error::last_os_error())));
        }
        duplicate_process_handle_into(&process, agent_process_id).map_err(|error| stop_child(format!("the capture child's handle could not be given to the agent {agent_process_id}: {error}")))
    }
}

/// 도우미가 만든 캡쳐 파이프를 클라이언트로 연다(`access` = 자식이 쓰는 출력이면 `GENERIC_WRITE`, 읽는 stdin 이면 `GENERIC_READ`). 서버가 그
/// 도우미 프로세스 · 그 세션인지 파이프에 묻는다 — 같은 사용자 권한의 다른 프로그램이 이름을 먼저 차지했으면 거부한다.
fn open_relay_capture_pipe(name: &str, access: u32, agent_process_id: u32, session_id: u32) -> io::Result<OwnedHandle> {
    let wide_name = wide_nul(OsStr::new(name));
    // 자식에게 물려줄 핸들이라 상속 가능하게 연다 — 실제로 무엇이 물려지는지는 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` 가 정한다.
    let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 1 };
    // 가장 수준을 '식별'로 낮춘다 — 파이프 서버(일반 사용자 프로세스)가 이 SYSTEM 프로세스를 가장하지 못하게.
    // SAFETY: wide_name · attributes 는 호출 동안 산다.
    let pipe = unsafe { CreateFileW(wide_name.as_ptr(), access, 0, &attributes, OPEN_EXISTING, SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, std::ptr::null_mut()) };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 성공한 CreateFileW 의 핸들 — 이제 OwnedHandle 이 닫는다.
    let pipe = unsafe { OwnedHandle::from_raw_handle(pipe) };
    let server_process_id = named_pipe_server_process_id(pipe.as_raw_handle())?;
    let server_session = named_pipe_server_session_id(pipe.as_raw_handle())?;
    if server_process_id != agent_process_id || server_session != session_id {
        return Err(io::Error::other(format!(
            "its server is process {server_process_id} in session {server_session}, not the agent {agent_process_id} in session {session_id}"
        )));
    }
    Ok(pipe)
}

/// 이 실행 파일을 `desktop` 에 멈춘 채로 띄운다. 물려주는 핸들은 stdout · stderr 와 (gsc 자식이면) stdin 뿐이다. 돌려주는 것은 (프로세스, 첫 스레드).
fn create_suspended_relay_capture_child(
    own_exe: &Path,
    args: &[String],
    system32: &Path,
    desktop: &str,
    stdin: Option<&OwnedHandle>,
    stdout: &OwnedHandle,
    stderr: &OwnedHandle,
) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut list_bytes = 0usize;
    // 첫 호출은 크기만 묻는다(실패가 정상이다).
    // SAFETY: 목록 없이 크기만 받는다.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut list_bytes) };
    if list_bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    // u64 로 잡는다 — 목록은 포인터 정렬을 요구한다.
    let mut list_buffer = vec![0u64; list_bytes.div_ceil(8)];
    let list: LPPROC_THREAD_ATTRIBUTE_LIST = list_buffer.as_mut_ptr().cast();
    // SAFETY: list 는 list_bytes 바이트 이상이고 이 함수 끝까지 산다. 성공하면 아래에서 한 번 지운다.
    if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut list_bytes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let inherited: Vec<HANDLE> = stdin.into_iter().chain([stdout, stderr]).map(|handle| handle.as_raw_handle()).collect();
    let application = wide_nul(own_exe.as_os_str());
    // 인자는 정규형만 받았다(`relay_capture_args_refusal`) — 공백 · 따옴표가 없어 그대로 이어 붙인다.
    let mut command_line = wide_nul(OsStr::new(&format!("\"{}\" {}", own_exe.display(), args.join(" "))));
    let mut desktop = wide_nul(OsStr::new(desktop));
    let current_dir = wide_nul(system32.as_os_str());
    let created = (|| {
        // SAFETY: inherited 는 CreateProcessW 가 끝날 때까지 산다(같은 함수의 지역 변수).
        if unsafe {
            UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, inherited.as_ptr().cast(), std::mem::size_of_val(inherited.as_slice()), std::ptr::null_mut(), std::ptr::null())
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 구조체 전체를 0 으로 둔 뒤 필요한 칸만 채운다.
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.lpDesktop = desktop.as_mut_ptr();
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = stdin.map_or(std::ptr::null_mut(), |stdin| stdin.as_raw_handle());
        startup.StartupInfo.hStdOutput = stdout.as_raw_handle();
        startup.StartupInfo.hStdError = stderr.as_raw_handle();
        startup.lpAttributeList = list;
        // SAFETY: 0 으로 둔 출력 구조체.
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: 문자열 버퍼는 전부 NUL 로 끝나고 호출 동안 산다. 명령줄 버퍼는 API 가 고쳐 쓸 수 있게 가변이다. 토큰 · 환경은 이 중계의 것이다.
        let ok = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                CREATE_NO_WINDOW | CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                current_dir.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 성공한 CreateProcessW 가 준 두 핸들 — 이제 OwnedHandle 이 닫는다.
        Ok(unsafe { (OwnedHandle::from_raw_handle(process.hProcess), OwnedHandle::from_raw_handle(process.hThread)) })
    })();
    // SAFETY: 위에서 초기화한 목록을 한 번 지운다.
    unsafe { DeleteProcThreadAttributeList(list) };
    created
}

/// 자식 프로세스 핸들을 도우미 프로세스 안에 만든다 — 도우미는 기다리고 · 종료 코드를 읽고 · 내릴 수만 있다. 돌려주는 것은 그쪽의 핸들 값.
fn duplicate_process_handle_into(process: &OwnedHandle, agent_process_id: u32) -> io::Result<usize> {
    // SAFETY: 핸들 복제 권한만으로 연다. 성공하면 OwnedHandle 이 닫는다.
    let agent = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, agent_process_id) };
    if agent.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 연 핸들.
    let agent = unsafe { OwnedHandle::from_raw_handle(agent) };
    let mut duplicated: HANDLE = std::ptr::null_mut();
    // SAFETY: 원본은 이 프로세스의 살아 있는 핸들이고, 결과 핸들은 도우미 프로세스 안에만 생긴다(여기서는 값만 읽는다).
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            process.as_raw_handle(),
            agent.as_raw_handle(),
            &mut duplicated,
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
            0,
            0,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(duplicated as usize)
}

// ---- 런처(예약 작업이 세션 0 에 SYSTEM 으로 띄운다) ----

pub(crate) fn open_this_process_token(access: u32) -> io::Result<OwnedHandle> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess 는 닫을 것이 없는 가짜 핸들이고 token 은 성공했을 때만 채워진다.
    if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 연 핸들 — 이제 OwnedHandle 이 닫는다.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// SYSTEM 토큰에 있지만 꺼져 있는 특권을 켠다: 세션 바꾸기(TCB) · 다른 토큰으로 프로세스 띄우기(AssignPrimaryToken · IncreaseQuota).
pub(crate) fn enable_token_privileges(token: HANDLE, names: &[windows_sys::core::PCWSTR]) -> io::Result<()> {
    for &name in names {
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        // SAFETY: name 은 windows-sys 의 NUL 로 끝나는 상수다.
        if unsafe { LookupPrivilegeValueW(std::ptr::null(), name, &mut luid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let wanted = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        // SAFETY: token 은 TOKEN_ADJUST_PRIVILEGES 로 연 핸들이다. 이전 상태는 받지 않는다.
        let adjusted = unsafe { AdjustTokenPrivileges(token, 0, &wanted, 0, std::ptr::null_mut(), std::ptr::null_mut()) };
        // 토큰에 없는 특권은 실패가 아니라 ERROR_NOT_ALL_ASSIGNED 로만 알려 준다.
        // SAFETY: 바로 앞 호출의 오류 코드.
        if adjusted == 0 || unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn active_session_ids() -> io::Result<Vec<u32>> {
    let mut sessions: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: 성공하면 sessions 에 count 개의 배열을 준다 — 읽은 뒤 WTSFreeMemory 로 한 번 놓는다.
    unsafe {
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count) == 0 {
            return Err(io::Error::last_os_error());
        }
        let ids = std::slice::from_raw_parts(sessions, count as usize).iter().map(|session| session.SessionId).collect();
        WTSFreeMemory(sessions.cast());
        Ok(ids)
    }
}

/// 그 세션의 도우미가 기다리는 파이프를 연다. 없으면(도우미가 없거나 이미 중계가 붙었으면) None.
fn open_waiting_agent_pipe(session_id: u32) -> Option<OwnedHandle> {
    let name = wide_nul(OsStr::new(&elevated_input_relay_pipe_name(session_id)));
    // 가장 수준을 '식별'로 낮춰 연다 — 파이프 서버(일반 사용자 프로세스)가 이 SYSTEM 프로세스를 가장하지 못하게.
    // SAFETY: name 은 NUL 로 끝나고 호출 동안 산다.
    let pipe = unsafe {
        CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, std::ptr::null_mut())
    };
    // 못 연 이유는 버린다 — 이 세션에 기다리는 도우미가 없다는 것이 답의 전부다(대부분 ERROR_FILE_NOT_FOUND · 붙은 뒤의 ERROR_PIPE_BUSY).
    // SAFETY: 성공한 CreateFileW 의 핸들 — 이제 OwnedHandle 이 닫는다.
    (pipe != INVALID_HANDLE_VALUE).then(|| unsafe { OwnedHandle::from_raw_handle(pipe) })
}

/// 같은 실행 파일을 그 세션에 SYSTEM 토큰으로 `--input-relay <핸들>` 로 띄운다. 파이프 핸들 하나만 물려준다.
fn launch_input_relay_in_session(token: HANDLE, session_id: u32, own_exe: &Path, system32: &Path, pipe: &OwnedHandle) -> io::Result<()> {
    let pipe_handle = pipe.as_raw_handle();
    // SAFETY: pipe 는 살아 있는 핸들이다. 이 런처는 세션마다 핸들을 하나씩 열고 닫으므로 상속 가능한 것은 언제나 이것 하나다.
    if unsafe { SetHandleInformation(pipe_handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // 기다리지 않으므로 프로세스 핸들은 바로 닫는다.
    spawn_this_exe_as_system_in_session(token, session_id, own_exe, &format!("{AGENT_INPUT_RELAY_ARG} {}", pipe_handle as usize), system32, true).map(drop)
}

/// 같은 실행 파일을 `token`(SYSTEM)의 복제로 그 세션에 띄운다 — `winsta0\default`, 창 없음, System32 에서. `inherit_handles` = 호출자가 상속
/// 표시를 켠 핸들을 물려준다. 돌려주는 것은 프로세스 핸들. SeTcb · SeAssignPrimaryToken · SeIncreaseQuota 가 켜져 있어야 된다(`enable_token_privileges`).
fn spawn_this_exe_as_system_in_session(token: HANDLE, session_id: u32, own_exe: &Path, args: &str, system32: &Path, inherit_handles: bool) -> io::Result<OwnedHandle> {
    let mut duplicated: HANDLE = std::ptr::null_mut();
    // SAFETY: token 은 TOKEN_DUPLICATE 로 연 핸들이다.
    if unsafe { DuplicateTokenEx(token, TOKEN_ALL_ACCESS, std::ptr::null(), SecurityImpersonation, TokenPrimary, &mut duplicated) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 만든 토큰 — 이제 OwnedHandle 이 닫는다.
    let duplicated = unsafe { OwnedHandle::from_raw_handle(duplicated) };
    // SAFETY: 세션 ID 는 u32 하나다. SeTcbPrivilege 가 켜져 있어야 된다(`enable_token_privileges`).
    if unsafe { SetTokenInformation(duplicated.as_raw_handle(), TokenSessionId, (&session_id as *const u32).cast(), std::mem::size_of::<u32>() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let application = wide_nul(own_exe.as_os_str());
    let mut command_line = wide_nul(OsStr::new(&format!("\"{}\" {args}", own_exe.display())));
    let mut desktop = wide_nul(OsStr::new("winsta0\\default"));
    let current_dir = wide_nul(system32.as_os_str());
    // SAFETY: 구조체 전체를 0 으로 둔 뒤 크기와 데스크톱만 채운다.
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    startup.lpDesktop = desktop.as_mut_ptr();
    // SAFETY: 0 으로 둔 출력 구조체.
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 문자열 버퍼는 전부 NUL 로 끝나고 호출 동안 산다. 명령줄 버퍼는 API 가 고쳐 쓸 수 있게 가변이다. 환경은 이 프로세스의 것을 물려준다.
    let created = unsafe {
        CreateProcessAsUserW(
            duplicated.as_raw_handle(),
            application.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            BOOL::from(inherit_handles),
            CREATE_NO_WINDOW,
            std::ptr::null(),
            current_dir.as_ptr(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 성공한 CreateProcessAsUserW 가 준 두 핸들 — 스레드는 쓰지 않으므로 바로 닫고 프로세스는 OwnedHandle 이 닫는다.
    unsafe {
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok(OwnedHandle::from_raw_handle(process.hProcess))
    }
}

fn run_input_relay_launcher() -> i32 {
    let Ok(own_exe) = std::env::current_exe() else { return INPUT_RELAY_EXIT_OWN_PATH_UNREADABLE };
    let Ok(system32) = system32_dir() else { return INPUT_RELAY_EXIT_SYSTEM_DIR_UNREADABLE };
    let Ok(token) = open_this_process_token(TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY) else { return INPUT_RELAY_EXIT_TOKEN_UNAVAILABLE };
    if enable_token_privileges(token.as_raw_handle(), &[SE_TCB_NAME, SE_ASSIGNPRIMARYTOKEN_NAME, SE_INCREASE_QUOTA_NAME]).is_err() {
        return INPUT_RELAY_EXIT_PRIVILEGE_MISSING;
    }
    let Ok(sessions) = active_session_ids() else { return INPUT_RELAY_EXIT_SESSIONS_UNREADABLE };
    let mut exit_code = 0;
    for session_id in sessions {
        let Some(pipe) = open_waiting_agent_pipe(session_id) else { continue };
        if !pipe_server_is_this_agent(pipe.as_raw_handle(), &own_exe, Some(session_id)) {
            continue;
        }
        // 한 세션이 실패해도 다른 세션은 띄운다 — 실패는 종료 코드로만 남는다.
        if launch_input_relay_in_session(token.as_raw_handle(), session_id, &own_exe, &system32, &pipe).is_err() {
            exit_code = INPUT_RELAY_EXIT_LAUNCH_FAILED;
        }
    }
    exit_code
}

// ---- SAS(툴바 [Ctrl+Alt+Del], 부록 D-7) ----

/// SendSAS 뒤에 정책을 되돌릴지. VM 실측(2026-12-09, Windows 11): 세션 0 의 SYSTEM 이 부르고 곧바로 정책을 지워도 Ctrl+Alt+Del 화면이
/// 뜬다 — 정책은 부르는 순간에만 본다. 끄면 서비스의 SAS 허용이 정책에 남는다.
const RESTORE_SAS_POLICY: bool = true;
const SAS_POLICY_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
const SAS_POLICY_VALUE: &str = "SoftwareSASGeneration";
/// `SoftwareSASGeneration` 의 비트: 1 = 서비스, 2 = 접근성 앱. 값이 없으면 0 이고, 그때 SendSAS 는 오류 없이 무시된다.
const SAS_POLICY_SERVICES_BIT: u32 = 1;

/// 서비스의 SendSAS 를 허용하려면 써 넣을 값. None = 이미 허용한다 — 손대지 않는다. 다른 비트(접근성 앱)는 그대로 둔다.
fn sas_policy_value_allowing_services(current: Option<u32>) -> Option<u32> {
    let current = current.unwrap_or(0);
    (current & SAS_POLICY_SERVICES_BIT == 0).then_some(current | SAS_POLICY_SERVICES_BIT)
}

pub(crate) fn secure_attention_is_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= SECURE_ATTENTION_MIN_INTERVAL)
}

fn secure_attention_reply_line(outcome: &Result<String, String>) -> String {
    match outcome {
        Ok(detail) => format!("Ctrl+Alt+Del: SendSAS was called ({detail})\n"),
        Err(problem) => format!("Ctrl+Alt+Del was not raised: {}\n", problem.replace(['\r', '\n'], " ")),
    }
}

fn describe_sas_policy_value(value: Option<u32>) -> String {
    value.map_or_else(|| "absent".to_string(), |value| value.to_string())
}

/// HKLM 의 시스템 정책 키(읽기 · 쓰기). 내려가며 닫는다.
pub(crate) struct SasPolicyKey(HKEY);

impl SasPolicyKey {
    pub(crate) fn open() -> Result<Self, String> {
        let path = wide_nul(OsStr::new(SAS_POLICY_KEY));
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: path 는 NUL 로 끝나고 key 는 호출 동안 산다. 성공하면 Drop 이 닫는다.
        let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY, &mut key) };
        if status != 0 {
            return Err(format!("HKLM\\{SAS_POLICY_KEY} could not be opened (OS error {status})"));
        }
        Ok(Self(key))
    }

    /// None = 값이 없다. DWORD 가 아닌 값은 Err — 모르는 것은 고쳐 쓰지 않는다.
    pub(crate) fn read(&self) -> Result<Option<u32>, String> {
        let name = wide_nul(OsStr::new(SAS_POLICY_VALUE));
        let (mut kind, mut value, mut size) = (0u32, 0u32, std::mem::size_of::<u32>() as u32);
        // SAFETY: 열린 키, NUL 로 끝나는 이름, value 는 size 바이트를 담는다.
        let status = unsafe { RegQueryValueExW(self.0, name.as_ptr(), std::ptr::null(), &mut kind, (&mut value as *mut u32).cast(), &mut size) };
        match status {
            0 if kind == REG_DWORD && size == 4 => Ok(Some(value)),
            0 => Err(format!("{SAS_POLICY_VALUE} is not a DWORD (type {kind}, {size} bytes), so it was left alone")),
            ERROR_FILE_NOT_FOUND => Ok(None),
            _ => Err(format!("{SAS_POLICY_VALUE} could not be read (OS error {status})")),
        }
    }

    /// None = 값을 지운다(원래 없던 것으로 되돌린다).
    pub(crate) fn write(&self, value: Option<u32>) -> Result<(), String> {
        let name = wide_nul(OsStr::new(SAS_POLICY_VALUE));
        // SAFETY: 열린 키, NUL 로 끝나는 이름, DWORD 4바이트.
        let status = unsafe {
            match value {
                Some(value) => RegSetValueExW(self.0, name.as_ptr(), 0, REG_DWORD, (&value as *const u32).cast(), 4),
                None => RegDeleteValueW(self.0, name.as_ptr()),
            }
        };
        // 없던 값을 "없음"으로 되돌리면 ERROR_FILE_NOT_FOUND 다 — 이미 원하는 상태다. 실패로 치면 sas-policy.json 이 남아 서비스가 시작할
        // 때마다 되돌리기 실패를 다시 적었다(Server 2022 VM 0.95.14)
        let already_absent = value.is_none() && status == ERROR_FILE_NOT_FOUND;
        if status != 0 && !already_absent {
            return Err(format!("{SAS_POLICY_VALUE} could not be set to {} (OS error {status})", describe_sas_policy_value(value)));
        }
        Ok(())
    }
}

impl Drop for SasPolicyKey {
    fn drop(&mut self) {
        // SAFETY: open 이 연 키를 한 번 닫는다. 닫기 실패는 되돌릴 방법도 알릴 곳도 없다(프로세스가 끝나면 풀린다).
        unsafe { RegCloseKey(self.0) };
    }
}

/// `SendSAS(FALSE)` — 호출자가 서비스라고 알린다. 반환값이 없다: 정책이 막거나 부른 곳이 맞지 않으면 조용히 아무 일도 없다. 문서는 호출자가
/// LocalSystem 서비스이거나 uiAccess 앱이어야 한다고 한다 — VM 실측으로 사용자 세션의 SYSTEM 중계에서는 무시되고, 세션 0 의 SYSTEM 프로세스
/// (서비스가 아니어도)에서는 먹는다. 그래서 `--input-relay-sas` 자식(세션 0)과 로그온 화면 서비스만 이것을 부른다.
fn call_send_sas() -> Result<(), String> {
    let name = wide_nul(OsStr::new("sas.dll"));
    // System32 에서만 찾는다 — SYSTEM 프로세스가 작업 폴더 · PATH 의 같은 이름 DLL 을 읽으면 안 된다.
    // SAFETY: name 은 NUL 로 끝난다.
    let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return Err(format!("sas.dll could not be loaded: {}", io::Error::last_os_error()));
    }
    // SAFETY: 방금 올린 모듈, NUL 로 끝나는 ANSI 이름.
    let outcome = match unsafe { GetProcAddress(module, b"SendSAS\0".as_ptr()) } {
        Some(proc) => {
            // SAFETY: sas.dll 의 SendSAS 는 `void WINAPI SendSAS(BOOL AsUser)` 다.
            let send_sas: unsafe extern "system" fn(BOOL) = unsafe { std::mem::transmute(proc) };
            // SAFETY: 위 시그니처 그대로 부른다.
            unsafe { send_sas(0) };
            Ok(())
        }
        None => Err(format!("SendSAS was not found in sas.dll: {}", io::Error::last_os_error())),
    };
    // SAFETY: 위에서 올린 모듈을 한 번 내린다. 실패해도 모듈이 남을 뿐이다(중계가 끝나면 풀린다).
    unsafe { FreeLibrary(module) };
    outcome
}

/// 정책을 서비스 허용으로 열고 `SendSAS` 를 부른 뒤 되돌린다. Ok = 불렀다(정책을 어떻게 다뤘는지 한 줄), Err = (종료 코드, 사유) — 부르지
/// 못했거나 되돌리지 못했다. 세션 0 의 `--input-relay-sas` 자식과 로그온 화면 서비스(`raise_logon_secure_attention_in_service`)만 부른다(`call_send_sas`).
pub(crate) fn raise_secure_attention_sequence() -> Result<String, (i32, String)> {
    let policy = SasPolicyKey::open().map_err(|problem| (INPUT_RELAY_EXIT_SAS_POLICY_UNOPENABLE, problem))?;
    let original = policy.read().map_err(|problem| (INPUT_RELAY_EXIT_SAS_POLICY_UNREADABLE, problem))?;
    let Some(allowing) = sas_policy_value_allowing_services(original) else {
        call_send_sas().map_err(|problem| (INPUT_RELAY_EXIT_SAS_DLL_FAILED, problem))?;
        return Ok(format!("{SAS_POLICY_VALUE}={} already allows services", describe_sas_policy_value(original)));
    };
    policy.write(Some(allowing)).map_err(|problem| (INPUT_RELAY_EXIT_SAS_POLICY_UNWRITABLE, problem))?;
    let sent = call_send_sas();
    let restored = if RESTORE_SAS_POLICY { policy.write(original).map(|()| "restored") } else { Ok("left in place (RESTORE_SAS_POLICY is off)") };
    // 되돌리지 못한 것이 SendSAS 실패보다 먼저다 — 서비스의 SAS 허용이 정책에 남았다는 뜻이다.
    match (sent, restored) {
        (Ok(()), Ok(how)) => Ok(format!("{SAS_POLICY_VALUE} was {}, set to {allowing} for the call and {how}", describe_sas_policy_value(original))),
        (Ok(()), Err(problem)) => Err((INPUT_RELAY_EXIT_SAS_POLICY_NOT_RESTORED, format!("SendSAS was called, but the policy was not restored: {problem}"))),
        (Err(problem), Ok(_)) => Err((INPUT_RELAY_EXIT_SAS_DLL_FAILED, problem)),
        (Err(problem), Err(restore)) => Err((INPUT_RELAY_EXIT_SAS_POLICY_NOT_RESTORED, format!("{problem}; the policy was not restored either: {restore}"))),
    }
}

/// `--input-relay-sas` 모드(SYSTEM 확인은 끝났다): 세션 0 에서만 SAS 를 한 번 낸다. 결과는 종료 코드뿐이다 — 띄운 중계가 상속 핸들 없이
/// 띄우므로 stderr 줄은 손으로 띄웠을 때(시험)만 보인다.
fn run_secure_attention_in_session_zero() -> i32 {
    if !matches!(this_process_session_id(), Ok(0)) {
        return INPUT_RELAY_EXIT_SAS_NOT_SESSION_ZERO;
    }
    match raise_secure_attention_sequence() {
        Ok(_) => 0,
        Err((exit_code, problem)) => {
            eprintln!("Ctrl+Alt+Del was not raised: {problem}");
            exit_code
        }
    }
}

/// SAS 자식의 종료 코드 → 중계가 도우미로 되쓰는 결과(`secure_attention_reply_line`).
fn secure_attention_child_outcome(exit_code: u32) -> Result<String, String> {
    let problem = match exit_code as i32 {
        0 => return Ok(format!("by a SYSTEM process in session 0 ({AGENT_INPUT_RELAY_SAS_ARG})")),
        INPUT_RELAY_EXIT_NOT_SYSTEM => "the session 0 process did not run as SYSTEM",
        INPUT_RELAY_EXIT_SAS_NOT_SESSION_ZERO => "the process did not start in session 0",
        INPUT_RELAY_EXIT_SAS_POLICY_UNOPENABLE => "the SoftwareSASGeneration policy key could not be opened",
        INPUT_RELAY_EXIT_SAS_POLICY_UNREADABLE => "the SoftwareSASGeneration policy could not be read (or is not a DWORD)",
        INPUT_RELAY_EXIT_SAS_POLICY_UNWRITABLE => "the SoftwareSASGeneration policy could not be opened for services",
        INPUT_RELAY_EXIT_SAS_POLICY_NOT_RESTORED => "the SoftwareSASGeneration policy was not restored after the call, so it may still allow services",
        INPUT_RELAY_EXIT_SAS_DLL_FAILED => "SendSAS could not be loaded from sas.dll",
        _ => return Err(format!("the session 0 process ended with exit code {exit_code}")),
    };
    Err(format!("{problem} (exit code {exit_code})"))
}

/// 중계 쪽 SAS: 같은 실행 파일을 세션 0 에 SYSTEM 으로 `--input-relay-sas` 로 띄우고 끝나기를 기다린다. 물려주는 핸들은 없다 — 그 자식은
/// 입력 파이프 · 캡쳐 파이프에 닿을 일이 없다. 중계 토큰은 런처의 SYSTEM 토큰 복제라 특권은 있지만 꺼져 있을 수 있어 다시 켠다.
pub(crate) fn raise_secure_attention_in_session_zero() -> Result<String, String> {
    let own_exe = std::env::current_exe().map_err(|error| format!("this relay's own path could not be read: {error}"))?;
    let system32 = system32_dir().map_err(|error| format!("the System32 folder could not be found: {error}"))?;
    let token = open_this_process_token(TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY)
        .map_err(|error| format!("this relay's token could not be opened: {error}"))?;
    enable_token_privileges(token.as_raw_handle(), &[SE_TCB_NAME, SE_ASSIGNPRIMARYTOKEN_NAME, SE_INCREASE_QUOTA_NAME])
        .map_err(|error| format!("the privileges to start a session 0 process could not be enabled: {error}"))?;
    let process = spawn_this_exe_as_system_in_session(token.as_raw_handle(), 0, &own_exe, AGENT_INPUT_RELAY_SAS_ARG, &system32, false)
        .map_err(|error| format!("{AGENT_INPUT_RELAY_SAS_ARG} could not be started in session 0: {error}"))?;
    // SAFETY: 방금 띄운 프로세스의 핸들(CreateProcessAsUserW 가 준 전체 권한).
    match unsafe { WaitForSingleObject(process.as_raw_handle(), SECURE_ATTENTION_CHILD_WAIT_MS) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => {
            // SAFETY: 같은 핸들.
            let killed = if unsafe { TerminateProcess(process.as_raw_handle(), 1) } != 0 {
                "was killed".to_string()
            } else {
                format!("could not be killed: {}", io::Error::last_os_error())
            };
            return Err(format!("the session 0 process did not finish within {SECURE_ATTENTION_CHILD_WAIT_MS} ms and {killed}"));
        }
        _ => return Err(format!("waiting for the session 0 process failed: {}", io::Error::last_os_error())),
    }
    let mut exit_code = 0u32;
    // SAFETY: 같은 핸들, 끝난 프로세스.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut exit_code) } == 0 {
        return Err(format!("the session 0 process's exit code could not be read: {}", io::Error::last_os_error()));
    }
    secure_attention_child_outcome(exit_code)
}

// ---- 도우미 쪽 연결 ----

const RELAY_STATE_WAITING: u8 = 0;
const RELAY_STATE_CONNECTED: u8 = 1;
const RELAY_STATE_GONE: u8 = 2;

type RelayCaptureReply = (u32, Result<usize, String>);

struct RelayPipeShared {
    /// 겹친(overlapped) I/O 로 연 서버 끝. 동기 핸들이면 읽기 스레드가 막혀 있는 동안 주 스레드의 쓰기도 같은 파일 객체 잠금에 막힌다.
    pipe: OwnedHandle,
    /// 수동 리셋 이벤트 — 켜지면 대기 중인 I/O 를 취소하고 스레드가 끝난다(I/O 를 걸기 전에 켜져도 놓치지 않는다).
    stop: OwnedHandle,
    state: AtomicU8,
    /// 중계의 인사 바이트(판). 붙기 전에는 0.
    protocol: AtomicU8,
    /// 쓰기용 이벤트. 쓰는 쪽이 주 스레드(입력)와 캡쳐 감독 스레드(캡쳐 시작) 둘이라 잠근 채로 쓴다 — 두 프레임이 섞이면 스트림이 어긋난다.
    writer: Mutex<OwnedHandle>,
    /// 캡쳐 시작의 답을 기다리는 쪽. 읽기 스레드가 `capture …` 줄을 여기로 넘긴다.
    capture_replies: Mutex<Option<mpsc::Sender<RelayCaptureReply>>>,
    /// 이 도우미의 Windows 세션 — 캡쳐 파이프 이름에 싣는다.
    session_id: u32,
}

impl RelayPipeShared {
    fn stop_requested(&self) -> bool {
        // SAFETY: 살아 있는 이벤트 핸들.
        unsafe { WaitForSingleObject(self.stop.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }

    fn is_connected(&self) -> bool {
        self.state.load(Ordering::SeqCst) == RELAY_STATE_CONNECTED
    }

    fn follows_input_desktop(&self) -> bool {
        self.is_connected() && self.protocol.load(Ordering::SeqCst) >= RELAY_PROTOCOL_VERSION
    }

    /// 프레임을 통째로 쓴다. false = 다 쓰지 못했다 — 반쯤 쓴 프레임 뒤로는 스트림이 어긋나므로 연결을 끊고 중계를 버린다(읽기 스레드도
    /// 끊김을 보고 끝난다).
    fn write_frames(&self, frames: &[u8], what: &str) -> bool {
        let writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let pipe = self.pipe.as_raw_handle();
        let written = finish_overlapped_pipe_io(pipe, writer.as_raw_handle(), self.stop.as_raw_handle(), RELAY_SEND_TIMEOUT_MS, |overlapped| {
            // SAFETY: frames 는 이 I/O 가 끝날 때까지 산다(finish_overlapped_pipe_io 가 끝을 기다린다).
            unsafe { WriteFile(pipe, frames.as_ptr(), frames.len() as u32, std::ptr::null_mut(), overlapped) }
        });
        if written == Ok(frames.len() as u32) {
            return true;
        }
        agent_log!(
            "the elevated input relay stopped taking {what} ({written:?}); this agent injects and captures by itself again, so elevated windows and the secure desktop are out of reach"
        );
        self.state.store(RELAY_STATE_GONE, Ordering::SeqCst);
        // SAFETY: 살아 있는 서버 끝. 실패해도(이미 끊김) 할 일이 없다.
        unsafe { DisconnectNamedPipe(pipe) };
        false
    }
}

/// 캡쳐 감독 스레드가 중계에 캡쳐를 청할 때 쓰는 지금 세션의 연결. 세션의 `ElevatedInputRelayLink` 가 걸고, 내려놓을 때 비운다.
static ELEVATED_RELAY_FOR_CAPTURE: Mutex<Option<Arc<RelayPipeShared>>> = Mutex::new(None);

/// 판 2 중계가 붙어 있다 — 캡쳐 자식을 SYSTEM 으로 지금의 입력 데스크톱에 띄울 수 있다(부록 D-7).
pub(crate) fn elevated_relay_can_start_capture() -> bool {
    ELEVATED_RELAY_FOR_CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|shared| shared.follows_input_desktop())
}

/// 중계가 띄운 SYSTEM 캡쳐 자식. 핸들 권한은 SYNCHRONIZE · 조회 · 종료뿐이다.
pub(crate) struct RelayedCaptureProcess {
    process: OwnedHandle,
    id: u32,
}

impl RelayedCaptureProcess {
    /// 중계가 답한 핸들 값을 넘겨받는다. 프로세스 핸들이 아니면 넘겨받지 않는다 — 이 프로세스의 다른 핸들을 닫게 될 수 있다.
    fn adopt(handle_value: usize) -> Result<Self, String> {
        let handle = handle_value as HANDLE;
        // SAFETY: 프로세스 핸들이 아니면 0 을 줄 뿐 아무것도 바꾸지 않는다.
        let id = unsafe { GetProcessId(handle) };
        if id == 0 {
            return Err(format!("the relay answered with handle {handle_value}, which is not a process handle here: {}", io::Error::last_os_error()));
        }
        // SAFETY: 중계가 이 프로세스 안에 만들어 준 프로세스 핸들 — 이제 이것이 닫는다.
        Ok(Self { process: unsafe { OwnedHandle::from_raw_handle(handle) }, id })
    }

    /// 이 프로세스가 직접 띄운 자식(`start_capture_child_as_system_on`).
    fn owned(process: OwnedHandle) -> Result<Self, String> {
        // SAFETY: CreateProcessW 가 준 살아 있는 프로세스 핸들.
        let id = unsafe { GetProcessId(process.as_raw_handle()) };
        if id == 0 {
            return Err(format!("the capture child's process id could not be read: {}", io::Error::last_os_error()));
        }
        Ok(Self { process, id })
    }

    pub(crate) fn id(&self) -> u32 {
        self.id
    }

    /// Ok(Some(code)) = 끝났다.
    pub(crate) fn try_exit_code(&self) -> io::Result<Option<i32>> {
        // SAFETY: SYNCHRONIZE 권한이 있는 살아 있는 핸들.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => {
                let mut code = 0u32;
                // SAFETY: PROCESS_QUERY_LIMITED_INFORMATION 권한이 있다.
                if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(code as i32))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// 이미 끝났으면 아무것도 하지 않는다.
    pub(crate) fn kill(&self) -> io::Result<()> {
        // SAFETY: PROCESS_TERMINATE 권한이 있다.
        if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // 끝난 프로세스에는 TerminateProcess 가 접근 거부로 실패한다 — 그것은 실패가 아니다.
        match self.try_exit_code() {
            Ok(Some(_)) => Ok(()),
            _ => Err(error),
        }
    }

    /// 끝나기를 `RELAYED_CAPTURE_EXIT_WAIT_MS` 까지 기다린다.
    pub(crate) fn wait(&self) -> io::Result<()> {
        // SAFETY: SYNCHRONIZE 권한이 있다.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), RELAYED_CAPTURE_EXIT_WAIT_MS) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => Err(io::Error::new(io::ErrorKind::TimedOut, format!("it did not exit within {RELAYED_CAPTURE_EXIT_WAIT_MS} ms"))),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

pub(crate) struct RelayedCaptureChild {
    pub(crate) process: RelayedCaptureProcess,
    /// FLV 출력 — 감독 루프가 net 으로 옮긴다.
    pub(crate) stdout: File,
    /// 캡쳐 자식의 사유 줄 — 감독 루프가 도우미 로그로 옮긴다.
    pub(crate) stderr: File,
    /// gsc 자식의 장 요청(9바이트 메시지) — 감독 루프가 쓴다. H.264 자식은 None.
    pub(crate) stdin: Option<File>,
}

/// 판 2 중계에 캡쳐 자식을 청한다: stdout · stderr 파이프를 만들고, 제어 프레임을 보내고, 답을 기한까지 기다린다. Err = 이유(호출자가 그
/// 한 번은 이 사용자 토큰으로 띄운다).
pub(crate) fn start_capture_child_through_relay(run: u32, args: &[String]) -> Result<RelayedCaptureChild, String> {
    let shared = ELEVATED_RELAY_FOR_CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("no elevated input relay is attached to this session")?;
    if !shared.follows_input_desktop() {
        return Err("the elevated input relay is not connected with protocol 2".to_string());
    }
    let frame = encode_relay_capture_start_frame(run, args)?;
    let agent_process_id = std::process::id();
    // 동기 핸들로 만든다 — 읽는 쪽이 `File` 이다(std 는 겹친 I/O 핸들의 대기 중인 읽기에서 프로세스를 끝낸다).
    let create = |stream| {
        let name = relay_capture_pipe_name(shared.session_id, agent_process_id, run, stream);
        create_elevated_input_relay_pipe(&name, false).map_err(|error| format!("pipe {name} could not be created: {error}"))
    };
    let (stdout, stderr) = (create(RelayCaptureStream::Stdout)?, create(RelayCaptureStream::Stderr)?);
    let stdin = if crate::native_capture::capture_args_take_screen_requests(args) { Some(create(RelayCaptureStream::Stdin)?) } else { None };
    let (replies, wait_reply) = mpsc::channel();
    *shared.capture_replies.lock().unwrap_or_else(|e| e.into_inner()) = Some(replies);
    let reply = if shared.write_frames(&frame, "a capture start") {
        wait_for_relay_capture_reply(&wait_reply, run)
    } else {
        Err("the capture start could not be written to the relay".to_string())
    };
    *shared.capture_replies.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // 기한과 비우기 사이에 온 답은 받는 쪽이 없다 — 늦게 띄운 자식은 내린다.
    while let Ok((late_run, outcome)) = wait_reply.try_recv() {
        discard_relay_capture_outcome(late_run, outcome, "it came after the wait ended");
    }
    let process = RelayedCaptureProcess::adopt(reply?)?;
    Ok(RelayedCaptureChild { process, stdout: File::from(stdout), stderr: File::from(stderr), stdin: stdin.map(File::from) })
}

/// `--logon-child`(이 도우미가 SYSTEM 이다, remote-logon-screen §4.2 캡쳐 경로 · 검토 I5): 중계 없이 캡쳐 자식을 `input_desktop` 에 SYSTEM 으로
/// 띄운다. 어느 데스크톱에 띄울지(Winlogon 한정 규칙)는 호출자가 정한다 — 판정한 그 이름에 띄워야 판정과 실행 사이에 데스크톱이 바뀌어도
/// 사용자 데스크톱을 잡지 않는다. 자식은 잡에 따로 넣지 않는다: 이 도우미가 든 잡(도우미 수명 잡 · 서비스 잡)에 태어나 도우미와 같이 끝난다.
pub(crate) fn start_capture_child_as_system_on(input_desktop: Option<&str>, args: &[String]) -> Result<RelayedCaptureChild, String> {
    if let Some(refusal) = relay_capture_args_refusal(args) {
        return Err(refusal);
    }
    let own_exe = std::env::current_exe().map_err(|error| format!("this agent's own path could not be read: {error}"))?;
    let system32 = system32_dir().map_err(|error| format!("the System32 folder could not be read: {error}"))?;
    let pipe = |child_reads, what| crate::logon_service_win32::child_pipe(child_reads, what).map_err(|error| error.to_string());
    let ((stdout, child_stdout), (stderr, child_stderr)) = (pipe(false, "capture child stdout")?, pipe(false, "capture child stderr")?);
    let (stdin, child_stdin) = if crate::native_capture::capture_args_take_screen_requests(args) {
        let (ours, childs) = pipe(true, "capture child stdin")?;
        (Some(ours), Some(childs))
    } else {
        (None, None)
    };
    let desktop = relay_capture_desktop_path(input_desktop);
    let (process, thread) = create_suspended_relay_capture_child(&own_exe, args, &system32, &desktop, child_stdin.as_ref(), &child_stdout, &child_stderr)
        .map_err(|error| format!("{} could not be started on {desktop}: {error}", own_exe.display()))?;
    // 자식 쪽 사본은 자식만 쓴다 — 쥐고 있으면 자식이 끝나도 출력 읽기가 끝(EOF)을 보지 못하고, stdin 을 닫아도 자식이 끝을 보지 못한다.
    drop((child_stdin, child_stdout, child_stderr));
    // SAFETY: CreateProcessW 가 준 첫 스레드 핸들.
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        let error = io::Error::last_os_error();
        // SAFETY: 방금 띄운 멈춘 자식. 실패해도 잡이 도우미와 같이 거둔다.
        unsafe { TerminateProcess(process.as_raw_handle(), 1) };
        return Err(format!("the capture child could not be resumed: {error}"));
    }
    Ok(RelayedCaptureChild { process: RelayedCaptureProcess::owned(process)?, stdout: File::from(stdout), stderr: File::from(stderr), stdin: stdin.map(File::from) })
}

fn wait_for_relay_capture_reply(replies: &mpsc::Receiver<RelayCaptureReply>, run: u32) -> Result<usize, String> {
    let deadline = Instant::now() + RELAY_CAPTURE_REPLY_TIMEOUT;
    loop {
        match replies.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((answered, outcome)) if answered == run => return outcome.map_err(|reason| format!("the relay refused: {reason}")),
            Ok((late_run, outcome)) => discard_relay_capture_outcome(late_run, outcome, "an earlier request already gave up on it"),
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(format!("the relay did not answer within {} ms", RELAY_CAPTURE_REPLY_TIMEOUT.as_millis())),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("the relay link went away while waiting for the answer".to_string()),
        }
    }
}

/// 기다리는 쪽이 없는 캡쳐 시작의 답. 띄운 자식은 내린다 — 그 출력 파이프는 이미 닫혔다.
fn discard_relay_capture_outcome(run: u32, outcome: Result<usize, String>, why: &str) {
    match outcome.and_then(RelayedCaptureProcess::adopt) {
        Ok(process) => {
            if let Err(error) = process.kill() {
                agent_log!("a late SYSTEM capture child {} (run {run}) was not stopped: {error}", process.id());
            }
            agent_log!("the elevated input relay started capture run {run} too late ({why}); that capture child was stopped");
        }
        Err(reason) => agent_log!("the elevated input relay's answer to capture run {run} was dropped ({why}): {reason}"),
    }
}

/// 읽기 스레드가 받은 `capture …` 답을 기다리는 쪽에 넘긴다.
fn hand_over_relay_capture_reply(shared: &RelayPipeShared, run: u32, outcome: Result<usize, String>) {
    let waiter = shared.capture_replies.lock().unwrap_or_else(|e| e.into_inner());
    let undelivered = match waiter.as_ref() {
        Some(waiter) => waiter.send((run, outcome)).err().map(|unsent| unsent.0),
        None => Some((run, outcome)),
    };
    drop(waiter);
    if let Some((run, outcome)) = undelivered {
        discard_relay_capture_outcome(run, outcome, "nobody was waiting for it");
    }
}

pub(crate) fn create_manual_reset_event() -> io::Result<OwnedHandle> {
    // SAFETY: 이름 없는 수동 리셋 이벤트, 처음은 꺼짐.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 방금 만든 핸들 — 이제 OwnedHandle 이 닫는다.
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

/// 겹친 I/O 하나를 걸고 끝날 때까지 기다린다. `stop` 이 켜지거나 기한이 지나면 그 I/O 를 취소하고 취소가 끝난 결과를 돌려준다.
/// Ok = 옮긴 바이트 수, Err = Win32 오류 코드.
fn finish_overlapped_pipe_io(pipe: HANDLE, event: HANDLE, stop: HANDLE, timeout_ms: u32, start: impl FnOnce(*mut OVERLAPPED) -> BOOL) -> Result<u32, u32> {
    // SAFETY: 0 으로 둔 OVERLAPPED 에 이벤트만 단다. 이 함수가 끝나기 전에 I/O 가 끝나므로(취소해도 결과를 기다린다) 스택에 둬도 된다.
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event;
    if start(&mut overlapped) == 0 {
        // SAFETY: 바로 앞 호출의 오류 코드.
        let error = unsafe { GetLastError() };
        if error != ERROR_IO_PENDING {
            return Err(error);
        }
        let handles = [event, stop];
        // SAFETY: 두 핸들 모두 살아 있다.
        if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) } != WAIT_OBJECT_0 {
            // SAFETY: 이 OVERLAPPED 로 건 I/O 만 취소한다. 이미 끝났으면 실패하는데, 그래도 아래에서 결과를 읽는다.
            unsafe { CancelIoEx(pipe, &overlapped) };
        }
    }
    let mut transferred = 0u32;
    // SAFETY: 끝날 때까지 기다린다(bWait) — 그 뒤에야 overlapped 를 놓을 수 있다.
    if unsafe { GetOverlappedResult(pipe, &overlapped, &mut transferred, 1) } == 0 {
        // SAFETY: 바로 앞 호출의 오류 코드.
        return Err(unsafe { GetLastError() });
    }
    Ok(transferred)
}

/// SYSTEM 만 접속할 수 있는 단일 인스턴스 파이프. 같은 이름이 이미 있으면(다른 프로세스가 먼저 만들었으면) 만들지 않는다.
/// 입력 파이프는 겹친 I/O(`overlapped`), 캡쳐 출력 파이프는 동기 핸들이다.
fn create_elevated_input_relay_pipe(name: &str, overlapped: bool) -> io::Result<OwnedHandle> {
    let sddl = wide_nul(OsStr::new("D:P(A;;GA;;;SY)"));
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: sddl 은 NUL 로 끝난다. 성공하면 LocalAlloc 한 설명자를 준다 — 아래에서 한 번 LocalFree.
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
    let name = wide_nul(OsStr::new(name));
    let mut attempts = 0;
    let created = loop {
        // SAFETY: name · attributes 는 호출 동안 산다.
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | if overlapped { FILE_FLAG_OVERLAPPED } else { 0 },
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64 * 1024,
                64 * 1024,
                0,
                &attributes,
            )
        };
        if pipe != INVALID_HANDLE_VALUE {
            // SAFETY: 방금 만든 핸들 — 이제 OwnedHandle 이 닫는다.
            break Ok(unsafe { OwnedHandle::from_raw_handle(pipe) });
        }
        let error = io::Error::last_os_error();
        attempts += 1;
        let busy = matches!(error.raw_os_error(), Some(code) if code as u32 == ERROR_ACCESS_DENIED || code as u32 == ERROR_PIPE_BUSY);
        if !busy || attempts >= RELAY_PIPE_CREATE_ATTEMPTS {
            break Err(error);
        }
        std::thread::sleep(RELAY_PIPE_CREATE_RETRY);
    };
    // SAFETY: 위에서 받은 설명자를 한 번 놓는다. 파이프는 만들 때 사본을 떠 둔다.
    unsafe { LocalFree(descriptor) };
    created
}

/// 도우미 쪽: 세션 동안 권한 입력 중계를 부르고, 붙으면 입력을 그쪽으로 보낸다. 내려놓으면(Drop) 파이프가 닫혀 중계가 끝난다.
pub(crate) struct ElevatedInputRelayLink {
    shared: Arc<RelayPipeShared>,
    waiter: Option<std::thread::JoinHandle<()>>,
}

impl ElevatedInputRelayLink {
    /// 파이프를 만들고 예약 작업에 중계를 요청한다. 연결은 뒤에서 기다린다 — 기한은 없다(오지 않으면 세션 끝까지 도우미가 직접 넣는다).
    pub(crate) fn request(session_id: u32) -> Option<Self> {
        let schtasks = match system32_dir() {
            Ok(dir) => dir.join("schtasks.exe"),
            Err(error) => {
                agent_log!("the elevated input relay was not requested: the System32 folder could not be read: {error}");
                return None;
            }
        };
        let pipe_name = elevated_input_relay_pipe_name(session_id);
        let pipe = match create_elevated_input_relay_pipe(&pipe_name, true) {
            Ok(pipe) => pipe,
            Err(error) => {
                agent_log!("the elevated input relay was not requested: pipe {pipe_name} could not be created: {error}");
                return None;
            }
        };
        let events = create_manual_reset_event().and_then(|stop| Ok((stop, create_manual_reset_event()?)));
        let (stop, write_event) = match events {
            Ok(events) => events,
            Err(error) => {
                agent_log!("the elevated input relay was not requested: an event could not be created: {error}");
                return None;
            }
        };
        let shared = Arc::new(RelayPipeShared {
            pipe,
            stop,
            state: AtomicU8::new(RELAY_STATE_WAITING),
            protocol: AtomicU8::new(0),
            writer: Mutex::new(write_event),
            capture_replies: Mutex::new(None),
            session_id,
        });
        let waiter_shared = Arc::clone(&shared);
        match std::thread::Builder::new().name("gpv-agent-input-relay".into()).spawn(move || wait_for_elevated_input_relay(&waiter_shared, &schtasks)) {
            Ok(waiter) => {
                *ELEVATED_RELAY_FOR_CAPTURE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&shared));
                Some(Self { shared, waiter: Some(waiter) })
            }
            Err(error) => {
                agent_log!("the elevated input relay was not requested: its thread did not start: {error}");
                None
            }
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.shared.is_connected()
    }

    /// 판 2 중계가 붙어 있다 — 입력이 보안 데스크톱(UAC · 암호 입력)까지 따라간다.
    pub(crate) fn follows_input_desktop(&self) -> bool {
        self.shared.follows_input_desktop()
    }

    /// 붙어 있을 때만 보낸다. false = 보내지 못했다 — 호출자가 그 묶음을 직접 넣는다.
    pub(crate) fn send(&self, inputs: &[INPUT]) -> bool {
        if !self.is_connected() {
            return false;
        }
        if inputs.is_empty() {
            return true;
        }
        self.shared.write_frames(&encode_relay_frames(inputs), "input")
    }

    /// 판 2 중계에 SAS 를 청한다. 결과는 중계가 사유 한 줄로 되써 도우미 로그에 남는다. false = 붙어 있지 않거나 판 1 이라 보내지 않았다.
    pub(crate) fn send_secure_attention(&self) -> bool {
        self.follows_input_desktop() && self.shared.write_frames(&[RELAY_CONTROL_FRAME, RELAY_CONTROL_SECURE_ATTENTION], "a Ctrl+Alt+Del request")
    }
}

impl Drop for ElevatedInputRelayLink {
    fn drop(&mut self) {
        {
            let mut for_capture = ELEVATED_RELAY_FOR_CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
            if for_capture.as_ref().is_some_and(|shared| Arc::ptr_eq(shared, &self.shared)) {
                *for_capture = None;
            }
        }
        // SAFETY: 살아 있는 이벤트 핸들. 읽기 스레드의 모든 대기가 이 이벤트를 같이 본다 — 그래서 join 이 걸리지 않는다.
        unsafe { SetEvent(self.shared.stop.as_raw_handle()) };
        if let Some(waiter) = self.waiter.take() {
            if waiter.join().is_err() {
                agent_log!("the elevated input relay thread panicked");
            }
        }
        // 파이프는 shared 가 내려가며 닫힌다 — 중계가 EOF 를 보고 끝난다.
    }
}

/// `schtasks /Run` 을 돌린다. 중지 요청이 오면 기다리지 않고 그 프로세스를 내린다. Ok(None) = 중지됐다.
fn run_remote_input_task(schtasks: &Path, stop: HANDLE) -> io::Result<Option<std::process::ExitStatus>> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(schtasks)
        .args(["/Run", "/TN", REMOTE_INPUT_TASK_NAME])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let handles = [child.as_raw_handle(), stop];
    // SAFETY: 두 핸들 모두 살아 있다(child 는 이 함수 끝까지 산다).
    if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) } != WAIT_OBJECT_0 {
        // 이미 끝났으면 kill 이 실패한다 — 어느 쪽이든 아래 wait 가 거둔다.
        let _ = child.kill();
        child.wait()?;
        return Ok(None);
    }
    child.wait().map(Some)
}

fn wait_for_elevated_input_relay(shared: &RelayPipeShared, schtasks: &Path) {
    let gone = |why: std::fmt::Arguments| {
        shared.state.store(RELAY_STATE_GONE, Ordering::SeqCst);
        agent_log!("{why}");
    };
    let pipe = shared.pipe.as_raw_handle();
    let stop = shared.stop.as_raw_handle();
    match run_remote_input_task(schtasks, stop) {
        Ok(None) => return,
        Ok(Some(status)) if status.success() => {}
        Ok(Some(status)) => return gone(format_args!("the elevated input relay is not installed ({} /Run {REMOTE_INPUT_TASK_NAME:?} exited with {status}) — elevated windows do not get input", schtasks.display())),
        Err(error) => return gone(format_args!("the elevated input relay is not installed ({} could not run: {error}) — elevated windows do not get input", schtasks.display())),
    }
    let event = match create_manual_reset_event() {
        Ok(event) => event,
        Err(error) => return gone(format_args!("the elevated input relay is not used: an event could not be created: {error}")),
    };
    let event = event.as_raw_handle();
    let connected = finish_overlapped_pipe_io(pipe, event, stop, INFINITE, |overlapped| {
        // SAFETY: 살아 있는 서버 끝.
        unsafe { ConnectNamedPipe(pipe, overlapped) }
    });
    // 중계가 ConnectNamedPipe 보다 먼저 붙었으면 ERROR_PIPE_CONNECTED 로 온다 — 그것도 연결이다.
    if shared.stop_requested() {
        return;
    }
    if let Err(code) = connected.or_else(|code| if code == ERROR_PIPE_CONNECTED { Ok(0) } else { Err(code) }) {
        return gone(format_args!("the elevated input relay did not connect (OS error {code})"));
    }
    let mut buffer = [0u8; 512];
    let read = |buffer: &mut [u8]| {
        finish_overlapped_pipe_io(pipe, event, stop, INFINITE, |overlapped| {
            // SAFETY: buffer 는 이 I/O 가 끝날 때까지 산다.
            unsafe { ReadFile(pipe, buffer.as_mut_ptr(), buffer.len() as u32, std::ptr::null_mut(), overlapped) }
        })
    };
    match read(&mut buffer[..1]) {
        Ok(1) if buffer[0] == RELAY_PROTOCOL_VERSION || buffer[0] == RELAY_PROTOCOL_VERSION_INPUT_ONLY => shared.protocol.store(buffer[0], Ordering::SeqCst),
        greeting => {
            if shared.stop_requested() {
                return;
            }
            gone(format_args!("the elevated input relay did not greet as expected ({greeting:?}, byte {}); it is not used", buffer[0]));
            // SAFETY: 살아 있는 서버 끝 — 붙은 것을 끊어 둔다.
            unsafe { DisconnectNamedPipe(pipe) };
            return;
        }
    }
    shared.state.store(RELAY_STATE_CONNECTED, Ordering::SeqCst);
    if buffer[0] == RELAY_PROTOCOL_VERSION {
        agent_log!("the elevated input relay is connected — input and capture now reach elevated windows, UAC prompts and the lock screen too");
    } else {
        agent_log!("the elevated input relay is connected with protocol {} — input now reaches elevated windows, but not UAC prompts or the lock screen", buffer[0]);
    }
    let mut pending = Vec::new();
    loop {
        let received = match read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(received) => received as usize,
        };
        pending.extend_from_slice(&buffer[..received]);
        while let Some(end) = pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).take(end.min(RELAY_REPORT_LINE_MAX_BYTES)).collect();
            match std::str::from_utf8(&line).ok().and_then(parse_relay_capture_reply) {
                Some((run, outcome)) => hand_over_relay_capture_reply(shared, run, outcome),
                None => agent_log!("elevated input relay: {}", line.escape_ascii()),
            }
        }
        if pending.len() > RELAY_REPORT_LINE_MAX_BYTES {
            agent_log!("elevated input relay: {} (cut)", pending[..RELAY_REPORT_LINE_MAX_BYTES].escape_ascii());
            pending.clear();
        }
    }
    if !shared.stop_requested() {
        gone(format_args!("the elevated input relay went away; this agent injects by itself again, so elevated windows no longer get input"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT_0, INPUT_HARDWARE, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_WHEEL};

    fn key_input(scancode: u16, flags: u32) -> INPUT {
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0, wScan: scancode, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
    }

    fn wheel_input(mouse_data: i32) -> INPUT {
        INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 3, dy: -4, mouseData: mouse_data as u32, dwFlags: MOUSEEVENTF_WHEEL, time: 0, dwExtraInfo: 0 } } }
    }

    /// 비교용 — INPUT 에는 PartialEq 가 없다.
    fn described(input: &INPUT) -> (u32, [u8; INPUT_BYTES]) {
        (input.r#type, relay_input_bytes(input))
    }

    struct FakeAgentPipe {
        from_agent: io::Cursor<Vec<u8>>,
        to_agent: Vec<u8>,
    }

    impl Read for FakeAgentPipe {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.from_agent.read(buffer)
        }
    }

    impl Write for FakeAgentPipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.to_agent.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    type InsertedBatches = Vec<Vec<(u32, [u8; INPUT_BYTES])>>;

    fn relay_over_with(
        from_agent: Vec<u8>,
        inserted_of: impl Fn(usize) -> usize,
        follow_input_desktop: impl FnMut() -> Option<String>,
        start_capture: impl FnMut(u32, &[String]) -> Result<usize, String>,
        raise_secure_attention: impl FnMut() -> Result<String, String>,
    ) -> (InputRelayEnd, InsertedBatches, Vec<u8>) {
        let mut pipe = FakeAgentPipe { from_agent: io::Cursor::new(from_agent), to_agent: Vec::new() };
        let mut inserted = Vec::new();
        let end = serve_elevated_input_relay(
            &mut pipe,
            follow_input_desktop,
            |inputs| {
                inserted.push(inputs.iter().map(described).collect::<Vec<_>>());
                let count = inserted_of(inputs.len());
                WindowsSendInputOutcome { inserted: count, os_error: (count < inputs.len()).then_some(5) }
            },
            start_capture,
            raise_secure_attention,
        );
        (end, inserted, pipe.to_agent)
    }

    fn relay_over(from_agent: Vec<u8>, inserted_of: impl Fn(usize) -> usize) -> (InputRelayEnd, InsertedBatches, Vec<u8>) {
        relay_over_with(
            from_agent,
            inserted_of,
            || None,
            |run, _| panic!("capture run {run} was started without being asked for"),
            || panic!("SendSAS was called without being asked for"),
        )
    }

    fn frame_inputs(frame: RelayFrame) -> Vec<INPUT> {
        match frame {
            RelayFrame::Inputs(inputs) => inputs,
            RelayFrame::StartCapture { run, .. } => panic!("an input frame was read as capture start {run}"),
            RelayFrame::SecureAttention => panic!("an input frame was read as a Ctrl+Alt+Del request"),
        }
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    /// `capture_args` 가 조립하는 모양 그대로.
    fn canonical_capture_args() -> Vec<String> {
        strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "mf-hw", "--size", "1920x1080", "--fps", "60", "--max-kbps", "8000"])
    }

    #[test]
    fn the_relay_pipe_is_named_after_the_windows_session() {
        assert_eq!(elevated_input_relay_pipe_name(1), r"\\.\pipe\gitpervisor-remote-input-relay-1");
        assert_eq!(elevated_input_relay_pipe_name(4_000_000_000), r"\\.\pipe\gitpervisor-remote-input-relay-4000000000");
    }

    #[test]
    fn frames_carry_at_most_64_inputs_and_round_trip_field_by_field() {
        let inputs: Vec<INPUT> = (0..130).map(|n| if n % 2 == 0 { key_input(n, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP) } else { wheel_input(-120) }).collect();
        let frames = encode_relay_frames(&inputs);
        assert_eq!(frames.len(), 3 + 130 * INPUT_BYTES);
        assert_eq!(frames[0], 64);
        assert_eq!(frames[1 + 64 * INPUT_BYTES], 64);
        assert_eq!(frames[2 + 128 * INPUT_BYTES], 2);
        let mut link = io::Cursor::new(frames);
        let mut decoded = Vec::new();
        while let Some(frame) = read_relay_frame(&mut link).unwrap() {
            decoded.extend(frame_inputs(frame));
        }
        assert_eq!(decoded.iter().map(described).collect::<Vec<_>>(), inputs.iter().map(described).collect::<Vec<_>>());
        // 필드가 제자리에 실렸다 — 음수 휠은 DWORD 에 2의 보수 그대로
        let mouse = unsafe { decoded[1].Anonymous.mi };
        assert_eq!((mouse.dx, mouse.dy, mouse.mouseData, mouse.dwFlags), (3, -4, 0xffff_ff88, MOUSEEVENTF_WHEEL));
        let key = unsafe { decoded[128].Anonymous.ki };
        assert_eq!((key.wScan, key.dwFlags), (128, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP));
        assert!(encode_relay_frames(&[]).is_empty());
    }

    #[test]
    fn frames_with_a_bad_count_or_input_type_are_refused() {
        let frame_of = |count: u8, inputs: &[INPUT]| {
            let mut frame = vec![count];
            for input in inputs {
                frame.extend_from_slice(&relay_input_bytes(input));
            }
            frame
        };
        let read = |bytes: Vec<u8>| read_relay_frame(&mut io::Cursor::new(bytes)).map(|frame| frame.map(|frame| frame_inputs(frame).len()));
        assert_eq!(read(frame_of(1, &[key_input(0x1e, KEYEVENTF_SCANCODE)])), Ok(Some(1)));
        // 개수 0 은 제어 프레임의 머리다 — 종류를 모르면 거부한다
        assert_eq!(read(vec![0, 7]), Err("a control frame of unknown kind 7".to_string()));
        assert_eq!(read(vec![65]), Err("a frame announced 65 inputs (1..=64 allowed)".to_string()));
        // 하드웨어 입력 하나가 섞이면 프레임 전체를 버린다
        let hardware = INPUT { r#type: INPUT_HARDWARE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: 0, time: 0, dwExtraInfo: 0 } } };
        assert_eq!(read(frame_of(2, &[key_input(0x1e, 0), hardware])), Err("a frame carried an input of type 2".to_string()));
        let mut unknown_type = frame_of(1, &[key_input(0x1e, 0)]);
        unknown_type[1..5].copy_from_slice(&7u32.to_ne_bytes());
        assert_eq!(read(unknown_type), Err("a frame carried an input of type 7".to_string()));
        // 끊긴 프레임은 위반이 아니라 닫힌 링크다 — 도우미가 죽은 것이다
        let mut cut = frame_of(2, &[key_input(1, 0), key_input(2, 0)]);
        cut.truncate(cut.len() - 1);
        assert_eq!(read(cut), Ok(None));
        assert_eq!(read(Vec::new()), Ok(None));
    }

    #[test]
    fn the_relay_greets_inserts_each_frame_and_ends_when_the_agent_closes_the_pipe() {
        let first = [key_input(0x2a, KEYEVENTF_SCANCODE), wheel_input(120)];
        let second = [key_input(0x2a, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)];
        let mut from_agent = encode_relay_frames(&first);
        from_agent.extend(encode_relay_frames(&second));
        let (end, inserted, to_agent) = relay_over(from_agent, |count| count);
        assert!(matches!(end, InputRelayEnd::LinkClosed), "{end:?}");
        assert_eq!(inserted, [first.iter().map(described).collect::<Vec<_>>(), second.iter().map(described).collect()]);
        // 다 넣었으면 인사 바이트 말고는 되쓰는 것이 없다
        assert_eq!(to_agent, [RELAY_PROTOCOL_VERSION]);
    }

    #[test]
    fn the_relay_reports_inputs_sendinput_did_not_take_once_then_as_a_periodic_total() {
        let batch = [key_input(1, 0), key_input(2, 0), key_input(3, 0)];
        let mut from_agent = encode_relay_frames(&batch);
        from_agent.extend(encode_relay_frames(&batch));
        let (end, inserted, to_agent) = relay_over(from_agent, |count| count - 1);
        assert!(matches!(end, InputRelayEnd::LinkClosed), "{end:?}");
        assert_eq!(inserted.len(), 2);
        assert_eq!(to_agent[0], RELAY_PROTOCOL_VERSION);
        let reports = std::str::from_utf8(&to_agent[1..]).unwrap();
        // 처음 한 번은 바로, 둘째는 간격 안이라 합계에 쌓이기만 한다
        assert_eq!(reports.lines().count(), 1, "{reports}");
        assert!(reports.ends_with('\n') && reports.contains("1 were not inserted by SendInput (last OS error 5)"), "{reports}");
    }

    #[test]
    fn the_relay_drops_the_link_on_a_frame_it_does_not_accept() {
        let mut from_agent = encode_relay_frames(&[key_input(1, 0)]);
        from_agent.extend([RELAY_CONTROL_FRAME, 9]);
        from_agent.extend(encode_relay_frames(&[key_input(2, 0)]));
        let (end, inserted, _) = relay_over(from_agent, |count| count);
        assert!(matches!(end, InputRelayEnd::ProtocolViolation(ref problem) if problem.contains("unknown kind 9")), "{end:?}");
        // 어긴 프레임 뒤의 것은 넣지 않는다
        assert_eq!(inserted.len(), 1);
    }

    #[test]
    fn a_capture_start_frame_round_trips_and_bad_ones_are_refused() {
        let args = canonical_capture_args();
        let frame = encode_relay_capture_start_frame(4_000_000_001, &args).unwrap();
        assert_eq!(&frame[..2], [RELAY_CONTROL_FRAME, RELAY_CONTROL_START_CAPTURE]);
        assert_eq!(&frame[2..6], 4_000_000_001u32.to_le_bytes());
        match read_relay_frame(&mut io::Cursor::new(frame.clone())) {
            Ok(Some(RelayFrame::StartCapture { run, args: decoded })) => assert_eq!((run, decoded), (4_000_000_001, args.clone())),
            Ok(Some(RelayFrame::Inputs(_))) => panic!("a capture start was read as inputs"),
            other => panic!("{:?}", other.map(|frame| frame.is_some())),
        }
        let read_error = |bytes: Vec<u8>| read_relay_frame(&mut io::Cursor::new(bytes)).err();
        // 인자 길이 상한 · UTF-8 아님
        let mut too_long = vec![RELAY_CONTROL_FRAME, RELAY_CONTROL_START_CAPTURE, 1, 0, 0, 0];
        too_long.extend_from_slice(&(RELAY_CAPTURE_ARGS_MAX_BYTES as u16 + 1).to_le_bytes());
        assert_eq!(read_error(too_long), Some("a capture start announced 4097 bytes of arguments (4096 allowed)".to_string()));
        let mut not_utf8 = vec![RELAY_CONTROL_FRAME, RELAY_CONTROL_START_CAPTURE, 1, 0, 0, 0, 2, 0];
        not_utf8.extend_from_slice(&[0xff, 0xfe]);
        assert_eq!(read_error(not_utf8), Some("the capture start arguments are not UTF-8".to_string()));
        // 끊긴 제어 프레임은 닫힌 링크다
        assert!(matches!(read_relay_frame(&mut io::Cursor::new(frame[..frame.len() - 1].to_vec())), Ok(None)));
        assert!(matches!(read_relay_frame(&mut io::Cursor::new(vec![RELAY_CONTROL_FRAME])), Ok(None)));
        // 보내는 쪽도 같은 규칙을 지킨다
        assert!(encode_relay_capture_start_frame(1, &strings(&["--capture", "a\0b"])).is_err());
        assert!(encode_relay_capture_start_frame(1, &[NATIVE_CAPTURE_ARG.to_string(), "x".repeat(RELAY_CAPTURE_ARGS_MAX_BYTES)]).is_err());
    }

    #[test]
    fn the_relay_answers_a_capture_start_on_the_same_stream_and_keeps_taking_input() {
        let mut from_agent = encode_relay_capture_start_frame(3, &canonical_capture_args()).unwrap();
        from_agent.extend(encode_relay_frames(&[key_input(1, 0)]));
        from_agent.extend(encode_relay_capture_start_frame(4, &strings(&["--capture"])).unwrap());
        let mut asked = Vec::new();
        let (end, inserted, to_agent) = relay_over_with(
            from_agent,
            |count| count,
            || Some("the input desktop could not be followed: test".to_string()),
            |run, args| {
                asked.push(run);
                if run == 3 { Ok(0x1234) } else { Err(format!("{} arguments\nrefused", args.len())) }
            },
            || panic!("SendSAS was called without being asked for"),
        );
        assert!(matches!(end, InputRelayEnd::LinkClosed), "{end:?}");
        assert_eq!(asked, [3, 4]);
        assert_eq!(inserted.len(), 1);
        assert_eq!(to_agent[0], RELAY_PROTOCOL_VERSION);
        let lines: Vec<&str> = std::str::from_utf8(&to_agent[1..]).unwrap().lines().collect();
        // 답 줄 안의 줄바꿈은 지워져 한 줄로 간다 — 도우미가 줄 단위로 가른다
        assert_eq!(lines, ["capture 3 started 4660", "the input desktop could not be followed: test", "capture 4 refused 1 arguments refused"]);
        assert_eq!(parse_relay_capture_reply(lines[0]), Some((3, Ok(4660))));
        assert_eq!(parse_relay_capture_reply(lines[2]), Some((4, Err("1 arguments refused".to_string()))));
        assert_eq!(parse_relay_capture_reply(lines[1]), None);
    }

    #[test]
    fn a_ctrl_alt_del_request_raises_the_sas_at_most_once_a_second_and_reports_each_outcome() {
        let request = [RELAY_CONTROL_FRAME, RELAY_CONTROL_SECURE_ATTENTION];
        assert!(matches!(read_relay_frame(&mut io::Cursor::new(request.to_vec())), Ok(Some(RelayFrame::SecureAttention))));
        // 연타한 두 번째는 부르지 않는다 — 그 사이의 입력은 그대로 넣는다
        let mut from_agent = request.to_vec();
        from_agent.extend(encode_relay_frames(&[key_input(1, 0)]));
        from_agent.extend(request);
        let mut raised = 0;
        let (end, inserted, to_agent) = relay_over_with(
            from_agent,
            |count| count,
            || None,
            |run, _| panic!("capture run {run} was started without being asked for"),
            || {
                raised += 1;
                Err("HKLM\\x could not be opened (OS error 5)\r\n".to_string())
            },
        );
        assert!(matches!(end, InputRelayEnd::LinkClosed), "{end:?}");
        assert_eq!((raised, inserted.len()), (1, 1));
        let lines: Vec<&str> = std::str::from_utf8(&to_agent[1..]).unwrap().lines().collect();
        assert_eq!(lines, ["Ctrl+Alt+Del was not raised: HKLM\\x could not be opened (OS error 5)  ", "a Ctrl+Alt+Del request came within 1000 ms of the previous one and was ignored"]);
        assert_eq!(secure_attention_reply_line(&Ok("restored".to_string())), "Ctrl+Alt+Del: SendSAS was called (restored)\n");

        let now = Instant::now();
        assert!(secure_attention_is_due(None, now));
        assert!(!secure_attention_is_due(Some(now), now + Duration::from_millis(999)));
        assert!(secure_attention_is_due(Some(now), now + SECURE_ATTENTION_MIN_INTERVAL));
    }

    #[test]
    fn the_session_zero_sas_child_exit_code_becomes_a_distinct_reason_line() {
        assert_eq!(
            secure_attention_reply_line(&secure_attention_child_outcome(0)),
            "Ctrl+Alt+Del: SendSAS was called (by a SYSTEM process in session 0 (--input-relay-sas))\n"
        );
        let codes = [
            INPUT_RELAY_EXIT_NOT_SYSTEM,
            INPUT_RELAY_EXIT_SAS_NOT_SESSION_ZERO,
            INPUT_RELAY_EXIT_SAS_POLICY_UNOPENABLE,
            INPUT_RELAY_EXIT_SAS_POLICY_UNREADABLE,
            INPUT_RELAY_EXIT_SAS_POLICY_UNWRITABLE,
            INPUT_RELAY_EXIT_SAS_POLICY_NOT_RESTORED,
            INPUT_RELAY_EXIT_SAS_DLL_FAILED,
        ];
        let reasons: Vec<String> = codes.iter().map(|&code| secure_attention_child_outcome(code as u32).unwrap_err()).collect();
        for (code, reason) in codes.iter().zip(&reasons) {
            assert!(reason.ends_with(&format!("(exit code {code})")), "{reason}");
        }
        let distinct: std::collections::HashSet<&String> = reasons.iter().collect();
        assert_eq!(distinct.len(), codes.len());
        // 모르는 코드(죽인 프로세스의 1 · NTSTATUS)는 숫자 그대로 적는다
        assert_eq!(secure_attention_child_outcome(1), Err("the session 0 process ended with exit code 1".to_string()));
        assert_eq!(secure_attention_child_outcome(0xC000_0005), Err("the session 0 process ended with exit code 3221225477".to_string()));
    }

    #[test]
    fn the_sas_policy_is_opened_for_services_only_when_it_does_not_already_allow_them() {
        // 없음 · 0 → 1, 접근성 앱만(2) → 둘 다(3), 이미 서비스를 허용하면(1 · 3) 손대지 않는다
        assert_eq!(sas_policy_value_allowing_services(None), Some(1));
        assert_eq!(sas_policy_value_allowing_services(Some(0)), Some(1));
        assert_eq!(sas_policy_value_allowing_services(Some(2)), Some(3));
        assert_eq!(sas_policy_value_allowing_services(Some(1)), None);
        assert_eq!(sas_policy_value_allowing_services(Some(3)), None);
        assert_eq!(describe_sas_policy_value(None), "absent");
        assert_eq!(describe_sas_policy_value(Some(2)), "2");
    }

    #[test]
    fn only_well_formed_capture_replies_are_taken_from_the_report_channel() {
        for outcome in [Ok(7usize), Err("pipe x could not be opened".to_string())] {
            let line = relay_capture_reply_line(12, &outcome);
            assert_eq!(parse_relay_capture_reply(line.trim_end()), Some((12, outcome)));
        }
        for junk in ["capture", "capture 1", "capture x started 5", "capture 1 started", "capture 1 started 0x10", "capture 1 started +5", "capture 1 done 5", "input was dropped: 1"] {
            assert_eq!(parse_relay_capture_reply(junk), None, "{junk}");
        }
    }

    #[test]
    fn capture_pipes_are_named_after_the_session_the_agent_and_the_run() {
        assert_eq!(relay_capture_pipe_name(1, 4321, 0, RelayCaptureStream::Stdout), r"\\.\pipe\gitpervisor-remote-capture-1-4321-0-out");
        assert_eq!(relay_capture_pipe_name(2, 4321, 4_000_000_000, RelayCaptureStream::Stderr), r"\\.\pipe\gitpervisor-remote-capture-2-4321-4000000000-err");
        assert_eq!(relay_capture_pipe_name(2, 4321, 7, RelayCaptureStream::Stdin), r"\\.\pipe\gitpervisor-remote-capture-2-4321-7-in");
    }

    #[test]
    fn the_capture_child_starts_on_the_input_desktop_or_the_default_one() {
        assert_eq!(relay_capture_desktop_path(Some("Winlogon")), r"winsta0\Winlogon");
        assert_eq!(relay_capture_desktop_path(Some("Default")), r"winsta0\Default");
        assert_eq!(relay_capture_desktop_path(Some("")), r"winsta0\default");
        assert_eq!(relay_capture_desktop_path(None), r"winsta0\default");
    }

    #[test]
    fn the_relay_thread_moves_only_when_the_input_desktop_is_known_and_different() {
        assert!(relay_thread_should_follow_input_desktop(Some("Default"), Some("Winlogon")));
        assert!(relay_thread_should_follow_input_desktop(Some("Winlogon"), Some("Default")));
        assert!(!relay_thread_should_follow_input_desktop(Some("Default"), Some("default")));
        assert!(!relay_thread_should_follow_input_desktop(Some("Winlogon"), None));
        assert!(!relay_thread_should_follow_input_desktop(None, None));
        assert!(relay_thread_should_follow_input_desktop(None, Some("Winlogon")));
    }

    #[test]
    fn the_relay_starts_only_canonical_capture_mode_arguments() {
        assert_eq!(relay_capture_args_refusal(&canonical_capture_args()), None);
        // 영상에 커서를 그리지 않는 실행(§10-P)의 정규형도 받는다 — 빠지면 UAC · 잠금 화면 · 로그온 화면의 캡처가 말없이 거절된다
        let mut no_cursor = canonical_capture_args();
        no_cursor.push("--no-cursor".to_string());
        assert_eq!(relay_capture_args_refusal(&no_cursor), None);
        // gsc(홀수 크기 그대로)도 받는다 — 그 실행만 stdin 파이프(`-in`)를 단다
        let screen_codec = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1366x767", "--fps", "60", "--max-kbps", "8000"]);
        assert_eq!(relay_capture_args_refusal(&screen_codec), None);
        assert!(crate::native_capture::capture_args_take_screen_requests(&screen_codec));
        // 도우미가 싣는 스레드 몫(`--threads`)도 정규형 자리면 받는다 — 빠지면 UAC · 잠금 · 로그온 화면의 gsc 캡처가 말없이 거절된다
        let shared = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1366x767", "--fps", "60", "--max-kbps", "8000", "--threads", "3", "--no-cursor"]);
        assert_eq!(relay_capture_args_refusal(&shared), None);
        let threads_last = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1366x767", "--fps", "60", "--max-kbps", "8000", "--no-cursor", "--threads", "3"]);
        assert_eq!(relay_capture_args_refusal(&threads_last).as_deref(), Some("the capture arguments are not in their canonical form"));
        // [화면] 단계의 기둥 수(`--columns`)도 — 스레드 몫 뒤가 정규형 자리다
        let profiled = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1280x718", "--fps", "60", "--max-kbps", "8000", "--threads", "3", "--columns", "2", "--no-cursor"]);
        assert_eq!(relay_capture_args_refusal(&profiled), None);
        let columns_first = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1280x718", "--fps", "60", "--max-kbps", "8000", "--columns", "2", "--threads", "3"]);
        assert_eq!(relay_capture_args_refusal(&columns_first).as_deref(), Some("the capture arguments are not in their canonical form"));
        // [화면] 단계의 요청 창 보정(`--window-extra`)도 — 기둥 수 뒤가 정규형 자리다. 빠지면 동영상 단계의 UAC · 잠금 · 로그온 화면 gsc 캡처가 말없이 거절된다
        let widened = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1280x718", "--fps", "60", "--max-kbps", "8000", "--threads", "3", "--columns", "4", "--window-extra", "1", "--no-cursor"]);
        assert_eq!(relay_capture_args_refusal(&widened), None);
        let sharp = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1920x1080", "--fps", "30", "--max-kbps", "8000", "--threads", "10", "--columns", "4", "--window-extra", "1", "--no-cursor"]);
        assert_eq!(relay_capture_args_refusal(&sharp), None);
        let window_extra_first = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1280x718", "--fps", "60", "--max-kbps", "8000", "--window-extra", "1", "--columns", "2"]);
        assert_eq!(relay_capture_args_refusal(&window_extra_first).as_deref(), Some("the capture arguments are not in their canonical form"));
        // 스트림 프로필(`--codec-profile`)도 — 요청 창 보정 뒤가 정규형 자리다. 빠지면 동영상 프로필의 UAC · 잠금 · 로그온 화면 gsc 캡처가 말없이 거절된다
        let video_profile = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1920x1080", "--fps", "30", "--max-kbps", "8000", "--threads", "10", "--columns", "4", "--window-extra", "1", "--codec-profile", "video", "--no-cursor"]);
        assert_eq!(relay_capture_args_refusal(&video_profile), None);
        assert!(crate::native_capture::capture_args_take_screen_requests(&video_profile));
        let profile_first = strings(&["--capture", "--source", "dxgi:0:1", "--encoder", "gsc", "--size", "1920x1080", "--fps", "30", "--max-kbps", "8000", "--codec-profile", "video", "--window-extra", "1"]);
        assert_eq!(relay_capture_args_refusal(&profile_first).as_deref(), Some("the capture arguments are not in their canonical form"));
        assert!(!crate::native_capture::capture_args_take_screen_requests(&canonical_capture_args()));
        // 같은 인자라도 자리가 정규형과 다르면 받지 않는다
        let mut no_cursor_first = canonical_capture_args();
        no_cursor_first.insert(1, "--no-cursor".to_string());
        assert_eq!(relay_capture_args_refusal(&no_cursor_first).as_deref(), Some("the capture arguments are not in their canonical form"));
        // 이 실행 파일의 다른 모드는 띄우지 않는다
        let mut other_mode = canonical_capture_args();
        other_mode[0] = AGENT_INPUT_RELAY_LAUNCHER_ARG.to_string();
        assert!(relay_capture_args_refusal(&other_mode).unwrap().contains("not --capture"));
        assert!(relay_capture_args_refusal(&[]).is_some());
        assert!(relay_capture_args_refusal(&strings(&["--child"])).is_some());
        // 캡쳐 모드가 받지 않는 인자 · 덧붙인 인자
        let mut extra = canonical_capture_args();
        extra.extend(strings(&["--input-relay", "12"]));
        assert!(relay_capture_args_refusal(&extra).unwrap().starts_with("the capture arguments were refused"));
        // 받기는 하지만 정규형이 아닌 값(명령줄에 그대로 이어 붙이므로)
        let mut not_canonical = canonical_capture_args();
        not_canonical[8] = "+60".to_string();
        assert_eq!(relay_capture_args_refusal(&not_canonical).as_deref(), Some("the capture arguments are not in their canonical form"));
        let mut spaced = canonical_capture_args();
        spaced[2] = "dxgi:0:1 --input-relay-launcher".to_string();
        assert!(relay_capture_args_refusal(&spaced).is_some());
    }

    #[test]
    fn only_the_exact_argument_shapes_select_a_relay_mode() {
        let mode = |args: &[&str]| input_relay_mode_of_args(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
        assert_eq!(mode(&["--input-relay-launcher"]), Some(InputRelayMode::Launcher));
        assert_eq!(mode(&["--input-relay-sas"]), Some(InputRelayMode::SecureAttention));
        assert_eq!(mode(&["--input-relay-sas", "1"]), None);
        assert_eq!(mode(&["--child", "--input-relay-sas"]), None);
        assert_eq!(mode(&["--input-relay", "1234"]), Some(InputRelayMode::Relay { pipe_handle: 1234 }));
        assert_eq!(mode(&["--input-relay"]), None);
        assert_eq!(mode(&["--input-relay", ""]), None);
        assert_eq!(mode(&["--input-relay", "0x10"]), None);
        assert_eq!(mode(&["--input-relay", "+5"]), None);
        assert_eq!(mode(&["--input-relay", "1", "2"]), None);
        assert_eq!(mode(&["--input-relay-launcher", "--child"]), None);
        assert_eq!(mode(&["--child", "--input-relay-launcher"]), None);
        assert_eq!(mode(&["--input-relay", "99999999999999999999999999"]), None);
    }

    #[test]
    fn only_a_system_token_may_run_the_relay_modes() {
        assert!(integrity_rid_allows_input_relay(&Ok(SYSTEM_INTEGRITY_RID)));
        assert!(!integrity_rid_allows_input_relay(&Ok(0x3000)));
        assert!(!integrity_rid_allows_input_relay(&Ok(0x2000)));
        assert!(!integrity_rid_allows_input_relay(&Err(io::Error::from_raw_os_error(5))));
    }

    #[test]
    fn image_paths_match_ignoring_case_only() {
        let agent = Path::new(r"C:\Program Files\Gitpervisor\gitpervisor-remote-agent.exe");
        assert!(same_image_path(agent, Path::new(r"c:\program files\GITPERVISOR\gitpervisor-remote-agent.EXE")));
        assert!(!same_image_path(agent, Path::new(r"C:\Users\me\gitpervisor-remote-agent.exe")));
        assert!(!same_image_path(agent, Path::new(r"C:\Program Files\Gitpervisor\gitpervisor-remote-net.exe")));
    }
}
