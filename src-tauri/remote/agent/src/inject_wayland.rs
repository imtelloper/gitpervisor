//! 원격 입력을 Wayland 에 넣는다(설계서 §7.2~§7.4 의 Wayland 판): `RemoteInputEvent` → 포털 `NotifyPointer*` · `NotifyKeyboard*`.
//!
//! 변환은 순수 함수(`wayland_inputs_for_events`)이고 보내는 곳은 포털 세션(`portal_linux`) 하나다. 테스트는 변환 결과를 모으는
//! 싱크로 돈다. 포털 입력은 컴포지터가 실제 장치의 것처럼 키보드 포커스 · 포인터 아래 창으로 보낸다.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpv_remote_core::keymap::{evdev_keycode_for_key_code, host_injects_key_repeat};
use gpv_remote_core::pointer::{stream_position_from_normalized, WheelStepAccumulator};
use gpv_remote_core::wire::{RemoteInputEvent, RemoteOs};

use crate::portal_linux::{PortalRemoteDesktopSession, PortalStream, PORTAL_DEVICE_KEYBOARD, PORTAL_DEVICE_POINTER};

/// `XK_Hangul` — 툴바 [한/영].
const XK_HANGUL: i32 = 0xff31;

// linux/input-event-codes.h 의 마우스 버튼.
const BTN_LEFT: i32 = 0x110;
const BTN_RIGHT: i32 = 0x111;
const BTN_MIDDLE: i32 = 0x112;
const BTN_SIDE: i32 = 0x113;
const BTN_EXTRA: i32 = 0x114;

/// `NotifyPointerAxisDiscrete` 의 축.
const PORTAL_AXIS_VERTICAL: u32 = 0;
const PORTAL_AXIS_HORIZONTAL: u32 = 1;

/// 포털 호출 하나의 내용. 키코드와 좌표가 들어 있어 출하 빌드에는 Debug 를 달지 않는다(§11.6).
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) enum WaylandInjectedInput {
    Keycode { evdev: i32, press: bool },
    Keysym { keysym: i32, press: bool },
    Button { evdev_button: i32, press: bool },
    /// 그 스트림(node)의 `size` 좌표.
    Motion { stream: u32, x: f64, y: f64 },
    /// 한 칸(±1). 양수 = 아래 · 오른쪽.
    AxisDiscrete { axis: u32, step: i32 },
}

impl WaylandInjectedInput {
    /// 포털이 이 입력을 받으려면 허락받아야 하는 장치 비트.
    fn needs_device(self) -> u32 {
        match self {
            Self::Keycode { .. } | Self::Keysym { .. } => PORTAL_DEVICE_KEYBOARD,
            Self::Button { .. } | Self::Motion { .. } | Self::AxisDiscrete { .. } => PORTAL_DEVICE_POINTER,
        }
    }
}

/// DOM `MouseEvent.button` → evdev 버튼. 주 · 가운데 · 보조 · 뒤로 · 앞으로.
fn evdev_button_for_dom_button(button: u8) -> Option<i32> {
    match button {
        0 => Some(BTN_LEFT),
        1 => Some(BTN_MIDDLE),
        2 => Some(BTN_RIGHT),
        3 => Some(BTN_SIDE),
        4 => Some(BTN_EXTRA),
        _ => None,
    }
}

fn push_wayland_axis_steps(inputs: &mut Vec<WaylandInjectedInput>, axis: u32, steps: i32) {
    for _ in 0..steps.unsigned_abs() {
        inputs.push(WaylandInjectedInput::AxisDiscrete { axis, step: steps.signum() });
    }
}

