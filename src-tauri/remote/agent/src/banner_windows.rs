//! Windows 의 세션 배너(설계서 §5.4 · T7): 세션 내내 주 모니터 위쪽 가운데에 떠 있는 항상 위 창 — "원격 접속 중 — 이름 · 권한 [끊기]".
//!
//! 창은 자기 스레드의 메시지 루프가 돌린다(주 스레드는 net 의 메시지를 기다리며 막혀 있다). 주 스레드가 하는 것은 올리기 ·
//! 내리기와 1초마다의 감시(읽기 + 비동기 복구 요청)이고, 창 스레드가 주 스레드에 돌려주는 것은 [끊기] 클릭 하나다.
//!
//! - 포커스를 가져가지 않는다: 활성화되지 않는 창이다(`WS_EX_NOACTIVATE` · `SWP_NOACTIVATE` · `MA_NOACTIVATE`) — 떠도, 눌러도
//!   사용자가 쓰던 창이 전경으로 남는다.
//! - 화면 캡쳐에서 빼지 않는다(`WDA_EXCLUDEFROMCAPTURE` 를 걸지 않는다): 원격 쪽도 같은 배너를 보고, 제어 세션이면 [끊기]를
//!   누를 수 있다(자기 접속을 끊는 것이라 해가 없다).
//! - 같은 권한의 프로세스는 이 창을 숨기고 옮기고 덮을 수 있다(§10). 감시가 되돌리고, 되돌려지지 않으면 세션을 끊는다. 감시가
//!   못 보는 것: 클릭이 통과하는 창(`WS_EX_TRANSPARENT`)으로 덮기 — `WindowFromPoint` 가 그런 창을 건너뛴다.
//! - 잠긴 PC 에서는 잠금 화면이 배너를 덮는다(explorer 의 `LockScreenBackstopFrame` — 화면 전체, 이 창이 넘을 수 없는 띠).
//!   감시는 그것을 다른 덮임과 가리지 않으므로 **호스트가 잠기면 세션이 약 5초 뒤 `bannerLost` 로 끝난다.** 자식 모드의 유인
//!   세션은 어차피 잠금을 넘지 못한다(§11.2). `[실측 — Windows 11 26300, 잠긴 채로 띄운 배너]` 그때 `OpenInputDesktop` 은
//!   열렸고 `control_reach` 는 Reachable 이었다 — 잠금 화면의 첫 단계는 보안 데스크톱이 아니다. 무인 접속(M2)은 잠긴 동안의
//!   감시를 따로 정해야 한다(설계서: 잠금 화면에는 배너를 그리지 않는다).

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gpv_remote_core::pointer::DesktopPixelRect;
use gpv_remote_core::wire::RemotePermission;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, DEFAULT_CHARSET, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FW_SEMIBOLD, HDC, HFONT, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClassNameW, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync,
    WindowFromPoint, GWLP_USERDATA, GWL_EXSTYLE, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, MSG, SM_CXSCREEN, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_SHOWNOACTIVATE, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::banner_text::{session_banner_disconnect_button, session_banner_label, SessionBannerLanguage};

/// 배너가 제자리에 보이지 않는 감시가 연달아 이 횟수에 닿으면 세션을 끊는다. 감시는 1초에 한 번이고 어긋난 것을 볼 때마다 되돌려
/// 놓으므로, 닿는다는 것은 되돌린 직후마다 다시 숨겨지거나 덮였다는 뜻이다 — 가려진 채로 가는 시간은 길어야 약 5초다.
/// 1~2 로 두면 헛되이 끊긴다: 이 창이 넘을 수 없는 시스템 화면(Alt+Tab · 작업 보기 · 창 맞춤 안내 · 화면 캡쳐 도구)이 배너 자리를
/// 잠깐 덮을 때, 전체 화면 전환 · 해상도 변경 · 탐색기 재시작으로 창 배치가 한두 박자 흔들릴 때, 스스로 맨 위로 올라오는 다른
/// 항상 위 창과 자리를 한 번 주고받을 때다. 크게 두면 조작자가 배너를 가린 채 움직일 수 있는 시간이 그만큼 는다.
/// **[가정 · 미실측]** 재서 정한 값이 아니다 — 전체 화면 독점 앱과 위의 시스템 화면이 `WindowFromPoint` 에 어떻게 보이고 얼마나
/// 머무는지는 재지 못했다(이 PC 에서는 입력 주입 · 디스플레이 설정 변경을 하지 않는다). 실기에서 헛된 끊김이 보이면 이 값을 올린다.
const SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END: u32 = 5;

