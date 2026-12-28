//! 로그온 화면 서비스의 Win32 호출부(DOCS/remote-logon-screen-design.md §3.2 · §4.1 · §4.4 · §4.5). 판단은 하지 않는다 — 판정은
//! `logon_service_decision` · `logon_store_check`, 순서는 `logon_service_windows` 가 한다. 실패는 대상(경로 · 세션 · 파이프)과 OS 오류를 담아
//! 돌려준다.
//!
//! 이 파일의 함수는 서비스(LocalSystem)로만 의미가 있다 — 개발기에서 부르는 테스트를 두지 않는다(실기는 격리 VM, 설계서 §8). 예외 하나:
//! `audit.log` 의 실제 DACL 은 임시 폴더에서 사용자 권한으로 잰다(아래 tests — 무해하다).

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use gpv_remote_core::local_frame::{parse_local_frame_prefix, LocalFrameKind, LOCAL_FRAME_PREFIX_BYTES};
use windows_sys::Win32::Foundation::{
    LocalFree, SetHandleInformation, BOOL, ERROR_NO_TOKEN, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DuplicateTokenEx, GetAce, GetAclInformation, GetSecurityDescriptorControl, GetTokenInformation, LogonUserW, SecurityImpersonation, SetTokenInformation, TokenIntegrityLevel,
    TokenPrimary, TokenSessionId, TokenUser, AclSizeInformation, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, DISABLE_MAX_PRIVILEGE, LOGON32_LOGON_SERVICE,
    LOGON32_PROVIDER_DEFAULT, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, SID_AND_ATTRIBUTES, TOKEN_ALL_ACCESS,
    TOKEN_MANDATORY_LABEL, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetFileType, BY_HANDLE_FILE_INFORMATION, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK,
    OPEN_ALWAYS, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, READ_CONTROL, SYNCHRONIZE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::EventLog::{RegisterEventSourceW, ReportEventW, EVENTLOG_INFORMATION_TYPE, EVENTLOG_WARNING_TYPE};
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, CreatePipe, DisconnectNamedPipe, GetNamedPipeClientProcessId, GetNamedPipeClientSessionId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::RemoteDesktop::{
    WTSDisconnectSession, WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTSQueryUserToken, WTSSessionInfoEx, WTSINFOEXW,
    WTS_CURRENT_SERVER_HANDLE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, DeleteProcThreadAttributeList, GetCurrentProcessId, InitializeProcThreadAttributeList, OpenProcess, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use crate::control_reach_windows::image_path_of_process_id;
use crate::input_relay_windows::{same_image_path, wide_nul};
use crate::logon_service_decision::console_session_from_wts;
use gpv_remote_core::logon_store_check::{LogonStoreAce, LogonStoreDirectoryObservation, LogonStoreFileObservation};
use crate::logon_service_plan::{log_file_needs_rotation, rotated_log_path};

/// windows-sys 는 이 값을 System_SystemServices 기능에 둔다 — 상수 하나 때문에 기능을 켜지 않는다.
const SE_GROUP_INTEGRITY: u32 = 0x20;

fn wide(text: &str) -> Vec<u16> {
    wide_nul(OsStr::new(text))
}

fn os_error(what: &str) -> io::Error {
    let error = io::Error::last_os_error();
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// `ConvertStringSecurityDescriptorToSecurityDescriptorW` 의 결과 — 놓을 때 한 번 `LocalFree`.
pub(crate) struct LogonSecurityDescriptor(PSECURITY_DESCRIPTOR);

impl LogonSecurityDescriptor {
    pub(crate) fn from_sddl(sddl: &str) -> io::Result<Self> {
        let text = wide(sddl);
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: text 는 NUL 로 끝난다. 성공하면 LocalAlloc 한 설명자를 준다 — Drop 이 놓는다.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) } == 0 {
            return Err(os_error(&format!("security descriptor {sddl}")));
        }
        Ok(Self(descriptor))
    }

    pub(crate) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.0, bInheritHandle: 0 }
    }
}

impl Drop for LogonSecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: from_sddl 이 받은 설명자를 한 번 놓는다.
        unsafe { LocalFree(self.0) };
    }
}

fn sid_to_string(sid: PSID) -> io::Result<String> {
    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: sid 는 호출자가 쥔 올바른 SID 다. 성공하면 LocalAlloc 한 문자열을 준다 — 읽은 뒤 한 번 놓는다.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(os_error("SID to string"));
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let result = String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(io::Error::other);
        LocalFree(text.cast());
        result
    }
}