/// 이벤트 하나를 `inputs` 에 잇는다. false = 바꿀 수 없어 버렸다(표에 없는 키 · 모르는 버튼 · 모르는 종류 · 스트림이 없는 이동).
/// `pointer_target` = 지금 캡쳐 중인 디스플레이의 스트림 — 뷰어가 보는 화면 안의 자리로 이동을 옮긴다.
fn push_wayland_inputs_for_event(event: &RemoteInputEvent, pointer_target: Option<PortalStream>, wheel: &mut WheelStepAccumulator, inputs: &mut Vec<WaylandInjectedInput>) -> bool {
    match event {
        RemoteInputEvent::Key { code, down, repeat } => {
            let Some(evdev) = evdev_keycode_for_key_code(code) else { return false };
            // 포커스를 가진 클라이언트가 눌린 키를 스스로 반복한다 — 뷰어의 반복까지 넣으면 두 배가 된다. 버린 것으로 세지 않는다.
            if *repeat && !host_injects_key_repeat(RemoteOs::Linux) {
                return true;
            }
            inputs.push(WaylandInjectedInput::Keycode { evdev: i32::from(evdev), press: *down });
        }
        RemoteInputEvent::Move { x, y } => {
            let Some(PortalStream { node, size: (width, height), .. }) = pointer_target else { return false };
            let (x, y) = stream_position_from_normalized(*x, *y, width, height);
            inputs.push(WaylandInjectedInput::Motion { stream: node, x, y });
        }
        RemoteInputEvent::Button { n, down } => {
            let Some(evdev_button) = evdev_button_for_dom_button(*n) else { return false };
            inputs.push(WaylandInjectedInput::Button { evdev_button, press: *down });
        }
        RemoteInputEvent::Wheel { dx, dy } => {
            // 포털의 discrete 축은 칸 단위다 — 한 칸(120)보다 작은 값(트랙패드)은 쌓아 두었다가 한 칸이 차면 넣는다. 와이어(DOM)의
            // dy > 0 은 아래로, dx > 0 은 오른쪽이고 포털도 양수가 아래 · 오른쪽이다.
            let (steps_x, steps_y) = wheel.add(*dx, *dy);
            push_wayland_axis_steps(inputs, PORTAL_AXIS_VERTICAL, steps_y);
            push_wayland_axis_steps(inputs, PORTAL_AXIS_HORIZONTAL, steps_x);
        }
        // SAS 는 Windows 호스트만 낸다 — 세션 가드가 로그에 적었다.
        RemoteInputEvent::SecureAttention => {}
        RemoteInputEvent::HangulToggle => {
            // 한국어 IME(ibus-hangul · fcitx5-hangul)는 keysym Hangul 을 토글 키로 받는 것이 기본이다. keysym 으로 넣으면 컴포지터가
            // 지금 배치에서 그 keysym 을 내는 키를 찾아 누른다. **실기 미실측**: IME 가 실제로 바뀌는지, 그런 키가 없는 배치에서 무엇이 되는지.
            inputs.push(WaylandInjectedInput::Keysym { keysym: XK_HANGUL, press: true });
            inputs.push(WaylandInjectedInput::Keysym { keysym: XK_HANGUL, press: false });
        }
        // 포털에는 지금 Lock 켜짐을 읽는 길이 없다 — 모르는 채 누르면 맞던 것이 어긋난다. 맞추지 않을 뿐 버린 입력으로 세지 않는다.
        RemoteInputEvent::LockState { .. } => {}
        RemoteInputEvent::Unknown => return false,
    }
    true
}

/// (넣을 입력들, 바꾸지 못해 버린 이벤트 수). 묶음 크기와 권한은 세션 가드가 먼저 걸렀다(`SessionGuard::inject`).
pub(crate) fn wayland_inputs_for_events(events: &[RemoteInputEvent], pointer_target: Option<PortalStream>, wheel: &mut WheelStepAccumulator) -> (Vec<WaylandInjectedInput>, usize) {
    let mut inputs = Vec::with_capacity(events.len());
    let not_converted = events.iter().filter(|event| !push_wayland_inputs_for_event(event, pointer_target, wheel, &mut inputs)).count();
    (inputs, not_converted)
}

/// 하나씩 보낸다. 돌려주는 것은 보내지 못한 수와 마지막 오류.
fn send_inputs_to_portal(session: &PortalRemoteDesktopSession, inputs: &[WaylandInjectedInput]) -> (usize, Option<String>) {
    let mut not_delivered = 0;
    let mut last_error = None;
    for input in inputs {
        let sent = match *input {
            WaylandInjectedInput::Keycode { evdev, press } => session.notify_keyboard_keycode(evdev, press),
            WaylandInjectedInput::Keysym { keysym, press } => session.notify_keyboard_keysym(keysym, press),
            WaylandInjectedInput::Button { evdev_button, press } => session.notify_pointer_button(evdev_button, press),
            WaylandInjectedInput::Motion { stream, x, y } => session.notify_pointer_motion_absolute(stream, x, y),
            WaylandInjectedInput::AxisDiscrete { axis, step } => session.notify_pointer_axis_discrete(axis, step),
        };
        if let Err(error) = sent {
            not_delivered += 1;
            last_error = Some(error);
        }
    }
    (not_delivered, last_error)
}

