//! `--gpv-remote-logon-access` 의 Win32 몫 — 주인 확인 · 사용자 파일 한 번 읽기 · 확인 창 · 사본 저장소 · 서비스 등록과 상태 조회
//! (DOCS/remote-logon-screen-design.md §3.2 · §5.1). 순서와 판정은 `remote_logon_access.rs` · core `logon_store_check` 에 있다.
//!
//! 저장소 관찰(`observe_store_directory`) · 검사 뒤 읽기(`read_checked_file`) · 바꿔 끼우기는 도우미의 `logon_service_win32.rs` 에 같은
//! 모양이 있다 — 메인 크레이트는 도우미 크레이트에 의존하지 않아(core 만) 따로 둔다. 판정 자체는 core 하나다.
//!
//! 이 PC(개발기)에서는 부르지 않는다 — 서비스 등록 · `%ProgramData%` 쓰기는 격리 VM 에서만 잰다(설계서 §8).

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpv_remote_core::host_address::decode_endpoint_id;
use gpv_remote_core::host_config_file::HostConfigFile;
use gpv_remote_core::local_frame::LOGON_SERVICE_NAME;
use gpv_remote_core::logon_store_check::{
    check_logon_audit_log_access, check_logon_store_directory, check_logon_store_file, logon_revoke_queue_sddl, LogonStoreAce, LogonStoreDirectoryKind, LogonStoreDirectoryObservation, LogonStoreFileKind,
    LogonStoreFileObservation, LOGON_SERVICE_DACL_SDDL, LOGON_STORE_PARENT_SDDL, LOGON_STORE_SDDL,
};
use gpv_remote_core::logon_store_config::{encode_logon_store_config, logon_store_paths, parse_logon_store_config, LogonStorePaths};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_NOT_ALL_ASSIGNED, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE, LUID,
};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetAce, GetAclInformation, GetSecurityDescriptorControl, GetTokenInformation, LookupPrivilegeValueW, TokenSessionId, TokenUser, AclSizeInformation, ACE_HEADER,
    ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_IMPERSONATE, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, GetFileInformationByHandle, GetFileType, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, OPEN_EXISTING, READ_CONTROL,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceConfigW, QueryServiceStatus,
    QueryServiceStatusEx, SC_STATUS_PROCESS_INFO, SERVICE_STATUS_PROCESS,
    SetServiceObjectSecurity, StartServiceW, QUERY_SERVICE_CONFIGW, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS,
    SERVICE_AUTO_START, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONTROL_STOP, SERVICE_DISABLED, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW,
    SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, FOLDERID_RoamingAppData};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MB_SETFOREGROUND, MB_TOPMOST};

use super::{
    parse_remote_logon_access_args, remote_logon_confirm_text, remote_logon_event_source_key, remote_logon_service_binary_path, remote_logon_service_state,
    remote_logon_store_config_from_host, RemoteLogonAccessExit as Exit, RemoteLogonAccessRequest, RemoteLogonAccessStatus, REMOTE_LOGON_ACCESS_FLAG,
    REMOTE_LOGON_FAILURE_RESET_SECS, REMOTE_LOGON_FAILURE_RESTART_DELAYS_MS,
};
use crate::i18n::{text_remote_logon as text, Lang};
use crate::remote_input_task::remote_agent_next_to;
use crate::update_elevated_helper::{current_exe_if_under_program_files, os_string_from_wide_ptr, process_is_elevated, same_path_ignoring_case, with_process_token};

/// 사용자 호스트 상태 폴더 `<앱 데이터>\remote-host\`(remote_host_link.rs `host_state_dir` · net `host_peers.rs` 와 같은 이름).
const REMOTE_HOST_STATE_DIR_NAME: &str = "remote-host";
const REMOTE_HOST_CONFIG_FILE_NAME: &str = "host.json";
const REMOTE_HOST_KEY_FILE_NAME: &str = "host.key";
/// 서비스 본체의 "저장소 다시 읽기"(도우미 `logon_service_windows.rs` 의 `SERVICE_CONTROL_RELOAD_LOGON_STORE`).
const SERVICE_CONTROL_RELOAD_LOGON_STORE: u32 = 128;
const LOGON_SERVICE_DISPLAY_NAME: &str = "Gitpervisor Remote Logon";
/// 서비스 상태가 바뀌기를 기다리는 상한 — 서비스의 정지 처리(세션 정리 · 도우미 종료)가 이 안에 끝난다(설치 훅의 정지 대기와 같다).
const SERVICE_SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
/// 메시지 파일이 없으면 이벤트 뷰어가 본문 앞에 "설명을 찾을 수 없습니다"를 붙인다. EventCreate.exe 의 메시지 표는 ID 1~1000 이 "%1" 이라
/// 서비스가 쓰는 ID 1 의 문자열이 그대로 보인다`[미실측 — VM]`.
const EVENT_MESSAGE_FILE: &str = r"%SystemRoot%\System32\EventCreate.exe";

pub(crate) fn run_remote_logon_access_mode() -> Option<i32> {
    // args_os: 다른 승격 도우미와 같은 이유(UTF-16 이 깨진 인자에서 args() 가 패닉한다).
    if std::env::args_os().nth(1).as_deref() != Some(OsStr::new(REMOTE_LOGON_ACCESS_FLAG)) {
        return None;
    }
    let args: Option<Vec<String>> = std::env::args_os().skip(2).map(|arg| arg.into_string().ok()).collect();
    let exit = match args.as_deref().and_then(parse_remote_logon_access_args) {
        None => Exit::BadArguments,
        Some(request) => run_remote_logon_access_request(request).err().unwrap_or(Exit::Done),
    };
    Some(exit.code())
}

fn run_remote_logon_access_request(request: RemoteLogonAccessRequest) -> Result<(), Exit> {
    if !process_is_elevated() {
        return Err(Exit::NotElevated);
    }
    // 사용자가 쓸 수 있는 곳의 exe 를 서비스로 등록하지 않는다 — dev 빌드 · 옮긴 설치는 여기서 끝난다(§5.3)
    let exe = current_exe_if_under_program_files().ok_or(Exit::OutsideProgramFiles)?;
    // %ProgramData% 도 환경 변수가 아니라 API 로 — 승격 프로세스의 환경은 사용자가 바꿀 수 있다
    let program_data = known_folder(&FOLDERID_ProgramData, std::ptr::null_mut());
    match request {
        RemoteLogonAccessRequest::Disable => disable_remote_logon_access(program_data.as_deref()),
        RemoteLogonAccessRequest::WriteCopy { create_service, gui_pid, endpoint_id, lang } => {
            let paths = logon_store_paths(&program_data.ok_or(Exit::StoreWriteFailed)?);
            write_remote_logon_copy(&exe, &paths, create_service, gui_pid, &endpoint_id, lang)
        }
    }
}

