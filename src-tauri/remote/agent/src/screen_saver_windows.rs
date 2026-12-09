//! 세션 동안 화면 보호기를 걷고 다시 뜨지 않게 한다(설계서 §13-Q46 · Q39 ②).
//!
//! 잠금 없는 화면 보호기는 별도 데스크톱("Screen-saver")에 뜬다 — 그동안 Desktop Duplication 은 접근 거부로 바로 끝나고(당시 ffmpeg
//! ddagrab 의 `Desktop duplication access denied`) 주입한 입력도 그 데스크톱으로 간다. 그래서 그 위에서 시작한 세션은 화면을 한 장도 못 받고 `captureFailed` 로 끝났다
//! (2026-11-30 두 번째 PC 실측). 암호를 거는 화면 보호기는 걷어도 잠금 화면이 나올 뿐이고 자식 모드는 잠금을 넘지 못하므로
//! (§11.2) 건드리지 않는다.

use std::io;

use windows_sys::Win32::Foundation::{CloseHandle, BOOL, GENERIC_ALL, HANDLE, HWND, LPARAM, TRUE};
use windows_sys::Win32::System::Power::{PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerSetRequest};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, EnumDesktopWindows, GetThreadDesktop, GetUserObjectInformationW, OpenDesktopW, OpenInputDesktop, SetThreadDesktop, DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS, HDESK,
    UOI_NAME,
};
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT};
use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, PostMessageW, SystemParametersInfoW, SPI_GETSCREENSAVERRUNNING, SPI_GETSCREENSAVESECURE, WM_CLOSE};

const POWER_REQUEST_CONTEXT_VERSION: u32 = 0;

fn system_flag(action: u32) -> bool {
    let mut value: BOOL = 0;
    let ok = unsafe { SystemParametersInfoW(action, 0, (&mut value as *mut BOOL).cast(), 0) };
    ok != 0 && value != 0
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn post_close_to_visible_window(window: HWND, closed: LPARAM) -> BOOL {
    if unsafe { IsWindowVisible(window) } != 0 && unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0 {
        unsafe { *(closed as *mut u32) += 1 };
    }
    TRUE
}

/// 잠금 없는 화면 보호기가 떠 있으면 닫으라고 보낸다(닫히는 것은 비동기다 — 데스크톱이 돌아오기까지 수십 ms). 닫으라고 보낸 창이
/// 있으면 true. 마이크로소프트가 안내하는 방법 그대로다: 그 데스크톱의 보이는 창에 `WM_CLOSE`.
pub(crate) fn close_unlocked_screen_saver() -> bool {
    if !system_flag(SPI_GETSCREENSAVERRUNNING) || system_flag(SPI_GETSCREENSAVESECURE) {
        return false;
    }
    let name = wide("Screen-saver");
    let desktop = unsafe { OpenDesktopW(name.as_ptr(), 0, 0, DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS) };
    if desktop.is_null() {
        agent_log!("the screen saver desktop could not be opened: {}", io::Error::last_os_error());
        return false;
    }
    let mut closed = 0u32;
    unsafe { EnumDesktopWindows(desktop, Some(post_close_to_visible_window), &mut closed as *mut u32 as LPARAM) };
    unsafe { CloseDesktop(desktop) };
    if closed > 0 {
        agent_log!("the screen saver was closed for the session ({closed} windows)");
    }
    closed > 0
}

/// 지금 입력 데스크톱이 사용자의 기본 데스크톱이 아니다(화면 보호기 · UAC 확인 창 · 잠금 화면의 암호 단계). 그동안 캡쳐 자식은
/// 인코더와 상관없이 바로 끝난다 — 감독 루프는 이것을 인코더 실패로 세지 않는다(§13-Q46).
pub(crate) fn input_desktop_is_elsewhere() -> bool {
    match input_desktop_name() {
        // 사용자 토큰으로 못 여는 데스크톱(Winlogon)이다.
        InputDesktopName::Unopenable => true,
        InputDesktopName::Unnamed => false,
        InputDesktopName::Named(name) => !name.eq_ignore_ascii_case("Default"),
    }
}

/// 데스크톱 객체의 이름(`UOI_NAME` — "Default" · "Winlogon" · "Screen-saver"). 못 읽으면 None.
pub(crate) fn desktop_object_name(desktop: HDESK) -> Option<String> {
    let mut name = [0u16; 64];
    let mut needed = 0u32;
    let ok = unsafe { GetUserObjectInformationW(desktop as HANDLE, UOI_NAME, name.as_mut_ptr().cast(), std::mem::size_of_val(&name) as u32, &mut needed) };
    if ok == 0 {
        return None;
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Some(String::from_utf16_lossy(&name[..len]))
}

pub(crate) enum InputDesktopName {
    /// 이 토큰으로는 입력 데스크톱을 열 수 없다(사용자 토큰에서 Winlogon).
    Unopenable,
    /// 열었지만 이름을 못 읽었다.
    Unnamed,
    Named(String),
}

pub(crate) fn input_desktop_name() -> InputDesktopName {
    let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if desktop.is_null() {
        return InputDesktopName::Unopenable;
    }
    let name = desktop_object_name(desktop);
    unsafe { CloseDesktop(desktop) };
    name.map_or(InputDesktopName::Unnamed, InputDesktopName::Named)
}

/// 이 스레드가 붙은 데스크톱의 이름. `GetThreadDesktop` 의 핸들은 닫지 않는다(문서).
pub(crate) fn this_thread_desktop_name() -> Option<String> {
    let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
    if desktop.is_null() {
        return None;
    }
    desktop_object_name(desktop)
}

/// 세션 동안 화면이 꺼지거나 화면 보호기 · 유휴 잠금으로 넘어가지 않게 거는 전원 요청(§11.2). 놓으면 풀린다.
/// 보기 전용 세션이나 빌드를 지켜보느라 입력이 없는 세션도 끊기지 않아야 한다.
pub(crate) struct DisplayKeptOn(HANDLE);

impl DisplayKeptOn {
    pub(crate) fn request() -> io::Result<Self> {
        let mut reason = wide("Gitpervisor remote session"); // i18n-ok: powercfg /requests 에만 보이는 진단 문자열
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: reason.as_mut_ptr() },
        };
        let request = unsafe { PowerCreateRequest(&context) };
        if request.is_null() || request == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        if unsafe { PowerSetRequest(request, PowerRequestDisplayRequired) } == 0 {
            let error = io::Error::last_os_error();
            unsafe { CloseHandle(request) };
            return Err(error);
        }
        Ok(Self(request))
    }
}