enum WaylandInputSink {
    /// 포털 세션이 아직 없다(열기 전 · 열지 못함 · 세션 정리 뒤) — 넣을 곳이 없다.
    NotConnected,
    Portal(Arc<PortalRemoteDesktopSession>),
    #[cfg(test)]
    Recorded(Arc<std::sync::Mutex<Vec<WaylandInjectedInput>>>),
}

/// 버린 입력을 로그에 적는 간격(X11 · Windows 와 같다 — 입력은 초당 수백 건이다).
const INJECTION_DROP_REPORT_INTERVAL: Duration = Duration::from_secs(10);

/// 버린 입력은 내용 없이 수만 센다(§11.6).
#[derive(Default)]
struct WaylandInjectionDropLog {
    not_converted: u64,
    not_delivered: u64,
    last_error: Option<String>,
    last_reported: Option<Instant>,
}

impl WaylandInjectionDropLog {
    /// 돌려주는 것은 지금 로그에 적을 줄 — 처음 버린 때 바로, 그 뒤로는 간격마다 그동안의 합계를.
    fn count(&mut self, not_converted: usize, not_delivered: usize, error: Option<String>, now: Instant) -> Option<String> {
        self.not_converted += not_converted as u64;
        self.not_delivered += not_delivered as u64;
        if error.is_some() {
            self.last_error = error;
        }
        let pending = self.not_converted + self.not_delivered > 0;
        let due = self.last_reported.is_none_or(|last| now.saturating_duration_since(last) >= INJECTION_DROP_REPORT_INTERVAL);
        if !pending || !due {
            return None;
        }
        let report = format!(
            "input was dropped: {} events could not be converted (unknown key or button, or no screen stream to aim the pointer at), {} were not delivered to the portal (last error: {})",
            self.not_converted,
            self.not_delivered,
            self.last_error.as_deref().unwrap_or("none")
        );
        *self = Self { last_reported: Some(now), ..Self::default() };
        Some(report)
    }
}

pub(crate) struct WaylandInputInjector {
    sink: WaylandInputSink,
    /// 포인터 좌표의 기준 — 지금 캡쳐 중인 디스플레이의 스트림(`aim_pointer_at`). 없으면 이동을 환산할 수 없다.
    pointer_target: Option<PortalStream>,
    /// 포털이 허락한 장치(`PORTAL_DEVICE_*`).
    allowed_devices: u32,
    wheel: WheelStepAccumulator,
    dropped: WaylandInjectionDropLog,
    /// 허락받지 못한 장치의 입력을 버렸다고 이미 알렸다 — 세션 동안 한 번만 적는다.
    reported_missing_devices: bool,
}

impl WaylandInputInjector {
    pub(crate) fn not_connected() -> Self {
        Self::with_sink(WaylandInputSink::NotConnected, 0)
    }

    pub(crate) fn sending_to(session: Arc<PortalRemoteDesktopSession>) -> Self {
        let allowed_devices = session.devices;
        Self::with_sink(WaylandInputSink::Portal(session), allowed_devices)
    }

    #[cfg(test)]
    pub(crate) fn recording(allowed_devices: u32, recorded: Arc<std::sync::Mutex<Vec<WaylandInjectedInput>>>) -> Self {
        Self::with_sink(WaylandInputSink::Recorded(recorded), allowed_devices)
    }

    fn with_sink(sink: WaylandInputSink, allowed_devices: u32) -> Self {
        Self { sink, pointer_target: None, allowed_devices, wheel: WheelStepAccumulator::new(), dropped: WaylandInjectionDropLog::default(), reported_missing_devices: false }
    }

    /// 캡쳐를 띄울 때마다 — 이 뒤의 이동은 그 스트림 안의 자리다.
    pub(crate) fn aim_pointer_at(&mut self, stream: Option<PortalStream>) {
        self.pointer_target = stream;
    }