fn write_remote_logon_copy(exe: &Path, paths: &LogonStorePaths, create_service: bool, gui_pid: u32, endpoint_id: &str, lang: Lang) -> Result<(), Exit> {
    crate::i18n::apply_setting(lang.code());
    let agent = remote_agent_next_to(exe).and_then(|path| path.to_str().map(str::to_string)).ok_or(Exit::AgentMissing)?;
    // 결과를 보지 않는다: 같은 계정의 승격이면 둘 다 필요 없고, 다른 관리자 계정이면 못 켠 결과가 아래 OpenProcess(5) · 폴더 만들기(1307)로
    // 드러난다. SeDebug = 다른 계정의 GUI 프로세스 열기(P0 12), SeRestore = 소유자를 SYSTEM 으로 둔 폴더 만들기. SeBackup = BA 에 아무 줄도 없는
    // 고치기 전 대기열 · audit.log(소유자 SY)를 관찰하고 옆으로 옮기기 — 옮기기(std rename 의 BACKUP_SEMANTICS 대체 경로)는 그 객체의
    // SYNCHRONIZE · 속성 읽기를 요구하는데 부모의 하위 삭제로는 DELETE 만 생긴다(개발기 실측). 이 깃발로 여는 곳은 관찰 · 이름 바꾸기뿐이다.
    let _ = enable_privilege("SeDebugPrivilege");
    let _ = enable_privilege("SeRestorePrivilege");
    let _ = enable_privilege("SeBackupPrivilege");

    let scm_access = SC_MANAGER_CONNECT | if create_service { SC_MANAGER_CREATE_SERVICE } else { 0 };
    let scm = ServiceHandle::open_manager(scm_access).map_err(|_| Exit::ServiceManagerFailed)?;
    let existing = scm.open_logon_service(SERVICE_ALL_ACCESS).map_err(|_| Exit::ServiceManagerFailed)?;
    if existing.is_none() && !create_service {
        return Err(Exit::ServiceMissing);
    }

    // 주인은 승격 토큰이 아니라 요청한 GUI 의 토큰이다 — 어깨너머 승격이면 이 프로세스는 다른 관리자 계정이다(검토 13/M1)
    let owner = open_owner_token(gui_pid, exe).map_err(|_| Exit::OwnerUnverified)?;
    let roaming = known_folder(&FOLDERID_RoamingAppData, owner.token.as_raw_handle()).ok_or(Exit::ProfileUnavailable)?;
    let host_dir = roaming.join(env!("GPV_APP_IDENTIFIER")).join(REMOTE_HOST_STATE_DIR_NAME);
    // 한 번 읽은 바이트로 확인 창을 그리고 그대로 쓴다(TOCTOU) — 사본에는 이 메모리만 들어간다
    let host_bytes = read_checked_file(&host_dir.join(REMOTE_HOST_CONFIG_FILE_NAME), LogonStoreFileKind::LogonJson).ok().flatten().ok_or(Exit::HostConfigUnreadable)?;
    let host: HostConfigFile = serde_json::from_slice(&host_bytes).map_err(|_| Exit::HostConfigUnreadable)?;
    let key_bytes = read_checked_file(&host_dir.join(REMOTE_HOST_KEY_FILE_NAME), LogonStoreFileKind::HostKey).ok().flatten().ok_or(Exit::HostKeyUnreadable)?;
    std::str::from_utf8(&key_bytes).ok().and_then(|text| decode_endpoint_id(text.trim()).ok()).ok_or(Exit::HostKeyUnreadable)?;
    let enabled_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let config = remote_logon_store_config_from_host(&host, &owner.sid, endpoint_id, enabled_at);
    if config.peers.is_empty() {
        return Err(Exit::NoLogonPeers);
    }

    let previous_owner = trusted_store_owner(paths);
    let owner_changes = previous_owner.as_deref().is_some_and(|previous| !previous.eq_ignore_ascii_case(&owner.sid));
    if !confirm_in_dialog(&remote_logon_confirm_text(&config, owner_changes)) {
        return Err(Exit::DeclinedInDialog);
    }

    prepare_logon_store(paths, &owner.sid).map_err(|_| Exit::StoreWriteFailed)?;
    // 키 먼저 — 서비스는 logon.json 이 있고 키가 없으면 "없음"으로 읽는다(받지 않는 쪽)
    replace_store_file(&paths.host_key, &key_bytes).map_err(|_| Exit::StoreWriteFailed)?;
    replace_store_file(&paths.config, &encode_logon_store_config(&config)).map_err(|_| Exit::StoreWriteFailed)?;
    register_event_source().map_err(|_| Exit::EventSourceFailed)?;

    let binary_path = remote_logon_service_binary_path(&agent);
    let service = match existing {
        Some(service) => {
            service.reconfigure_logon_service(&binary_path).map_err(|_| Exit::ServiceConfigureFailed)?;
            service
        }
        None => scm.create_logon_service(&binary_path).map_err(|_| Exit::ServiceCreateFailed)?,
    };
    service.set_logon_failure_actions().map_err(|_| Exit::ServiceConfigureFailed)?;
    service.restrict_logon_service_dacl().map_err(|_| Exit::ServiceConfigureFailed)?;
    // 주인이 바뀌면 다시 시작한다 — 서비스의 임대 파이프 DACL 은 프로세스 수명이라 "다시 읽기"로는 새 주인을 못 받는다(logon_service_windows.rs)
    service.start_or_reload(owner_changes).map_err(|_| Exit::ServiceStartFailed)
}

/// 끄기는 단계마다 이어 간다 — 하나가 실패해도 남은 것(특히 키 사본)을 지운다. 돌려주는 것은 첫 실패.
fn disable_remote_logon_access(program_data: Option<&Path>) -> Result<(), Exit> {
    // 고치기 전 설명자로 만든 대기열 · audit.log 는 BA 에 줄이 없다 — 지우기(remove_dir_all 의 BACKUP_SEMANTICS 열기)가 목록 · 삭제에 쓴다.
    // 결과를 보지 않는다: 못 켜면 지우기 실패로 드러난다
    let _ = enable_privilege("SeBackupPrivilege");
    let _ = enable_privilege("SeRestorePrivilege");
    let mut failures = Vec::new();
    match ServiceHandle::open_manager(SC_MANAGER_CONNECT) {
        Err(_) => failures.push(Exit::ServiceManagerFailed),
        Ok(scm) => match scm.open_logon_service(SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE) {
            Err(_) => failures.push(Exit::ServiceManagerFailed),
            Ok(None) => {}
            Ok(Some(service)) => {
                if service.stop_and_wait().is_err() {
                    failures.push(Exit::ServiceStopFailed);
                }
                if service.delete().is_err() {
                    failures.push(Exit::ServiceDeleteFailed);
                }
            }
        },
    }
    match program_data {
        Some(program_data) => {
            if delete_logon_store(&logon_store_paths(program_data)).is_err() {
                failures.push(Exit::StoreDeleteFailed);
            }
        }
        None => failures.push(Exit::StoreDeleteFailed),
    }
    if delete_event_source().is_err() {
        failures.push(Exit::EventSourceFailed);
    }
    failures.first().map_or(Ok(()), |&exit| Err(exit))
}

