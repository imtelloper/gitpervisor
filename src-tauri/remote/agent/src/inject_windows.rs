//! 원격 입력을 Windows 에 넣는다(설계서 §7.2~§7.4): `RemoteInputEvent` → `SendInput` 의 INPUT.
//!
//! 변환은 순수 함수(`windows_inputs_for_events`)이고 OS 를 부르는 곳은 `send_win32_inputs_to_windows` 하나다. 테스트는 변환 결과를
//! 모으는 싱크로 돈다 — 실제 주입은 지금 누가 쓰고 있는 PC 의 키보드와 마우스를 움직인다.
//!
//! 승격 창이 앞에 있으면 넣은 입력이 그 창에 닿지 않는데, `SendInput` 은 그것을 반환값으로도 `GetLastError` 로도 알려 주지
//! 않는다(MSDN SendInput: "neither GetLastError nor the return value will indicate the failure was caused by UIPI blocking").
//! 그래서 그 상태는 반환값이 아니라 전경 창의 무결성 수준으로 따로 잰다(`control_reach_windows`). 반환값이 모자란 것은 세어서
//! 로그에 남기기만 한다 — 왜 모자랐는지는 여기서 알 수 없다. 권한 입력 중계(`input_relay_windows`, SYSTEM)가 붙어 있는 동안에는
//! 이 프로세스 대신 그쪽이 넣는다 — 승격 창에도 닿는다.

use std::time::{Duration, Instant};

use gpv_remote_core::keymap::{host_injects_key_repeat, input_batch_has_lock_state, lock_keys_to_toggle, windows_scancode_for_key_code, LockKeyStates};
use gpv_remote_core::pointer::{windows_absolute_from_normalized, DesktopPixelRect};
use gpv_remote_core::wire::{RemoteInputEvent, RemoteOs};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, VK_CAPITAL, VK_HANGUL, VK_NUMLOCK, VK_PAUSE, VK_RCONTROL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON, XBUTTON1, XBUTTON2};

use crate::display_layout::display_output_for_id;
use crate::displays_windows::DxgiDisplayOutput;

/// 포인터 좌표를 환산할 사각형 둘(가상 데스크톱 위의 물리 픽셀).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowsPointerTarget {
    /// 지금 잡고 있는 디스플레이 — 뷰어가 보낸 0~65535 는 이 안의 자리다.
    display: DesktopPixelRect,
    /// `MOUSEEVENTF_VIRTUALDESK` 의 0~65535 가 걸리는 범위 = 모든 디스플레이를 감싼 사각형.
    virtual_desktop: DesktopPixelRect,
}

/// 출력들을 감싼 사각형. `GetSystemMetrics(SM_*VIRTUALSCREEN)` 과 같은 값이다(이 PC 에서 대조 — 아래 테스트) — 캡쳐가 쓰는
/// 열거 하나에서 뽑아야 디스플레이 사각형과 같은 순간의 배치가 된다.
fn virtual_desktop_rect_of_outputs(outputs: &[DxgiDisplayOutput]) -> Option<DesktopPixelRect> {
    let left = outputs.iter().map(|output| i64::from(output.desktop_rect.left)).min()?;
    let top = outputs.iter().map(|output| i64::from(output.desktop_rect.top)).min()?;
    let right = outputs.iter().map(|output| i64::from(output.desktop_rect.left) + i64::from(output.desktop_rect.width)).max()?;
    let bottom = outputs.iter().map(|output| i64::from(output.desktop_rect.top) + i64::from(output.desktop_rect.height)).max()?;
    Some(DesktopPixelRect { left: left as i32, top: top as i32, width: (right - left) as u32, height: (bottom - top) as u32 })
}

/// `CaptureStart.display_id` 가 고른 디스플레이의 포인터 기준. 캡쳐 인자와 같은 규칙으로 고른다(사라진 번호 → 주 모니터) —
/// 화면에 보이는 디스플레이와 포인터가 가는 디스플레이가 갈라지면 안 된다. None = 잡을 출력이 없다.
pub(crate) fn windows_pointer_target(outputs: &[DxgiDisplayOutput], display_id: u32) -> Option<WindowsPointerTarget> {
    Some(WindowsPointerTarget { display: display_output_for_id(outputs, display_id)?.desktop_rect, virtual_desktop: virtual_desktop_rect_of_outputs(outputs)? })
}

/// `SendInput` 에 넘길 INPUT 하나의 내용. 스캔코드와 좌표가 들어 있어 출하 빌드에는 Debug 를 달지 않는다(§11.6).
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) enum WindowsInjectedInput {
    Key { scancode: u16, flags: u32 },
    /// 가상 키로 넣는 키 — 툴바의 [한/영](VK_HANGUL) · 오른쪽 Ctrl(VK_RCONTROL) · Pause(VK_PAUSE). 스캔코드는 그 키의 자리(없으면 0)다.
    VirtualKey { virtual_key: u16, scancode: u16, extended: bool, up: bool },
    Mouse { dx: i32, dy: i32, mouse_data: i32, flags: u32 },
}

