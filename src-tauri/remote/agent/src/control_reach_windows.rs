//! Windows 에서 "원격 입력이 닿는가"를 재는 조회(설계서 §7.5)와 도우미 자신의 토큰 검사. 전부 읽기만 한다 — 창도 입력도
//! 건드리지 않는다.
//!
//! 기준은 무결성 수준이다. Windows(UIPI)는 보내는 프로세스의 무결성 수준이 받는 창의 것보다 낮으면 `SendInput` 을 조용히
//! 버린다. 그래서 "전경 창이 승격됐는가"도 "도우미가 승격돼 떴는가"도 같은 값을 읽어 가린다.

use std::io;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
use windows_sys::Win32::Security::{GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY};
use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::control_reach::DesktopControlReach;

/// 무결성 수준 SID 의 마지막 값(`SECURITY_MANDATORY_*_RID`): Medium 0x2000 · High 0x3000(승격된 관리자) · System 0x4000.
pub(crate) const MEDIUM_INTEGRITY_RID: u32 = 0x2000;
const HIGH_INTEGRITY_RID: u32 = 0x3000;
pub(crate) const SYSTEM_INTEGRITY_RID: u32 = 0x4000;

fn integrity_rid_is_elevated(rid: u32) -> bool {
    rid >= HIGH_INTEGRITY_RID
}

/// 자식 모드의 도우미가 이 토큰으로 뜨면 안 되는 이유(§7.5 마지막 문단). None = 떠도 된다.
/// 승격된 도우미에게는 UIPI 의 벽이 없다 — GUI 를 관리자 권한으로 띄운 김에 원격 조작자가 승격 창과 관리자 셸을 만지게 된다.
/// 읽지 못한 토큰도 거부한다: 모르는 채로 입력을 넣기 시작하는 쪽이 위험하다.
pub(crate) fn child_mode_token_refusal(own_integrity_rid: &io::Result<u32>) -> Option<String> {
    match own_integrity_rid {
        Ok(rid) if integrity_rid_is_elevated(*rid) => Some(format!("this process runs with an elevated token (integrity level {rid:#06x})")),
        Ok(_) => None,
        Err(error) => Some(format!("the integrity level of this process could not be read: {error}")),
    }
}

/// 전경 창이 넣은 입력을 받지 않는가. `foreground_integrity_rid` 가 None 이면 그 프로세스의 토큰을 열지 못한 것이다 — 승격된 것으로
/// 친다(M0: 같은 세션의 High 프로세스 23~27개는 전부 읽혔고, 못 연 3개는 보호된 프로세스였다).
fn foreground_window_refuses_input(foreground_integrity_rid: Option<u32>, own_integrity_rid: u32) -> bool {
    foreground_integrity_rid.is_none_or(|rid| rid > own_integrity_rid)
}