pub(super) fn query_remote_logon_access_status() -> io::Result<RemoteLogonAccessStatus> {
    let store = logon_store_paths_for_this_pc()?.store;
    // 저장소는 SYSTEM · 관리자 전용이라 안은 못 보지만, 부모가 BU 에 목록을 줘서 있는지는 보인다. 거부도 "있다"는 뜻이다
    let store_present = match std::fs::symlink_metadata(&store) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => true,
        Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", store.display()))),
    };
    let scm = ServiceHandle::open_manager(SC_MANAGER_CONNECT)?;
    let Some(service) = scm.open_logon_service(SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG)? else {
        return Ok(RemoteLogonAccessStatus { service_installed: false, service_state: None, start_disabled: false, store_present });
    };
    Ok(RemoteLogonAccessStatus {
        service_installed: true,
        service_state: remote_logon_service_state(service.current_state()?),
        start_disabled: service.start_type()? == SERVICE_DISABLED,
        store_present,
    })
}

/// 서비스의 지금 PID — 임대 파이프 서버가 정말 이 서비스인지 대조한다(§4.4 · 본 설계서 §5.7 "로컬 IPC 접근"). None = 서비스 없음,
/// Some(0) = 등록돼 있지만 돌지 않는다. 조회 권한(IU 에 남겨 둔 것)만 쓴다.
pub(crate) fn logon_service_process_id() -> io::Result<Option<u32>> {
    let scm = ServiceHandle::open_manager(SC_MANAGER_CONNECT)?;
    let Some(service) = scm.open_logon_service(SERVICE_QUERY_STATUS)? else { return Ok(None) };
    // SAFETY: 0 으로 둔 출력 구조체.
    let mut status: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
    let mut needed = 0u32;
    // SAFETY: 열린 서비스(조회 권한) · 구조체 크기만큼의 출력 버퍼.
    let ok = unsafe {
        QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, (&mut status as *mut SERVICE_STATUS_PROCESS).cast(), std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32, &mut needed)
    };
    if ok == 0 {
        return Err(os_error(&format!("process status of service {LOGON_SERVICE_NAME}")));
    }
    Ok(Some(status.dwProcessId))
}

/// 이 PC 의 사본 저장소 경로 — `%ProgramData%` 환경 변수가 아니라 알려진 폴더로 찾는다(§3.2).
pub(crate) fn logon_store_paths_for_this_pc() -> io::Result<LogonStorePaths> {
    let program_data = known_folder(&FOLDERID_ProgramData, std::ptr::null_mut()).ok_or_else(|| io::Error::other("ProgramData known folder"))?;
    Ok(logon_store_paths(&program_data))
}

// ─────────────────────────────── 공용 ───────────────────────────────

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

fn wide_str(text: &str) -> Vec<u16> {
    wide(OsStr::new(text))
}

fn os_error(what: &str) -> io::Error {
    let error = io::Error::last_os_error();
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

fn win32_error(code: u32, what: &str) -> io::Error {
    let error = io::Error::from_raw_os_error(code as i32);
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

fn known_folder(id: &GUID, token: HANDLE) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: id 는 유효한 GUID, token 은 null(이 프로세스) 또는 TOKEN_QUERY | TOKEN_IMPERSONATE 로 연 남의 토큰.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, token, &mut raw) };
    let path = (hr >= 0 && !raw.is_null()).then(|| {
        // SAFETY: 성공한 SHGetKnownFolderPath 는 NUL 로 끝나는 문자열을 돌려준다.
        PathBuf::from(unsafe { os_string_from_wide_ptr(raw) })
    });
    // SAFETY: 실패해도 CoTaskMemFree 로 풀어야 한다(문서) — null 은 무시된다.
    unsafe { CoTaskMemFree(raw.cast()) };
    path
}

fn enable_privilege(name: &str) -> io::Result<()> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess 는 닫지 않는 의사 핸들, token 은 성공 시에만 채워진다.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) } == 0 {
        return Err(os_error("open own token"));
    }
    // SAFETY: 방금 연 핸들 — OwnedHandle 이 닫는다.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut luid = LUID { LowPart: 0, HighPart: 0 };
    let name_wide = wide_str(name);
    // SAFETY: 로컬 시스템, NUL 로 끝나는 이름.
    if unsafe { LookupPrivilegeValueW(std::ptr::null(), name_wide.as_ptr(), &mut luid) } == 0 {
        return Err(os_error(name));
    }
    let privileges = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
    // SAFETY: 열린 토큰 · 특권 하나. 이전 상태는 받지 않는다.
    let ok = unsafe { AdjustTokenPrivileges(token.as_raw_handle(), 0, &privileges, 0, std::ptr::null_mut(), std::ptr::null_mut()) } != 0;
    // 토큰에 그 특권이 없으면 성공을 돌려주고 마지막 오류만 ERROR_NOT_ALL_ASSIGNED 다
    // SAFETY: 인자 없는 호출.
    let last = unsafe { GetLastError() };
    if !ok || last == ERROR_NOT_ALL_ASSIGNED {
        return Err(win32_error(last, name));
    }
    Ok(())
}

fn token_information(token: HANDLE, class: i32, what: &str) -> io::Result<Vec<u64>> {
    let mut needed = 0u32;
    // SAFETY: 길이만 묻는 첫 호출.
    unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut needed) };
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    // SAFETY: needed 바이트 이상인 버퍼(8바이트 정렬).
    if unsafe { GetTokenInformation(token, class, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut needed) } == 0 {
        return Err(os_error(what));
    }
    Ok(buffer)
}

fn token_session_id(token: HANDLE) -> io::Result<u32> {
    let buffer = token_information(token, TokenSessionId, "TokenSessionId")?;
    Ok(buffer[0] as u32)
}

fn sid_to_string(sid: PSID) -> io::Result<String> {
    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: sid 는 호출자가 쥔 올바른 SID 다. 성공하면 LocalAlloc 한 문자열을 준다 — 읽은 뒤 한 번 놓는다.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(os_error("SID to string"));
        }
        let result = os_string_from_wide_ptr(text).into_string().map_err(|_| io::Error::other("SID string is not Unicode"));
        LocalFree(text.cast());
        result
    }
}

struct OwnerToken {
    token: OwnedHandle,
    sid: String,
}

/// 요청한 GUI 프로세스 = 설치 폴더의 같은 exe · 이 승격 프로세스와 같은 세션 — 그 토큰의 사용자가 주인이다(§3.2).
fn open_owner_token(gui_pid: u32, own_exe: &Path) -> io::Result<OwnerToken> {
    // SAFETY: 인자만 넘기는 호출 — 실패하면 null.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, gui_pid) };
    if process.is_null() {
        return Err(os_error(&format!("open GUI process {gui_pid}")));
    }
    // SAFETY: 방금 연 핸들.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut buffer = vec![0u16; 32_768];
    let mut len = buffer.len() as u32;
    // SAFETY: 버퍼와 그 길이를 넘긴다.
    if unsafe { QueryFullProcessImageNameW(process.as_raw_handle(), PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) } == 0 {
        return Err(os_error(&format!("image of process {gui_pid}")));
    }
    let image = PathBuf::from(OsString::from_wide(&buffer[..len as usize]));
    if !same_path_ignoring_case(&image, own_exe) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("process {gui_pid} runs {} instead of {}", image.display(), own_exe.display())));
    }
    let mut token: HANDLE = std::ptr::null_mut();
    // SHGetKnownFolderPath(토큰)은 TOKEN_IMPERSONATE 도 요구한다 — 못 열면 조회만으로 열어 두고 프로필 찾기가 실패로 알린다`[미실측 P0 12]`
    // SAFETY: 열린 프로세스 핸들, token 은 성공 시에만 채워진다.
    let opened = unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY | TOKEN_IMPERSONATE, &mut token) } != 0
        || unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) } != 0;
    if !opened {
        return Err(os_error(&format!("token of process {gui_pid}")));
    }
    // SAFETY: 방금 연 핸들.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let own_session = with_process_token(|own| token_session_id(own).ok()).ok_or_else(|| io::Error::other("own session id"))?;
    let gui_session = token_session_id(token.as_raw_handle())?;
    if gui_session != own_session {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("process {gui_pid} is in session {gui_session}, not {own_session}")));
    }
    let user = token_information(token.as_raw_handle(), TokenUser, "TokenUser")?;
    // SAFETY: 성공한 TokenUser 조회는 버퍼 앞에 TOKEN_USER 를 둔다. SID 는 같은 버퍼 안이다.
    let sid = sid_to_string(unsafe { (*(user.as_ptr() as *const TOKEN_USER)).User.Sid })?;
    Ok(OwnerToken { token, sid })
}