/// DOM `MouseEvent.button` → (`MOUSEEVENTF_*`, mouseData). 모르는 번호는 None.
fn windows_mouse_button_flags(button: u8, down: bool, primary_button_is_right: bool) -> Option<(u32, i32)> {
    // DOM 의 0 은 "주 버튼"이고 `SendInput` 의 LEFT 는 물리 왼쪽 버튼이다. 호스트가 버튼을 바꿔 쓰는 설정(왼손잡이)이면 물리
    // 왼쪽이 보조 버튼으로 읽히므로, 뷰어의 주 클릭이 호스트의 주 클릭이 되게 미리 뒤집는다(Chromium 원격 호스트와 같은 처리).
    let physical_button = match (button, primary_button_is_right) {
        (0, true) => 2,
        (2, true) => 0,
        (same, _) => same,
    };
    Some(match (physical_button, down) {
        (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (0, false) => (MOUSEEVENTF_LEFTUP, 0),
        (1, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (1, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (2, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (2, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (3, true) => (MOUSEEVENTF_XDOWN, i32::from(XBUTTON1)),
        (3, false) => (MOUSEEVENTF_XUP, i32::from(XBUTTON1)),
        (4, true) => (MOUSEEVENTF_XDOWN, i32::from(XBUTTON2)),
        (4, false) => (MOUSEEVENTF_XUP, i32::from(XBUTTON2)),
        _ => return None,
    })
}

/// 이벤트 하나를 INPUT 0~4개로 바꿔 `inputs` 에 잇는다. false = 바꿀 수 없어 버렸다(표에 없는 키 · 모르는 버튼 · 모르는 종류 ·
/// 기준 디스플레이가 없는 이동). `host_locks` = 묶음 앞에서 읽은 호스트의 Lock 켜짐(묶음에 `LockState` 가 있을 때만) — 이 묶음에서
/// 넣은 Lock 키 누름을 따라 고친다.
fn push_windows_inputs_for_event(
    event: &RemoteInputEvent,
    pointer: Option<&WindowsPointerTarget>,
    primary_button_is_right: bool,
    host_locks: &mut Option<LockKeyStates>,
    inputs: &mut Vec<WindowsInjectedInput>,
) -> bool {
    let mouse = |flags, mouse_data| WindowsInjectedInput::Mouse { dx: 0, dy: 0, mouse_data, flags };
    match event {
        RemoteInputEvent::Key { code, down, repeat } => {
            if let Some(locks) = host_locks {
                locks.note_injected_key(code, *down, *repeat);
            }
            // Pause 는 가상 키로 넣는다 — 실제 키는 E1 1D 45 를 내는데 `SendInput` 의 스캔코드로는 E1 접두를 못 실어서 core 는
            // 스캔코드를 주지 않는다(`windows_scancode_for_key_code`). 반복은 다른 키와 같이 그대로 넣는다(Windows 는 넣은 키가
            // 스스로 반복되지 않는다). Ctrl+Pause 는 실제 키보드처럼 VK_CANCEL 이 되지 않고 Ctrl + VK_PAUSE 로 간다(설계서 Q41).
            if code == "Pause" {
                let (scancode, extended) = windows_scancode_for_virtual_key(VK_PAUSE);
                inputs.push(WindowsInjectedInput::VirtualKey { virtual_key: VK_PAUSE, scancode, extended, up: !*down });
                return true;
            }
            let Some(key) = windows_scancode_for_key_code(code) else { return false };
            // `SendInput` 으로 넣은 keydown 은 스스로 반복되지 않는다 — 뷰어가 보낸 반복을 그대로 넣어야 누르고 있는 Backspace 가 이어진다.
            if *repeat && !host_injects_key_repeat(RemoteOs::Windows) {
                return true;
            }
            // 오른쪽 Ctrl 은 가상 키로 넣는다 — 한국어 배열은 E0 1D 를 한자(VK_HANJA)로 바꿔 Ctrl 조합이 안 된다(2026-11-30 실기:
            // keydown VK_PROCESSKEY + VK_HANJA). W3C `ControlRight` 의 뜻대로 Ctrl 을 준다. 다른 배열에서는 배열이 내는 것과 같다.
            // 오른쪽 Alt(이 배열: 한/영)는 그대로 둔다 — 한국어 키보드 뷰어의 한/영 키가 그 자리로 온다.
            if code == "ControlRight" {
                inputs.push(WindowsInjectedInput::VirtualKey { virtual_key: VK_RCONTROL, scancode: u16::from(key.scancode), extended: key.extended, up: !*down });
                return true;
            }
            let mut flags = KEYEVENTF_SCANCODE;
            if key.extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !*down {
                flags |= KEYEVENTF_KEYUP;
            }
            inputs.push(WindowsInjectedInput::Key { scancode: u16::from(key.scancode), flags });
        }
        RemoteInputEvent::Move { x, y } => {
            let Some(pointer) = pointer else { return false };
            let (dx, dy) = windows_absolute_from_normalized(*x, *y, pointer.display, pointer.virtual_desktop);
            // VIRTUALDESK 가 없으면 0~65535 가 주 모니터에만 걸린다 — 다른 모니터로는 포인터를 보낼 수 없다.
            inputs.push(WindowsInjectedInput::Mouse { dx, dy, mouse_data: 0, flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK });
        }
        RemoteInputEvent::Button { n, down } => {
            let Some((flags, mouse_data)) = windows_mouse_button_flags(*n, *down, primary_button_is_right) else { return false };
            inputs.push(mouse(flags, mouse_data));
        }
        RemoteInputEvent::Wheel { dx, dy } => {
            // 단위는 양쪽 다 한 칸 = 120 이다. 부호만 다르다: 와이어(DOM)의 dy > 0 은 아래로, Windows 의 세로 휠은 양수가 위로
            // (바퀴를 사용자 반대쪽으로 굴림). 가로는 둘 다 양수가 오른쪽이다.
            if *dy != 0 {
                inputs.push(mouse(MOUSEEVENTF_WHEEL, -i32::from(*dy)));
            }
            if *dx != 0 {
                inputs.push(mouse(MOUSEEVENTF_HWHEEL, i32::from(*dx)));
            }
        }
        // INPUT 이 아니다 — `SendInput` 으로 넣은 Ctrl+Alt+Del 은 SAS 가 되지 않는다. `inject` 가 권한 입력 중계에 따로 청한다.
        RemoteInputEvent::SecureAttention => {}
        RemoteInputEvent::HangulToggle => {
            // 스캔코드로는 넣지 않는다 — 한/영이 어느 스캔코드인지는 배열마다 다르다(이 개발기: 0x72 는 모르고 E0 38 이 한/영).
            // 가상 키 VK_HANGUL 은 배열과 무관하게 한국어 IME 가 토글로 받는다. 누름과 뗌을 같은 묶음에 넣어 눌린 채 남지 않는다.
            // 실제 키보드처럼 그 가상 키를 내는 스캔코드를 같이 싣는다(이 배열: E0 38) — 창이 받는 메시지가 물리 한/영 키와 같아진다
            // (2026-11-30 실기: keydown VK_PROCESSKEY · keyup VK_HANGUL, IME 가 한↔영 토글). 스캔코드 0 이 실패하는지는 재지 않았다.
            let (scancode, extended) = windows_scancode_for_virtual_key(VK_HANGUL);
            inputs.push(WindowsInjectedInput::VirtualKey { virtual_key: VK_HANGUL, scancode, extended, up: false });
            inputs.push(WindowsInjectedInput::VirtualKey { virtual_key: VK_HANGUL, scancode, extended, up: true });
        }
        RemoteInputEvent::LockState { caps, num } => {
            let Some(host) = *host_locks else { return false };
            // 다른 키와 같은 스캔코드 경로로 누르고 뗀다 — 권한 입력 중계가 붙어 있으면 그 묶음째 중계가 넣는다. 누름 · 뗌이 한 묶음에
            // 들어가 눌린 키 장부에 남을 것이 없다.
            for code in lock_keys_to_toggle(host, LockKeyStates { caps: *caps, num: *num }) {
                for down in [true, false] {
                    push_windows_inputs_for_event(&RemoteInputEvent::Key { code: code.into(), down, repeat: false }, pointer, primary_button_is_right, host_locks, inputs);
                }
            }
        }
        RemoteInputEvent::Unknown => return false,
    }
    true
}

/// 지금 호스트의 Caps Lock · Num Lock 켜짐(토글 비트). **실기 미실측**: 창 없는 도우미 스레드에서 이 값이 최신인지 — `GetKeyState` 는
/// 스레드가 읽은 키 메시지만큼의 상태라고 문서가 말한다. 묵은 값이면 읽는 자리를 주입하는 프로세스(권한 중계)로 옮긴다(설계서 §8 L).
fn windows_host_lock_keys() -> LockKeyStates {
    // SAFETY: 인자 하나짜리 질의다.
    let toggled = |virtual_key: u16| (unsafe { GetKeyState(i32::from(virtual_key)) } & 1) != 0;
    LockKeyStates { caps: Some(toggled(VK_CAPITAL)), num: Some(toggled(VK_NUMLOCK)) }
}

/// 호스트 배열에서 그 가상 키를 내는 (스캔코드, E0 여부). 배열에 없거나 E0 로 실을 수 없는 스캔코드면 (0, false).
fn windows_scancode_for_virtual_key(virtual_key: u16) -> (u16, bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC_EX};
    windows_scancode_of_prefixed(unsafe { MapVirtualKeyW(u32::from(virtual_key), MAPVK_VK_TO_VSC_EX) })
}

/// `MAPVK_VK_TO_VSC_EX` 의 값(상위 바이트 = 접두) → `KEYBDINPUT` 의 (wScan, EXTENDEDKEY).
fn windows_scancode_of_prefixed(prefixed: u32) -> (u16, bool) {
    match prefixed & 0xff00 {
        0 => ((prefixed & 0xff) as u16, false),
        0xe000 => ((prefixed & 0xff) as u16, true),
        // E1(Pause 의 E1 1D): KEYBDINPUT 에는 E1 칸이 없다. 1D 만 실으면 스캔코드를 읽는 앱(원시 입력 · 저수준 훅)에는 왼쪽 Ctrl 로 보인다
        _ => (0, false),
    }
}

/// (넣을 INPUT 들, 바꾸지 못해 버린 이벤트 수). 묶음 크기와 권한은 세션 가드가 먼저 걸렀다(`SessionGuard::inject`).
fn windows_inputs_for_events(events: &[RemoteInputEvent], pointer: Option<&WindowsPointerTarget>, primary_button_is_right: bool, mut host_locks: Option<LockKeyStates>) -> (Vec<WindowsInjectedInput>, usize) {
    let mut inputs = Vec::with_capacity(events.len());
    let not_converted = events.iter().filter(|event| !push_windows_inputs_for_event(event, pointer, primary_button_is_right, &mut host_locks, &mut inputs)).count();
    (inputs, not_converted)
}

/// 기록 싱크에는 키보드가 없다 — 흔한 상태(Caps 꺼짐 · Num 켜짐)로 친다.
#[cfg(test)]
const RECORDED_SINK_HOST_LOCK_KEYS: LockKeyStates = LockKeyStates { caps: Some(false), num: Some(true) };

fn win32_input(input: &WindowsInjectedInput) -> INPUT {
    match *input {
        // wVk 는 0 이다 — SCANCODE 면 OS 가 호스트의 자판 배열로 가상 키를 정한다(한/영 · 한글 조합은 호스트의 IME 가 한다).
        WindowsInjectedInput::Key { scancode, flags } => INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0, wScan: scancode, dwFlags: flags, time: 0, dwExtraInfo: 0 } } },
        WindowsInjectedInput::VirtualKey { virtual_key, scancode, extended, up } => {
            // SCANCODE 플래그는 주지 않는다 — 주면 wVk 를 무시하고 배열이 스캔코드에서 가상 키를 다시 고른다
            let flags = if up { KEYEVENTF_KEYUP } else { 0 } | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
            INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: virtual_key, wScan: scancode, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
        }
        WindowsInjectedInput::Mouse { dx, dy, mouse_data, flags } => {
            // mouseData 는 DWORD 지만 휠에서는 부호 있는 값이다 — 비트 그대로 옮긴다.
            INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: mouse_data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
        }
    }
}

/// 테스트가 실제 `SendInput` 에 닿으면 사용자의 키보드 · 마우스가 움직인다. 실제 주입 시험(#[ignore]) 하나만 이것을 켠다.
#[cfg(test)]
static REAL_INPUT_ALLOWED_IN_THIS_TEST_PROCESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) struct WindowsSendInputOutcome {
    pub(crate) inserted: usize,
    /// 모자랐을 때의 `GetLastError`.
    pub(crate) os_error: Option<u32>,
}

