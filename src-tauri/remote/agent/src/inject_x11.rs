//! 원격 입력을 X11 에 넣는다(설계서 §7.2~§7.4 의 X11 판): `RemoteInputEvent` → XTEST `FakeInput`.
//!
//! 변환은 순수 함수(`x11_inputs_for_events`)이고 X 서버에 보내는 곳은 `send_inputs_to_x11` 하나다. 테스트는 변환 결과를 모으는
//! 싱크로 돈다. XTEST 로 넣은 입력은 실제 장치의 것처럼 키보드 포커스 · 포인터 아래 창으로 간다 — 받는 쪽이 가려 버리는 장치가
//! 없어 Windows 의 UIPI 같은 "조용히 버려짐"이 없다.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpv_remote_core::keymap::{evdev_keycode_for_key_code, host_injects_key_repeat, input_batch_has_lock_state, lock_keys_to_toggle, LockKeyStates};
use gpv_remote_core::pointer::{display_pixel_from_normalized, DesktopPixelRect, WheelStepAccumulator};
use gpv_remote_core::wire::{RemoteInputEvent, RemoteOs};
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT};
use x11rb::protocol::xtest::ConnectionExt as _;

use crate::displays_x11::X11DisplayConnection;

/// XKB 의 evdev 규칙: X 키코드 = evdev 키코드 + 8. X 키코드는 8~255 다 — 넘는 evdev 코드는 X11 로 넣을 수 없다.
const EVDEV_TO_X11_KEYCODE_OFFSET: u16 = 8;
/// `XK_Hangul` — 툴바 [한/영]을 넣을 키를 호스트의 키 배치에서 찾는 keysym.
const XK_HANGUL: u32 = 0xff31;

// X 의 포인터 버튼 번호. 휠은 버튼 4~7 의 누름 · 뗌 한 번이 한 칸이다.
const X11_BUTTON_WHEEL_UP: u8 = 4;
const X11_BUTTON_WHEEL_DOWN: u8 = 5;
const X11_BUTTON_WHEEL_LEFT: u8 = 6;
const X11_BUTTON_WHEEL_RIGHT: u8 = 7;

/// `FakeInput` 하나의 내용. 키코드와 좌표가 들어 있어 출하 빌드에는 Debug 를 달지 않는다(§11.6).
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) enum X11InjectedInput {
    Key { keycode: u8, press: bool },
    Button { button: u8, press: bool },
    /// 루트 창 좌표.
    Motion { x: i16, y: i16 },
}

fn x11_keycode_for_key_code(code: &str) -> Option<u8> {
    u8::try_from(evdev_keycode_for_key_code(code)? + EVDEV_TO_X11_KEYCODE_OFFSET).ok()
}

/// DOM `MouseEvent.button` → X 버튼. DOM 은 주 · 가운데 · 보조(0 · 1 · 2)이고 X 는 왼쪽 · 가운데 · 오른쪽(1 · 2 · 3)이다 — 순서가
/// 같다. 뒤로 · 앞으로(3 · 4)는 휠(4~7) 다음의 8 · 9 다. 왼손잡이 설정(`xmodmap` 의 버튼 바꿈)은 보정하지 않는다 — XTEST 장치에
/// 그 매핑이 걸리는지 재지 않았다.
fn x11_button_for_dom_button(button: u8) -> Option<u8> {
    match button {
        0 => Some(1),
        1 => Some(2),
        2 => Some(3),
        3 => Some(8),
        4 => Some(9),
        _ => None,
    }
}

fn push_x11_click(inputs: &mut Vec<X11InjectedInput>, button: u8, clicks: i32) {
    for _ in 0..clicks.unsigned_abs() {
        inputs.push(X11InjectedInput::Button { button, press: true });
        inputs.push(X11InjectedInput::Button { button, press: false });
    }
}