fn open_for_inspection(path: &Path, access: u32, directory: bool) -> io::Result<OwnedHandle> {
    let name = wide_nul(path.as_os_str());
    let flags = FILE_FLAG_OPEN_REPARSE_POINT | if directory { FILE_FLAG_BACKUP_SEMANTICS } else { 0 };
    // SAFETY: name 은 NUL 로 끝난다. 리파스 지점을 따라가지 않고 그 자체를 연다(§3.2 2).
    let handle = unsafe { CreateFileW(name.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, flags, std::ptr::null_mut()) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(os_error(&format!("open {}", path.display())));
    }
    // SAFETY: 방금 연 핸들 — 이제 OwnedHandle 이 닫는다.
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

/// 폴더의 소유자 · DACL · 리파스 여부(§3.2 1). 없으면 `NotFound` 종류의 오류다.
pub(crate) fn observe_logon_store_directory(path: &Path) -> io::Result<LogonStoreDirectoryObservation> {
    let handle = open_for_inspection(path, READ_CONTROL | FILE_READ_ATTRIBUTES, true)?;
    let info = file_information(&handle, path)?;
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: 열린 핸들. owner · dacl 은 descriptor 안을 가리킨다 — descriptor 를 놓기 전까지만 읽는다.
    let status = unsafe {
        GetSecurityInfo(handle.as_raw_handle(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut descriptor)
    };
    if status != 0 {
        return Err(io::Error::new(io::Error::from_raw_os_error(status as i32).kind(), format!("security of {}: OS error {status}", path.display())));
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

/// 허용 · 거부 ACE 만 아는 것이 아니다 — 모르는 종류(객체 · 콜백 ACE)는 허용으로 읽는다. 마스크 자리는 종류가 달라도 머리 바로 뒤다.
/// 검사가 받지 않는 쪽으로만 틀린다.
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

/// 파일을 리파스 열기로 한 번 열어 관찰하고, 검사(`check`)를 통과하면 같은 핸들에서 끝까지 읽는다(검사와 읽기 사이 바꿔치기가 없게).
/// Ok(None) = 파일 없음.
pub(crate) fn read_checked_logon_store_file(
    path: &Path,
    check: impl FnOnce(&LogonStoreFileObservation) -> Result<(), String>,
) -> io::Result<Option<Vec<u8>>> {
    let handle = match open_for_inspection(path, GENERIC_READ, false) {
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
    check(&observed).map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, format!("{} refused: {reason}", path.display())))?;
    let mut bytes = Vec::with_capacity(observed.size_bytes as usize);
    // 크기 상한은 검사가 봤다 — 그 사이 자란 만큼은 상한 + 1 까지만 읽어 잘린 것을 알아챈다
    File::from(handle).take(observed.size_bytes + 1).read_to_end(&mut bytes).map_err(|e| io::Error::new(e.kind(), format!("read {}: {e}", path.display())))?;
    if bytes.len() as u64 != observed.size_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} changed size while it was read", path.display())));
    }
    Ok(Some(bytes))
}

/// 같은 폴더의 임시 파일에 쓰고 바꿔 끼운다(§3.2 2). 임시 파일은 새로 만든다 — 이미 있으면(남이 심은 링크 포함) 실패한다.
pub(crate) fn replace_logon_store_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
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

/// 한 줄을 붙인다 — 상한을 넘으면 먼저 `.1` 로 돌린다. 새로 만들 때만 `creation_sddl` 을 붙인다(`audit.log` 의 주인 읽기).
pub(crate) fn append_logon_store_log_line(path: &Path, line: &[u8], creation_sddl: Option<&str>, max_bytes: u64) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a plain file", path.display())));
        }
        Ok(meta) if log_file_needs_rotation(meta.len(), line.len() as u64, max_bytes) => {
            std::fs::rename(path, rotated_log_path(path)).map_err(|e| io::Error::new(e.kind(), format!("rotate {}: {e}", path.display())))?;
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
    }
    let descriptor = creation_sddl.map(LogonSecurityDescriptor::from_sddl).transpose()?;
    let attributes = descriptor.as_ref().map(LogonSecurityDescriptor::attributes);
    let name = wide_nul(path.as_os_str());
    // SAFETY: name 은 NUL 로 끝나고 attributes 는 호출 동안 산다. 리파스 지점이면 따라가지 않고 아래에서 거절한다.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_APPEND_DATA | SYNCHRONIZE | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
            attributes.as_ref().map_or(std::ptr::null(), |a| a as *const SECURITY_ATTRIBUTES),
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(os_error(&format!("open {} for append", path.display())));
    }
    // SAFETY: 방금 연 핸들.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    if file_information(&handle, path)?.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} is a reparse point", path.display())));
    }
    File::from(handle).write_all(line).map_err(|e| io::Error::new(e.kind(), format!("append to {}: {e}", path.display())))
}

// ---- 세션 ----

pub(crate) fn active_console_session() -> Option<u32> {
    // SAFETY: 인자 없는 조회.
    console_session_from_wts(unsafe { WTSGetActiveConsoleSessionId() })
}