fn token_integrity_rid(token: HANDLE) -> io::Result<u32> {
    let mut needed_bytes = 0u32;
    // 첫 호출은 크기만 묻는다(실패가 정상이다).
    unsafe { GetTokenInformation(token, TokenIntegrityLevel, std::ptr::null_mut(), 0, &mut needed_bytes) };
    if needed_bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    // u64 로 잡는다 — 버퍼 머리를 포인터가 든 구조체로 읽는다.
    let mut label_bytes = vec![0u64; needed_bytes as usize / 8 + 1];
    if unsafe { GetTokenInformation(token, TokenIntegrityLevel, label_bytes.as_mut_ptr().cast(), needed_bytes, &mut needed_bytes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        let sid = (*label_bytes.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let sub_authorities = *GetSidSubAuthorityCount(sid);
        if sub_authorities == 0 {
            return Err(io::Error::other("the integrity level SID has no sub-authority"));
        }
        Ok(*GetSidSubAuthority(sid, u32::from(sub_authorities) - 1))
    }
}

fn process_integrity_rid(process: HANDLE) -> io::Result<u32> {
    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let rid = token_integrity_rid(token);
    unsafe { CloseHandle(token) };
    rid
}

pub(crate) fn this_process_integrity_rid() -> io::Result<u32> {
    // GetCurrentProcess 는 닫을 것이 없는 가짜 핸들을 준다.
    process_integrity_rid(unsafe { GetCurrentProcess() })
}

fn integrity_rid_of_process_id(process_id: u32) -> io::Result<u32> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let rid = process_integrity_rid(process);
    unsafe { CloseHandle(process) };
    rid
}

/// 그 프로세스의 실행 파일 전체 경로(Win32 꼴). 권한 입력 중계가 파이프 상대를 확인하고, 승격 창 알림의 진단 로그가 쓴다.
pub(crate) fn image_path_of_process_id(process_id: u32) -> io::Result<PathBuf> {
    // SAFETY: 조회 권한만으로 연다 — 성공하면 아래에서 한 번 닫는다.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u16; 32_768];
    let mut len = buffer.len() as u32;
    // SAFETY: 버퍼 길이를 같이 넘긴다. 성공하면 len 이 NUL 을 뺀 글자 수다.
    let read = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) };
    let error = io::Error::last_os_error();
    unsafe { CloseHandle(process) };
    if read == 0 {
        return Err(error);
    }
    String::from_utf16(&buffer[..len as usize]).map(PathBuf::from).map_err(io::Error::other)
}

fn foreground_window_process_id() -> Option<u32> {
    let window = unsafe { GetForegroundWindow() };
    if window.is_null() {
        return None;
    }
    let mut process_id = 0u32;
    unsafe { GetWindowThreadProcessId(window, &mut process_id) };
    (process_id != 0).then_some(process_id)
}

/// 사용자 토큰으로는 UAC 확인 창 · 잠금 화면(Winlogon 데스크톱)을 열지 못한다. 그 화면에서의 오류 코드는 미실측이다(M0 W1 —
/// 관리자 권한이 필요한 시험) — 그래서 코드를 가리지 않고 "못 열었다"만 본다. 기본 데스크톱에서 열리는 것은 M0 가 쟀다.
fn input_desktop_opens() -> bool {
    let desktop = unsafe { OpenInputDesktop(0, 0, GENERIC_ALL) };
    if desktop.is_null() {
        return false;
    }
    unsafe { CloseDesktop(desktop) };
    true
}

/// 판정만 한다. 권한 입력 중계(SYSTEM)가 붙어 있으면 승격 창에도 입력이 닿으므로 전경 창은 읽지도 않는다(부록 D-6). 보안 데스크톱은
/// 판 2 중계(입력 데스크톱을 따라가고 SYSTEM 캡쳐를 띄운다 — 부록 D-7)만 닿는다.
fn judge_windows_control_reach(
    input_desktop_opens: bool,
    elevated_input_relay_connected: bool,
    elevated_input_relay_follows_input_desktop: bool,
    foreground_window_refuses: impl FnOnce() -> bool,
) -> DesktopControlReach {
    if !input_desktop_opens {
        if elevated_input_relay_follows_input_desktop {
            DesktopControlReach::Reachable
        } else {
            DesktopControlReach::SecureDesktop
        }
    } else if !elevated_input_relay_connected && foreground_window_refuses() {
        DesktopControlReach::ElevatedWindowInFront
    } else {
        DesktopControlReach::Reachable
    }
}

pub(crate) fn observe_windows_control_reach(own_integrity_rid: u32, elevated_input_relay_connected: bool, elevated_input_relay_follows_input_desktop: bool) -> DesktopControlReach {
    judge_windows_control_reach(input_desktop_opens(), elevated_input_relay_connected, elevated_input_relay_follows_input_desktop, || {
        // 전경 창이 없는 순간(창이 바뀌는 중)에는 입력을 막을 창도 없다.
        let Some(process_id) = foreground_window_process_id() else { return false };
        // 못 읽은 이유는 버린다 — 읽지 못했다는 것 자체가 판정이다(`foreground_window_refuses_input`).
        foreground_window_refuses_input(integrity_rid_of_process_id(process_id).ok(), own_integrity_rid)
    })
}