    /// 넣을 곳이 있는데 키보드나 포인터를 허락받지 못했다(동의 창의 원격 조작 스위치를 켜지 않았다).
    pub(crate) fn lacks_control_devices(&self) -> bool {
        let required = PORTAL_DEVICE_KEYBOARD | PORTAL_DEVICE_POINTER;
        !matches!(self.sink, WaylandInputSink::NotConnected) && self.allowed_devices & required != required
    }

    pub(crate) fn inject(&mut self, events: &[RemoteInputEvent]) {
        let (mut inputs, not_converted) = wayland_inputs_for_events(events, self.pointer_target, &mut self.wheel);
        let before = inputs.len();
        inputs.retain(|input| self.allowed_devices & input.needs_device() != 0);
        if inputs.len() < before && !self.reported_missing_devices && !matches!(self.sink, WaylandInputSink::NotConnected) {
            self.reported_missing_devices = true;
            agent_log!("input is dropped: the portal session did not grant the keyboard or the pointer (allowed devices {:#x})", self.allowed_devices);
        }
        let (not_delivered, error) = match &self.sink {
            WaylandInputSink::NotConnected => (before, None),
            WaylandInputSink::Portal(session) => send_inputs_to_portal(session, &inputs),
            #[cfg(test)]
            WaylandInputSink::Recorded(recorded) => {
                recorded.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&inputs);
                (0, None)
            }
        };
        if let Some(report) = self.dropped.count(not_converted, not_delivered, error, Instant::now()) {
            agent_log!("{report}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down, repeat: false }
    }

    fn convert(events: &[RemoteInputEvent], pointer_target: Option<PortalStream>) -> (Vec<WaylandInjectedInput>, usize) {
        wayland_inputs_for_events(events, pointer_target, &mut WheelStepAccumulator::new())
    }

    const STREAM: PortalStream = PortalStream { node: 63, size: (1600, 900), primary: true };

    fn keycode(evdev: i32, press: bool) -> WaylandInjectedInput {
        WaylandInjectedInput::Keycode { evdev, press }
    }

    fn step(axis: u32, step: i32) -> WaylandInjectedInput {
        WaylandInjectedInput::AxisDiscrete { axis, step }
    }

    #[test]
    fn keys_go_in_as_plain_evdev_codes_and_repeats_are_left_to_the_client() {
        // evdev 값 그대로다 — X11 의 +8 이 붙으면 KeyA(30)가 38(KeyL)로 간다
        let (inputs, dropped) = convert(&[key("KeyA", true), key("KeyA", false), key("Escape", true), key("ShiftLeft", true), key("ArrowUp", true), key("Lang1", true)], None);
        assert_eq!(dropped, 0);
        assert_eq!(inputs, [keycode(30, true), keycode(30, false), keycode(1, true), keycode(42, true), keycode(103, true), keycode(122, true)]);
        let held = RemoteInputEvent::Key { code: "Backspace".into(), down: true, repeat: true };
        assert_eq!(convert(&[key("Backspace", true), held.clone(), held], None), (vec![keycode(14, true)], 0));
        assert_eq!(convert(&[key("NotAKey", true), RemoteInputEvent::Unknown], None), (Vec::new(), 2));
    }

    #[test]
    fn dom_buttons_map_to_evdev_buttons() {
        let button = |n| convert(&[RemoteInputEvent::Button { n, down: true }], None).0;
        assert_eq!([0, 1, 2, 3, 4].map(button), [0x110, 0x112, 0x111, 0x113, 0x114].map(|evdev_button| vec![WaylandInjectedInput::Button { evdev_button, press: true }]));
        assert_eq!(convert(&[RemoteInputEvent::Button { n: 2, down: false }], None).0, [WaylandInjectedInput::Button { evdev_button: 0x111, press: false }]);
        assert_eq!(convert(&[RemoteInputEvent::Button { n: 5, down: true }], None), (Vec::new(), 1));
    }

    #[test]
    fn the_wheel_sends_one_discrete_step_per_notch_and_keeps_the_remainder() {
        let mut wheel = WheelStepAccumulator::new();
        let mut turn = |dx, dy| wayland_inputs_for_events(&[RemoteInputEvent::Wheel { dx, dy }], None, &mut wheel);
        // DOM 의 아래로(+) = 세로축 +1, 위로 = -1, 오른쪽(+) = 가로축 +1
        assert_eq!(turn(0, 120), (vec![step(0, 1)], 0));
        assert_eq!(turn(0, -240), (vec![step(0, -1), step(0, -1)], 0));
        assert_eq!(turn(120, 0), (vec![step(1, 1)], 0));
        assert_eq!(turn(-120, 0), (vec![step(1, -1)], 0));
        assert_eq!(turn(0, 60), (Vec::new(), 0));
        assert_eq!(turn(0, 60), (vec![step(0, 1)], 0));
    }

    #[test]
    fn moves_land_inside_the_stream_in_its_coordinates() {
        let moved = |x, y| convert(&[RemoteInputEvent::Move { x, y }], Some(STREAM)).0;
        assert_eq!(moved(0, 0), [WaylandInjectedInput::Motion { stream: 63, x: 0.0, y: 0.0 }]);
        // 끝값은 마지막 픽셀이다 — 스트림 밖으로 나가지 않는다
        assert_eq!(moved(65535, 65535), [WaylandInjectedInput::Motion { stream: 63, x: 1599.0, y: 899.0 }]);
        // 스트림을 받기 전의 이동은 기준이 없다
        assert_eq!(convert(&[RemoteInputEvent::Move { x: 1, y: 1 }], None), (Vec::new(), 1));
    }

    #[test]
    fn the_toolbar_hangul_toggle_presses_and_releases_the_hangul_keysym() {
        assert_eq!(
            convert(&[RemoteInputEvent::HangulToggle], None),
            (vec![WaylandInjectedInput::Keysym { keysym: 0xff31, press: true }, WaylandInjectedInput::Keysym { keysym: 0xff31, press: false }], 0)
        );
    }

    #[test]
    fn input_for_a_device_the_portal_did_not_grant_is_dropped() {
        let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
        let take_recorded = || std::mem::take(&mut *recorded.lock().unwrap_or_else(|e| e.into_inner()));
        let batch = [RemoteInputEvent::Move { x: 0, y: 0 }, key("KeyA", true), RemoteInputEvent::Button { n: 0, down: true }];
        let mut pointer_only = WaylandInputInjector::recording(PORTAL_DEVICE_POINTER, Arc::clone(&recorded));
        pointer_only.aim_pointer_at(Some(STREAM));
        assert!(pointer_only.lacks_control_devices());
        pointer_only.inject(&batch);
        assert_eq!(take_recorded(), [WaylandInjectedInput::Motion { stream: 63, x: 0.0, y: 0.0 }, WaylandInjectedInput::Button { evdev_button: BTN_LEFT, press: true }]);
        let mut both = WaylandInputInjector::recording(PORTAL_DEVICE_KEYBOARD | PORTAL_DEVICE_POINTER, Arc::clone(&recorded));
        both.aim_pointer_at(Some(STREAM));
        assert!(!both.lacks_control_devices());
        both.inject(&batch);
        assert_eq!(take_recorded().len(), 3, "the batch order is kept and nothing is dropped");
        // 세션이 없으면 판정할 것도 없다
        assert!(!WaylandInputInjector::not_connected().lacks_control_devices());
    }

    #[test]
    fn dropped_input_is_reported_at_once_and_then_only_as_a_periodic_total() {
        let mut dropped = WaylandInjectionDropLog::default();
        let start = Instant::now();
        assert_eq!(dropped.count(0, 0, None, start), None);
        let first = dropped.count(2, 1, Some("NotifyPointerButton failed".into()), start).unwrap();
        assert!(first.contains("2 events could not be converted") && first.contains("1 were not delivered to the portal (last error: NotifyPointerButton failed)"), "{first}");
        assert_eq!(dropped.count(1, 0, None, start + Duration::from_secs(1)), None);
        let total = dropped.count(0, 0, None, start + INJECTION_DROP_REPORT_INTERVAL).unwrap();
        assert!(total.contains("1 events could not be converted") && total.contains("0 were not delivered"), "{total}");
    }
}