/// 한 묶음을 한 번에 넣는다 — 나눠 부르면 사용자의 실제 입력이나 다른 주입이 사이에 낄 수 있다. 권한 입력 중계도 이것으로 넣는다.
pub(crate) fn send_win32_inputs_to_windows(win32_inputs: &[INPUT]) -> WindowsSendInputOutcome {
    #[cfg(test)]
    assert!(
        REAL_INPUT_ALLOWED_IN_THIS_TEST_PROCESS.load(std::sync::atomic::Ordering::SeqCst),
        "a test reached the real SendInput path — tests use WindowsInputInjector::recording"
    );
    if win32_inputs.is_empty() {
        return WindowsSendInputOutcome { inserted: 0, os_error: None };
    }
    // 반환값과 오류 코드를 같이 믿으려면 부르기 전에 지워야 한다(M0 W3-가).
    let (inserted, os_error) = unsafe {
        SetLastError(0);
        let inserted = SendInput(win32_inputs.len() as u32, win32_inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) as usize;
        (inserted, GetLastError())
    };
    WindowsSendInputOutcome { inserted, os_error: (inserted < win32_inputs.len()).then_some(os_error) }
}

enum WindowsInputSink {
    SendInput,
    #[cfg(test)]
    Recorded(std::sync::Arc<std::sync::Mutex<Vec<WindowsInjectedInput>>>),
}

/// 버린 입력을 로그에 적는 간격. 입력은 초당 수백 건이라 건마다 적으면 도우미 로그(= 앱 로그)가 그것으로 찬다.
const INJECTION_DROP_REPORT_INTERVAL: Duration = Duration::from_secs(10);

/// 버린 입력은 내용 없이 수만 센다(§11.6). 권한 입력 중계도 같은 규칙으로 도우미에 되쓴다.
#[derive(Default)]
pub(crate) struct InjectionDropLog {
    not_converted: u64,
    not_inserted: u64,
    last_os_error: u32,
    last_reported: Option<Instant>,
}

impl InjectionDropLog {
    /// 돌려주는 것은 지금 로그에 적을 줄 — 처음 버린 때 바로, 그 뒤로는 간격마다 그동안의 합계를.
    pub(crate) fn count(&mut self, not_converted: usize, not_inserted: usize, os_error: Option<u32>, now: Instant) -> Option<String> {
        self.not_converted += not_converted as u64;
        self.not_inserted += not_inserted as u64;
        if let Some(os_error) = os_error {
            self.last_os_error = os_error;
        }
        let pending = self.not_converted + self.not_inserted > 0;
        let due = self.last_reported.is_none_or(|last| now.saturating_duration_since(last) >= INJECTION_DROP_REPORT_INTERVAL);
        if !pending || !due {
            return None;
        }
        let report = format!(
            "input was dropped: {} events could not be converted (unknown key or button, or no captured display to aim the pointer at), {} were not inserted by SendInput (last OS error {})",
            self.not_converted, self.not_inserted, self.last_os_error
        );
        *self = Self { last_reported: Some(now), ..Self::default() };
        Some(report)
    }
}

pub(crate) struct WindowsInputInjector {
    sink: WindowsInputSink,
    /// 마지막 `CaptureStart` 가 고른 디스플레이. 없으면 이동 이벤트를 환산할 기준이 없다 — 화면을 보내기 전에 온 이동은 버린다.
    pointer: Option<WindowsPointerTarget>,
    dropped: InjectionDropLog,
    /// 제어 세션 동안의 권한 입력 중계. 붙어 있으면 OS 로 보내는 입력을 그쪽이 넣는다.
    elevated_relay: Option<crate::input_relay_windows::ElevatedInputRelayLink>,
    /// Some = `--logon-child`(SYSTEM, remote-logon-screen §4.2): 넣기 전마다 입력 데스크톱으로 옮겨 간다 — 잠금 화면은 첫 키 뒤 Default →
    /// Winlogon 으로 바뀐다(P0 6). SAS 도 중계 대신 세션 0 자식으로 낸다.
    logon_child_desktop: Option<crate::input_relay_windows::RelayInputDesktopFollower>,
}

impl WindowsInputInjector {
    pub(crate) fn sending_to_os() -> Self {
        Self { sink: WindowsInputSink::SendInput, pointer: None, dropped: InjectionDropLog::default(), elevated_relay: None, logon_child_desktop: None }
    }

    pub(crate) fn sending_to_os_as_logon_child() -> Self {
        Self { logon_child_desktop: Some(crate::input_relay_windows::RelayInputDesktopFollower::default()), ..Self::sending_to_os() }
    }

    /// 변환 결과를 `recorded` 에 모으기만 한다 — 중계도 타지 않는다.
    #[cfg(test)]
    pub(crate) fn recording(recorded: std::sync::Arc<std::sync::Mutex<Vec<WindowsInjectedInput>>>) -> Self {
        Self { sink: WindowsInputSink::Recorded(recorded), pointer: None, dropped: InjectionDropLog::default(), elevated_relay: None, logon_child_desktop: None }
    }

    /// 세션 시작에 걸고 세션 정리에서 None 으로 내려놓는다(파이프가 닫히며 SYSTEM 중계가 끝난다).
    pub(crate) fn attach_elevated_relay(&mut self, relay: Option<crate::input_relay_windows::ElevatedInputRelayLink>) {
        self.elevated_relay = relay;
    }

    pub(crate) fn elevated_relay_connected(&self) -> bool {
        self.elevated_relay.as_ref().is_some_and(|relay| relay.is_connected())
    }

    /// 판 2 중계 — 보안 데스크톱(UAC · 암호 입력)에도 입력이 닿는다(부록 D-7).
    pub(crate) fn elevated_relay_follows_input_desktop(&self) -> bool {
        self.elevated_relay.as_ref().is_some_and(|relay| relay.follows_input_desktop())
    }

    pub(crate) fn aim_pointer_at(&mut self, pointer: Option<WindowsPointerTarget>) {
        self.pointer = pointer;
    }