/// 이벤트 하나를 `inputs` 에 잇는다. false = 바꿀 수 없어 버렸다(표에 없는 키 · X 키코드 범위 밖 · 모르는 버튼 · 모르는 종류 ·
/// 기준 모니터가 없는 이동 · 호스트 배치에 한/영 키가 없는 [한/영]).
/// `host_locks` = 묶음 앞에서 읽은 호스트의 Lock 켜짐(묶음에 `LockState` 가 있을 때만) — 이 묶음에서 넣은 Lock 키 누름을 따라 고친다.
fn push_x11_inputs_for_event(
    event: &RemoteInputEvent,
    pointer: Option<DesktopPixelRect>,
    wheel: &mut WheelStepAccumulator,
    hangul_keycode: Option<u8>,
    host_locks: &mut Option<LockKeyStates>,
    inputs: &mut Vec<X11InjectedInput>,
) -> bool {
    match event {
        RemoteInputEvent::Key { code, down, repeat } => {
            let Some(keycode) = x11_keycode_for_key_code(code) else { return false };
            if let Some(locks) = host_locks {
                locks.note_injected_key(code, *down, *repeat);
            }
            // 포커스를 가진 클라이언트가 눌린 키를 스스로 반복한다 — 뷰어의 반복까지 넣으면 두 배가 된다. 버린 것으로 세지 않는다.
            if *repeat && !host_injects_key_repeat(RemoteOs::Linux) {
                return true;
            }
            inputs.push(X11InjectedInput::Key { keycode, press: *down });
        }
        RemoteInputEvent::Move { x, y } => {
            let Some(monitor) = pointer else { return false };
            let (pixel_x, pixel_y) = display_pixel_from_normalized(*x, *y, monitor);
            let to_wire = |pixel: i32| pixel.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            inputs.push(X11InjectedInput::Motion { x: to_wire(pixel_x), y: to_wire(pixel_y) });
        }
        RemoteInputEvent::Button { n, down } => {
            let Some(button) = x11_button_for_dom_button(*n) else { return false };
            inputs.push(X11InjectedInput::Button { button, press: *down });
        }
        RemoteInputEvent::Wheel { dx, dy } => {
            // X 의 휠은 칸 단위뿐이다 — 한 칸(120)보다 작은 값(트랙패드)은 쌓아 두었다가 한 칸이 차면 넣는다. 와이어(DOM)의
            // dy > 0 은 아래로(버튼 5), dx > 0 은 오른쪽(버튼 7)이다.
            let (steps_x, steps_y) = wheel.add(*dx, *dy);
            push_x11_click(inputs, if steps_y > 0 { X11_BUTTON_WHEEL_DOWN } else { X11_BUTTON_WHEEL_UP }, steps_y);
            push_x11_click(inputs, if steps_x > 0 { X11_BUTTON_WHEEL_RIGHT } else { X11_BUTTON_WHEEL_LEFT }, steps_x);
        }
        // SAS 는 Windows 호스트만 낸다 — 세션 가드가 로그에 적었다.
        RemoteInputEvent::SecureAttention => {}
        RemoteInputEvent::HangulToggle => {
            // X11 에는 배치와 무관하게 IME 를 토글하는 가상 키(Windows 의 VK_HANGUL)가 없다. 한국어 IME(ibus-hangul · fcitx5-hangul)는
            // keysym Hangul 을 토글 키로 받는 것이 기본이라, 지금 키 배치에서 그 keysym 을 내는 키를 눌렀다 뗀다. 그런 키가 없는
            // 배치(한국어 배치를 쓰지 않는 호스트)에서는 넣을 것이 없다 — 버리고 센다. **실기 미실측**: IME 가 실제로 바뀌는지.
            let Some(keycode) = hangul_keycode else { return false };
            inputs.push(X11InjectedInput::Key { keycode, press: true });
            inputs.push(X11InjectedInput::Key { keycode, press: false });
        }
        RemoteInputEvent::LockState { caps, num } => {
            // 읽지 못한 묶음(X 서버가 답하지 않았다)은 맞추지 않는다 — 모르는 채 누르면 맞던 것이 어긋난다
            let Some(host) = *host_locks else { return false };
            for code in lock_keys_to_toggle(host, LockKeyStates { caps: *caps, num: *num }) {
                for down in [true, false] {
                    push_x11_inputs_for_event(&RemoteInputEvent::Key { code: code.into(), down, repeat: false }, pointer, wheel, hangul_keycode, host_locks, inputs);
                }
            }
        }
        RemoteInputEvent::Unknown => return false,
    }
    true
}