pub(crate) fn session_is_locked(session_id: u32) -> io::Result<bool> {
    let mut buffer: windows_sys::core::PWSTR = std::ptr::null_mut();
    let mut bytes = 0u32;
    // SAFETY: 성공하면 WTSINFOEXW 하나를 담은 버퍼를 준다 — 읽은 뒤 WTSFreeMemory 로 한 번 놓는다.
    unsafe {
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, session_id, WTSSessionInfoEx, &mut buffer, &mut bytes) == 0 {
            return Err(os_error(&format!("WTSSessionInfoEx of session {session_id}")));
        }
        let info = &*(buffer as *const WTSINFOEXW);
        let locked = if info.Level == 1 { crate::logon_service_plan::wts_session_flags_locked(info.Data.WTSInfoExLevel1.SessionFlags) } else { false };
        WTSFreeMemory(buffer.cast());
        Ok(locked)
    }
}

/// 그 세션의 사용자 토큰(SeTcbPrivilege). Ok(None) = 로그온한 사용자가 없다.
pub(crate) fn session_user_token(session_id: u32) -> io::Result<Option<OwnedHandle>> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: 성공하면 token 을 준다 — OwnedHandle 이 닫는다.
    if unsafe { WTSQueryUserToken(session_id, &mut token) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NO_TOKEN as i32) {
            return Ok(None);
        }
        return Err(io::Error::new(error.kind(), format!("user token of session {session_id}: {error}")));
    }
    // SAFETY: 방금 받은 토큰.
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(token) }))
}

pub(crate) fn token_user_sid(token: &OwnedHandle) -> io::Result<String> {
    let mut buffer = vec![0u64; 64];
    let mut len = 0u32;
    // SAFETY: 512 바이트 버퍼 — TOKEN_USER 와 SID 하나(최대 68바이트)가 넉넉히 들어간다. u64 라 정렬도 맞다.
    if unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut len) } == 0 {
        return Err(os_error("TokenUser"));
    }
    // SAFETY: 성공한 TokenUser 조회는 버퍼 앞에 TOKEN_USER 를 둔다.
    sid_to_string(unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid })
}

/// 콘솔 세션을 끊는다 — 그 세션은 끊김 + 잠김이 되고 콘솔은 새 번호의 로그온 화면이 된다(P0 8). 도우미가 없을 때의 잠금 수단.
pub(crate) fn disconnect_session(session_id: u32) -> io::Result<()> {
    // SAFETY: 인자만 넘기는 호출. 기다리지 않는다 — 결과는 세션 알림으로 다시 판정한다.
    if unsafe { WTSDisconnectSession(WTS_CURRENT_SERVER_HANDLE, session_id, 0) } == 0 {
        return Err(os_error(&format!("WTSDisconnectSession({session_id})")));
    }
    Ok(())
}

// ---- 이벤트 로그 ----

/// Application 로그의 원본. 원본 등록은 승격 단계(P5) 몫이라 없을 수 있다 — `RegisterEventSourceW` 는 그래도 핸들을 주고 본문만
/// "설명을 찾을 수 없음"으로 보인다. 실패는 호출자가 서비스 로그에 남긴다.
pub(crate) struct LogonEventLog(HANDLE);

// SAFETY: 이벤트 원본 핸들은 스레드를 가리지 않는다(ReportEventW 는 스레드 안전).
unsafe impl Send for LogonEventLog {}
unsafe impl Sync for LogonEventLog {}

impl LogonEventLog {
    pub(crate) fn open(source: &str) -> io::Result<Self> {
        let name = wide(source);
        // SAFETY: 로컬 컴퓨터, NUL 로 끝나는 이름.
        let handle = unsafe { RegisterEventSourceW(std::ptr::null(), name.as_ptr()) };
        if handle.is_null() {
            return Err(os_error(&format!("event source {source}")));
        }
        Ok(Self(handle))
    }

    pub(crate) fn report(&self, text: &str, warning: bool) -> io::Result<()> {
        let text = wide(text);
        let strings = [text.as_ptr()];
        // SAFETY: 열린 원본 · 문자열 하나. 이벤트 ID 1 — 메시지 파일이 없으니 본문은 문자열 그대로다.
        let ok = unsafe {
            ReportEventW(self.0, if warning { EVENTLOG_WARNING_TYPE } else { EVENTLOG_INFORMATION_TYPE }, 0, 1, std::ptr::null_mut(), 1, 0, strings.as_ptr(), std::ptr::null())
        };
        if ok == 0 {
            return Err(os_error("ReportEventW"));
        }
        Ok(())
    }
}

// ---- 프로세스 기동 ----

fn set_inheritable(handle: HANDLE, what: &str) -> io::Result<()> {
    // SAFETY: 호출자가 쥔 살아 있는 핸들.
    if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
        return Err(os_error(&format!("make {what} inheritable")));
    }
    Ok(())
}