/// 승격 창 알림을 보낼 때 로그에 남기는 근거 — "관리자 창이 없는데 왜 뜨냐"에 답할 수 있게 전경 창 프로세스를 적는다.
pub(crate) fn describe_foreground_window_process() -> String {
    let Some(process_id) = foreground_window_process_id() else { return "no foreground window now".to_string() };
    let image = match image_path_of_process_id(process_id) {
        Ok(path) => path.file_name().unwrap_or(path.as_os_str()).display().to_string(),
        Err(error) => format!("image unreadable: {error}"),
    };
    let integrity = match integrity_rid_of_process_id(process_id) {
        Ok(rid) => format!("integrity level {rid:#06x}"),
        Err(error) => format!("integrity level unreadable: {error}"),
    };
    format!("foreground window process {process_id} ({image}), {integrity}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOW_INTEGRITY_RID: u32 = 0x1000;
    /// uiAccess 프로세스(화상 키보드 등)가 받는 "Medium 보다 조금 높은" 수준.
    const MEDIUM_PLUS_INTEGRITY_RID: u32 = 0x2010;

    #[test]
    fn only_a_medium_or_lower_token_may_run_the_child_mode_agent() {
        assert_eq!(child_mode_token_refusal(&Ok(MEDIUM_INTEGRITY_RID)), None);
        assert_eq!(child_mode_token_refusal(&Ok(LOW_INTEGRITY_RID)), None);
        assert_eq!(child_mode_token_refusal(&Ok(MEDIUM_PLUS_INTEGRITY_RID)), None);
        assert_eq!(child_mode_token_refusal(&Ok(HIGH_INTEGRITY_RID)).as_deref(), Some("this process runs with an elevated token (integrity level 0x3000)"));
        assert!(child_mode_token_refusal(&Ok(SYSTEM_INTEGRITY_RID)).is_some());
        // 읽지 못했으면 모르는 채로 띄우지 않는다
        let unreadable = child_mode_token_refusal(&Err(io::Error::from_raw_os_error(5))).unwrap();
        assert!(unreadable.starts_with("the integrity level of this process could not be read"), "{unreadable}");
    }

    #[test]
    fn a_foreground_window_above_the_agents_integrity_level_refuses_input() {
        assert!(foreground_window_refuses_input(Some(HIGH_INTEGRITY_RID), MEDIUM_INTEGRITY_RID));
        assert!(foreground_window_refuses_input(Some(SYSTEM_INTEGRITY_RID), MEDIUM_INTEGRITY_RID));
        assert!(foreground_window_refuses_input(Some(MEDIUM_PLUS_INTEGRITY_RID), MEDIUM_INTEGRITY_RID));
        assert!(!foreground_window_refuses_input(Some(MEDIUM_INTEGRITY_RID), MEDIUM_INTEGRITY_RID));
        // 브라우저의 샌드박스 프로세스 같은 낮은 수준의 창에는 그대로 들어간다
        assert!(!foreground_window_refuses_input(Some(LOW_INTEGRITY_RID), MEDIUM_INTEGRITY_RID));
        // 토큰을 열지 못한 전경 프로세스는 승격된 것으로 친다
        assert!(foreground_window_refuses_input(None, MEDIUM_INTEGRITY_RID));
    }

    #[test]
    fn an_elevated_window_is_reachable_while_the_elevated_input_relay_is_connected() {
        let refuses = || true;
        let accepts = || false;
        // 중계가 없으면 지금 판정 그대로
        assert_eq!(judge_windows_control_reach(true, false, false, refuses), DesktopControlReach::ElevatedWindowInFront);
        assert_eq!(judge_windows_control_reach(true, false, false, accepts), DesktopControlReach::Reachable);
        // 중계가 붙어 있으면 전경 창을 읽지도 않는다
        assert_eq!(judge_windows_control_reach(true, true, false, || panic!("the foreground window was read while the relay is connected")), DesktopControlReach::Reachable);
        assert_eq!(judge_windows_control_reach(true, true, true, || panic!("the foreground window was read while the relay is connected")), DesktopControlReach::Reachable);
        // 보안 데스크톱은 판 1 중계도 따라가지 않는다
        assert_eq!(judge_windows_control_reach(false, true, false, refuses), DesktopControlReach::SecureDesktop);
        assert_eq!(judge_windows_control_reach(false, false, false, accepts), DesktopControlReach::SecureDesktop);
    }

    #[test]
    fn the_secure_desktop_is_reachable_only_through_a_relay_that_follows_the_input_desktop() {
        // 판 2 중계: UAC 확인 창 · 암호 입력(Winlogon)에도 입력과 SYSTEM 캡쳐가 닿는다
        assert_eq!(judge_windows_control_reach(false, true, true, || panic!("the foreground window is not read on the secure desktop")), DesktopControlReach::Reachable);
        // 판 1 이거나 중계가 없으면 그대로 알린다
        assert_eq!(judge_windows_control_reach(false, true, false, || true), DesktopControlReach::SecureDesktop);
        assert_eq!(judge_windows_control_reach(false, false, false, || true), DesktopControlReach::SecureDesktop);
    }

    /// 실제 OS 를 읽는다(읽기만 한다).
    #[test]
    fn integrity_levels_are_read_from_real_processes() {
        let own = this_process_integrity_rid().expect("this process cannot read its own integrity level");
        println!("  this test process runs at integrity level {own:#06x}");
        assert!((LOW_INTEGRITY_RID..=SYSTEM_INTEGRITY_RID).contains(&own), "{own:#x}");
        // PID 로 여는 길(전경 창에 쓰는 길)이 같은 값을 낸다
        assert_eq!(integrity_rid_of_process_id(std::process::id()).unwrap(), own);
        // PID 4(System)는 일반 권한으로 열리지 않는다 — "못 열면 승격으로 친다"가 실제 실패에서 도는지 본다
        if own < SYSTEM_INTEGRITY_RID {
            let system_process = integrity_rid_of_process_id(4);
            println!("  the System process: {system_process:?}");
            assert!(foreground_window_refuses_input(system_process.ok(), own));
        }
        assert!(integrity_rid_of_process_id(u32::MAX).is_err());
        // 같은 프로세스를 여는 길로 실행 파일 경로를 읽는다
        assert_eq!(image_path_of_process_id(std::process::id()).unwrap(), std::env::current_exe().unwrap());
        assert!(image_path_of_process_id(u32::MAX).is_err());
        println!("  {}", describe_foreground_window_process());
    }

    /// 지금 이 데스크톱의 상태를 한 번 잰다 — 값은 그때그때 다르다(잠긴 PC 에서는 SecureDesktop). 조회가 서로 어긋나지 않는지만 본다.
    #[test]
    fn the_real_desktop_is_probed_without_touching_it() {
        let own = this_process_integrity_rid().unwrap();
        let started = std::time::Instant::now();
        let input_desktop_was_open = input_desktop_opens();
        let reach = observe_windows_control_reach(own, false, false);
        // 세션 동안 주 스레드가 1초마다 부른다 — 얼마나 드는지 남긴다
        println!("  control reach now: {reach:?} (input desktop opens: {input_desktop_was_open}), probed in {:?}", started.elapsed());
        if input_desktop_was_open && input_desktop_opens() {
            assert_ne!(reach, DesktopControlReach::SecureDesktop);
        }
    }
}