/// 승격 창이라 중간 무결성 스크립트가 누르지 못한다(§3.2 — D-7 의 한계는 그대로).
fn confirm_in_dialog(body: &str) -> bool {
    let body = wide_str(body);
    let title = wide_str(text::remote_logon_confirm_title());
    // SAFETY: 두 문자열 모두 NUL 로 끝난다. 부모 창 없음.
    unsafe { MessageBoxW(std::ptr::null_mut(), body.as_ptr(), title.as_ptr(), MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST) == IDOK }
}

// ─────────────────────────────── 저장소 ───────────────────────────────

/// `ConvertStringSecurityDescriptorToSecurityDescriptorW` 의 결과 — 놓을 때 한 번 `LocalFree`.
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let text = wide_str(sddl);
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: text 는 NUL 로 끝난다. 성공하면 LocalAlloc 한 설명자를 준다 — Drop 이 놓는다.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) } == 0 {
            return Err(os_error(&format!("security descriptor {sddl}")));
        }
        Ok(Self(descriptor))
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: from_sddl 이 받은 설명자를 한 번 놓는다.
        unsafe { LocalFree(self.0) };
    }
}

fn open_for_inspection(path: &Path, access: u32, flags: u32) -> io::Result<OwnedHandle> {
    let name = wide(path.as_os_str());
    // SAFETY: name 은 NUL 로 끝난다. 리파스 지점을 따라가지 않고 그 자체를 연다(§3.2 2).
    let handle = unsafe {
        CreateFileW(name.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT | flags, std::ptr::null_mut())
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(os_error(&format!("open {}", path.display())));
    }
    // SAFETY: 방금 연 핸들.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn file_information(handle: &OwnedHandle, path: &Path) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    // SAFETY: 0 으로 둔 출력 구조체.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 열린 핸들 · 출력 구조체.
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(os_error(&format!("file information of {}", path.display())));
    }
    Ok(info)
}

/// 폴더의 소유자 · DACL · 리파스 여부. 없으면 `NotFound` 종류의 오류다.
fn observe_store_directory(path: &Path) -> io::Result<LogonStoreDirectoryObservation> {
    let handle = open_for_inspection(path, READ_CONTROL | FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS)?;
    let info = file_information(&handle, path)?;
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: 열린 핸들. owner · dacl 은 descriptor 안을 가리킨다 — descriptor 를 놓기 전까지만 읽는다.
    let status = unsafe {
        GetSecurityInfo(handle.as_raw_handle(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut descriptor)
    };
    if status != 0 {
        return Err(win32_error(status, &format!("security of {}", path.display())));
    }
    let observed = (|| {
        let mut control = 0u16;
        let mut revision = 0u32;
        // SAFETY: GetSecurityInfo 가 준 설명자.
        if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0 {
            return Err(os_error(&format!("security descriptor control of {}", path.display())));
        }
        let dacl = if dacl.is_null() { None } else { Some(dacl_entries(dacl).map_err(|e| io::Error::new(e.kind(), format!("DACL of {}: {e}", path.display())))?) };
        Ok(LogonStoreDirectoryObservation {
            is_reparse_point: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0,
            is_directory: info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
            owner_sid: sid_to_string(owner)?,
            dacl_protected: control & SE_DACL_PROTECTED != 0,
            dacl,
        })
    })();
    // SAFETY: GetSecurityInfo 가 LocalAlloc 한 설명자를 한 번 놓는다.
    unsafe { LocalFree(descriptor) };
    observed
}

/// 모르는 종류(객체 · 콜백 ACE)는 허용으로 읽는다 — 검사가 받지 않는 쪽으로만 틀린다(도우미 `logon_service_win32.rs` 와 같은 규칙).
fn dacl_entries(dacl: *mut ACL) -> io::Result<Vec<LogonStoreAce>> {
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    // SAFETY: 0 으로 둔 출력 구조체.
    let mut size: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: dacl 은 GetSecurityInfo 가 준 ACL 이다.
    if unsafe { GetAclInformation(dacl, std::ptr::addr_of_mut!(size).cast(), std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut entries = Vec::with_capacity(size.AceCount as usize);
    for index in 0..size.AceCount {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: index 는 개수 안이다. ace 는 ACL 안을 가리킨다.
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 모든 ACE 는 ACE_HEADER 로 시작하고 그 뒤에 u32 마스크가 온다.
        let (header, mask) = unsafe { (*(ace as *const ACE_HEADER), *(ace.cast::<u8>().add(std::mem::size_of::<ACE_HEADER>()) as *const u32)) };
        let trustee_sid = if header.AceType == ACCESS_ALLOWED_ACE_TYPE || header.AceType == ACCESS_DENIED_ACE_TYPE {
            // SAFETY: 이 두 종류는 마스크 뒤에 SID 가 바로 온다(ACCESS_ALLOWED_ACE.SidStart).
            sid_to_string(unsafe { ace.cast::<u8>().add(std::mem::size_of::<ACE_HEADER>() + 4) } as PSID)?
        } else {
            format!("(ace type {})", header.AceType)
        };
        entries.push(LogonStoreAce { trustee_sid, allow: header.AceType != ACCESS_DENIED_ACE_TYPE, access_mask: mask });
    }
    Ok(entries)
}

/// 리파스 열기로 한 번 열어 관찰하고, 검사를 통과하면 같은 핸들에서 끝까지 읽는다(검사와 읽기 사이 바꿔치기가 없게). Ok(None) = 파일 없음.
/// 사용자 프로필 쪽 파일도 이것으로 연다 — 가장 수준 '식별'은 파이프로 바꿔치기된 경로가 이 승격 프로세스를 가장하지 못하게 한다.
fn read_checked_file(path: &Path, kind: LogonStoreFileKind) -> io::Result<Option<Vec<u8>>> {
    let handle = match open_for_inspection(path, GENERIC_READ, SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION) {
        Ok(handle) => handle,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let info = file_information(&handle, path)?;
    // SAFETY: 열린 핸들.
    let is_disk_file = unsafe { GetFileType(handle.as_raw_handle()) } == FILE_TYPE_DISK;
    let observed = LogonStoreFileObservation {
        is_reparse_point: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        is_regular_file: is_disk_file && info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0,
        hard_link_count: info.nNumberOfLinks,
        size_bytes: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
    };
    check_logon_store_file(&observed, kind).map_err(|rejection| io::Error::new(io::ErrorKind::InvalidData, format!("{} refused: {rejection:?}", path.display())))?;
    let mut bytes = Vec::with_capacity(observed.size_bytes as usize);
    File::from(handle).take(observed.size_bytes + 1).read_to_end(&mut bytes).map_err(|e| io::Error::new(e.kind(), format!("read {}: {e}", path.display())))?;
    if bytes.len() as u64 != observed.size_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} changed size while it was read", path.display())));
    }
    Ok(Some(bytes))
}

/// 지금 사본의 주인 — 저장소 검사를 통과하고 logon.json 이 읽힐 때만. 확인 창의 "주인이 바뀐다" 안내와 서비스 재시작 판단에 쓴다.
fn trusted_store_owner(paths: &LogonStorePaths) -> Option<String> {
    for (path, kind) in [(&paths.parent, LogonStoreDirectoryKind::Parent), (&paths.store, LogonStoreDirectoryKind::Store)] {
        check_logon_store_directory(&observe_store_directory(path).ok()?, &kind).ok()?;
    }
    let bytes = read_checked_file(&paths.config, LogonStoreFileKind::LogonJson).ok()??;
    parse_logon_store_config(&bytes).ok().map(|config| config.owner_sid)
}

fn create_directory_with_sddl(path: &Path, sddl: &str) -> io::Result<()> {
    let descriptor = SecurityDescriptor::from_sddl(sddl)?;
    let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: 0 };
    let name = wide(path.as_os_str());
    // SAFETY: name 은 NUL 로 끝나고 attributes · descriptor 는 호출 동안 산다.
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        return Err(os_error(&format!("create {}", path.display())));
    }
    Ok(())
}