/// 익명 파이프 하나. `child_reads` = 자식이 읽는 쪽(stdin)이면 참. 자식 쪽 핸들만 상속 가능하게 한다.
pub(crate) fn child_pipe(child_reads: bool, what: &str) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: 두 출력 핸들 — 성공하면 OwnedHandle 이 닫는다.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(os_error(&format!("pipe for {what}")));
    }
    // SAFETY: 방금 만든 두 핸들.
    let (read, write) = unsafe { (OwnedHandle::from_raw_handle(read), OwnedHandle::from_raw_handle(write)) };
    let (ours, childs) = if child_reads { (write, read) } else { (read, write) };
    set_inheritable(childs.as_raw_handle(), what)?;
    Ok((ours, childs))
}

/// 물려줄 핸들 목록만 상속하는 `CreateProcessAsUserW` + 잡 + 재개. `stdio` = (stdin, stdout, stderr).
#[allow(clippy::too_many_arguments)]
fn create_process_in_job(
    token: &OwnedHandle,
    application: &Path,
    command_line: &str,
    current_dir: &Path,
    desktop: &str,
    stdio: [HANDLE; 3],
    inherited: &[HANDLE],
    environment: *const core::ffi::c_void,
    process_sddl: Option<&str>,
    job: Option<&OwnedHandle>,
) -> io::Result<(OwnedHandle, u32)> {
    let mut list_bytes = 0usize;
    // SAFETY: 첫 호출은 크기만 묻는다(실패가 정상이다).
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut list_bytes) };
    if list_bytes == 0 {
        return Err(os_error("attribute list size"));
    }
    let mut list_buffer = vec![0u64; list_bytes.div_ceil(8)];
    let list: LPPROC_THREAD_ATTRIBUTE_LIST = list_buffer.as_mut_ptr().cast();
    // SAFETY: list 는 list_bytes 바이트 이상이고 이 함수 끝까지 산다. 성공하면 아래에서 한 번 지운다.
    if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut list_bytes) } == 0 {
        return Err(os_error("attribute list"));
    }
    let descriptor = process_sddl.map(LogonSecurityDescriptor::from_sddl).transpose();
    let created = descriptor.and_then(|descriptor| {
        let attributes = descriptor.as_ref().map(LogonSecurityDescriptor::attributes);
        let attributes_ptr = attributes.as_ref().map_or(std::ptr::null(), |a| a as *const SECURITY_ATTRIBUTES);
        // SAFETY: inherited 는 CreateProcessAsUserW 가 끝날 때까지 산다. 빈 목록은 API 가 거절하므로 물려줄 것이 없으면 걸지 않는다.
        if !inherited.is_empty() && unsafe { UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, inherited.as_ptr().cast(), std::mem::size_of_val(inherited), std::ptr::null_mut(), std::ptr::null()) } == 0 {
            return Err(os_error("handle list attribute"));
        }
        let application_w = wide_nul(application.as_os_str());
        let mut command_line_w = wide(command_line);
        let mut desktop_w = wide(desktop);
        let current_dir_w = wide_nul(current_dir.as_os_str());
        // SAFETY: 구조체 전체를 0 으로 둔 뒤 필요한 칸만 채운다.
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.lpDesktop = desktop_w.as_mut_ptr();
        if !stdio.iter().all(|h| h.is_null()) {
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = stdio[0];
            startup.StartupInfo.hStdOutput = stdio[1];
            startup.StartupInfo.hStdError = stdio[2];
        }
        startup.lpAttributeList = list;
        // SAFETY: 0 으로 둔 출력 구조체.
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let mut flags = CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT;
        if job.is_some() {
            flags |= CREATE_SUSPENDED;
        }
        // SAFETY: 문자열 버퍼는 전부 NUL 로 끝나고 호출 동안 산다. 명령줄 버퍼는 API 가 고쳐 쓸 수 있게 가변이다.
        let ok = unsafe {
            CreateProcessAsUserW(
                token.as_raw_handle(),
                application_w.as_ptr(),
                command_line_w.as_mut_ptr(),
                attributes_ptr,
                attributes_ptr,
                BOOL::from(!inherited.is_empty()),
                flags,
                environment,
                current_dir_w.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            )
        };
        if ok == 0 {
            return Err(os_error(&format!("start {}", application.display())));
        }
        // SAFETY: 성공한 CreateProcessAsUserW 가 준 두 핸들.
        let (process_handle, thread) = unsafe { (OwnedHandle::from_raw_handle(process.hProcess), OwnedHandle::from_raw_handle(process.hThread)) };
        if let Some(job) = job {
            // SAFETY: 두 핸들 모두 살아 있다. 잡에 못 넣었으면 재개하지 않고 끝낸다 — 서비스 수명에 묶이지 않은 자식을 남기지 않는다.
            unsafe {
                if AssignProcessToJobObject(job.as_raw_handle(), process_handle.as_raw_handle()) == 0 {
                    let error = os_error(&format!("put {} (pid {}) into its job", application.display(), process.dwProcessId));
                    TerminateProcess(process_handle.as_raw_handle(), 1);
                    return Err(error);
                }
                if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                    let error = os_error(&format!("resume {} (pid {})", application.display(), process.dwProcessId));
                    TerminateProcess(process_handle.as_raw_handle(), 1);
                    return Err(error);
                }
            }
        }
        Ok((process_handle, process.dwProcessId))
    });
    // SAFETY: 위에서 초기화한 목록을 한 번 지운다.
    unsafe { DeleteProcThreadAttributeList(list) };
    created
}