/// (넣을 입력들, 바꾸지 못해 버린 이벤트 수). 묶음 크기와 권한은 세션 가드가 먼저 걸렀다(`SessionGuard::inject`).
fn x11_inputs_for_events(
    events: &[RemoteInputEvent],
    pointer: Option<DesktopPixelRect>,
    wheel: &mut WheelStepAccumulator,
    hangul_keycode: Option<u8>,
    mut host_locks: Option<LockKeyStates>,
) -> (Vec<X11InjectedInput>, usize) {
    let mut inputs = Vec::with_capacity(events.len());
    let not_converted = events.iter().filter(|event| !push_x11_inputs_for_event(event, pointer, wheel, hangul_keycode, &mut host_locks, &mut inputs)).count();
    (inputs, not_converted)
}

/// 수식키 표(`GetModifierMapping`)에서 그 키코드가 걸린 수식키의 마스크. Num Lock 이 어느 수식키(대개 Mod2)인지는 배치가 정한다.
fn x11_modifier_mask_of_keycode(keycodes_per_modifier: u8, keycodes: &[u8], keycode: u8) -> Option<u16> {
    let per_modifier = usize::from(keycodes_per_modifier).max(1);
    let index = keycodes.iter().position(|held| *held == keycode)?;
    u16::try_from(index / per_modifier).ok().filter(|modifier| *modifier < 8).map(|modifier| 1 << modifier)
}

/// 지금 호스트의 Caps Lock · Num Lock 켜짐 — 코어 프로토콜의 포인터 질의가 주는 수식키 상태(잠긴 수식키 포함)에서 읽는다. XKB 확장
/// (`XkbGetState`)은 x11rb 의 그 기능을 새로 켜야 해서 쓰지 않는다. None = X 서버가 답하지 않았다.
fn x11_host_lock_keys(x: &X11DisplayConnection) -> Option<LockKeyStates> {
    let pointer = x.conn.query_pointer(x.root).map_err(ReplyError::from).and_then(|cookie| cookie.reply());
    let modifiers = x.conn.get_modifier_mapping().map_err(ReplyError::from).and_then(|cookie| cookie.reply());
    match (pointer, modifiers) {
        (Ok(pointer), Ok(modifiers)) => {
            let state = u16::from(pointer.mask);
            let num_mask = x11_keycode_for_key_code("NumLock").and_then(|keycode| x11_modifier_mask_of_keycode(modifiers.keycodes_per_modifier(), &modifiers.keycodes, keycode));
            Some(LockKeyStates { caps: Some(state & u16::from(KeyButMask::LOCK) != 0), num: num_mask.map(|mask| state & mask != 0) })
        }
        (Err(error), _) | (_, Err(error)) => {
            agent_log!("the lock key state of the X display {} was not read, so Caps Lock and Num Lock are not aligned: {error}", x.display_name);
            None
        }
    }
}

/// `GetKeyboardMapping` 의 답에서 그 keysym 을 내는 첫 키코드(어느 칸이든 — Shift · 그룹 칸 포함).
fn x11_keycode_for_keysym(min_keycode: u8, keysyms_per_keycode: u8, keysyms: &[u32], wanted: u32) -> Option<u8> {
    let per_keycode = usize::from(keysyms_per_keycode).max(1);
    let index = keysyms.iter().position(|keysym| *keysym == wanted)?;
    u8::try_from(usize::from(min_keycode) + index / per_keycode).ok()
}

/// 지금 키 배치에서 `XK_Hangul` 을 내는 키. 툴바를 누를 때마다 묻는다 — 드물게 오는 이벤트이고, 세션 도중 배치가 바뀌어도 따라간다.
fn x11_hangul_keycode(x: &X11DisplayConnection) -> Option<u8> {
    let setup = x.conn.setup();
    let (min_keycode, max_keycode) = (setup.min_keycode, setup.max_keycode);
    match x.conn.get_keyboard_mapping(min_keycode, max_keycode - min_keycode + 1).map_err(ReplyError::from).and_then(|cookie| cookie.reply()) {
        Ok(mapping) => x11_keycode_for_keysym(min_keycode, mapping.keysyms_per_keycode, &mapping.keysyms, XK_HANGUL),
        Err(error) => {
            agent_log!("the keyboard mapping of the X display {} was not read, so the Hangul toggle is dropped: {error}", x.display_name);
            None
        }
    }
}