/// 지우지 않고 옆 이름(`<이름>.untrusted-<ms>`)으로 옮긴다 — 남이 심은 정션을 따라 들어가 엉뚱한 것을 지우지 않게. 옮기기는 정션 자체의
/// 이름을 바꾼다. 그 객체의 DACL 이 관리자를 막아도 된다 — 이름 바꾸기는 부모의 하위 삭제 권한으로 된다.
fn move_store_entry_aside(path: &Path) -> io::Result<()> {
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis());
    let mut aside = path.as_os_str().to_os_string();
    aside.push(format!(".untrusted-{millis}"));
    std::fs::rename(path, &aside).map_err(|e| io::Error::new(e.kind(), format!("move {} aside: {e}", path.display())))
}

/// 없으면 설명자와 함께 만들고, 있으면 검사한다. 검사에 걸리면 옆으로 옮긴 뒤 새로 만든다(검토 C2). 관리자가 보안 정보를 못 읽는 것도
/// 걸린 것이다 — 고치기 전 설명자의 대기열(소유자 SY · 주인 줄만)이 그랬다. 우리 설명자는 BA 에 전부를 준다.
fn prepare_store_directory(path: &Path, sddl: &str, kind: &LogonStoreDirectoryKind) -> io::Result<()> {
    match observe_store_directory(path) {
        Ok(observed) if check_logon_store_directory(&observed, kind).is_ok() => return Ok(()),
        Ok(_) => move_store_entry_aside(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => move_store_entry_aside(path)?,
        Err(e) => return Err(e),
    }
    create_directory_with_sddl(path, sddl)
}

/// 서비스가 덧붙이지 못하는 `audit.log`(고치기 전 설명자 — SY 없음)를 옆으로 옮긴다. 다음 감사 줄에 서비스가 새 설명자로 다시 만든다.
/// 옮긴 파일은 주인이 그대로 읽을 수 있다.
fn prepare_audit_log(path: &Path) -> io::Result<()> {
    match observe_store_directory(path) {
        Ok(observed) if !observed.is_reparse_point && !observed.is_directory && check_logon_audit_log_access(&observed).is_ok() => Ok(()),
        Ok(_) => move_store_entry_aside(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => move_store_entry_aside(path),
        Err(e) => Err(e),
    }
}

fn prepare_logon_store(paths: &LogonStorePaths, owner_sid: &str) -> io::Result<()> {
    prepare_store_directory(&paths.parent, LOGON_STORE_PARENT_SDDL, &LogonStoreDirectoryKind::Parent)?;
    prepare_store_directory(&paths.store, LOGON_STORE_SDDL, &LogonStoreDirectoryKind::Store)?;
    let queue_sddl = logon_revoke_queue_sddl(owner_sid).ok_or_else(|| io::Error::other(format!("owner {owner_sid:?} is not a SID")))?;
    // 주인이 바뀌면 옛 주인의 "파일 추가" 줄이 남은 대기열은 검사에 걸려 옆으로 옮겨지고 새 주인 것으로 다시 만들어진다
    prepare_store_directory(&paths.revoke_queue, &queue_sddl, &LogonStoreDirectoryKind::RevokeQueue { owner_sid: owner_sid.to_string() })?;
    prepare_audit_log(&paths.audit_log)
}

/// 같은 폴더의 임시 파일에 쓰고 바꿔 끼운다(§3.2 2) — 임시 파일은 새로 만든다(이미 있으면 남이 심은 것일 수 있어 실패한다). 임시 파일은
/// 저장소의 설명자를 상속한다.
fn replace_store_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let written = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary).and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()));
    if let Err(e) = written.and_then(|()| std::fs::rename(&temporary, path)) {
        if let Err(cleanup) = std::fs::remove_file(&temporary) {
            if cleanup.kind() != io::ErrorKind::NotFound {
                return Err(io::Error::new(e.kind(), format!("replace {}: {e} (and {} stayed behind: {cleanup})", path.display(), temporary.display())));
            }
        }
        return Err(io::Error::new(e.kind(), format!("replace {}: {e}", path.display())));
    }
    Ok(())
}

/// 검사를 통과한 저장소만 지운다 — 걸린 것은 남이 만든 것일 수 있다(서비스도 그런 저장소로는 받지 않는다). 부모는 비었을 때만 지운다.
fn delete_logon_store(paths: &LogonStorePaths) -> io::Result<()> {
    for (path, kind) in [(&paths.parent, LogonStoreDirectoryKind::Parent), (&paths.store, LogonStoreDirectoryKind::Store)] {
        match observe_store_directory(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
            Ok(observed) if check_logon_store_directory(&observed, &kind).is_err() => return Ok(()),
            Ok(_) => {}
        }
    }
    std::fs::remove_dir_all(&paths.store).map_err(|e| io::Error::new(e.kind(), format!("remove {}: {e}", paths.store.display())))?;
    match std::fs::remove_dir(&paths.parent) {
        Ok(()) => Ok(()),
        // 옆으로 옮겨 둔 폴더(…untrusted-*) 같은 다른 것이 남아 있으면 부모는 그대로 둔다
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(e) => Err(io::Error::new(e.kind(), format!("remove {}: {e}", paths.parent.display()))),
    }
}

