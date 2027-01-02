//! Windows: 콘솔 창이 닫힐 때 엉뚱한 우리 창이 앞으로 나오는 것을 되돌린다.
//!
//! Windows Terminal 창이 닫히면 Windows 는 바로 밑에 있던 창이 아니라 **같은 스레드에서 그 전에 활성이던 창**을 올린다. 그래서 메인
//! 창의 버튼으로 연 리소스 모니터에서 콘솔 작업을 [지금 실행]하면, 작업이 끝나는 순간 메인 창이 모니터를 덮었다. 우리 코드가 하는
//! 일이 아니라(창 둘짜리 다른 프로그램도 똑같다 — 2027-01-02 VM 실측) 막을 자리가 없어, 넘어온 뒤에 되돌린다.
//!
//! 앞 창이 **콘솔이었고 그 콘솔이 정말 닫혔을 때만** 한다. Alt+Tab 전환 창 · 시작 메뉴처럼 떴다 사라지는 다른 창까지 넣으면
//! 사용자가 방금 고른 창을 도로 뺏는다.

use std::cell::RefCell;
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow,
    EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT,
};

/// Windows Terminal 의 최상위 창. 옛 콘솔 호스트(`ConsoleWindowClass`)는 닫힐 때 바로 밑의 창이 올라와 볼 필요가 없다(같은 날 실측).
const TERMINAL_WINDOW_CLASS: &str = "CASCADIA_HOSTING_WINDOW_CLASS";

#[derive(Clone, Copy)]
enum FrontWindowKind {
    Console,
    Own,
    Other,
}

struct ConsoleCloseTracker {
    /// 바로 앞 차례의 앞 창이 콘솔이면 그 손잡이, 아니면 0.
    front_console: isize,
    /// 마지막으로 앞에 있던 우리 창(0 = 아직 없다).
    last_own: isize,
}

/// 콘솔 다음에 우리의 다른 창이 앞으로 나왔다 — 콘솔이 닫힌 것이면 `back_to` 로 되돌린다.
#[derive(Debug, PartialEq)]
struct ConsoleHandover {
    console: isize,
    back_to: isize,
}

impl ConsoleCloseTracker {
    fn on_front_window(&mut self, hwnd: isize, kind: FrontWindowKind) -> Option<ConsoleHandover> {
        let console = std::mem::take(&mut self.front_console);
        match kind {
            FrontWindowKind::Console => self.front_console = hwnd,
            FrontWindowKind::Other => {}
            FrontWindowKind::Own => {
                let back_to = std::mem::replace(&mut self.last_own, hwnd);
                if console != 0 && back_to != 0 && back_to != hwnd {
                    return Some(ConsoleHandover { console, back_to });
                }
            }
        }
        None
    }
}

thread_local! {
    static TRACKER: RefCell<ConsoleCloseTracker> = const { RefCell::new(ConsoleCloseTracker { front_console: 0, last_own: 0 }) };
}

/// **메인 스레드에서** 부른다 — 이벤트는 건 스레드의 메시지 루프로 온다. 훅은 프로세스가 끝날 때 Windows 가 거둔다.
pub fn watch_console_close() {
    // SAFETY: 콜백은 'static 함수이고 다른 프로세스에 DLL 을 넣지 않는 방식(OUTOFCONTEXT)이다.
    let hook = unsafe {
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, std::ptr::null_mut(), Some(on_foreground_event), 0, 0, WINEVENT_OUTOFCONTEXT)
    };
    if hook.is_null() {
        log::warn!("[window] 앞 창 이벤트를 걸지 못했다 — 콘솔 창이 닫히면 다른 우리 창이 앞으로 나올 수 있다: {}", std::io::Error::last_os_error());
    }
}

unsafe extern "system" fn on_foreground_event(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    let front = hwnd as isize;
    let Some(ConsoleHandover { console, back_to }) = TRACKER.with_borrow_mut(|t| t.on_front_window(front, front_window_kind(hwnd))) else {
        return;
    };
    // 다른 스레드에서 한다 — 여기서 바로 창을 바꾸면 메시지를 꺼내는 중인 tao 안으로 포커스 메시지가 재진입하고(Cargo.toml 의
    // vendor/tao 설명), 콘솔 창이 아직 다 사라지지 않았을 수도 있다.
    std::thread::spawn(move || {
        // SAFETY: 손잡이를 묻기만 하는 호출이라 이미 사라진 창이어도 거짓을 돌려줄 뿐이다.
        unsafe {
            // 사용자가 콘솔을 두고 우리 창을 고른 것이면 끝까지 남아 있다 — 그때는 아무것도 하지 않는다.
            for _ in 0..20 {
                if IsWindow(console as HWND) == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let back = back_to as HWND;
            if IsWindow(console as HWND) == 0
                && GetForegroundWindow() as isize == front
                && IsWindowVisible(back) != 0
                && IsIconic(back) == 0
                && IsWindowEnabled(back) != 0
                && SetForegroundWindow(back) == 0
            {
                log::warn!("[window] 콘솔 창이 닫힌 뒤 쓰던 창을 앞으로 되돌리지 못했다");
            }
        }
    });
}

fn front_window_kind(hwnd: HWND) -> FrontWindowKind {
    let mut class = [0u16; 64];
    let mut pid = 0u32;
    // SAFETY: 버퍼 길이를 그대로 넘기고, 사라진 창이면 둘 다 0 을 돌려준다.
    let len = unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
        GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32)
    };
    let class = String::from_utf16_lossy(&class[..len.max(0) as usize]);
    if class == TERMINAL_WINDOW_CLASS {
        FrontWindowKind::Console
    } else if pid == std::process::id() {
        FrontWindowKind::Own
    } else {
        FrontWindowKind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FrontWindowKind::{Console, Other, Own};

    const MAIN: isize = 1;
    const MONITOR: isize = 2;
    const TERMINAL: isize = 9;

    fn last_handover(steps: &[(isize, FrontWindowKind)]) -> Option<ConsoleHandover> {
        let mut t = ConsoleCloseTracker { front_console: 0, last_own: 0 };
        steps.iter().map(|&(h, k)| t.on_front_window(h, k)).last().flatten()
    }

    #[test]
    fn console_close_returns_to_the_window_in_use() {
        let back = Some(ConsoleHandover { console: TERMINAL, back_to: MONITOR });
        assert_eq!(last_handover(&[(MAIN, Own), (MONITOR, Own), (TERMINAL, Console), (MAIN, Own)]), back);
    }

    #[test]
    fn windows_the_user_picked_are_left_alone() {
        // 쓰던 창으로 제대로 돌아왔다
        assert_eq!(last_handover(&[(MAIN, Own), (MONITOR, Own), (TERMINAL, Console), (MONITOR, Own)]), None);
        // 콘솔을 지나 다른 프로그램을 쓰다가 메인을 골랐다
        assert_eq!(last_handover(&[(MONITOR, Own), (TERMINAL, Console), (7, Other), (MAIN, Own)]), None);
        // 콘솔이 아닌 창(Alt+Tab 전환 창 등)에서 넘어왔다
        assert_eq!(last_handover(&[(MONITOR, Own), (7, Other), (MAIN, Own)]), None);
        // 우리 창끼리 바꿨다
        assert_eq!(last_handover(&[(MONITOR, Own), (MAIN, Own)]), None);
    }
}