/// 창 스레드가 창을 띄워 알려 오기를 기다리는 시간. 평소에는 수십 ms 다 — 넘기면 배너 없는 세션이 되므로 세션을 끝낸다.
const SESSION_BANNER_RAISE_TIMEOUT: Duration = Duration::from_secs(2);
/// 내릴 때 창 스레드가 끝나기를 기다리는 시간. 세션 종료 정리의 한 단계라 짧아야 한다: 캡쳐 정지 대기(2초)와 합쳐 net 이 정리
/// 보고를 기다리는 3초(`AGENT_SESSION_END_TIMEOUT_MS`) 안이어야 한다.
const SESSION_BANNER_LOWER_TIMEOUT: Duration = Duration::from_millis(500);

// 배율 100%(96 DPI)에서의 픽셀 값들.
const SESSION_BANNER_HEIGHT_AT_96_DPI: i32 = 36;
const SESSION_BANNER_FONT_HEIGHT_AT_96_DPI: i32 = 15;
const SESSION_BANNER_SIDE_PADDING_AT_96_DPI: i32 = 14;
const SESSION_BANNER_BUTTON_TEXT_PADDING_AT_96_DPI: i32 = 12;
const SESSION_BANNER_BUTTON_INSET_AT_96_DPI: i32 = 6;

// COLORREF = 0x00BBGGRR. 녹화 중 표시처럼 눈에 띄는 붉은 바탕에 흰 글자, 버튼은 뒤집은 색.
const SESSION_BANNER_BACKGROUND: u32 = 0x001E_1EB0;
const SESSION_BANNER_FOREGROUND: u32 = 0x00FF_FFFF;