/// §4.1 1: LocalService 서비스 로그온 → 특권을 SeChangeNotify 하나로 → 무결성 High(P0 1 — 그대로면 System 이다).
fn restricted_local_service_token() -> io::Result<OwnedHandle> {
    let (user, domain) = (wide("LocalService"), wide("NT AUTHORITY"));
    let mut logon: HANDLE = std::ptr::null_mut();
    // SAFETY: NUL 로 끝나는 이름 · 암호 없음(서비스 계정).
    if unsafe { LogonUserW(user.as_ptr(), domain.as_ptr(), std::ptr::null(), LOGON32_LOGON_SERVICE, LOGON32_PROVIDER_DEFAULT, &mut logon) } == 0 {
        return Err(os_error("LogonUserW(LocalService)"));
    }
    // SAFETY: 방금 받은 토큰.
    let logon = unsafe { OwnedHandle::from_raw_handle(logon) };
    let mut restricted: HANDLE = std::ptr::null_mut();
    // SAFETY: 지울 SID · 특권 목록 없이 DISABLE_MAX_PRIVILEGE 만.
    if unsafe { CreateRestrictedToken(logon.as_raw_handle(), DISABLE_MAX_PRIVILEGE, 0, std::ptr::null(), 0, std::ptr::null(), 0, std::ptr::null(), &mut restricted) } == 0 {
        return Err(os_error("CreateRestrictedToken(DISABLE_MAX_PRIVILEGE)"));
    }
    // SAFETY: 방금 만든 토큰.
    let restricted = unsafe { OwnedHandle::from_raw_handle(restricted) };
    let high = wide("S-1-16-12288");
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: NUL 로 끝나는 SID 문자열 — 성공하면 LocalAlloc 한 SID 를 준다(아래에서 한 번 놓는다).
    if unsafe { ConvertStringSidToSidW(high.as_ptr(), &mut sid) } == 0 {
        return Err(os_error("High integrity SID"));
    }
    let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: SE_GROUP_INTEGRITY } };
    // SAFETY: label 은 호출 동안 산다. 무결성은 내리는 방향이라 특권이 필요 없다.
    let set = unsafe { SetTokenInformation(restricted.as_raw_handle(), TokenIntegrityLevel, std::ptr::addr_of!(label).cast(), std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32) };
    let error = os_error("lower the net token to High integrity");
    // SAFETY: ConvertStringSidToSidW 가 준 SID 를 한 번 놓는다.
    unsafe { LocalFree(sid) };
    if set == 0 {
        return Err(error);
    }
    Ok(restricted)
}

pub(crate) struct LogonSpawnedNet {
    pub process: OwnedHandle,
    pub process_id: u32,
    pub stdin: File,
    pub stdout: File,
    pub stderr: File,
}

/// §4.1 1 · 2: 제한 토큰 · 창 스테이션 `""` · 프로세스 SD SYSTEM 만 · cwd System32 · 서비스의 잡 · stdio 는 서비스가 쥔다.
pub(crate) fn spawn_logon_net(net_exe: &Path, system32: &Path, process_sddl: &str, job: &OwnedHandle) -> io::Result<LogonSpawnedNet> {
    let token = restricted_local_service_token()?;
    let mut environment: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: LocalService 의 환경 블록(사용자 환경을 섞지 않는다) — 기동 뒤 한 번 놓는다.
    if unsafe { CreateEnvironmentBlock(&mut environment, token.as_raw_handle(), 0) } == 0 {
        return Err(os_error("environment block for the net token"));
    }
    let spawned = (|| {
        let (stdin_ours, stdin_child) = child_pipe(true, "net stdin")?;
        let (stdout_ours, stdout_child) = child_pipe(false, "net stdout")?;
        let (stderr_ours, stderr_child) = child_pipe(false, "net stderr")?;
        let stdio = [stdin_child.as_raw_handle(), stdout_child.as_raw_handle(), stderr_child.as_raw_handle()];
        let command_line = format!("\"{}\" {}", net_exe.display(), crate::logon_service_plan::LOGON_NET_ARGS);
        let (process, process_id) = create_process_in_job(&token, net_exe, &command_line, system32, "", stdio, &stdio, environment, Some(process_sddl), Some(job))?;
        Ok(LogonSpawnedNet { process, process_id, stdin: File::from(stdin_ours), stdout: File::from(stdout_ours), stderr: File::from(stderr_ours) })
    })();
    // SAFETY: CreateEnvironmentBlock 이 준 블록을 한 번 놓는다.
    unsafe { DestroyEnvironmentBlock(environment) };
    spawned
}