    pub(crate) fn inject(&mut self, events: &[RemoteInputEvent]) {
        let primary_button_is_right = match &self.sink {
            WindowsInputSink::SendInput => (unsafe { GetSystemMetrics(SM_SWAPBUTTON) }) != 0,
            #[cfg(test)]
            WindowsInputSink::Recorded(_) => false,
        };
        let host_locks = input_batch_has_lock_state(events).then(|| match &self.sink {
            WindowsInputSink::SendInput => windows_host_lock_keys(),
            #[cfg(test)]
            WindowsInputSink::Recorded(_) => RECORDED_SINK_HOST_LOCK_KEYS,
        });
        let (inputs, not_converted) = windows_inputs_for_events(events, self.pointer.as_ref(), primary_button_is_right, host_locks);
        let outcome = match &self.sink {
            WindowsInputSink::SendInput => {
                let win32_inputs: Vec<INPUT> = inputs.iter().map(win32_input).collect();
                if let Some(problem) = self.logon_child_desktop.as_mut().and_then(|follower| follower.follow()) {
                    agent_log!("{problem}");
                }
                // 중계가 받지 못한 묶음은 직접 넣는다 — 승격 창에는 닿지 않아도 묶음을 잃지는 않는다.
                if self.elevated_relay.as_ref().is_some_and(|relay| relay.send(&win32_inputs)) {
                    WindowsSendInputOutcome { inserted: inputs.len(), os_error: None }
                } else {
                    send_win32_inputs_to_windows(&win32_inputs)
                }
            }
            #[cfg(test)]
            WindowsInputSink::Recorded(recorded) => {
                recorded.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&inputs);
                WindowsSendInputOutcome { inserted: inputs.len(), os_error: None }
            }
        };
        if let Some(report) = self.dropped.count(not_converted, inputs.len().saturating_sub(outcome.inserted), outcome.os_error, Instant::now()) {
            agent_log!("{report}");
        }
        if events.contains(&RemoteInputEvent::SecureAttention) {
            self.request_secure_attention();
        }
    }

    /// 툴바 [Ctrl+Alt+Del]. `SendSAS` 는 이 프로세스(중간 무결성)가 부를 수 없어 SYSTEM 중계만 낸다 — 중계가 없으면 로그만 남긴다.
    fn request_secure_attention(&self) {
        match &self.sink {
            WindowsInputSink::SendInput => match &self.elevated_relay {
                Some(relay) if relay.send_secure_attention() => agent_log!("Ctrl+Alt+Del (SAS) was handed to the elevated input relay"),
                // 콘솔 세션 SYSTEM 의 SendSAS 는 무시되고(D-7 8) 잡 안이라 세션 0 자식도 못 띄운다 — 로그온 화면 서비스에 청한다
                _ if self.logon_child_desktop.is_some() => crate::logon_child_windows::raise_logon_secure_attention(),
                _ => agent_log!("Ctrl+Alt+Del (SAS) was not sent: the elevated input relay is not connected with protocol 2, and only it can call SendSAS"),
            },
            #[cfg(test)]
            WindowsInputSink::Recorded(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down, repeat: false }
    }

    fn output_at(left: i32, top: i32, width: u32, height: u32) -> DxgiDisplayOutput {
        DxgiDisplayOutput { adapter_index: 0, output_index: 0, desktop_rect: DesktopPixelRect { left, top, width, height }, device_name: [0; 32] }
    }

    /// 이 개발기의 배치(M1b 캡쳐 단계 실측): 주 모니터 왼쪽에 내장 패널(원점 음수), 오른쪽에 4K 하나, 아래에 FHD 둘.
    fn this_dev_machines_outputs() -> [DxgiDisplayOutput; 5] {
        [output_at(0, 0, 3840, 2160), output_at(-2560, 966, 2560, 1600), output_at(3840, 11, 3840, 2160), output_at(1915, 2160, 1920, 1080), output_at(3835, 2171, 1920, 1080)]
    }

    fn convert(events: &[RemoteInputEvent], pointer: Option<&WindowsPointerTarget>) -> (Vec<WindowsInjectedInput>, usize) {
        windows_inputs_for_events(events, pointer, false, None)
    }

    fn moved_to(x: u16, y: u16, pointer: &WindowsPointerTarget) -> (i32, i32) {
        match convert(&[RemoteInputEvent::Move { x, y }], Some(pointer)).0[..] {
            [WindowsInjectedInput::Mouse { dx, dy, mouse_data: 0, flags }] => {
                assert_eq!(flags, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
                (dx, dy)
            }
            ref other => panic!("a move became {other:?}"),
        }
    }

    #[test]
    fn keys_go_in_as_scancodes_with_the_e0_flag_on_extended_keys() {
        let scancode = |code: &str, down: bool| match convert(&[key(code, down)], None).0[..] {
            [WindowsInjectedInput::Key { scancode, flags }] => (scancode, flags),
            ref other => panic!("{code} became {other:?}"),
        };
        assert_eq!(scancode("KeyA", true), (0x1e, KEYEVENTF_SCANCODE));
        assert_eq!(scancode("KeyA", false), (0x1e, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP));
        // 같은 스캔코드를 E0 로만 가르는 쌍 — 플래그가 빠지면 화살표가 숫자패드 8 이 된다
        assert_eq!(scancode("ArrowUp", true), (0x48, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY));
        assert_eq!(scancode("Numpad8", true), (0x48, KEYEVENTF_SCANCODE));
        assert_eq!(scancode("ControlLeft", false), (0x1d, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP));
        assert_eq!(scancode("MetaLeft", true), (0x5b, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY));
        // 한/영 — 글자가 아니라 키 자리를 넣는다(조합은 호스트의 IME 가 한다)
        assert_eq!(scancode("Lang1", true), (0x72, KEYEVENTF_SCANCODE));
    }

    #[test]
    fn the_right_control_goes_in_as_vk_rcontrol_so_a_korean_layout_does_not_turn_it_into_hanja() {
        let (inputs, dropped) = convert(&[key("ControlRight", true), key("ControlRight", false)], None);
        assert_eq!(dropped, 0);
        assert_eq!(
            inputs,
            [
                WindowsInjectedInput::VirtualKey { virtual_key: VK_RCONTROL, scancode: 0x1d, extended: true, up: false },
                WindowsInjectedInput::VirtualKey { virtual_key: VK_RCONTROL, scancode: 0x1d, extended: true, up: true },
            ]
        );
        let release = unsafe { win32_input(&inputs[1]).Anonymous.ki };
        assert_eq!((release.wVk, release.wScan, release.dwFlags), (0xa3, 0x1d, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY));
        // 왼쪽 Ctrl 은 그대로 스캔코드다
        assert_eq!(convert(&[key("ControlLeft", true)], None).0, [WindowsInjectedInput::Key { scancode: 0x1d, flags: KEYEVENTF_SCANCODE }]);
    }

    #[test]
    fn the_toolbar_ctrl_alt_del_is_not_an_input_and_is_not_counted_as_dropped() {
        assert_eq!(convert(&[RemoteInputEvent::SecureAttention], None), (Vec::new(), 0));
    }

    #[test]
    fn the_toolbar_hangul_toggle_goes_in_as_a_vk_hangul_press_and_release() {
        let (inputs, dropped) = convert(&[RemoteInputEvent::HangulToggle], None);
        assert_eq!(dropped, 0);
        let (scancode, extended) = windows_scancode_for_virtual_key(0x15);
        assert_eq!(
            inputs,
            [WindowsInjectedInput::VirtualKey { virtual_key: 0x15, scancode, extended, up: false }, WindowsInjectedInput::VirtualKey { virtual_key: 0x15, scancode, extended, up: true }]
        );
        let release = unsafe { win32_input(&WindowsInjectedInput::VirtualKey { virtual_key: 0x15, scancode: 0x38, extended: true, up: true }).Anonymous.ki };
        // SCANCODE 플래그가 붙으면 wVk 를 무시하고 배열이 스캔코드로 고른 키(한국어가 아닌 배열이면 오른쪽 Alt)가 눌린다
        assert_eq!((release.wVk, release.wScan, release.dwFlags), (0x15, 0x38, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY));
    }

    fn scancode_press(scancode: u16) -> [WindowsInjectedInput; 2] {
        [WindowsInjectedInput::Key { scancode, flags: KEYEVENTF_SCANCODE }, WindowsInjectedInput::Key { scancode, flags: KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP }]
    }

    #[test]
    fn lock_state_presses_only_the_lock_keys_that_differ_from_the_host() {
        const CAPS_LOCK: u16 = 0x3a;
        const NUM_LOCK: u16 = 0x45;
        let lock = |caps, num| RemoteInputEvent::LockState { caps, num };
        let host = |caps, num| Some(LockKeyStates { caps: Some(caps), num: Some(num) });
        let convert_with = |events: &[RemoteInputEvent], host_locks| windows_inputs_for_events(events, None, false, host_locks);
        // 같으면 누르지 않는다 — 버린 것도 아니다
        assert_eq!(convert_with(&[lock(Some(false), Some(true))], host(false, true)), (Vec::new(), 0));
        assert_eq!(convert_with(&[lock(Some(true), Some(true))], host(false, true)), (scancode_press(CAPS_LOCK).to_vec(), 0));
        assert_eq!(convert_with(&[lock(Some(true), Some(false))], host(false, true)), ([scancode_press(CAPS_LOCK), scancode_press(NUM_LOCK)].concat(), 0));
        // 지운 칸(None)은 맞추지 않는다
        assert_eq!(convert_with(&[lock(None, Some(true))], host(true, true)), (Vec::new(), 0));
        // 같은 묶음에서 앞서 넣은 Caps Lock 누름이 읽은 값을 뒤집는다 — 맞추기가 한 번 더 누르지 않는다
        let (inputs, _) = convert_with(&[key("CapsLock", true), key("CapsLock", false), lock(Some(true), Some(true)), lock(Some(false), Some(true))], host(false, true));
        assert_eq!(inputs, [scancode_press(CAPS_LOCK), scancode_press(CAPS_LOCK)].concat(), "the second LockState flips it back once");
        // 호스트 상태를 읽지 않은 묶음(있을 수 없지만)은 버리고 센다
        assert_eq!(convert_with(&[lock(Some(true), Some(true))], None), (Vec::new(), 1));
    }

    #[test]
    fn the_injector_reads_the_host_lock_keys_and_aligns_them_before_the_key() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let take_recorded = || std::mem::take(&mut *recorded.lock().unwrap_or_else(|e| e.into_inner()));
        let mut injector = WindowsInputInjector::recording(Arc::clone(&recorded));
        // 기록 싱크의 호스트는 Caps 꺼짐 · Num 켜짐이다
        injector.inject(&[RemoteInputEvent::LockState { caps: Some(true), num: Some(true) }, key("KeyA", true)]);
        assert_eq!(take_recorded(), [scancode_press(0x3a).as_slice(), &[WindowsInjectedInput::Key { scancode: 0x1e, flags: KEYEVENTF_SCANCODE }]].concat());
        injector.inject(&[RemoteInputEvent::LockState { caps: Some(false), num: Some(true) }, key("KeyA", false)]);
        assert_eq!(take_recorded(), [WindowsInjectedInput::Key { scancode: 0x1e, flags: KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP }]);
    }

    #[test]
    fn pause_goes_in_as_vk_pause_because_its_e1_scancode_cannot() {
        let held_pause = RemoteInputEvent::Key { code: "Pause".into(), down: true, repeat: true };
        let (inputs, dropped) = convert(&[key("Pause", true), held_pause, key("Pause", false)], None);
        assert_eq!(dropped, 0);
        // 배열은 VK_PAUSE 를 E1 1D 로 안다 — 실을 수 없는 접두라 스캔코드 칸은 0 이다
        let pause = |up| WindowsInjectedInput::VirtualKey { virtual_key: 0x13, scancode: 0, extended: false, up };
        assert_eq!(inputs, [pause(false), pause(false), pause(true)]);
        let release = unsafe { win32_input(&inputs[2]).Anonymous.ki };
        assert_eq!((release.wVk, release.wScan, release.dwFlags), (0x13, 0, KEYEVENTF_KEYUP));
        // 스캔코드 0x45(E0 없음)는 NumLock 이다 — Pause 가 그것으로 가면 안 된다
        assert!(!inputs.iter().any(|input| matches!(input, WindowsInjectedInput::Key { scancode: 0x45, .. })));
    }

    #[test]
    fn prefixed_scancodes_keep_only_what_keybdinput_can_carry() {
        assert_eq!(windows_scancode_of_prefixed(0x001d), (0x1d, false));
        assert_eq!(windows_scancode_of_prefixed(0xe038), (0x38, true));
        // E1 1D(Pause) — 1D 만 남기면 왼쪽 Ctrl 이 된다
        assert_eq!(windows_scancode_of_prefixed(0xe11d), (0, false));
        assert_eq!(windows_scancode_of_prefixed(0), (0, false));
    }

    #[test]
    fn repeated_keydowns_are_injected_again_and_unknown_events_are_dropped_and_counted() {
        let held_backspace = RemoteInputEvent::Key { code: "Backspace".into(), down: true, repeat: true };
        let backspace_down = WindowsInjectedInput::Key { scancode: 0x0e, flags: KEYEVENTF_SCANCODE };
        assert_eq!(convert(&[key("Backspace", true), held_backspace.clone(), held_backspace], None), (vec![backspace_down; 3], 0));

        let events = [
            key("NotAKey", true),
            key("KeyB", true),
            RemoteInputEvent::Button { n: 5, down: true },
            RemoteInputEvent::Unknown,
            // 화면을 잡기 전의 이동 — 어느 디스플레이의 자리인지 모른다
            RemoteInputEvent::Move { x: 1, y: 1 },
            RemoteInputEvent::Button { n: 0, down: true },
        ];
        let (inputs, not_converted) = convert(&events, None);
        assert_eq!(inputs, [WindowsInjectedInput::Key { scancode: 0x30, flags: KEYEVENTF_SCANCODE }, WindowsInjectedInput::Mouse { dx: 0, dy: 0, mouse_data: 0, flags: MOUSEEVENTF_LEFTDOWN }]);
        assert_eq!(not_converted, 4);
    }

    #[test]
    fn the_pointer_lands_on_the_captured_display_when_the_desktop_origin_is_not_the_primary_monitor() {
        // 기대값은 환산식((픽셀 − 가상 데스크톱 원점) × 65535 ÷ (크기 − 1))을 따로 계산한 것이다
        let outputs = this_dev_machines_outputs();
        let on = |display_id| windows_pointer_target(&outputs, display_id).unwrap();
        assert_eq!(on(0).virtual_desktop, DesktopPixelRect { left: -2560, top: 0, width: 10240, height: 3251 });
        // 주 모니터의 왼쪽 위는 0 이 아니다 — 원점(-2560)을 빼지 않으면 왼쪽 내장 패널을 찍는다
        assert_eq!(moved_to(0, 0, &on(0)), (16385, 0));
        assert_eq!(moved_to(65535, 65535, &on(0)), (40956, 43535));
        assert_eq!(moved_to(32768, 32768, &on(0)), (28674, 21777));
        // 가상 데스크톱의 왼쪽 끝에 붙은 패널(세로로는 966 내려가 있다)
        assert_eq!(moved_to(0, 0, &on(1)), (0, 19479));
        assert_eq!(moved_to(65535, 65535, &on(1)), (16378, 51722));
        // 오른쪽 끝 · 아래쪽 끝에 닿는 모니터에서 끝값이 65535 를 넘지 않는다
        assert_eq!(moved_to(65535, 65535, &on(2)), (65535, 43757));
        assert_eq!(moved_to(0, 0, &on(4)), (40931, 43777));
        assert_eq!(moved_to(65535, 65535, &on(4)), (53213, 65535));
        // 사라진 번호는 캡쳐와 같이 주 모니터로 돌아간다
        assert_eq!(on(9), on(0));

        // 주 모니터의 위와 왼쪽에 모니터가 있는 배치 — 원점이 두 축 모두 음수다
        let stacked = [output_at(-1920, 0, 1920, 1080), output_at(0, -1080, 1920, 1080), output_at(0, 0, 1920, 1080)];
        let primary = windows_pointer_target(&stacked, 2).unwrap();
        assert_eq!(primary.virtual_desktop, DesktopPixelRect { left: -1920, top: -1080, width: 3840, height: 2160 });
        assert_eq!(moved_to(0, 0, &primary), (32776, 32782));
        assert_eq!(moved_to(65535, 65535, &primary), (65535, 65535));
        assert_eq!(moved_to(32768, 32768, &primary), (49164, 49174));
        let above = windows_pointer_target(&stacked, 1).unwrap();
        assert_eq!(moved_to(0, 0, &above), (32776, 0));
        assert_eq!(moved_to(65535, 65535, &above), (65535, 32752));

        assert_eq!(windows_pointer_target(&[], 0), None);
    }

    #[test]
    fn dom_buttons_map_to_the_five_windows_buttons() {
        let button = |n, down, primary_button_is_right| match windows_inputs_for_events(&[RemoteInputEvent::Button { n, down }], None, primary_button_is_right, None).0[..] {
            [WindowsInjectedInput::Mouse { dx: 0, dy: 0, mouse_data, flags }] => Some((flags, mouse_data)),
            [] => None,
            ref other => panic!("button {n} became {other:?}"),
        };
        assert_eq!(button(0, true, false), Some((MOUSEEVENTF_LEFTDOWN, 0)));
        assert_eq!(button(0, false, false), Some((MOUSEEVENTF_LEFTUP, 0)));
        assert_eq!(button(1, true, false), Some((MOUSEEVENTF_MIDDLEDOWN, 0)));
        assert_eq!(button(1, false, false), Some((MOUSEEVENTF_MIDDLEUP, 0)));
        assert_eq!(button(2, true, false), Some((MOUSEEVENTF_RIGHTDOWN, 0)));
        assert_eq!(button(2, false, false), Some((MOUSEEVENTF_RIGHTUP, 0)));
        // 뒤로 · 앞으로는 같은 플래그에 번호만 다르다
        assert_eq!(button(3, true, false), Some((MOUSEEVENTF_XDOWN, 1)));
        assert_eq!(button(3, false, false), Some((MOUSEEVENTF_XUP, 1)));
        assert_eq!(button(4, true, false), Some((MOUSEEVENTF_XDOWN, 2)));
        assert_eq!(button(4, false, false), Some((MOUSEEVENTF_XUP, 2)));
        assert_eq!(button(5, true, false), None);
        assert_eq!(button(255, false, false), None);
        // 호스트가 버튼을 바꿔 쓰면 주 버튼(0)이 물리 오른쪽으로 간다. 가운데 · 뒤로 · 앞으로는 그대로다
        assert_eq!(button(0, true, true), Some((MOUSEEVENTF_RIGHTDOWN, 0)));
        assert_eq!(button(2, false, true), Some((MOUSEEVENTF_LEFTUP, 0)));
        assert_eq!(button(1, true, true), Some((MOUSEEVENTF_MIDDLEDOWN, 0)));
        assert_eq!(button(3, true, true), Some((MOUSEEVENTF_XDOWN, 1)));
    }

    #[test]
    fn the_wheel_keeps_its_units_and_flips_only_the_vertical_sign() {
        let wheel = |dx, dy| convert(&[RemoteInputEvent::Wheel { dx, dy }], None);
        let turned = |flags, mouse_data| WindowsInjectedInput::Mouse { dx: 0, dy: 0, mouse_data, flags };
        // DOM 의 아래로(+) 는 Windows 의 음수다
        assert_eq!(wheel(0, 120), (vec![turned(MOUSEEVENTF_WHEEL, -120)], 0));
        assert_eq!(wheel(0, -120), (vec![turned(MOUSEEVENTF_WHEEL, 120)], 0));
        // 가로는 부호가 같다(+ = 오른쪽)
        assert_eq!(wheel(120, 0), (vec![turned(MOUSEEVENTF_HWHEEL, 120)], 0));
        assert_eq!(wheel(-40, 0), (vec![turned(MOUSEEVENTF_HWHEEL, -40)], 0));
        // 한 칸보다 작은 값(트랙패드)도 그대로 — Windows 가 직접 쌓는다
        assert_eq!(wheel(-30, 15), (vec![turned(MOUSEEVENTF_WHEEL, -15), turned(MOUSEEVENTF_HWHEEL, -30)], 0));
        // 움직이지 않은 휠은 넣을 것이 없다 — 버린 것으로 세지도 않는다
        assert_eq!(wheel(0, 0), (Vec::new(), 0));
        assert_eq!(wheel(i16::MIN, i16::MIN), (vec![turned(MOUSEEVENTF_WHEEL, 32768), turned(MOUSEEVENTF_HWHEEL, -32768)], 0));
    }

    #[test]
    fn win32_inputs_carry_the_converted_fields() {
        // x64 의 INPUT 은 40바이트다 — SendInput 의 cbSize 가 이 값과 다르면 호출 전체가 거부된다
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<INPUT>(), 40);
        let key_up = win32_input(&WindowsInjectedInput::Key { scancode: 0x48, flags: KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP });
        assert_eq!(key_up.r#type, INPUT_KEYBOARD);
        let keyboard = unsafe { key_up.Anonymous.ki };
        assert_eq!((keyboard.wVk, keyboard.wScan, keyboard.dwFlags, keyboard.time, keyboard.dwExtraInfo), (0, 0x48, 0x0008 | 0x0001 | 0x0002, 0, 0));

        let wheel_down = win32_input(&WindowsInjectedInput::Mouse { dx: 0, dy: 0, mouse_data: -120, flags: MOUSEEVENTF_WHEEL });
        assert_eq!(wheel_down.r#type, INPUT_MOUSE);
        let mouse = unsafe { wheel_down.Anonymous.mi };
        // 음수 휠은 DWORD 에 2의 보수 그대로 실린다
        assert_eq!((mouse.dx, mouse.dy, mouse.mouseData, mouse.dwFlags), (0, 0, 0xffff_ff88, 0x0800));
        let moved = win32_input(&WindowsInjectedInput::Mouse { dx: 16385, dy: 7, mouse_data: 0, flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK });
        let mouse = unsafe { moved.Anonymous.mi };
        assert_eq!((mouse.dx, mouse.dy, mouse.mouseData, mouse.dwFlags), (16385, 7, 0, 0x0001 | 0x8000 | 0x4000));
    }

    #[test]
    fn dropped_input_is_reported_at_once_and_then_only_as_a_periodic_total() {
        let mut dropped = InjectionDropLog::default();
        let start = Instant::now();
        // 버린 것이 없으면 적을 것도 없다
        assert_eq!(dropped.count(0, 0, None, start), None);
        let first = dropped.count(2, 3, Some(5), start).unwrap();
        assert!(first.contains("2 events could not be converted") && first.contains("3 were not inserted by SendInput (last OS error 5)"), "{first}");
        // 간격 안에서는 세기만 한다
        assert_eq!(dropped.count(1, 0, None, start + Duration::from_secs(1)), None);
        assert_eq!(dropped.count(0, 4, Some(87), start + INJECTION_DROP_REPORT_INTERVAL - Duration::from_millis(1)), None);
        let total = dropped.count(0, 0, None, start + INJECTION_DROP_REPORT_INTERVAL).unwrap();
        assert!(total.contains("1 events could not be converted") && total.contains("4 were not inserted by SendInput (last OS error 87)"), "{total}");
        // 적은 뒤에는 다시 0 부터 센다
        assert_eq!(dropped.count(0, 0, None, start + INJECTION_DROP_REPORT_INTERVAL * 3), None);
    }

    #[test]
    fn the_injector_aims_moves_at_the_captured_display_and_keeps_the_batch_order() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let take_recorded = || std::mem::take(&mut *recorded.lock().unwrap_or_else(|e| e.into_inner()));
        let mut injector = WindowsInputInjector::recording(Arc::clone(&recorded));
        let batch = [RemoteInputEvent::Move { x: 0, y: 0 }, key("ShiftLeft", true), RemoteInputEvent::Button { n: 0, down: true }];
        injector.inject(&batch);
        // 화면을 잡기 전: 이동만 빠진다
        assert_eq!(take_recorded().len(), 2);

        injector.aim_pointer_at(windows_pointer_target(&this_dev_machines_outputs(), 1));
        injector.inject(&batch);
        assert_eq!(
            take_recorded(),
            [
                WindowsInjectedInput::Mouse { dx: 0, dy: 19479, mouse_data: 0, flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK },
                WindowsInjectedInput::Key { scancode: 0x2a, flags: KEYEVENTF_SCANCODE },
                WindowsInjectedInput::Mouse { dx: 0, dy: 0, mouse_data: 0, flags: MOUSEEVENTF_LEFTDOWN },
            ]
        );
    }

    /// 실제 OS 를 읽는다(읽기만 한다): 출력들을 감싼 사각형이 Windows 가 말하는 가상 화면과 같은가.
    #[test]
    fn the_outputs_of_the_real_desktop_span_the_virtual_screen() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
        crate::displays_windows::declare_per_monitor_dpi_awareness();
        let outputs = crate::displays_windows::enumerate_dxgi_display_outputs();
        let Some(spanned) = virtual_desktop_rect_of_outputs(&outputs) else {
            println!("SKIPPED the_outputs_of_the_real_desktop_span_the_virtual_screen: this machine has no display output attached to the desktop");
            return;
        };
        let metric = |index| unsafe { GetSystemMetrics(index) };
        let virtual_screen = DesktopPixelRect { left: metric(SM_XVIRTUALSCREEN), top: metric(SM_YVIRTUALSCREEN), width: metric(SM_CXVIRTUALSCREEN) as u32, height: metric(SM_CYVIRTUALSCREEN) as u32 };
        println!("  virtual screen {virtual_screen:?}, spanned by {} outputs", outputs.len());
        assert_eq!(spanned, virtual_screen);
    }

    /// 실제 자판 배열을 읽는다(읽기만 한다 — 키를 넣지 않는다): 표의 스캔코드를 OS 가 어느 가상 키로 푸는가. `SendInput` 의
    /// SCANCODE 주입이 거치는 것과 같은 배열 표다. 실제로 눌리는지의 증거는 아니다 — 그것은 실기(아래 #[ignore] 시험)의 몫이다.
    #[test]
    fn the_active_keyboard_layout_knows_the_tables_scancodes() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VSC_TO_VK_EX};
        const VK_NUMLOCK: u32 = 0x90;
        // 상위 바이트 0xe0 · 0xe1 = 접두가 붙은 스캔코드
        let virtual_key_of_scancode = |prefixed_scancode: u32| unsafe { MapVirtualKeyW(prefixed_scancode, MAPVK_VSC_TO_VK_EX) };
        let virtual_key = |code: &str| {
            let key = windows_scancode_for_key_code(code).unwrap();
            virtual_key_of_scancode(u32::from(key.scancode) | if key.extended { 0xe000 } else { 0 })
        };
        // 자판 배열과 무관한 키들: Esc · Enter · 왼쪽 Shift · 왼쪽 화살표(E0) · 왼쪽 Win(E0)
        assert_eq!(["Escape", "Enter", "ShiftLeft", "ArrowLeft", "MetaLeft"].map(virtual_key), [0x1b, 0x0d, 0xa0, 0x25, 0x5b]);
        // core 의 keymap 이 표(Chromium)와 다르게 넣는 두 키의 근거: E0 없는 0x45 가 NumLock 이고(표는 그것을 Pause 라 한다),
        // 표가 NumLock 이라 하는 E0 45 는 NumLock 이 아니다
        assert_eq!(virtual_key("NumLock"), VK_NUMLOCK);
        assert_eq!(virtual_key_of_scancode(0x45), VK_NUMLOCK);
        assert_ne!(virtual_key_of_scancode(0xe045), VK_NUMLOCK);
        println!("  scancode E0 45: virtual key {:#04x} · E1 1D (the real Pause key): {:#04x}", virtual_key_of_scancode(0xe045), virtual_key_of_scancode(0xe11d));
        // 실기 확인 대상(설계서 §7.2 한/영 · A57)의 값을 남긴다 — 0 이면 이 배열이 그 스캔코드를 모른다
        for code in ["Lang1", "Lang2", "AltRight", "ControlRight", "PrintScreen", "IntlRo", "IntlYen", "IntlBackslash", "Convert", "NonConvert", "KanaMode", "ContextMenu"] {
            println!("  {code}: virtual key {:#04x}", virtual_key(code));
        }
    }

    /// 실제 입력을 넣는다 — **사용자가 허락했을 때만** 돌린다:
    /// `cargo test -p gpv-remote-agent -- --ignored --nocapture real_input_reaches`
    /// 맨 위 창 하나를 주 모니터에 만들고 그 창 안으로만 넣는다: 이동 · 왼쪽 클릭(이 클릭으로 창이 전경이 된다) · 휠, 그리고 창이
    /// 전경이 된 것을 확인한 뒤에만 글자를 찍지 않는 키들(왼쪽 Shift · 오른쪽 화살표 · 한/영 두 번 · 오른쪽 Ctrl · Pause). 커서는 제자리로 돌린다.
    #[test]
    #[ignore = "injects real input — run only with the user's go-ahead"]
    fn real_input_reaches_a_window_of_this_test_and_nothing_else() {
        use windows_sys::Win32::Foundation::{HWND, POINT};
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetForegroundWindow, PeekMessageW, RegisterClassW, SetCursorPos, ShowWindow, TranslateMessage,
            UnregisterClassW, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WNDCLASSW, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_POPUP,
        };

        const WINDOW_OFFSET_ON_DISPLAY: i32 = 200;
        const WINDOW_WIDTH: i32 = 240;
        const WINDOW_HEIGHT: i32 = 160;
        const STEP_TIMEOUT: Duration = Duration::from_millis(350);

        /// 실패해도 창을 없애고 커서를 되돌린다.
        struct TestWindow {
            window: HWND,
            class_name: Vec<u16>,
            cursor_before: POINT,
        }
        impl Drop for TestWindow {
            fn drop(&mut self) {
                unsafe {
                    SetCursorPos(self.cursor_before.x, self.cursor_before.y);
                    DestroyWindow(self.window);
                    UnregisterClassW(self.class_name.as_ptr(), GetModuleHandleW(std::ptr::null()));
                }
            }
        }
        /// 이 창에 온 메시지를 `done` 이 참이 될 때까지(또는 기한까지) 모은다.
        fn collect_window_messages(window: HWND, seen: &mut Vec<(u32, usize, isize)>, done: impl Fn(&[(u32, usize, isize)]) -> bool) {
            let give_up_at = Instant::now() + STEP_TIMEOUT;
            while !done(seen) && Instant::now() < give_up_at {
                let mut message: MSG = unsafe { std::mem::zeroed() };
                while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
                    if message.hwnd == window {
                        seen.push((message.message, message.wParam, message.lParam));
                    }
                    // 실제 앱의 루프처럼 TranslateMessage 를 거친다 — IME 는 VK_PROCESSKEY 로 가로챈 키를 여기서 처리한다(한/영 토글 포함).
                    unsafe {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let has = |seen: &[(u32, usize, isize)], wanted: u32| seen.iter().any(|(message, _, _)| *message == wanted);

        let started = Instant::now();
        crate::displays_windows::declare_per_monitor_dpi_awareness();
        let outputs = crate::displays_windows::enumerate_dxgi_display_outputs();
        use crate::display_layout::LayoutDisplayOutput;
        let primary_id = outputs.iter().position(DxgiDisplayOutput::is_primary).expect("this machine has no primary display") as u32;
        let pointer = windows_pointer_target(&outputs, primary_id).unwrap();

        let class_name: Vec<u16> = "GpvRemoteAgentInjectionTest\0".encode_utf16().collect();
        let (window_left, window_top) = (pointer.display.left + WINDOW_OFFSET_ON_DISPLAY, pointer.display.top + WINDOW_OFFSET_ON_DISPLAY);
        let test_window = unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(DefWindowProcW);
            class.hInstance = module;
            class.lpszClassName = class_name.as_ptr();
            assert_ne!(RegisterClassW(&class), 0, "the test window class was not registered: {}", std::io::Error::last_os_error());
            // 테두리 없는 창이라 클라이언트 영역 = 창 사각형이다. TOOLWINDOW: 작업 표시줄에 뜨지 않는다.
            let window = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name.as_ptr(),
                class_name.as_ptr(),
                WS_POPUP,
                window_left,
                window_top,
                WINDOW_WIDTH,
                WINDOW_HEIGHT,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module,
                std::ptr::null(),
            );
            assert!(!window.is_null(), "the test window was not created: {}", std::io::Error::last_os_error());
            let mut cursor_before = POINT { x: 0, y: 0 };
            assert_ne!(GetCursorPos(&mut cursor_before), 0, "the cursor position was not read");
            // 전경을 빼앗지 않고 띄운다 — 전경은 아래의 주입된 클릭이 가져온다.
            ShowWindow(window, SW_SHOWNOACTIVATE);
            TestWindow { window, class_name, cursor_before }
        };
        let window = test_window.window;

        REAL_INPUT_ALLOWED_IN_THIS_TEST_PROCESS.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut injector = WindowsInputInjector::sending_to_os();
        injector.aim_pointer_at(Some(pointer));
        let mut seen = Vec::new();

        // 창 한가운데로 — 디스플레이 안의 픽셀을 뷰어가 보내는 0~65535 로 되돌려 넣는다
        let (center_x, center_y) = (WINDOW_WIDTH / 2, WINDOW_HEIGHT / 2);
        let normalized = |pixel_on_display: i32, extent: u32| ((i64::from(pixel_on_display) * 65535 + i64::from(extent - 1) / 2) / i64::from(extent - 1)) as u16;
        let aimed = RemoteInputEvent::Move { x: normalized(WINDOW_OFFSET_ON_DISPLAY + center_x, pointer.display.width), y: normalized(WINDOW_OFFSET_ON_DISPLAY + center_y, pointer.display.height) };
        injector.inject(&[aimed]);
        collect_window_messages(window, &mut seen, |seen| has(seen, WM_MOUSEMOVE));
        // lParam = 클라이언트 좌표(x 하위 16비트, y 상위 16비트). 설계서 I4: 오차 1px 이내
        let landed = seen.iter().filter(|(message, _, _)| *message == WM_MOUSEMOVE).map(|(_, _, position)| ((*position & 0xffff) as i16 as i32, ((*position >> 16) & 0xffff) as i16 as i32)).last();
        let (landed_x, landed_y) = landed.expect("the injected move did not reach the test window");
        println!("  aimed at ({center_x}, {center_y}) of the window, landed at ({landed_x}, {landed_y})");
        assert!((landed_x - center_x).abs() <= 1 && (landed_y - center_y).abs() <= 1, "the pointer landed at ({landed_x}, {landed_y}), not ({center_x}, {center_y})");

        injector.inject(&[RemoteInputEvent::Button { n: 0, down: true }, RemoteInputEvent::Button { n: 0, down: false }]);
        collect_window_messages(window, &mut seen, |seen| has(seen, WM_LBUTTONDOWN) && has(seen, WM_LBUTTONUP));
        assert!(has(&seen, WM_LBUTTONDOWN) && has(&seen, WM_LBUTTONUP), "the injected click did not reach the test window");

        // DOM 의 아래로 한 칸(+120) → WM_MOUSEWHEEL 의 −120(wParam 상위 16비트, 부호 있음)
        injector.inject(&[RemoteInputEvent::Wheel { dx: 0, dy: 120 }]);
        collect_window_messages(window, &mut seen, |seen| has(seen, WM_MOUSEWHEEL));
        let wheel_delta = seen.iter().find(|(message, _, _)| *message == WM_MOUSEWHEEL).map(|(_, turned, _)| ((*turned >> 16) & 0xffff) as i16);
        assert_eq!(wheel_delta, Some(-120), "the injected wheel step did not reach the test window");

        // 키는 전경 창으로 간다 — 이 창이 전경이 아니면 사용자가 쓰던 창에 들어가므로 넣지 않는다
        assert!(unsafe { GetForegroundWindow() } == window, "the test window did not become the foreground window after the injected click — no key was injected");
        // 확장 키는 오른쪽 화살표로 잰다 — 오른쪽 Ctrl 은 한국어 배열에서 한자 키라 IME 가 keydown 을 하나 더 만든다(2026-11-30 실측:
        // 스캔코드 (0x1d, 확장) keydown 두 번). 그 키는 아래에서 가상 키만 찍고 단언하지 않는다(설계서 Q41).
        injector.inject(&[key("ShiftLeft", true), key("ShiftLeft", false), key("ArrowRight", true), key("ArrowRight", false)]);
        let key_messages = |seen: &[(u32, usize, isize)], wanted: u32| -> Vec<(isize, isize)> {
            // lParam: 16~23 비트 = 스캔코드, 24 비트 = 확장 키
            seen.iter().filter(|(message, _, _)| *message == wanted).map(|(_, _, detail)| ((*detail >> 16) & 0xff, (*detail >> 24) & 1)).collect()
        };
        collect_window_messages(window, &mut seen, |seen| key_messages(seen, WM_KEYUP).len() >= 2);
        assert_eq!(key_messages(&seen, WM_KEYDOWN), [(0x2a, 0), (0x4d, 1)]);
        assert_eq!(key_messages(&seen, WM_KEYUP), [(0x2a, 0), (0x4d, 1)]);

        // 툴바 [한/영](VK_HANGUL) — 이 창의 IME 변환 모드에서 한글(NATIVE) 비트가 뒤집히는지 본다. 두 번 넣어 처음 상태로 돌린다.
        let hangul_mode = || unsafe {
            use windows_sys::Win32::UI::Input::Ime::{ImmGetContext, ImmGetConversionStatus, ImmReleaseContext, IME_CMODE_NATIVE};
            let context = ImmGetContext(window);
            assert!(!context.is_null(), "the test window has no IME context — the Hangul toggle cannot be checked on this machine");
            let (mut conversion, mut sentence) = (0, 0);
            let read = ImmGetConversionStatus(context, &mut conversion, &mut sentence);
            ImmReleaseContext(window, context);
            assert_ne!(read, 0, "the IME conversion mode was not read");
            conversion & IME_CMODE_NATIVE != 0
        };
        let key_lines = |seen: &[(u32, usize, isize)]| -> Vec<String> {
            seen.iter()
                .filter(|(message, _, _)| matches!(*message, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP))
                .map(|(message, virtual_key, detail)| format!("0x{message:04x} vk=0x{virtual_key:02x} scan=0x{:02x} ext={}", (*detail >> 16) & 0xff, (*detail >> 24) & 1))
                .collect()
        };
        let hangul_before = hangul_mode();
        println!("  VK_HANGUL goes in with scancode/E0 {:?}", windows_scancode_for_virtual_key(VK_HANGUL));
        for expected in [!hangul_before, hangul_before] {
            seen.clear();
            injector.inject(&[RemoteInputEvent::HangulToggle]);
            let flipped_at = Instant::now() + STEP_TIMEOUT;
            while hangul_mode() != expected && Instant::now() < flipped_at {
                collect_window_messages(window, &mut seen, |_| false);
            }
            // 판정보다 먼저 찍는다 — 빨갛게 끝나도 창이 무엇을 받았는지 남아야 원인을 가른다
            println!("  Hangul toggle → window got {:?}, Hangul mode now {} (want {expected})", key_lines(&seen), hangul_mode());
            assert_eq!(hangul_mode(), expected, "the toolbar Hangul toggle did not switch the IME of the test window (Hangul mode before: {hangul_before})");
        }
        println!("  toolbar Hangul toggle switched the IME and back (Hangul mode before: {hangul_before})");

        seen.clear();
        injector.inject(&[key("ControlRight", true), key("ControlRight", false)]);
        collect_window_messages(window, &mut seen, |seen| has(seen, WM_KEYUP));
        // 창 메시지의 wParam 은 좌우를 가르지 않는 VK_CONTROL(0x11)이다. 한국어 배열에서 스캔코드로 넣었을 때는 VK_PROCESSKEY + VK_HANJA 였다.
        println!("  ControlRight → window got {:?}", key_lines(&seen));
        let right_control: Vec<(u32, usize, isize, isize)> = seen
            .iter()
            .filter(|(message, _, _)| matches!(*message, WM_KEYDOWN | WM_KEYUP))
            .map(|(message, virtual_key, detail)| (*message, *virtual_key, (*detail >> 16) & 0xff, (*detail >> 24) & 1))
            .collect();
        assert_eq!(right_control, [(WM_KEYDOWN, 0x11, 0x1d, 1), (WM_KEYUP, 0x11, 0x1d, 1)], "the right Ctrl did not reach the test window as a Ctrl key");

        // Pause — 스캔코드로는 넣을 수 없어 VK_PAUSE 로 간다. 글자를 찍지 않는 키다. 스캔코드 칸은 찍기만 한다(0 이 그대로 오는지 · OS 가 채우는지).
        seen.clear();
        injector.inject(&[key("Pause", true), key("Pause", false)]);
        collect_window_messages(window, &mut seen, |seen| has(seen, WM_KEYUP));
        println!("  Pause → window got {:?}", key_lines(&seen));
        let pause: Vec<(u32, usize)> = seen.iter().filter(|(message, _, _)| matches!(*message, WM_KEYDOWN | WM_KEYUP)).map(|(message, virtual_key, _)| (*message, *virtual_key)).collect();
        assert_eq!(pause, [(WM_KEYDOWN, 0x13), (WM_KEYUP, 0x13)], "Pause did not reach the test window as VK_PAUSE");

        drop(test_window);
        let elapsed = started.elapsed();
        println!("  real input injection checked in {elapsed:?}");
        assert!(elapsed < Duration::from_secs(2), "the real injection test took {elapsed:?}");
    }
}