/// 한 묶음을 보내고 서버가 받았는지 한 번의 왕복으로 확인한다(모든 요청이 앞서 나가 있어 첫 확인 하나가 끝까지 동기화한다).
/// 돌려주는 것은 서버가 거부했거나 보내지 못한 수와 마지막 오류.
fn send_inputs_to_x11(x: &X11DisplayConnection, inputs: &[X11InjectedInput]) -> (usize, Option<String>) {
    let mut cookies = Vec::with_capacity(inputs.len());
    let mut last_error = None;
    let mut not_inserted = 0;
    for input in inputs {
        let (event_type, detail, root_x, root_y) = match *input {
            X11InjectedInput::Key { keycode, press } => (if press { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, keycode, 0, 0),
            X11InjectedInput::Button { button, press } => (if press { BUTTON_PRESS_EVENT } else { BUTTON_RELEASE_EVENT }, button, 0, 0),
            // detail 0 = 절대 좌표.
            X11InjectedInput::Motion { x: root_x, y: root_y } => (MOTION_NOTIFY_EVENT, 0, root_x, root_y),
        };
        // time 0 = CurrentTime(지금 넣는다), deviceid 0 = XTEST 의 기본 장치.
        match x.conn.xtest_fake_input(event_type, detail, 0, x.root, root_x, root_y, 0) {
            Ok(cookie) => cookies.push(cookie),
            Err(error) => {
                not_inserted += 1;
                last_error = Some(error.to_string());
            }
        }
    }
    for cookie in cookies {
        if let Err(error) = cookie.check() {
            not_inserted += 1;
            last_error = Some(error.to_string());
        }
    }
    (not_inserted, last_error)
}

enum X11InputSink {
    Xtest(Arc<X11DisplayConnection>),
    #[cfg(test)]
    Recorded(Arc<std::sync::Mutex<Vec<X11InjectedInput>>>),
}

/// 버린 입력을 로그에 적는 간격(Windows 와 같다 — 입력은 초당 수백 건이다).
const INJECTION_DROP_REPORT_INTERVAL: Duration = Duration::from_secs(10);

/// 버린 입력은 내용 없이 수만 센다(§11.6).
#[derive(Default)]
struct X11InjectionDropLog {
    not_converted: u64,
    not_inserted: u64,
    last_error: Option<String>,
    last_reported: Option<Instant>,
}

impl X11InjectionDropLog {
    /// 돌려주는 것은 지금 로그에 적을 줄 — 처음 버린 때 바로, 그 뒤로는 간격마다 그동안의 합계를.
    fn count(&mut self, not_converted: usize, not_inserted: usize, error: Option<String>, now: Instant) -> Option<String> {
        self.not_converted += not_converted as u64;
        self.not_inserted += not_inserted as u64;
        if error.is_some() {
            self.last_error = error;
        }
        let pending = self.not_converted + self.not_inserted > 0;
        let due = self.last_reported.is_none_or(|last| now.saturating_duration_since(last) >= INJECTION_DROP_REPORT_INTERVAL);
        if !pending || !due {
            return None;
        }
        let report = format!(
            "input was dropped: {} events could not be converted (unknown key or button, no captured monitor to aim the pointer at, or no Hangul key in the host's keymap), {} were not taken by the X server (last error: {})",
            self.not_converted,
            self.not_inserted,
            self.last_error.as_deref().unwrap_or("none")
        );
        *self = Self { last_reported: Some(now), ..Self::default() };
        Some(report)
    }
}

pub(crate) struct X11InputInjector {
    sink: X11InputSink,
    /// 마지막 `CaptureStart` 가 고른 모니터(루트 창 좌표). 없으면 이동을 환산할 기준이 없다 — 화면을 보내기 전에 온 이동은 버린다.
    pointer: Option<DesktopPixelRect>,
    wheel: WheelStepAccumulator,
    dropped: X11InjectionDropLog,
}

impl X11InputInjector {
    pub(crate) fn sending_to(x: Arc<X11DisplayConnection>) -> Self {
        Self { sink: X11InputSink::Xtest(x), pointer: None, wheel: WheelStepAccumulator::new(), dropped: X11InjectionDropLog::default() }
    }

    #[cfg(test)]
    pub(crate) fn recording(recorded: Arc<std::sync::Mutex<Vec<X11InjectedInput>>>) -> Self {
        Self { sink: X11InputSink::Recorded(recorded), pointer: None, wheel: WheelStepAccumulator::new(), dropped: X11InjectionDropLog::default() }
    }

    pub(crate) fn aim_pointer_at(&mut self, monitor: Option<DesktopPixelRect>) {
        self.pointer = monitor;
    }

    pub(crate) fn inject(&mut self, events: &[RemoteInputEvent]) {
        let wants_hangul = events.iter().any(|event| matches!(event, RemoteInputEvent::HangulToggle));
        let hangul_keycode = match &self.sink {
            X11InputSink::Xtest(x) if wants_hangul => x11_hangul_keycode(x),
            X11InputSink::Xtest(_) => None,
            // 기록 싱크에는 키 배치가 없다 — 한국어 배치의 한/영 키(evdev 122 = Lang1 자리)를 쓴다.
            #[cfg(test)]
            X11InputSink::Recorded(_) => Some(130),
        };
        let host_locks = match &self.sink {
            X11InputSink::Xtest(x) if input_batch_has_lock_state(events) => x11_host_lock_keys(x),
            X11InputSink::Xtest(_) => None,
            // 기록 싱크에는 키보드가 없다 — 흔한 상태(Caps 꺼짐 · Num 켜짐)로 친다
            #[cfg(test)]
            X11InputSink::Recorded(_) => Some(LockKeyStates { caps: Some(false), num: Some(true) }),
        };
        let (inputs, not_converted) = x11_inputs_for_events(events, self.pointer, &mut self.wheel, hangul_keycode, host_locks);
        let (not_inserted, error) = match &self.sink {
            X11InputSink::Xtest(x) => send_inputs_to_x11(x, &inputs),
            #[cfg(test)]
            X11InputSink::Recorded(recorded) => {
                recorded.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&inputs);
                (0, None)
            }
        };
        if let Some(report) = self.dropped.count(not_converted, not_inserted, error, Instant::now()) {
            agent_log!("{report}");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down, repeat: false }
    }

    fn convert(events: &[RemoteInputEvent], pointer: Option<DesktopPixelRect>, hangul_keycode: Option<u8>) -> (Vec<X11InjectedInput>, usize) {
        x11_inputs_for_events(events, pointer, &mut WheelStepAccumulator::new(), hangul_keycode, None)
    }

    fn press(keycode: u8) -> X11InjectedInput {
        X11InjectedInput::Key { keycode, press: true }
    }

    fn click(button: u8) -> [X11InjectedInput; 2] {
        [X11InjectedInput::Button { button, press: true }, X11InjectedInput::Button { button, press: false }]
    }

    #[test]
    fn keys_go_in_as_evdev_codes_plus_eight_and_repeats_are_left_to_the_client() {
        // 값은 X 서버의 evdev 키 배치(`xmodmap -pk`)에서 그 키의 키코드다
        let (inputs, dropped) = convert(&[key("KeyA", true), key("KeyA", false), key("Escape", true), key("ArrowUp", true), key("ControlRight", true), key("Pause", true), key("Lang1", true)], None, None);
        assert_eq!(dropped, 0);
        assert_eq!(inputs, [press(38), X11InjectedInput::Key { keycode: 38, press: false }, press(9), press(111), press(105), press(127), press(130)]);
        // 누르고 있는 Backspace 의 반복은 넣지 않는다 — 버린 것으로도 세지 않는다
        let held = RemoteInputEvent::Key { code: "Backspace".into(), down: true, repeat: true };
        assert_eq!(convert(&[key("Backspace", true), held.clone(), held], None, None), (vec![press(22)], 0));
        // 표에 없는 키는 버리고 센다
        assert_eq!(convert(&[key("NotAKey", true)], None, None), (Vec::new(), 1));
    }

    #[test]
    fn dom_buttons_map_to_x_buttons_one_two_three_eight_nine() {
        let button = |n| convert(&[RemoteInputEvent::Button { n, down: true }], None, None).0;
        assert_eq!([0, 1, 2, 3, 4].map(button), [1, 2, 3, 8, 9].map(|b| vec![X11InjectedInput::Button { button: b, press: true }]));
        assert_eq!(convert(&[RemoteInputEvent::Button { n: 2, down: false }], None, None).0, [X11InjectedInput::Button { button: 3, press: false }]);
        assert_eq!(convert(&[RemoteInputEvent::Button { n: 5, down: true }, RemoteInputEvent::Unknown], None, None), (Vec::new(), 2));
    }

    #[test]
    fn the_wheel_clicks_buttons_four_to_seven_and_keeps_the_remainder() {
        let mut wheel = WheelStepAccumulator::new();
        let mut turn = |dx, dy| x11_inputs_for_events(&[RemoteInputEvent::Wheel { dx, dy }], None, &mut wheel, None, None);
        // DOM 의 아래로(+) = 버튼 5, 위로 = 4, 오른쪽(+) = 7, 왼쪽 = 6
        assert_eq!(turn(0, 120), (click(5).to_vec(), 0));
        assert_eq!(turn(0, -240), ([click(4), click(4)].concat(), 0));
        assert_eq!(turn(120, 0), (click(7).to_vec(), 0));
        assert_eq!(turn(-120, 0), (click(6).to_vec(), 0));
        // 트랙패드의 반 칸 둘이 한 칸이 된다 — 아직 차지 않은 칸은 넣을 것이 없고 버린 것도 아니다
        assert_eq!(turn(0, 60), (Vec::new(), 0));
        assert_eq!(turn(0, 60), (click(5).to_vec(), 0));
        assert_eq!(turn(-30, 15), (Vec::new(), 0));
    }

    #[test]
    fn moves_land_inside_the_captured_monitor_in_root_coordinates() {
        let right = DesktopPixelRect { left: 1920, top: 0, width: 2560, height: 1440 };
        let moved = |x, y| convert(&[RemoteInputEvent::Move { x, y }], Some(right), None).0;
        assert_eq!(moved(0, 0), [X11InjectedInput::Motion { x: 1920, y: 0 }]);
        // 끝값은 마지막 픽셀이다 — 옆 모니터로 넘어가지 않는다
        assert_eq!(moved(65535, 65535), [X11InjectedInput::Motion { x: 1920 + 2559, y: 1439 }]);
        assert_eq!(moved(32768, 32768), [X11InjectedInput::Motion { x: 1920 + 1280, y: 720 }]);
        // 화면을 잡기 전의 이동은 어느 모니터의 자리인지 모른다
        assert_eq!(convert(&[RemoteInputEvent::Move { x: 1, y: 1 }], None, None), (Vec::new(), 1));
        // X 좌표(i16)를 넘는 사각형도 범위 안으로 묶는다
        let beyond = DesktopPixelRect { left: 32000, top: 0, width: 4000, height: 10 };
        assert_eq!(convert(&[RemoteInputEvent::Move { x: 65535, y: 0 }], Some(beyond), None).0, [X11InjectedInput::Motion { x: i16::MAX, y: 0 }]);
    }

    #[test]
    fn the_toolbar_hangul_toggle_presses_the_hangul_key_or_is_dropped_without_one() {
        assert_eq!(convert(&[RemoteInputEvent::HangulToggle], None, Some(130)), (vec![press(130), X11InjectedInput::Key { keycode: 130, press: false }], 0));
        assert_eq!(convert(&[RemoteInputEvent::HangulToggle], None, None), (Vec::new(), 1));
    }

    #[test]
    fn lock_state_presses_only_the_lock_keys_that_differ_from_the_host() {
        // Caps Lock = evdev 58 + 8, Num Lock = evdev 69 + 8
        let pressed = |keycode| [press(keycode), X11InjectedInput::Key { keycode, press: false }];
        let lock = |caps, num| RemoteInputEvent::LockState { caps, num };
        let host = Some(LockKeyStates { caps: Some(false), num: Some(true) });
        let convert_with = |events: &[RemoteInputEvent], host_locks| x11_inputs_for_events(events, None, &mut WheelStepAccumulator::new(), None, host_locks);
        assert_eq!(convert_with(&[lock(Some(false), Some(true))], host), (Vec::new(), 0));
        assert_eq!(convert_with(&[lock(Some(true), Some(false))], host), ([pressed(66), pressed(77)].concat(), 0));
        // 같은 묶음에서 앞서 넣은 Caps Lock 누름을 따른다
        assert_eq!(convert_with(&[key("CapsLock", true), key("CapsLock", false), lock(Some(true), Some(true))], host), (pressed(66).to_vec(), 0));
        // X 서버가 답하지 않은 묶음은 맞추지 않고 센다
        assert_eq!(convert_with(&[lock(Some(true), Some(true))], None), (Vec::new(), 1));
        // Num Lock 이 걸린 수식키의 마스크 — 줄은 Shift · Lock · Control · Mod1 · Mod2 순, 여기서는 다섯째 줄(Mod2)
        assert_eq!(x11_modifier_mask_of_keycode(2, &[50, 62, 66, 0, 37, 105, 64, 108, 77, 0], 77), Some(1 << 4));
        assert_eq!(x11_modifier_mask_of_keycode(2, &[50, 62, 66, 0], 77), None);
    }

    #[test]
    fn the_hangul_keysym_is_found_in_any_column_of_the_keymap() {
        // 키코드 8 부터 칸 넷씩: 9 = Escape, 130 = Hangul(한국어 배치), 108 = Alt_R 의 셋째 칸에 Hangul(일부 배치)
        let mut keysyms = vec![0u32; (255 - 8 + 1) * 4];
        keysyms[(9 - 8) * 4] = 0xff1b;
        keysyms[(130 - 8) * 4] = XK_HANGUL;
        assert_eq!(x11_keycode_for_keysym(8, 4, &keysyms, XK_HANGUL), Some(130));
        keysyms[(130 - 8) * 4] = 0;
        keysyms[(108 - 8) * 4 + 2] = XK_HANGUL;
        assert_eq!(x11_keycode_for_keysym(8, 4, &keysyms, XK_HANGUL), Some(108));
        assert_eq!(x11_keycode_for_keysym(8, 4, &[0; 16], XK_HANGUL), None);
    }

    #[test]
    fn dropped_input_is_reported_at_once_and_then_only_as_a_periodic_total() {
        let mut dropped = X11InjectionDropLog::default();
        let start = Instant::now();
        assert_eq!(dropped.count(0, 0, None, start), None);
        let first = dropped.count(2, 1, Some("BadValue".into()), start).unwrap();
        assert!(first.contains("2 events could not be converted") && first.contains("1 were not taken by the X server (last error: BadValue)"), "{first}");
        assert_eq!(dropped.count(1, 0, None, start + Duration::from_secs(1)), None);
        let total = dropped.count(0, 0, None, start + INJECTION_DROP_REPORT_INTERVAL).unwrap();
        assert!(total.contains("1 events could not be converted") && total.contains("0 were not taken"), "{total}");
    }

    #[test]
    fn the_injector_aims_moves_at_the_captured_monitor_and_keeps_the_batch_order() {
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let take_recorded = || std::mem::take(&mut *recorded.lock().unwrap_or_else(|e| e.into_inner()));
        let mut injector = X11InputInjector::recording(Arc::clone(&recorded));
        let batch = [RemoteInputEvent::Move { x: 0, y: 0 }, key("ShiftLeft", true), RemoteInputEvent::Button { n: 0, down: true }, RemoteInputEvent::HangulToggle];
        injector.inject(&batch);
        // 화면을 잡기 전: 이동만 빠진다
        assert_eq!(take_recorded().len(), 4);
        injector.aim_pointer_at(Some(DesktopPixelRect { left: 1920, top: 0, width: 1920, height: 1080 }));
        injector.inject(&batch);
        assert_eq!(
            take_recorded(),
            [
                X11InjectedInput::Motion { x: 1920, y: 0 },
                press(50),
                X11InjectedInput::Button { button: 1, press: true },
                press(130),
                X11InjectedInput::Key { keycode: 130, press: false },
            ]
        );
    }
}