/// 콘솔 세션의 주인 앱(§4.5 (1) 6, P0 11): 사용자 토큰 · 사용자 환경 · `winsta0\default` · 잡 밖.
pub(crate) fn launch_user_app_in_session(session_id: u32, gui_exe: &Path) -> io::Result<u32> {
    let token = session_user_token(session_id)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no user is logged on to session {session_id}")))?;
    let mut environment: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: 사용자 토큰의 환경 블록 — 기동 뒤 한 번 놓는다.
    if unsafe { CreateEnvironmentBlock(&mut environment, token.as_raw_handle(), 0) } == 0 {
        return Err(os_error(&format!("environment block of session {session_id}")));
    }
    let directory = gui_exe.parent().unwrap_or(gui_exe);
    let launched = create_process_in_job(&token, gui_exe, &format!("\"{}\"", gui_exe.display()), directory, r"winsta0\default", [std::ptr::null_mut(); 3], &[], environment, None, None);
    // SAFETY: CreateEnvironmentBlock 이 준 블록을 한 번 놓는다.
    unsafe { DestroyEnvironmentBlock(environment) };
    launched.map(|(_, process_id)| process_id)
}

/// 이 서비스의 SYSTEM 토큰을 복제해 세션만 바꾼 기본 토큰(SeTcb).
fn system_token_in_session(session_id: u32) -> io::Result<OwnedHandle> {
    let own = crate::input_relay_windows::open_this_process_token(TOKEN_ALL_ACCESS).map_err(|e| io::Error::new(e.kind(), format!("service token: {e}")))?;
    let mut duplicated: HANDLE = std::ptr::null_mut();
    // SAFETY: own 은 TOKEN_DUPLICATE 를 포함해 연 핸들이다.
    if unsafe { DuplicateTokenEx(own.as_raw_handle(), TOKEN_ALL_ACCESS, std::ptr::null(), SecurityImpersonation, TokenPrimary, &mut duplicated) } == 0 {
        return Err(os_error("duplicate the service token"));
    }
    // SAFETY: 방금 만든 토큰.
    let duplicated = unsafe { OwnedHandle::from_raw_handle(duplicated) };
    // SAFETY: 세션 ID 는 u32 하나다.
    if unsafe { SetTokenInformation(duplicated.as_raw_handle(), TokenSessionId, (&session_id as *const u32).cast(), 4) } == 0 {
        return Err(os_error(&format!("move the service token to session {session_id}")));
    }
    Ok(duplicated)
}

/// 콘솔 세션에 SYSTEM `--logon-child`(§4.1 ②ⓕ). `pipes` = (stdin, stdout) — 두 도우미 파이프(`logon_agent_pipe_names` 의 to_agent ·
/// from_agent)의 서버 쪽 핸들, stderr = 서비스 로그로 옮길 파이프. 세 이벤트 핸들(주인 확인 · 인계됨 · SAS 청함)을 같이 물려준다. 돌려주는 것 = (프로세스, PID, stderr 의 우리 쪽).
pub(crate) fn spawn_logon_child(
    own_exe: &Path,
    system32: &Path,
    session_id: u32,
    pipes: [&OwnedHandle; 2],
    events: [&OwnedHandle; 3],
    job: &OwnedHandle,
) -> io::Result<(OwnedHandle, u32, File)> {
    let token = system_token_in_session(session_id)?;
    let (stderr_ours, stderr_child) = child_pipe(false, "logon child stderr")?;
    for (handle, what) in [(pipes[0].as_raw_handle(), "agent stdin pipe"), (pipes[1].as_raw_handle(), "agent stdout pipe"), (events[0].as_raw_handle(), "owner-confirmed event"), (events[1].as_raw_handle(), "handed-over event"), (events[2].as_raw_handle(), "sas-request event")] {
        set_inheritable(handle, what)?;
    }
    let args = crate::logon_service_plan::logon_child_command_args(events[0].as_raw_handle() as usize, events[1].as_raw_handle() as usize, events[2].as_raw_handle() as usize);
    let command_line = format!("\"{}\" {args}", own_exe.display());
    let stdio = [pipes[0].as_raw_handle(), pipes[1].as_raw_handle(), stderr_child.as_raw_handle()];
    let inherited = [pipes[0].as_raw_handle(), pipes[1].as_raw_handle(), stderr_child.as_raw_handle(), events[0].as_raw_handle(), events[1].as_raw_handle(), events[2].as_raw_handle()];
    // 환경은 서비스의 것(SYSTEM) — 도우미는 사용자 경로를 읽지 않는다
    let (process, process_id) = create_process_in_job(&token, own_exe, &command_line, system32, r"winsta0\default", stdio, &inherited, std::ptr::null(), None, Some(job))?;
    Ok((process, process_id, File::from(stderr_ours)))
}