/// 창의 클라이언트 영역 안의 사각형(픽셀).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionBannerClientRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl SessionBannerClientRect {
    fn contains(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    fn win32_rect(&self) -> RECT {
        RECT { left: self.left, top: self.top, right: self.right, bottom: self.bottom }
    }

    #[cfg(test)]
    pub(crate) fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionBannerLayout {
    width: i32,
    height: i32,
    pub(crate) label: SessionBannerClientRect,
    pub(crate) button: SessionBannerClientRect,
}

fn pixels_at_dpi(pixels_at_96_dpi: i32, dpi: u32) -> i32 {
    (pixels_at_96_dpi * dpi as i32 + 48) / 96
}

/// 문구 왼쪽 · [끊기] 오른쪽의 한 줄. 문구가 길어 화면 폭을 넘으면 문구 쪽을 줄인다(그릴 때 말줄임표가 붙는다) — [끊기]는 언제나
/// 다 보여야 한다.
fn session_banner_layout(dpi: u32, label_text_width: i32, button_text_width: i32, display_width: i32) -> SessionBannerLayout {
    let height = pixels_at_dpi(SESSION_BANNER_HEIGHT_AT_96_DPI, dpi);
    let side_padding = pixels_at_dpi(SESSION_BANNER_SIDE_PADDING_AT_96_DPI, dpi);
    let button_inset = pixels_at_dpi(SESSION_BANNER_BUTTON_INSET_AT_96_DPI, dpi);
    let button_width = button_text_width + 2 * pixels_at_dpi(SESSION_BANNER_BUTTON_TEXT_PADDING_AT_96_DPI, dpi);
    let width_without_label = side_padding + side_padding + button_width + button_inset;
    let label_width = label_text_width.min(display_width - width_without_label).max(0);
    let width = width_without_label + label_width;
    SessionBannerLayout {
        width,
        height,
        label: SessionBannerClientRect { left: side_padding, top: 0, right: side_padding + label_width, bottom: height },
        button: SessionBannerClientRect { left: width - button_inset - button_width, top: button_inset, right: width - button_inset, bottom: height - button_inset },
    }
}

/// 주 모니터 위쪽 가운데. Windows 는 주 모니터의 왼쪽 위를 가상 데스크톱의 원점에 둔다.
fn session_banner_desktop_rect(banner_width: i32, banner_height: i32, primary_display_width: i32) -> DesktopPixelRect {
    DesktopPixelRect { left: (primary_display_width - banner_width) / 2, top: 0, width: banner_width.max(0) as u32, height: banner_height.max(0) as u32 }
}

/// 감시 한 번이 본 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionBannerObservation {
    /// 창이 없다 — 창 스레드가 죽었거나 누가 창을 없앴다.
    WindowGone,
    Present {
        visible: bool,
        rect: DesktopPixelRect,
        topmost: bool,
        /// 배너가 있어야 할 자리 한가운데에서 마우스를 받는 창이 배너인가(다른 창에 덮이지 않았는가).
        center_hit_is_banner: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionBannerWatchAction {
    Keep,
    /// 다시 보이게 하고 제자리 · 맨 위로 돌려놓는다.
    Restore,
    /// 되돌려지지 않는다 — 표시 없이 세션을 이어가지 않는다(T7).
    EndSession,
}

/// (할 일, 이어진 어긋남 횟수). 어긋남 = 보이지 않음 · 자리가 다름 · 항상 위가 풀림 · 덮임 가운데 하나라도.
fn session_banner_watch_action(observed: SessionBannerObservation, expected_rect: DesktopPixelRect, wrong_checks_so_far: u32) -> (SessionBannerWatchAction, u32) {
    let SessionBannerObservation::Present { visible, rect, topmost, center_hit_is_banner } = observed else {
        // 되돌릴 창이 없다 — 기다려도 달라지지 않는다.
        return (SessionBannerWatchAction::EndSession, wrong_checks_so_far + 1);
    };
    if visible && rect == expected_rect && topmost && center_hit_is_banner {
        return (SessionBannerWatchAction::Keep, 0);
    }
    let wrong_checks = wrong_checks_so_far + 1;
    if wrong_checks >= SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END {
        (SessionBannerWatchAction::EndSession, wrong_checks)
    } else {
        (SessionBannerWatchAction::Restore, wrong_checks)
    }
}

/// 도우미는 GUI 의 설정을 읽지 않는다(GUI 없이도 뜬다) — Windows 의 표시 언어를 따른다. GUI 의 기본값("시스템 언어")과 같은
/// 답이고, GUI 에서 언어를 따로 고른 사용자에게는 배너만 OS 언어로 나온다.
fn windows_session_banner_language() -> SessionBannerLanguage {
    const PRIMARY_LANGUAGE_MASK: u16 = 0x3ff;
    const LANG_KOREAN: u16 = 0x12;
    if unsafe { GetUserDefaultUILanguage() } & PRIMARY_LANGUAGE_MASK == LANG_KOREAN {
        SessionBannerLanguage::Korean
    } else {
        SessionBannerLanguage::English
    }
}

fn nul_terminated_utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 창 스레드가 갖고 창 프로시저가 읽는 것(`GWLP_USERDATA` 에 주소를 건다). 창이 사라질 때까지 창 스레드의 스택에 산다.
struct SessionBannerWindowState {
    /// 둘 다 NUL 로 끝난다.
    label: Vec<u16>,
    button: Vec<u16>,
    layout: SessionBannerLayout,
    /// null 이면 시스템 글꼴로 그린다.
    font: HFONT,
    on_disconnect_clicked: Arc<dyn Fn() + Send + Sync>,
    /// 세션 종료 정리가 내리는 중인가 — 이것이 서 있을 때의 `WM_CLOSE` 만 창을 닫는다.
    closing: Arc<AtomicBool>,
}

/// 창 스레드가 주 스레드에 알리는 "떴다".
struct RaisedSessionBanner {
    /// HWND(스레드를 건너려고 정수로).
    window: isize,
    window_thread_id: u32,
    layout: SessionBannerLayout,
}

/// 떠 있는 배너를 주 스레드가 쥐는 손잡이. 창은 창 스레드의 것이다 — 주 스레드는 읽기와 비동기 요청(`ShowWindowAsync` ·
/// `SWP_ASYNCWINDOWPOS` · `PostMessageW`)만 한다. 창 스레드가 멎어도 세션 종료 정리(주 스레드)가 따라 멎으면 안 된다.
pub(crate) struct SessionBannerWindow {
    window: isize,
    window_thread_id: u32,
    pub(crate) layout: SessionBannerLayout,
    closing: Arc<AtomicBool>,
    window_thread: std::thread::JoinHandle<()>,
    wrong_checks: u32,
}

impl SessionBannerWindow {
    /// 배너를 띄우고, 뜬 것을 확인한 뒤 돌아온다. `peer_name` 은 정리된(`sanitize_peer_text`) 이름이다.
    /// `on_disconnect_clicked` 는 창 스레드에서 불린다 — 주 루프에 이벤트를 넣기만 해야 한다.
    pub(crate) fn raise(peer_name: &str, permission: RemotePermission, on_disconnect_clicked: Arc<dyn Fn() + Send + Sync>) -> io::Result<Self> {
        let language = windows_session_banner_language();
        let label = nul_terminated_utf16(&session_banner_label(language, peer_name, permission));
        let button = nul_terminated_utf16(session_banner_disconnect_button(language));
        let closing = Arc::new(AtomicBool::new(false));
        let window_closing = Arc::clone(&closing);
        let (raised, raised_on_window_thread) = mpsc::sync_channel(1);
        let window_thread = std::thread::Builder::new()
            .name("gpv-agent-session-banner".into())
            .spawn(move || run_session_banner_window(label, button, on_disconnect_clicked, window_closing, raised))?;
        match raised_on_window_thread.recv_timeout(SESSION_BANNER_RAISE_TIMEOUT) {
            Ok(Ok(RaisedSessionBanner { window, window_thread_id, layout })) => Ok(Self { window, window_thread_id, layout, closing, window_thread, wrong_checks: 0 }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(io::Error::other(format!("the banner window thread reported no window within {SESSION_BANNER_RAISE_TIMEOUT:?}"))),
        }
    }

    /// 이 손잡이의 HWND 가 아직 우리 창인가. 창이 사라진 뒤 같은 값이 남의 창에 다시 쓰일 수 있다 — 그 창을 옮기거나 닫으면 안 된다.
    fn window_is_still_ours(&self) -> bool {
        let window = self.window as HWND;
        unsafe { IsWindow(window) != 0 && GetWindowThreadProcessId(window, std::ptr::null_mut()) == self.window_thread_id }
    }

    fn expected_desktop_rect(&self) -> DesktopPixelRect {
        // 부를 때마다 주 모니터의 지금 폭을 읽는다 — 해상도 · 주 모니터가 바뀌면 다음 감시가 배너를 새 가운데로 옮긴다.
        // ponytail: 크기는 띄울 때의 배율 그대로다. 세션 도중 배율을 바꾸면 다음 세션부터 맞는다 — 거슬리면 WM_DPICHANGED 에서 다시 잰다.
        session_banner_desktop_rect(self.layout.width, self.layout.height, unsafe { GetSystemMetrics(SM_CXSCREEN) })
    }

    fn observe(&self, expected_rect: DesktopPixelRect) -> SessionBannerObservation {
        if !self.window_is_still_ours() {
            return SessionBannerObservation::WindowGone;
        }
        let window = self.window as HWND;
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // 실패하면 0 사각형으로 남는다 = 제자리가 아니다.
        unsafe { GetWindowRect(window, &mut rect) };
        SessionBannerObservation::Present {
            visible: unsafe { IsWindowVisible(window) } != 0,
            rect: DesktopPixelRect { left: rect.left, top: rect.top, width: (rect.right - rect.left).max(0) as u32, height: (rect.bottom - rect.top).max(0) as u32 },
            topmost: unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0,
            center_hit_is_banner: unsafe { WindowFromPoint(center_of(expected_rect)) } == window,
        }
    }

    /// 감시 한 번(§5.4 배너 감시): 어긋나 있으면 되돌려 놓는다. true = 되돌려지지 않는다, 세션을 끊어야 한다.
    pub(crate) fn watch(&mut self) -> bool {
        let expected_rect = self.expected_desktop_rect();
        let observed = self.observe(expected_rect);
        let (action, wrong_checks) = session_banner_watch_action(observed, expected_rect, self.wrong_checks);
        self.wrong_checks = wrong_checks;
        // 덮은 창의 클래스 이름을 로그에 남긴다 — 잠금 화면(`LockScreenBackstopFrame`)인지 다른 앱인지가 여기서 갈린다.
        let observed = || match observed {
            SessionBannerObservation::Present { center_hit_is_banner: false, .. } => format!("{observed:?}, covered by a window of class {:?}", window_class_at_center_of(expected_rect)),
            _ => format!("{observed:?}"),
        };
        match action {
            SessionBannerWatchAction::Keep => false,
            SessionBannerWatchAction::Restore => {
                agent_log!("the session banner is not in view ({}, expected at {expected_rect:?}); restoring it — check {wrong_checks} of {SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END}", observed());
                let window = self.window as HWND;
                // SW_SHOWNOACTIVATE 는 숨긴 것 · 최소화한 것을 둘 다 되돌린다. 두 요청은 창 스레드의 대기열로 간다.
                let shown = unsafe { ShowWindowAsync(window, SW_SHOWNOACTIVATE) };
                let placed = unsafe {
                    SetWindowPos(window, HWND_TOPMOST, expected_rect.left, expected_rect.top, expected_rect.width as i32, expected_rect.height as i32, SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS)
                };
                if shown == 0 || placed == 0 {
                    agent_log!("the session banner could not be asked to come back: {}", io::Error::last_os_error());
                }
                false
            }
            SessionBannerWatchAction::EndSession => {
                agent_log!("the session banner could not be kept in view ({}) after {wrong_checks} checks in a row", observed());
                true
            }
        }
    }

    /// 배너를 내린다 — 세션 종료 정리만 부른다.
    pub(crate) fn lower(self) {
        self.closing.store(true, Ordering::SeqCst);
        // 창은 만든 스레드만 없앨 수 있다 — 닫으라고 청한다.
        if self.window_is_still_ours() && unsafe { PostMessageW(self.window as HWND, WM_CLOSE, 0, 0) } == 0 {
            agent_log!("the session banner was not asked to close: {}", io::Error::last_os_error());
        }
        let give_up_at = Instant::now() + SESSION_BANNER_LOWER_TIMEOUT;
        while !self.window_thread.is_finished() && Instant::now() < give_up_at {
            std::thread::sleep(Duration::from_millis(2));
        }
        if !self.window_thread.is_finished() {
            // 기다리지 않는다 — 남은 정리 단계와 `SessionEnded` 보고가 먼저다. 창은 늦어도 이 프로세스와 같이 사라진다.
            agent_log!("the session banner did not close within {SESSION_BANNER_LOWER_TIMEOUT:?}; it goes away with this process");
        } else if self.window_thread.join().is_err() {
            agent_log!("the session banner window thread panicked");
        }
    }

    #[cfg(test)]
    pub(crate) fn window_handle(&self) -> HWND {
        self.window as HWND
    }

    /// 지금 제자리에 보이는가(감시가 "그대로 둔다"고 할 상태인가).
    #[cfg(test)]
    pub(crate) fn is_in_view(&self) -> bool {
        let expected_rect = self.expected_desktop_rect();
        session_banner_watch_action(self.observe(expected_rect), expected_rect, 0).0 == SessionBannerWatchAction::Keep
    }
}

fn center_of(rect: DesktopPixelRect) -> POINT {
    POINT { x: rect.left + rect.width as i32 / 2, y: rect.top + rect.height as i32 / 2 }
}

/// 그 자리 한가운데에서 마우스를 받는 창의 클래스 이름(읽기만 한다). 창이 없으면 빈 문자열.
pub(crate) fn window_class_at_center_of(rect: DesktopPixelRect) -> String {
    let mut class_name = [0u16; 128];
    let len = unsafe { GetClassNameW(WindowFromPoint(center_of(rect)), class_name.as_mut_ptr(), class_name.len() as i32) };
    String::from_utf16_lossy(&class_name[..len.max(0) as usize])
}

/// 창 스레드의 몸통: 창을 만들어 띄우고, 닫힐 때까지 메시지를 돌린다.
fn run_session_banner_window(label: Vec<u16>, button: Vec<u16>, on_disconnect_clicked: Arc<dyn Fn() + Send + Sync>, closing: Arc<AtomicBool>, raised: mpsc::SyncSender<io::Result<RaisedSessionBanner>>) {
    let class_name = nul_terminated_utf16(crate::AGENT_SESSION_BANNER_WINDOW_CLASS);
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        // 클래스는 프로세스에 한 번 등록하고 지우지 않는다 — 프로세스가 끝나면 같이 사라진다.
        static CLASS_REGISTERED: std::sync::Once = std::sync::Once::new();
        CLASS_REGISTERED.call_once(|| {
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(session_banner_window_proc);
            class.hInstance = module;
            class.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
            class.lpszClassName = class_name.as_ptr();
            if RegisterClassW(&class) == 0 {
                agent_log!("the session banner window class was not registered: {}", io::Error::last_os_error());
            }
        });
        // TOOLWINDOW: 작업 표시줄 · Alt+Tab 에 나오지 않는다. 테두리 없는 창이라 창 사각형 = 클라이언트 영역이다.
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            label.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            module,
            std::ptr::null(),
        );
        if window.is_null() {
            // 기다리던 쪽이 이미 포기했으면 알릴 곳이 없다.
            let _ = raised.send(Err(io::Error::last_os_error()));
            return;
        }
        // 원점(주 모니터)에 만든 창이라 주 모니터의 배율이 나온다(프로세스가 Per-Monitor v2 다 — `declare_per_monitor_dpi_awareness`).
        let dpi = GetDpiForWindow(window);
        let font = CreateFontW(
            -pixels_at_dpi(SESSION_BANNER_FONT_HEIGHT_AT_96_DPI, dpi),
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            0,
            0,
            u32::from(CLEARTYPE_QUALITY),
            0,
            // 한글은 Windows 가 맑은 고딕으로 이어 그린다(글꼴 연결).
            nul_terminated_utf16("Segoe UI").as_ptr(),
        );
        let device_context = GetDC(window);
        let previous_font = if font.is_null() { std::ptr::null_mut() } else { SelectObject(device_context, font) };
        let layout = session_banner_layout(dpi, text_width(device_context, &label), text_width(device_context, &button), GetSystemMetrics(SM_CXSCREEN));
        if !previous_font.is_null() {
            SelectObject(device_context, previous_font);
        }
        ReleaseDC(window, device_context);

        let state = SessionBannerWindowState { label, button, layout, font, on_disconnect_clicked, closing };
        SetWindowLongPtrW(window, GWLP_USERDATA, &state as *const SessionBannerWindowState as isize);
        let place = session_banner_desktop_rect(layout.width, layout.height, GetSystemMetrics(SM_CXSCREEN));
        SetWindowPos(window, HWND_TOPMOST, place.left, place.top, layout.width, layout.height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        if raised.send(Ok(RaisedSessionBanner { window: window as isize, window_thread_id: GetCurrentThreadId(), layout })).is_ok() {
            let mut message: MSG = std::mem::zeroed();
            // 0 = WM_QUIT(창이 닫혔다), -1 = 오류.
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
        // 루프가 창보다 먼저 끝난 경우(기다리던 쪽이 포기했다 · 누가 WM_QUIT 을 넣었다)에도 창을 남기지 않는다 — `state` 가
        // 사라지기 전에 없애야 창 프로시저가 죽은 주소를 읽지 않는다. 이미 없으면 실패하고 그만이다.
        DestroyWindow(window);
        if !font.is_null() {
            DeleteObject(font);
        }
    }
}

/// `text` 는 NUL 로 끝난다. 못 재면 0 이다 — 문구 자리가 없는 배너가 되지만 [끊기]는 남는다.
unsafe fn text_width(device_context: HDC, text: &[u16]) -> i32 {
    let mut size = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(device_context, text.as_ptr(), text.len() as i32 - 1, &mut size);
    size.cx
}

unsafe extern "system" fn session_banner_window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // 창을 만드는 도중의 메시지는 상태가 걸리기 전에 온다.
    let Some(state) = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const SessionBannerWindowState).as_ref() else {
        return DefWindowProcW(window, message, wparam, lparam);
    };
    match message {
        WM_PAINT => {
            paint_session_banner(window, state);
            0
        }
        // WM_PAINT 가 전부 칠한다 — 지우고 다시 그리는 깜빡임을 만들지 않는다.
        WM_ERASEBKGND => 1,
        // 눌러도 활성화되지 않는다 — 사용자가 쓰던 창이 전경으로 남는다.
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_LBUTTONUP => {
            // lParam = 클라이언트 좌표(x 하위 16비트, y 상위 16비트, 부호 있음).
            let (x, y) = ((lparam & 0xffff) as i16, ((lparam >> 16) & 0xffff) as i16);
            if state.layout.button.contains(i32::from(x), i32::from(y)) {
                (state.on_disconnect_clicked)();
            }
            0
        }
        // 배너를 내리는 것은 세션 종료 정리뿐이다 — 다른 프로세스가 보낸 WM_CLOSE · 시스템 메뉴의 닫기로는 닫히지 않는다.
        WM_CLOSE => {
            if state.closing.load(Ordering::SeqCst) {
                DestroyWindow(window);
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

unsafe fn paint_session_banner(window: HWND, state: &SessionBannerWindowState) {
    let mut paint: PAINTSTRUCT = std::mem::zeroed();
    let device_context = BeginPaint(window, &mut paint);
    if device_context.is_null() {
        return;
    }
    let fill = |rect: &RECT, color: u32| {
        let brush = CreateSolidBrush(color);
        FillRect(device_context, rect, brush);
        DeleteObject(brush);
    };
    let layout = &state.layout;
    fill(&RECT { left: 0, top: 0, right: layout.width, bottom: layout.height }, SESSION_BANNER_BACKGROUND);
    let (mut label_rect, mut button_rect) = (layout.label.win32_rect(), layout.button.win32_rect());
    fill(&button_rect, SESSION_BANNER_FOREGROUND);
    let previous_font = if state.font.is_null() { std::ptr::null_mut() } else { SelectObject(device_context, state.font) };
    SetBkMode(device_context, TRANSPARENT as i32);
    // NOPREFIX: 이름에 든 '&' 가 밑줄로 바뀌지 않는다. END_ELLIPSIS: 화면보다 긴 문구는 말줄임표로 끝난다.
    SetTextColor(device_context, SESSION_BANNER_FOREGROUND);
    DrawTextW(device_context, state.label.as_ptr(), -1, &mut label_rect, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS | DT_NOPREFIX);
    SetTextColor(device_context, SESSION_BANNER_BACKGROUND);
    DrawTextW(device_context, state.button.as_ptr(), -1, &mut button_rect, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX);
    if !previous_font.is_null() {
        SelectObject(device_context, previous_font);
    }
    EndPaint(window, &paint);
}

#[cfg(test)]
mod tests {
    use super::*;
    use SessionBannerWatchAction::{EndSession, Keep, Restore};

    const EXPECTED: DesktopPixelRect = DesktopPixelRect { left: 1700, top: 0, width: 440, height: 54 };

    fn in_view() -> SessionBannerObservation {
        SessionBannerObservation::Present { visible: true, rect: EXPECTED, topmost: true, center_hit_is_banner: true }
    }

    fn wrong_observations() -> [SessionBannerObservation; 4] {
        let SessionBannerObservation::Present { visible, rect, topmost, center_hit_is_banner } = in_view() else { unreachable!() };
        [
            // ShowWindowAsync(SW_HIDE)
            SessionBannerObservation::Present { visible: false, rect, topmost, center_hit_is_banner },
            // 화면 밖으로 옮김 · 최소화(-32000)
            SessionBannerObservation::Present { visible, rect: DesktopPixelRect { left: -32000, top: -32000, ..rect }, topmost, center_hit_is_banner },
            // 항상 위를 풂
            SessionBannerObservation::Present { visible, rect, topmost: false, center_hit_is_banner },
            // 다른 창으로 덮음
            SessionBannerObservation::Present { visible, rect, topmost, center_hit_is_banner: false },
        ]
    }

    #[test]
    fn a_banner_in_view_is_left_alone_and_clears_the_count() {
        assert_eq!(session_banner_watch_action(in_view(), EXPECTED, 0), (Keep, 0));
        assert_eq!(session_banner_watch_action(in_view(), EXPECTED, SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END - 1), (Keep, 0));
    }

    #[test]
    fn each_way_of_losing_the_banner_is_restored_until_it_keeps_failing() {
        for wrong in wrong_observations() {
            assert_eq!(session_banner_watch_action(wrong, EXPECTED, 0), (Restore, 1), "{wrong:?}");
            let mut wrong_checks = 0;
            let mut actions = Vec::new();
            for _ in 0..SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END {
                let (action, counted) = session_banner_watch_action(wrong, EXPECTED, wrong_checks);
                wrong_checks = counted;
                actions.push(action);
            }
            // 마지막 한 번만 세션을 끊는다 — 그 전에는 매번 되돌린다
            assert_eq!(actions.last(), Some(&EndSession), "{wrong:?}");
            assert!(actions[..actions.len() - 1].iter().all(|action| *action == Restore), "{wrong:?}: {actions:?}");
        }
    }

    #[test]
    fn a_banner_that_comes_back_between_checks_never_ends_the_session() {
        // 다른 항상 위 창과 자리를 주고받는 흐름: 덮였다 되돌아오기를 되풀이해도 연달아가 아니면 끊지 않는다
        let covered = wrong_observations()[3];
        let mut wrong_checks = 0;
        for round in 0..100 {
            for observed in [covered, covered, covered, covered, in_view()] {
                let (action, counted) = session_banner_watch_action(observed, EXPECTED, wrong_checks);
                wrong_checks = counted;
                assert_ne!(action, EndSession, "round {round}");
            }
        }
    }

    #[test]
    fn a_banner_window_that_is_gone_ends_the_session_at_once() {
        assert_eq!(session_banner_watch_action(SessionBannerObservation::WindowGone, EXPECTED, 0).0, EndSession);
    }

    #[test]
    fn the_layout_scales_with_the_display_and_never_squeezes_the_button() {
        let at_100 = session_banner_layout(96, 300, 40, 1920);
        assert_eq!((at_100.width, at_100.height), (14 + 300 + 14 + 64 + 6, 36));
        assert_eq!(at_100.label, SessionBannerClientRect { left: 14, top: 0, right: 314, bottom: 36 });
        assert_eq!(at_100.button, SessionBannerClientRect { left: 328, top: 6, right: 392, bottom: 30 });
        // 배율 150%: 글자 폭은 그 글꼴로 잰 값이 들어오고, 여백과 높이가 같이 커진다
        let at_150 = session_banner_layout(144, 450, 60, 3840);
        assert_eq!((at_150.width, at_150.height), (21 + 450 + 21 + 96 + 9, 54));
        // 화면보다 긴 문구: 문구 자리만 줄고 버튼은 화면 안에 다 남는다
        let narrow = session_banner_layout(96, 5000, 40, 800);
        assert_eq!(narrow.width, 800);
        assert_eq!(narrow.button, SessionBannerClientRect { left: 800 - 6 - 64, top: 6, right: 794, bottom: 30 });
        assert!(narrow.label.right <= narrow.button.left);
        // 버튼 안팎
        assert!(at_100.button.contains(328, 6) && at_100.button.contains(391, 29));
        assert!(!at_100.button.contains(327, 10) && !at_100.button.contains(392, 10) && !at_100.button.contains(340, 30) && !at_100.button.contains(100, 18));
    }

    #[test]
    fn the_banner_sits_at_the_top_center_of_the_primary_display() {
        assert_eq!(session_banner_desktop_rect(440, 54, 3840), DesktopPixelRect { left: 1700, top: 0, width: 440, height: 54 });
        assert_eq!(session_banner_desktop_rect(392, 36, 1920), DesktopPixelRect { left: 764, top: 0, width: 392, height: 36 });
    }
}