// ─────────────────────────────── 이벤트 원본 ───────────────────────────────

fn register_event_source() -> io::Result<()> {
    let key_path = wide_str(&remote_logon_event_source_key());
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: NUL 로 끝나는 하위 키, key 는 성공 시에만 채워진다.
    let status = unsafe { RegCreateKeyExW(HKEY_LOCAL_MACHINE, key_path.as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, std::ptr::null(), &mut key, std::ptr::null_mut()) };
    if status != 0 {
        return Err(win32_error(status, "create event source key"));
    }
    let message_file = wide_str(EVENT_MESSAGE_FILE);
    let types_supported: u32 = 7; // 오류 · 경고 · 정보
    let set = |name: &str, kind: u32, data: *const u8, len: usize| {
        let name = wide_str(name);
        // SAFETY: 열린 키 · NUL 로 끝나는 이름 · len 바이트의 데이터.
        let status = unsafe { RegSetValueExW(key, name.as_ptr(), 0, kind, data, len as u32) };
        if status != 0 {
            return Err(win32_error(status, "set event source value"));
        }
        Ok(())
    };
    let result = set("EventMessageFile", REG_EXPAND_SZ, message_file.as_ptr().cast(), message_file.len() * 2)
        .and_then(|()| set("TypesSupported", REG_DWORD, (&types_supported as *const u32).cast(), 4));
    // SAFETY: 위에서 연 키를 한 번 닫는다.
    unsafe { RegCloseKey(key) };
    result
}

fn delete_event_source() -> io::Result<()> {
    let key_path = wide_str(&remote_logon_event_source_key());
    // SAFETY: NUL 로 끝나는 하위 키(값만 있고 하위 키는 없다).
    match unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, key_path.as_ptr()) } {
        0 | ERROR_FILE_NOT_FOUND => Ok(()),
        status => Err(win32_error(status, "delete event source key")),
    }
}

// ─────────────────────────────── 서비스 ───────────────────────────────

/// SCM · 서비스 핸들 — 놓을 때 한 번 `CloseServiceHandle`.
struct ServiceHandle(SC_HANDLE);

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        // SAFETY: 열린 핸들을 한 번 닫는다.
        unsafe { CloseServiceHandle(self.0) };
    }
}

impl ServiceHandle {
    fn open_manager(access: u32) -> io::Result<Self> {
        // SAFETY: 로컬 컴퓨터 · 기본 데이터베이스.
        let handle = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
        if handle.is_null() {
            return Err(os_error("open service manager"));
        }
        Ok(Self(handle))
    }

    /// Ok(None) = 서비스가 없다.
    fn open_logon_service(&self, access: u32) -> io::Result<Option<Self>> {
        let name = wide_str(LOGON_SERVICE_NAME);
        // SAFETY: 열린 SCM · NUL 로 끝나는 이름.
        let handle = unsafe { OpenServiceW(self.0, name.as_ptr(), access) };
        if handle.is_null() {
            // SAFETY: 인자 없는 호출.
            let error = unsafe { GetLastError() };
            if error == ERROR_SERVICE_DOES_NOT_EXIST {
                return Ok(None);
            }
            return Err(win32_error(error, &format!("open service {LOGON_SERVICE_NAME}")));
        }
        Ok(Some(Self(handle)))
    }