/// 시작 때 잔재 정리(§4.3 끝 · 검토 21): 이 exe 이미지이면서 명령줄이 `--logon-child` 인 프로세스. 잡이 서비스와 같이 거두므로 방어용이다.
/// 돌려주는 것 = 내린 PID 목록.
pub(crate) fn terminate_stale_logon_children(own_exe: &Path) -> io::Result<Vec<u32>> {
    // SAFETY: 프로세스 스냅숏 — OwnedHandle 이 닫는다.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(os_error("process snapshot"));
    }
    // SAFETY: 방금 만든 핸들.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    // SAFETY: 0 으로 둔 구조체에 크기를 적는다.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: 열린 스냅숏 · 크기를 적은 구조체.
    let own_id = unsafe { GetCurrentProcessId() };
    let mut terminated = Vec::new();
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        let process_id = entry.th32ProcessID;
        if process_id != own_id && image_path_of_process_id(process_id).is_ok_and(|image| same_image_path(&image, own_exe)) && process_command_line(process_id).is_ok_and(|line| line.contains(gpv_remote_core::local_frame::AGENT_LOGON_CHILD_ARG)) {
            // SAFETY: 끝내기 권한만으로 연다 — 한 번 닫는다.
            unsafe {
                let process = OpenProcess(PROCESS_TERMINATE, 0, process_id);
                if !process.is_null() {
                    if TerminateProcess(process, 1) != 0 {
                        terminated.push(process_id);
                    }
                    drop(OwnedHandle::from_raw_handle(process));
                }
            }
        }
        // SAFETY: 같은 스냅숏 · 같은 구조체.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    Ok(terminated)
}

fn process_command_line(process_id: u32) -> io::Result<String> {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    // SAFETY: 조회 권한만으로 연다 — OwnedHandle 이 닫는다.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Err(os_error(&format!("open process {process_id}")));
    }
    // SAFETY: 방금 연 핸들.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    // UNICODE_STRING(u16 길이 · u16 최대 · 포인터) + 본문. 명령줄 상한 32767 글자라 64KiB + 머리로 충분하다
    let mut buffer = vec![0u64; (65_536 + 16) / 8];
    let mut len = 0u32;
    // SAFETY: 버퍼 길이를 같이 넘긴다. 성공하면 버퍼 앞에 UNICODE_STRING 이 오고 그 Buffer 는 같은 버퍼 안을 가리킨다.
    let status = unsafe { NtQueryInformationProcess(process.as_raw_handle(), ProcessCommandLineInformation, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut len) };
    if status < 0 {
        return Err(io::Error::other(format!("command line of process {process_id}: NTSTATUS {status:#x}")));
    }
    // SAFETY: 위 성공 조건.
    unsafe {
        let length_bytes = *(buffer.as_ptr() as *const u16) as usize;
        let text = *(buffer.as_ptr().cast::<u8>().add(8) as *const *const u16);
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(text, length_bytes / 2)))
    }
}

// ---- 이름 있는 파이프 ----

/// 첫 인스턴스 · 인스턴스 1 · 원격 거부 · 동기 바이트 파이프. 이름을 남이 먼저 만들었으면 실패한다(§4.1 ②ⓑ · §4.4).
pub(crate) fn create_logon_pipe_server(name: &str, sddl: &str) -> io::Result<OwnedHandle> {
    let descriptor = LogonSecurityDescriptor::from_sddl(sddl)?;
    let attributes = descriptor.attributes();
    let name_w = wide(name);
    // SAFETY: name_w · attributes 는 호출 동안 산다.
    let pipe = unsafe {
        CreateNamedPipeW(name_w.as_ptr(), PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 64 * 1024, 64 * 1024, 0, &attributes)
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(os_error(&format!("create pipe {name}")));
    }
    // SAFETY: 방금 만든 핸들.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}

/// 클라이언트가 붙을 때까지 막힌다. 붙은 클라이언트의 PID 를 돌려준다.
pub(crate) fn wait_for_logon_pipe_client(pipe: HANDLE, name: &str) -> io::Result<u32> {
    // SAFETY: 동기 파이프 — 붙을 때까지 기다린다. 그 사이 이미 붙었으면 ERROR_PIPE_CONNECTED 로 실패한다(성공과 같다).
    if unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } == 0 && io::Error::last_os_error().raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
        return Err(os_error(&format!("wait for a client on {name}")));
    }
    let mut client = 0u32;
    // SAFETY: 열린 파이프 서버 핸들.
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut client) } == 0 {
        return Err(os_error(&format!("client of {name}")));
    }
    Ok(client)
}

/// 붙어 있는 클라이언트 프로세스의 Windows 세션 번호 — 클라이언트가 보낸 값이 아니라 커널이 아는 값이다.
pub(crate) fn logon_pipe_client_session(pipe: HANDLE, name: &str) -> io::Result<u32> {
    let mut session = 0u32;
    // SAFETY: 클라이언트가 붙은 파이프 서버 핸들.
    if unsafe { GetNamedPipeClientSessionId(pipe, &mut session) } == 0 {
        return Err(os_error(&format!("session of the client of {name}")));
    }
    Ok(session)
}