/// 꺼진 화면을 켠다. 전원 요청(`DisplayKeptOn`)은 켜진 화면이 꺼지지 않게 할 뿐 이미 꺼진 화면을 켜지 않고, 화면이 꺼져 있는 동안
/// Desktop Duplication 은 한 장도 주지 않는다 — 유휴로 화면이 꺼진 PC 에 접속하면 세션이 `captureFailed` 로 끝났다(2026-12-08
/// Hyper-V VM 실기: 5분 유휴 뒤 `AcquireNextFrame` 이 계속 시간 초과, 키를 하나 누르자 바로 나왔다). 화면을 켜는 것은 입력뿐이라
/// 마우스를 한 점 옮겼다 되돌린다 — 보기 전용 세션에서도 넣는다(커서는 제자리다).
///
/// 입력은 **입력 데스크톱에 붙은 새 스레드**가 보낸다. 다른 데스크톱에 붙은 스레드의 `SendInput` 은 접근 거부(오류 5)다 — 로그온 도우미(SYSTEM)의
/// 스레드는 `winsta0\default` 에 붙어 있어, 유휴로 화면이 꺼진 로그온 화면(Winlogon)에 접속하면 매번 깨우기가 막히고 `captureFailed` 로
/// 끝났다(0.95.7 VM 실기). 새 스레드인 것은 `SetThreadDesktop` 이 창 · 훅이 있는 스레드에서 실패하기 때문이고, 부르는 쪽(세션 루프 · 캡쳐
/// 감독)이 어느 스레드든 상관없게 하려는 것이다.
pub(crate) fn wake_sleeping_display() {
    match std::thread::Builder::new().name("gpv-display-wake".into()).spawn(send_display_wake_on_input_desktop) {
        Ok(thread) => {
            if thread.join().is_err() {
                agent_log!("the display wake-up thread panicked");
            }
        }
        Err(error) => agent_log!("the display wake-up thread did not start: {error}"),
    }
}

fn send_display_wake_on_input_desktop() {
    // SAFETY: 입력 데스크톱을 연다 — 성공하면 아래에서 닫는다. 사용자 토큰으로 못 여는 데스크톱(Winlogon)이면 null 이다.
    let desktop = unsafe { OpenInputDesktop(0, 0, GENERIC_ALL) };
    // SAFETY: 이 스레드가 처음 붙은 데스크톱 — 닫지 않는 핸들이다(문서).
    let original = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
    let attached = if desktop.is_null() {
        Err(format!("the input desktop could not be opened: {}", io::Error::last_os_error()))
    } else if unsafe { SetThreadDesktop(desktop) } == 0 {
        Err(format!("this thread could not move to the input desktop: {}", io::Error::last_os_error()))
    } else {
        Ok(())
    };
    let nudge = |dx| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy: 0, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE, time: 0, dwExtraInfo: 0 } } };
    let inputs = [nudge(1), nudge(-1)];
    if unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) } != inputs.len() as u32 {
        let error = io::Error::last_os_error();
        agent_log!("the display wake-up input was not sent: {error} ({})", attached.as_ref().err().map_or("this thread was on the input desktop", String::as_str));
    }
    if attached.is_ok() {
        // 붙은 데스크톱은 닫을 수 없다 — 처음 것으로 되돌린 뒤 닫는다. 되돌리기가 실패하면 닫기도 실패해 핸들 하나가 남는다(스레드는 곧 끝난다).
        unsafe { SetThreadDesktop(original) };
    }
    if !desktop.is_null() {
        unsafe { CloseDesktop(desktop) };
    }
}

impl Drop for DisplayKeptOn {
    fn drop(&mut self) {
        unsafe {
            PowerClearRequest(self.0, PowerRequestDisplayRequired);
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_display_request_can_be_taken_and_released() {
        let kept = DisplayKeptOn::request().expect("PowerCreateRequest / PowerSetRequest");
        drop(kept);
    }

    /// 지금 이 PC 의 상태를 읽기만 한다 — 화면 보호기가 없으면 아무것도 닫지 않는다.
    #[test]
    fn closing_without_a_running_screen_saver_does_nothing() {
        if !system_flag(SPI_GETSCREENSAVERRUNNING) {
            assert!(!close_unlocked_screen_saver());
        }
    }
}