    /// `sc.exe` 가 아니라 API — 경로 따옴표를 문자열 조립 실수에 맡기지 않는다(§5.1). 계정 null = LocalSystem.
    fn create_logon_service(&self, binary_path: &str) -> io::Result<Self> {
        let (name, display, binary) = (wide_str(LOGON_SERVICE_NAME), wide_str(LOGON_SERVICE_DISPLAY_NAME), wide_str(binary_path));
        // SAFETY: 열린 SCM(만들기 권한), NUL 로 끝나는 문자열들, 나머지는 null(그룹 · 태그 · 의존 · 계정 · 암호 없음).
        let handle = unsafe {
            CreateServiceW(
                self.0,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                binary.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if handle.is_null() {
            return Err(os_error(&format!("create service {LOGON_SERVICE_NAME}")));
        }
        Ok(Self(handle))
    }

    /// 다시 적용 · DISABLED 복구(§5.2 · P8) — 경로(설치 폴더가 바뀌었을 수 있다) · 자동 시작 · LocalSystem 을 다시 맞춘다.
    fn reconfigure_logon_service(&self, binary_path: &str) -> io::Result<()> {
        let (binary, account) = (wide_str(binary_path), wide_str("LocalSystem"));
        // SAFETY: 열린 서비스(전체 권한), NUL 로 끝나는 문자열들. 그룹 · 의존 · 표시 이름은 바꾸지 않는다(null).
        let ok = unsafe {
            ChangeServiceConfigW(
                self.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                binary.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                account.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
            )
        } != 0;
        if !ok {
            return Err(os_error(&format!("reconfigure service {LOGON_SERVICE_NAME}")));
        }
        Ok(())
    }

    /// 재시작 5초 / 30초 / 60초, 하루 뒤 초기화, 크래시가 아닌 실패(0 아닌 종료 코드로 STOPPED)에도 적용(§5.1).
    fn set_logon_failure_actions(&self) -> io::Result<()> {
        let mut actions = REMOTE_LOGON_FAILURE_RESTART_DELAYS_MS.map(|delay| SC_ACTION { Type: SC_ACTION_RESTART, Delay: delay });
        let failure_actions = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: REMOTE_LOGON_FAILURE_RESET_SECS,
            lpRebootMsg: std::ptr::null_mut(),
            lpCommand: std::ptr::null_mut(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        // SAFETY: 열린 서비스(재시작 동작에 필요한 SERVICE_START 포함 전체 권한), 구조체 · 배열은 호출 동안 산다.
        if unsafe { ChangeServiceConfig2W(self.0, SERVICE_CONFIG_FAILURE_ACTIONS, (&failure_actions as *const SERVICE_FAILURE_ACTIONSW).cast()) } == 0 {
            return Err(os_error("service failure actions"));
        }
        let flag = SERVICE_FAILURE_ACTIONS_FLAG { fFailureActionsOnNonCrashFailures: 1 };
        // SAFETY: 위와 같다.
        if unsafe { ChangeServiceConfig2W(self.0, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, (&flag as *const SERVICE_FAILURE_ACTIONS_FLAG).cast()) } == 0 {
            return Err(os_error("service failure actions flag"));
        }
        Ok(())
    }

    /// CreateService 기본 SD 의 IU · SU 사용자 정의 제어(`CR`)를 뺀다(검토 15/M2 · P0 12) — 남은 IU 권한은 조회뿐이다.
    fn restrict_logon_service_dacl(&self) -> io::Result<()> {
        let descriptor = SecurityDescriptor::from_sddl(LOGON_SERVICE_DACL_SDDL)?;
        // SAFETY: 열린 서비스(WRITE_DAC 포함 전체 권한), 설명자는 호출 동안 산다.
        if unsafe { SetServiceObjectSecurity(self.0, DACL_SECURITY_INFORMATION, descriptor.0) } == 0 {
            return Err(os_error("service security"));
        }
        Ok(())
    }

    fn status(&self) -> io::Result<SERVICE_STATUS> {
        // SAFETY: 0 으로 둔 출력 구조체.
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: 열린 서비스(조회 권한) · 출력 구조체.
        if unsafe { QueryServiceStatus(self.0, &mut status) } == 0 {
            return Err(os_error(&format!("status of service {LOGON_SERVICE_NAME}")));
        }
        Ok(status)
    }

    fn current_state(&self) -> io::Result<u32> {
        Ok(self.status()?.dwCurrentState)
    }

    fn start_type(&self) -> io::Result<u32> {
        let mut needed = 0u32;
        // SAFETY: 길이만 묻는 첫 호출 — ERROR_INSUFFICIENT_BUFFER 로 실패하는 것이 정상이다.
        if unsafe { QueryServiceConfigW(self.0, std::ptr::null_mut(), 0, &mut needed) } == 0 {
            // SAFETY: 인자 없는 호출.
            let error = unsafe { GetLastError() };
            if error != ERROR_INSUFFICIENT_BUFFER {
                return Err(win32_error(error, &format!("config size of service {LOGON_SERVICE_NAME}")));
            }
        }
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        // SAFETY: needed 바이트 이상인 8바이트 정렬 버퍼.
        if unsafe { QueryServiceConfigW(self.0, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut needed) } == 0 {
            return Err(os_error(&format!("config of service {LOGON_SERVICE_NAME}")));
        }
        // SAFETY: 성공한 조회는 버퍼 앞에 QUERY_SERVICE_CONFIGW 를 둔다.
        Ok(unsafe { (*(buffer.as_ptr() as *const QUERY_SERVICE_CONFIGW)).dwStartType })
    }

    /// 대기 상태(START · STOP · CONTINUE · PAUSE _PENDING)가 끝날 때까지 — 상한이 지나면 마지막 상태를 돌려준다.
    fn wait_until_settled(&self) -> io::Result<u32> {
        let deadline = Instant::now() + SERVICE_SETTLE_TIMEOUT;
        loop {
            let state = self.current_state()?;
            if !matches!(state, 2 | 3 | 5 | 6) || Instant::now() >= deadline {
                return Ok(state);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn stop_and_wait(&self) -> io::Result<()> {
        // SAFETY: 0 으로 둔 출력 구조체.
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: 열린 서비스(정지 권한) · 출력 구조체.
        if unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
            // SAFETY: 인자 없는 호출.
            let error = unsafe { GetLastError() };
            if error != ERROR_SERVICE_NOT_ACTIVE {
                return Err(win32_error(error, &format!("stop service {LOGON_SERVICE_NAME}")));
            }
        }
        match self.wait_until_settled()? {
            SERVICE_STOPPED => Ok(()),
            state => Err(io::Error::new(io::ErrorKind::TimedOut, format!("service {LOGON_SERVICE_NAME} is still in state {state}"))),
        }
    }

    fn start_and_wait(&self) -> io::Result<()> {
        // SAFETY: 열린 서비스(시작 권한), 인자 없음.
        if unsafe { StartServiceW(self.0, 0, std::ptr::null()) } == 0 {
            // SAFETY: 인자 없는 호출.
            let error = unsafe { GetLastError() };
            if error != ERROR_SERVICE_ALREADY_RUNNING {
                return Err(win32_error(error, &format!("start service {LOGON_SERVICE_NAME}")));
            }
        }
        // 백신이 막거나 시작 직후 끝나면 여기서 RUNNING 이 아니다 — 등록은 됐어도 실패로 알린다
        match self.wait_until_settled()? {
            SERVICE_RUNNING => Ok(()),
            state => Err(io::Error::other(format!("service {LOGON_SERVICE_NAME} did not stay running (state {state})"))),
        }
    }

    fn start_or_reload(&self, restart: bool) -> io::Result<()> {
        match self.wait_until_settled()? {
            SERVICE_STOPPED => self.start_and_wait(),
            _ if restart => {
                self.stop_and_wait()?;
                self.start_and_wait()
            }
            _ => {
                // SAFETY: 0 으로 둔 출력 구조체.
                let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
                // SAFETY: 열린 서비스(사용자 정의 제어 권한 — SY · BA 에 남아 있다).
                if unsafe { ControlService(self.0, SERVICE_CONTROL_RELOAD_LOGON_STORE, &mut status) } == 0 {
                    return Err(os_error(&format!("reload service {LOGON_SERVICE_NAME}")));
                }
                Ok(())
            }
        }
    }

    fn delete(&self) -> io::Result<()> {
        // SAFETY: 열린 서비스(DELETE 권한).
        if unsafe { DeleteService(self.0) } == 0 {
            // SAFETY: 인자 없는 호출.
            let error = unsafe { GetLastError() };
            if error != ERROR_SERVICE_MARKED_FOR_DELETE {
                return Err(win32_error(error, &format!("delete service {LOGON_SERVICE_NAME}")));
            }
        }
        Ok(())
    }
}

/// 실제 DACL 을 잰다 — SDDL 문자열 비교만으로는 "상속으로 SY 가 붙는다"는 틀린 가정을 못 잡았다(VM 실측: 대기열 · audit.log 가 보호된 DACL 에
/// 주인 줄만 남았다). 임시 폴더에 제품 함수로 만들고 OS 가 돌려주는 DACL 을 읽는다. 소유자 `O:SY` 는 SeRestore 가 있어야 붙으므로 떼고
/// 만든 뒤, 소유자만 관찰값에서 SY 로 바꿔 검사한다(서비스 · 승격 단계는 소유자를 SY 로 만든다).
#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::logon_store_check::{logon_audit_log_sddl, logon_system_access, LogonStoreRejection, LOGON_SYSTEM_AUDIT_LOG_ACCESS, LOGON_SYSTEM_DIRECTORY_ACCESS};
    use windows_sys::Win32::Foundation::GENERIC_WRITE;
    use windows_sys::Win32::Storage::FileSystem::CREATE_NEW;

    const SID_LOCAL_SYSTEM: &str = "S-1-5-18";

    fn own_sid() -> String {
        with_process_token(|token| {
            let user = token_information(token, TokenUser, "TokenUser").ok()?;
            // SAFETY: 성공한 TokenUser 조회는 버퍼 앞에 TOKEN_USER 를 둔다.
            sid_to_string(unsafe { (*(user.as_ptr() as *const TOKEN_USER)).User.Sid }).ok()
        })
        .expect("own SID")
    }

    fn without_owner(sddl: &str) -> &str {
        sddl.strip_prefix("O:SY").expect("our SDDL starts with O:SY")
    }

    /// 제품 SDDL + 이 테스트 프로세스에게 보안 읽기 · 동기화 · 속성 읽기(쓰기 아님 — 검사의 "남의 쓰기"에 안 걸린다). 없으면 SY · BA 전용 폴더를
    /// 관찰도 정리도 못 한다(CreateFileW 는 SYNCHRONIZE · FILE_READ_ATTRIBUTES 를 늘 더해 요청한다). SY 몫은 제품 SDDL 그대로다.
    fn with_test_reader(sddl: &str, me: &str) -> String {
        format!("{}(A;;0x120080;;;{me})", without_owner(sddl))
    }

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("gpv-logon-dacl-{name}-{}", std::process::id()));
        // 지난 실행의 같은 이름 — 이 테스트가 만든 것만 지운다
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("old scratch folder");
        }
        std::fs::create_dir(&root).expect("scratch folder");
        root
    }

    fn observed_as_system_owned(path: &Path) -> LogonStoreDirectoryObservation {
        LogonStoreDirectoryObservation { owner_sid: SID_LOCAL_SYSTEM.into(), ..observe_store_directory(path).expect("observe") }
    }

    #[test]
    fn remote_logon_store_directories_really_grant_system_what_the_service_does() {
        let owner = own_sid();
        let root = scratch("dirs");
        let queue_sddl = logon_revoke_queue_sddl(&owner).unwrap();
        for (name, sddl, kind) in [
            ("parent", LOGON_STORE_PARENT_SDDL, LogonStoreDirectoryKind::Parent),
            ("store", LOGON_STORE_SDDL, LogonStoreDirectoryKind::Store),
            ("revoke-queue", queue_sddl.as_str(), LogonStoreDirectoryKind::RevokeQueue { owner_sid: owner.clone() }),
        ] {
            let path = root.join(name);
            create_directory_with_sddl(&path, &with_test_reader(sddl, &owner)).expect(name);
            let observed = observed_as_system_owned(&path);
            let system = logon_system_access(observed.dacl.as_deref());
            assert_eq!(system & LOGON_SYSTEM_DIRECTORY_ACCESS, LOGON_SYSTEM_DIRECTORY_ACCESS, "{name}: SY 가 받은 것 {system:#x} — {:?}", observed.dacl);
            assert!(observed.dacl_protected, "{name}: 남의 상속 ACE 가 섞이지 않는다");
            assert_eq!(check_logon_store_directory(&observed, &kind), Ok(()), "{name}");
        }
        // 고치기 전 대기열 설명자(보호하지 않아도 상속 ACE 는 안 붙는다)는 서비스 판정이 거절한다 — 승격 단계가 옆으로 옮기고 새로 만드는 근거
        let old = root.join("old-queue");
        create_directory_with_sddl(&old, &format!("D:(A;;0x2;;;{owner})(A;;0x120080;;;{owner})")).unwrap();
        assert_eq!(
            check_logon_store_directory(&observed_as_system_owned(&old), &LogonStoreDirectoryKind::RevokeQueue { owner_sid: owner.clone() }),
            Err(LogonStoreRejection::SystemAccessMissing { missing: LOGON_SYSTEM_DIRECTORY_ACCESS })
        );
        // 저장소 폴더는 지금 프로세스가 목록을 못 본다(SY · BA 전용) — 전부 빈 폴더라 부모 권한으로 하나씩 지운다
        for name in ["parent", "store", "revoke-queue", "old-queue"] {
            std::fs::remove_dir(root.join(name)).unwrap();
        }
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn remote_logon_store_entry_admin_cannot_inspect_is_moved_aside_and_recreated() {
        let owner = own_sid();
        let root = scratch("aside");
        let queue = root.join("revoke-queue");
        // 지금 프로세스가 보안 정보를 못 읽는 폴더 — VM 의 고치기 전 대기열은 소유자가 SY 라 관리자가 못 읽었다. 여기서는 OWNER RIGHTS 줄이 소유자의
        // 암묵 READ_CONTROL 을 지운다. 동기화 · 속성 읽기는 남긴다 — 이름 바꾸기에 필요하고, VM 에서는 승격 단계가 켠 SeBackup 이 준다
        create_directory_with_sddl(&queue, "D:P(A;;0x100080;;;OW)").unwrap();
        assert_eq!(observe_store_directory(&queue).map(|_| ()).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let queue_sddl = logon_revoke_queue_sddl(&owner).unwrap();
        let kind = LogonStoreDirectoryKind::RevokeQueue { owner_sid: owner.clone() };
        prepare_store_directory(&queue, &with_test_reader(&queue_sddl, &owner), &kind).expect("move aside and recreate");
        assert_eq!(check_logon_store_directory(&observed_as_system_owned(&queue), &kind), Ok(()));
        let aside: Vec<PathBuf> = std::fs::read_dir(&root).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path != &queue).collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert!(aside[0].file_name().unwrap().to_string_lossy().starts_with("revoke-queue.untrusted-"), "{aside:?}");
        // 둘 다 지금 프로세스가 목록을 못 본다 — 빈 폴더라 부모 권한으로 하나씩 지운다
        std::fs::remove_dir(&aside[0]).unwrap();
        std::fs::remove_dir(&queue).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    fn create_file_with_sddl(path: &Path, sddl: &str) {
        let descriptor = SecurityDescriptor::from_sddl(sddl).unwrap();
        let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: 0 };
        let name = wide(path.as_os_str());
        // SAFETY: name 은 NUL 로 끝나고 attributes · descriptor 는 호출 동안 산다. 만든 사람은 요청한 권한을 받는다(DACL 과 무관).
        let handle = unsafe { CreateFileW(name.as_ptr(), GENERIC_WRITE, 0, &attributes, CREATE_NEW, 0, std::ptr::null_mut()) };
        assert_ne!(handle, INVALID_HANDLE_VALUE, "create {}: {}", path.display(), io::Error::last_os_error());
        // SAFETY: 방금 연 핸들.
        File::from(unsafe { OwnedHandle::from_raw_handle(handle) }).write_all(b"{}\n").unwrap();
    }

    #[test]
    fn remote_logon_audit_log_without_system_append_is_moved_aside() {
        let owner = own_sid();
        let root = scratch("audit");
        // 서비스가 지금 설명자로 만든 것 — 실제 DACL 에 SY 덧붙이기가 있고, 그대로 둔다
        let good = root.join("good").join("audit.log");
        std::fs::create_dir(good.parent().unwrap()).unwrap();
        create_file_with_sddl(&good, without_owner(&logon_audit_log_sddl(&owner).unwrap()));
        let system = logon_system_access(observe_store_directory(&good).unwrap().dacl.as_deref());
        assert_eq!(system & LOGON_SYSTEM_AUDIT_LOG_ACCESS, LOGON_SYSTEM_AUDIT_LOG_ACCESS, "SY 가 받은 것 {system:#x}");
        prepare_audit_log(&good).unwrap();
        assert!(good.exists());
        // 고치기 전 설명자(주인 읽기만) — 서비스가 첫 줄 뒤 덧붙이지 못했다. 옆으로 옮겨진다
        let old = root.join("old").join("audit.log");
        std::fs::create_dir(old.parent().unwrap()).unwrap();
        create_file_with_sddl(&old, &format!("D:P(A;;FR;;;{owner})"));
        prepare_audit_log(&old).unwrap();
        assert!(!old.exists());
        let aside: Vec<PathBuf> = std::fs::read_dir(old.parent().unwrap()).unwrap().map(|entry| entry.unwrap().path()).collect();
        assert!(aside.len() == 1 && aside[0].file_name().unwrap().to_string_lossy().starts_with("audit.log.untrusted-"), "{aside:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