pub(crate) fn disconnect_logon_pipe_client(pipe: HANDLE, name: &str) -> io::Result<()> {
    // SAFETY: 열린 파이프 서버 핸들.
    if unsafe { DisconnectNamedPipe(pipe) } == 0 {
        return Err(os_error(&format!("disconnect the client of {name}")));
    }
    Ok(())
}

/// 기다리는 서버를 풀어 준다 — 기한이 지난 도우미 파이프에 서비스 자신이 붙는다(그러면 PID 대조가 실패해 그 기동은 실패로 끝난다).
pub(crate) fn poke_logon_pipe(name: &str) {
    let name_w = wide(name);
    // SAFETY: NUL 로 끝나는 이름. 열렸으면 바로 닫는다 — 실패는 서버가 이미 붙었거나 사라진 것이라 할 일이 없다.
    let handle = unsafe { CreateFileW(name_w.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if handle != INVALID_HANDLE_VALUE {
        // SAFETY: 방금 연 핸들.
        drop(unsafe { OwnedHandle::from_raw_handle(handle) });
    }
}

/// 로컬 프레임 하나(JSON 만). `max_body` 를 넘으면 거절한다 — 임대 파이프 상대는 주인 권한 프로그램이다.
pub(crate) fn read_logon_json_frame(reader: &mut impl Read, max_body: usize) -> io::Result<Option<Vec<u8>>> {
    let mut prefix = [0u8; LOCAL_FRAME_PREFIX_BYTES];
    match reader.read_exact(&mut prefix) {
        Ok(()) => {}
        Err(e) if matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe) => return Ok(None),
        Err(e) => return Err(e),
    }
    let (kind, body_len) = parse_local_frame_prefix(prefix).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    if kind != LocalFrameKind::Json || body_len > max_body {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unexpected {kind:?} frame of {body_len} bytes")));
    }
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

/// 파이프 핸들을 놓지 않고 `Read`/`Write` 로 쓴다 — 서버 핸들은 클라이언트가 바뀌어도 그대로다.
pub(crate) struct LogonPipeIo(pub HANDLE);

// SAFETY: 핸들 값일 뿐이다. 한 연결의 읽기 · 쓰기는 임대 스레드 하나가 번갈아 한다(동기 핸들은 동시 I/O 를 줄 세운다).
unsafe impl Send for LogonPipeIo {}

impl Read for LogonPipeIo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: self.0 은 살아 있는 파이프 핸들이다. ManuallyDrop 이라 닫지 않는다.
        let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(self.0) });
        file.read(buf)
    }
}

impl Write for LogonPipeIo {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // SAFETY: 위와 같다.
        let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(self.0) });
        file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `audit.log` 의 실제 DACL — 서비스가 만드는 함수 그대로 임시 폴더에 만들고 OS 가 돌려주는 DACL 을 읽는다. SDDL 문자열만 비교한 테스트는
/// "상속으로 SY 가 붙는다"는 틀린 가정을 못 잡았다(VM: 보호된 DACL 에 주인 읽기만 남아 첫 줄 뒤 덧붙이기가 거부됐다). 소유자 `O:SY` 는
/// SeRestore 가 있어야 붙어서 떼고 만든다.
#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::logon_store_check::{check_logon_audit_log_access, logon_audit_log_sddl, logon_system_access, LOGON_SYSTEM_AUDIT_LOG_ACCESS};
    use windows_sys::Win32::Security::TOKEN_QUERY;

    #[test]
    fn audit_log_created_by_the_service_really_lets_system_append() {
        let token = crate::input_relay_windows::open_this_process_token(TOKEN_QUERY).unwrap();
        let owner = token_user_sid(&token).unwrap();
        let root = std::env::temp_dir().join(format!("gpv-logon-audit-dacl-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let audit = root.join("audit.log");
        let sddl = logon_audit_log_sddl(&owner).unwrap();
        append_logon_store_log_line(&audit, b"{}\n", Some(sddl.strip_prefix("O:SY").unwrap()), 1024 * 1024).unwrap();
        let observed = LogonStoreDirectoryObservation { owner_sid: "S-1-5-18".into(), ..observe_logon_store_directory(&audit).unwrap() };
        let system = logon_system_access(observed.dacl.as_deref());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(system & LOGON_SYSTEM_AUDIT_LOG_ACCESS, LOGON_SYSTEM_AUDIT_LOG_ACCESS, "SY 가 받은 것 {system:#x} — {:?}", observed.dacl);
        assert_eq!(check_logon_audit_log_access(&observed), Ok(()));
        assert!(observed.dacl_protected, "남의 상속 ACE 가 섞이지 않는다");
    }
}
