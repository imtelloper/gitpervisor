//! 원격 입력을 macOS 에 넣는다(설계서 §7.2~§7.4 의 macOS 판): `RemoteInputEvent` → `CGEventPost`.
//!
//! 변환은 상태를 가진 순수 코드(`MacInputState::convert`)이고 OS 에 보내는 곳은 `post_macos_inputs` 하나다. macOS 는 X11 · Windows 와
//! 달리 OS 가 대신 해 주지 않는 것이 셋 있어 여기서 만든다:
//! - 버튼을 누른 채 움직이면 `MouseMoved` 가 아니라 `…MouseDragged` 여야 끌기가 된다.
//! - 더블클릭은 OS 가 시간으로 세지 않는다 — 이벤트의 `clickState` 에 몇 번째 클릭인지 적어야 한다.
//! - 수식키를 눌러도 다음 이벤트의 플래그가 저절로 붙지 않는다 — 눌린 수식키로 플래그를 만들어 모든 이벤트에 단다.
//! 손쉬운 사용 권한이 없으면 OS 가 넣은 입력을 조용히 버린다 — 도우미가 세션 시작에 권한을 보고 뷰어에 알린다(`desktop_macos`).

use std::time::{Duration, Instant};

use gpv_remote_core::keymap::{host_injects_key_repeat, input_batch_has_lock_state, lock_keys_to_toggle, macos_keycode_for_key_code, LockKeyStates};
use gpv_remote_core::pointer::{macos_point_from_normalized, WheelStepAccumulator};
use gpv_remote_core::wire::{RemoteInputEvent, RemoteOs};

use crate::macos_sys::*;

/// 더블클릭으로 세는 간격과 거리 — macOS 기본값(시스템 설정의 "이중 클릭 속도" 가운데 · 몇 포인트 안)에 맞춘다.
const MACOS_MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);
const MACOS_MULTI_CLICK_DISTANCE_POINTS: f64 = 4.0;

/// 포인터가 가는 디스플레이 — 전역 좌표의 포인트 사각형(영상의 픽셀이 아니다).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MacPointerTarget {
    pub(crate) origin: (f64, f64),
    pub(crate) size: (f64, f64),
}

/// `CGEventPost` 하나의 내용. 키코드 · 좌표가 들어 있어 출하 빌드에는 Debug 를 달지 않는다(§11.6).
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) enum MacInjectedInput {
    Key { keycode: u16, down: bool, repeat: bool, flags: u64 },
    Mouse { event_type: u32, x: f64, y: f64, button: u32, clicks: i64, flags: u64 },
    /// 줄 단위. 양수 = 위 · 왼쪽(CGEvent 의 부호 — DOM 과 반대다).
    Scroll { lines_y: i32, lines_x: i32 },
    /// HID 시스템의 Caps Lock 잠금을 이 값으로 둔다 — 키 이벤트(kVK_CapsLock)로는 잠금이 뒤집히지 않는다.
    CapsLock { on: bool },
    /// [한/영] — 시스템의 입력 소스 단축키를 누르고 뗀다. 어느 키인지는 넣는 순간에 읽는다(`macos_input_source_shortcut`).
    InputSourceShortcut,
}

/// 수식키 `code` → 그 키가 켜는 플래그. 왼쪽 · 오른쪽을 따로 세어 한쪽만 떼도 다른 쪽 플래그가 남는다.
fn modifier_flag(code: &str) -> Option<(usize, u64)> {
    Some(match code {
        "ShiftLeft" => (0, kCGEventFlagMaskShift),
        "ShiftRight" => (1, kCGEventFlagMaskShift),
        "ControlLeft" => (2, kCGEventFlagMaskControl),
        "ControlRight" => (3, kCGEventFlagMaskControl),
        "AltLeft" => (4, kCGEventFlagMaskAlternate),
        "AltRight" => (5, kCGEventFlagMaskAlternate),
        "MetaLeft" => (6, kCGEventFlagMaskCommand),
        "MetaRight" => (7, kCGEventFlagMaskCommand),
        _ => return None,
    })
}

/// DOM 버튼(0 왼쪽 · 1 가운데 · 2 오른쪽 · 3 뒤로 · 4 앞으로) → (CGMouseButton, 누름, 뗌, 끌기 이벤트 종류). CGMouseButton 은 왼쪽 0 ·
/// 오른쪽 1 · 가운데 2 · 그 밖 3 · 4 다 — DOM 과 가운데 · 오른쪽 순서가 다르다.
fn macos_button_for_dom_button(button: u8) -> Option<(u32, u32, u32, u32)> {
    Some(match button {
        0 => (0, kCGEventLeftMouseDown, kCGEventLeftMouseUp, kCGEventLeftMouseDragged),
        2 => (1, kCGEventRightMouseDown, kCGEventRightMouseUp, kCGEventRightMouseDragged),
        1 => (2, kCGEventOtherMouseDown, kCGEventOtherMouseUp, kCGEventOtherMouseDragged),
        3 => (3, kCGEventOtherMouseDown, kCGEventOtherMouseUp, kCGEventOtherMouseDragged),
        4 => (4, kCGEventOtherMouseDown, kCGEventOtherMouseUp, kCGEventOtherMouseDragged),
        _ => return None,
    })
}

struct LastClick {
    button: u8,
    at: Instant,
    position: (f64, f64),
    count: i64,
}

/// 입력 소스를 바꾸는 시스템 단축키 하나.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MacShortcut {
    keycode: u16,
    flags: u64,
}

/// `com.apple.symbolichotkeys` 의 항목 하나 — `parameters` 는 [글자, 키코드, 수식키 플래그]다. 플래그의 비트는 CGEventFlags 와 같다.
#[derive(Debug, Clone, Copy, PartialEq)]
struct MacSymbolicHotKey {
    enabled: bool,
    parameters: Option<[i64; 3]>,
}

/// 입력 소스를 바꿀 단축키를 고른다: "이전 입력 소스 선택"(60 — 기본 ⌃Space)이 먼저, 꺼 두었으면 "입력 메뉴에서 다음 소스 선택"(61 —
/// 기본 ⌃⌥Space). 사용자가 건드린 적 없는 단축키는 설정에 없다 — 기본값으로 켜져 있다. None = 둘 다 꺼 두었다.
fn mac_input_source_shortcut(previous: Option<MacSymbolicHotKey>, next: Option<MacSymbolicHotKey>) -> Option<MacShortcut> {
    const SPACE: u16 = 49;
    let previous_default = MacShortcut { keycode: SPACE, flags: kCGEventFlagMaskControl };
    let next_default = MacShortcut { keycode: SPACE, flags: kCGEventFlagMaskControl | kCGEventFlagMaskAlternate };
    [(previous, previous_default), (next, next_default)].into_iter().find_map(|(saved, default)| match saved {
        None => Some(default),
        Some(MacSymbolicHotKey { enabled: false, .. }) => None,
        Some(MacSymbolicHotKey { parameters: None, .. }) => Some(default),
        Some(MacSymbolicHotKey { parameters: Some([_, keycode, flags]), .. }) => Some(MacShortcut { keycode: u16::try_from(keycode).ok()?, flags: u64::try_from(flags).ok()? }),
    })
}

/// 변환이 기억하는 것: 포인터 자리 · 눌린 버튼 · 눌린 수식키 · 클릭 횟수 · 휠 나머지.
pub(crate) struct MacInputState {
    pointer: Option<MacPointerTarget>,
    position: Option<(f64, f64)>,
    /// DOM 버튼 번호마다 눌려 있는가(0~4).
    buttons_down: [bool; 5],
    modifiers_down: [bool; 8],
    last_click: Option<LastClick>,
    wheel: WheelStepAccumulator,
}

impl MacInputState {
    pub(crate) fn new() -> Self {
        Self { pointer: None, position: None, buttons_down: [false; 5], modifiers_down: [false; 8], last_click: None, wheel: WheelStepAccumulator::new() }
    }

    fn flags(&self) -> u64 {
        const FLAG_OF_SLOT: [u64; 8] = [kCGEventFlagMaskShift, kCGEventFlagMaskShift, kCGEventFlagMaskControl, kCGEventFlagMaskControl, kCGEventFlagMaskAlternate, kCGEventFlagMaskAlternate, kCGEventFlagMaskCommand, kCGEventFlagMaskCommand];
        self.modifiers_down.iter().zip(FLAG_OF_SLOT).filter(|(down, _)| **down).fold(0, |flags, (_, flag)| flags | flag)
    }

    /// 눌린 버튼이 있으면 그 버튼의 끌기 이벤트(왼쪽이 먼저) — 없으면 그냥 움직임.
    fn move_event(&self) -> (u32, u32) {
        (0u8..5)
            .filter(|&button| self.buttons_down[button as usize])
            .find_map(macos_button_for_dom_button)
            .map_or((kCGEventMouseMoved, 0), |(cg_button, _, _, dragged)| (dragged, cg_button))
    }

    /// 이벤트 하나를 `inputs` 에 잇는다. false = 바꿀 수 없어 버렸다(표에 없는 키 · 화면을 고르기 전의 이동 · 모르는 버튼 · 모르는 종류). `here` = 아직 움직인 적이 없을 때 버튼을 누를 자리(지금 커서 자리).
    /// `host_locks` = 묶음 앞에서 읽은 호스트의 Lock 켜짐(묶음에 `LockState` 가 있을 때만).
    fn push(&mut self, event: &RemoteInputEvent, now: Instant, here: (f64, f64), host_locks: &mut Option<LockKeyStates>, inputs: &mut Vec<MacInjectedInput>) -> bool {
        match event {
            RemoteInputEvent::Key { code, down, repeat } => {
                let Some(keycode) = macos_keycode_for_key_code(code) else { return false };
                if *repeat && !host_injects_key_repeat(RemoteOs::Macos) {
                    return true;
                }
                if let Some((slot, _)) = modifier_flag(code) {
                    self.modifiers_down[slot] = *down;
                }
                inputs.push(MacInjectedInput::Key { keycode, down: *down, repeat: *repeat, flags: self.flags() });
            }
            RemoteInputEvent::Move { x, y } => {
                let Some(target) = self.pointer else { return false };
                let (px, py) = macos_point_from_normalized(*x, *y, target.origin, target.size);
                self.position = Some((px, py));
                let (event_type, button) = self.move_event();
                let clicks = if event_type == kCGEventMouseMoved { 0 } else { self.last_click.as_ref().map_or(1, |click| click.count) };
                inputs.push(MacInjectedInput::Mouse { event_type, x: px, y: py, button, clicks, flags: self.flags() });
            }
            RemoteInputEvent::Button { n, down } => {
                let Some((cg_button, down_type, up_type, _)) = macos_button_for_dom_button(*n) else { return false };
                let position = *self.position.get_or_insert(here);
                let clicks = if *down {
                    let follows = self.last_click.as_ref().filter(|last| {
                        last.button == *n
                            && now.saturating_duration_since(last.at) <= MACOS_MULTI_CLICK_INTERVAL
                            && (last.position.0 - position.0).hypot(last.position.1 - position.1) <= MACOS_MULTI_CLICK_DISTANCE_POINTS
                    });
                    let count = follows.map_or(1, |last| last.count + 1);
                    self.last_click = Some(LastClick { button: *n, at: now, position, count });
                    count
                } else {
                    self.last_click.as_ref().filter(|last| last.button == *n).map_or(1, |last| last.count)
                };
                self.buttons_down[*n as usize] = *down;
                inputs.push(MacInjectedInput::Mouse { event_type: if *down { down_type } else { up_type }, x: position.0, y: position.1, button: cg_button, clicks, flags: self.flags() });
            }
            RemoteInputEvent::Wheel { dx, dy } => {
                // 트랙패드처럼 한 칸(120)보다 작은 값은 쌓아 두었다가 한 칸이 차면 넣는다. DOM 의 dy > 0(아래로)은 CGEvent 의 음수다.
                let (steps_x, steps_y) = self.wheel.add(*dx, *dy);
                if steps_x != 0 || steps_y != 0 {
                    inputs.push(MacInjectedInput::Scroll { lines_y: -steps_y, lines_x: -steps_x });
                }
            }
            // SAS 는 Windows 호스트만 낸다 — 세션 가드가 로그에 적었다.
            RemoteInputEvent::SecureAttention => {}
            RemoteInputEvent::LockState { caps, num } => {
                let Some(host) = host_locks.as_mut() else { return false };
                // Mac 에는 Num Lock 이 없다(읽은 값이 None 이라 맞추지 않는다). Caps Lock 은 키를 누르는 대신 잠금 값을 직접 둔다.
                let wanted = LockKeyStates { caps: *caps, num: *num };
                if lock_keys_to_toggle(*host, wanted).contains(&"CapsLock") {
                    let on = wanted.caps == Some(true);
                    inputs.push(MacInjectedInput::CapsLock { on });
                    host.caps = Some(on);
                }
            }
            // TIS(`TISSelectInputSource`)를 쓰지 않는다 — 메인 스레드 전용이고, 배경 프로세스가 한국어 같은 입력기를 고르면 메뉴 막대의
            // 표시만 바뀌고 앞에 있는 앱의 입력은 그대로인 문제가 알려져 있다. 단축키는 시스템이 앞의 앱까지 함께 바꾼다.
            RemoteInputEvent::HangulToggle => inputs.push(MacInjectedInput::InputSourceShortcut),
            RemoteInputEvent::Unknown => return false,
        }
        true
    }

    /// (넣을 입력들, 바꾸지 못해 버린 이벤트 수).
    pub(crate) fn convert(&mut self, events: &[RemoteInputEvent], now: Instant, here: (f64, f64)) -> (Vec<MacInjectedInput>, usize) {
        self.convert_with_host_locks(events, now, here, None)
    }

    fn convert_with_host_locks(&mut self, events: &[RemoteInputEvent], now: Instant, here: (f64, f64), mut host_locks: Option<LockKeyStates>) -> (Vec<MacInjectedInput>, usize) {
        let mut inputs = Vec::with_capacity(events.len());
        let not_converted = events.iter().filter(|event| !self.push(event, now, here, &mut host_locks, &mut inputs)).count();
        (inputs, not_converted)
    }
}

/// 지금 호스트의 Caps Lock 잠금(HID 시스템 상태의 AlphaShift). Mac 키보드에는 Num Lock 이 없다.
fn macos_host_lock_keys() -> LockKeyStates {
    // SAFETY: 인자 하나짜리 질의다.
    let flags = unsafe { CGEventSourceFlagsState(kCGEventSourceStateHIDSystemState) };
    LockKeyStates { caps: Some(flags & kCGEventFlagMaskAlphaShift != 0), num: None }
}

/// HID 시스템의 Caps Lock 잠금을 켜거나 끈다. false = HID 시스템을 열지 못했거나 거절했다.
fn set_macos_caps_lock(on: bool) -> bool {
    // SAFETY: IOHIDSystem 서비스를 찾아 열고, 잠금 하나를 바꾸고, 연 것을 닫고 놓는다. 찾기용 사전은 찾기 호출이 가져간다.
    unsafe {
        let matching = IOServiceMatching(c"IOHIDSystem".as_ptr());
        if matching.is_null() {
            return false;
        }
        let service = IOServiceGetMatchingService(kIOMainPortDefault, matching);
        if service == 0 {
            return false;
        }
        let mut connect: mach_port_t = 0;
        let opened = IOServiceOpen(service, mach_task_self_, kIOHIDParamConnectType, &mut connect);
        IOObjectRelease(service);
        if opened != kIOReturnSuccess {
            return false;
        }
        let set = IOHIDSetModifierLockState(connect, kIOHIDCapsLockState, on);
        IOServiceClose(connect);
        set == kIOReturnSuccess
    }
}

/// 사전 안의 정수(CFNumber · CFBoolean). 다른 형이거나 없으면 None.
///
/// # Safety
/// `value` 는 NULL 이거나 살아 있는 CF 객체다.
unsafe fn cf_integer(value: CFTypeRef) -> Option<i64> {
    if value.is_null() {
        return None;
    }
    let type_id = CFGetTypeID(value);
    if type_id == CFBooleanGetTypeID() {
        return Some(i64::from(CFBooleanGetValue(value)));
    }
    let mut number = 0i64;
    (type_id == CFNumberGetTypeID() && CFNumberGetValue(value, kCFNumberSInt64Type, std::ptr::addr_of_mut!(number).cast()) != 0).then_some(number)
}

/// `dictionary[key]` — `dictionary` 가 사전이 아니거나 키가 없으면 NULL.
///
/// # Safety
/// `dictionary` 는 NULL 이거나 살아 있는 CF 객체다. 돌려주는 값은 그 사전이 쥐고 있다(Get 규칙).
unsafe fn cf_dictionary_value(dictionary: CFTypeRef, key: &std::ffi::CStr) -> CFTypeRef {
    if dictionary.is_null() || CFGetTypeID(dictionary) != CFDictionaryGetTypeID() {
        return std::ptr::null();
    }
    OwnedCFString::new(key).map_or(std::ptr::null(), |key| CFDictionaryGetValue(dictionary, key.0))
}

/// 이 Mac 에서 지금 입력 소스를 바꾸는 단축키. None = 사용자가 둘 다 꺼 두었다. 넣을 때마다 읽는다 — 세션 중에 설정을 바꿀 수 있다.
fn macos_input_source_shortcut() -> Option<MacShortcut> {
    let (key, application) = (OwnedCFString::new(c"AppleSymbolicHotKeys")?, OwnedCFString::new(c"com.apple.symbolichotkeys")?);
    // SAFETY: Copy 규칙으로 받은 설정 하나를 읽는 동안만 쥐고 놓는다. 안의 값은 형을 확인하고 꺼낸다.
    unsafe {
        let hot_keys = CFPreferencesCopyAppValue(key.0, application.0);
        let read = |id: &std::ffi::CStr| {
            let entry = cf_dictionary_value(hot_keys, id);
            if entry.is_null() {
                return None;
            }
            let parameters = cf_dictionary_value(cf_dictionary_value(entry, c"value"), c"parameters");
            let parameters = (!parameters.is_null() && CFGetTypeID(parameters) == CFArrayGetTypeID() && CFArrayGetCount(parameters) == 3)
                .then(|| [0, 1, 2].map(|index| cf_integer(CFArrayGetValueAtIndex(parameters, index))))
                .and_then(|[character, keycode, flags]| Some([character?, keycode?, flags?]));
            Some(MacSymbolicHotKey { enabled: cf_integer(cf_dictionary_value(entry, c"enabled")) != Some(0), parameters })
        };
        let shortcut = mac_input_source_shortcut(read(c"60"), read(c"61"));
        if !hot_keys.is_null() {
            CFRelease(hot_keys);
        }
        shortcut
    }
}

/// 지금 커서 자리(전역 포인트). 못 읽으면 원점이다.
fn current_cursor_location() -> (f64, f64) {
    // SAFETY: 빈 이벤트를 만들어 자리만 읽고 놓는다.
    unsafe {
        let event = CGEventCreate(std::ptr::null_mut());
        if event.is_null() {
            return (0.0, 0.0);
        }
        let location = CGEventGetLocation(event);
        CFRelease(event as CFTypeRef);
        (location.x, location.y)
    }
}

/// 돌려주는 것은 OS 가 받지 않은(이벤트를 만들지 못한) 수.
fn post_macos_inputs(source: CGEventSourceRef, inputs: &[MacInjectedInput]) -> usize {
    let mut not_posted = 0;
    for input in inputs {
        // SAFETY: Create 규칙의 이벤트를 만들어 보내고 놓는다. NULL 이면 보내지 않는다.
        unsafe {
            let event = match *input {
                MacInjectedInput::Key { keycode, down, repeat, flags } => {
                    let event = CGEventCreateKeyboardEvent(source, keycode, down);
                    if !event.is_null() {
                        CGEventSetFlags(event, flags);
                        CGEventSetIntegerValueField(event, kCGKeyboardEventAutorepeat, i64::from(repeat));
                    }
                    event
                }
                MacInjectedInput::Mouse { event_type, x, y, button, clicks, flags } => {
                    let event = CGEventCreateMouseEvent(source, event_type, CGPoint { x, y }, button);
                    if !event.is_null() {
                        CGEventSetFlags(event, flags);
                        if clicks > 0 {
                            CGEventSetIntegerValueField(event, kCGMouseEventClickState, clicks);
                        }
                    }
                    event
                }
                MacInjectedInput::Scroll { lines_y, lines_x } => CGEventCreateScrollWheelEvent(source, kCGScrollEventUnitLine, 2, lines_y, lines_x),
                MacInjectedInput::CapsLock { on } => {
                    if !set_macos_caps_lock(on) {
                        not_posted += 1;
                    }
                    continue;
                }
                MacInjectedInput::InputSourceShortcut => {
                    // 수식키는 따로 누르지 않고 플래그로만 단다 — 시스템 단축키는 이벤트의 플래그로 맞춰 보고, 원격 사용자가 쥔 수식키의
                    // 상태를 건드리지 않는다.
                    not_posted += match macos_input_source_shortcut() {
                        Some(MacShortcut { keycode, flags }) => post_macos_inputs(source, &[true, false].map(|down| MacInjectedInput::Key { keycode, down, repeat: false, flags })),
                        None => {
                            agent_log!("the Hangul toggle was dropped: both input source shortcuts are turned off on this Mac (System Settings > Keyboard > Keyboard Shortcuts > Input Sources)");
                            1
                        }
                    };
                    continue;
                }
            };
            if event.is_null() {
                not_posted += 1;
                continue;
            }
            CGEventPost(kCGHIDEventTap, event);
            CFRelease(event as CFTypeRef);
        }
    }
    not_posted
}

/// 버린 입력을 로그에 적는 간격(Windows · X11 과 같다 — 입력은 초당 수백 건이다).
const INJECTION_DROP_REPORT_INTERVAL: Duration = Duration::from_secs(10);

enum MacInputSink {
    Post(CGEventSourceRef),
    #[cfg(test)]
    Recorded(std::sync::Arc<std::sync::Mutex<Vec<MacInjectedInput>>>),
}

pub(crate) struct MacInputInjector {
    sink: MacInputSink,
    state: MacInputState,
    dropped: u64,
    last_reported: Option<Instant>,
}

// SAFETY: 이벤트 원본은 CoreGraphics 의 CF 객체라 어느 스레드에서 써도 된다 — 도우미의 주 루프 하나만 쓴다.
unsafe impl Send for MacInputInjector {}

impl MacInputInjector {
    pub(crate) fn posting_to_os() -> Self {
        // HID 상태의 원본 — 넣은 수식키가 시스템의 키 상태에 들어간다. NULL 이어도 CGEvent 는 기본 원본으로 만든다.
        // SAFETY: 인자 하나짜리 생성이다. 놓지 않는다 — 도우미 수명 내내 쓴다.
        let source = unsafe { CGEventSourceCreate(kCGEventSourceStateHIDSystemState) };
        Self { sink: MacInputSink::Post(source), state: MacInputState::new(), dropped: 0, last_reported: None }
    }

    #[cfg(test)]
    pub(crate) fn recording(recorded: std::sync::Arc<std::sync::Mutex<Vec<MacInjectedInput>>>) -> Self {
        Self { sink: MacInputSink::Recorded(recorded), state: MacInputState::new(), dropped: 0, last_reported: None }
    }

    pub(crate) fn aim_pointer_at(&mut self, target: Option<MacPointerTarget>) {
        self.state.pointer = target;
    }

    pub(crate) fn inject(&mut self, events: &[RemoteInputEvent]) {
        let here = match &self.sink {
            MacInputSink::Post(_) if self.state.position.is_none() => current_cursor_location(),
            _ => (0.0, 0.0),
        };
        let now = Instant::now();
        let host_locks = input_batch_has_lock_state(events).then(|| match &self.sink {
            MacInputSink::Post(_) => macos_host_lock_keys(),
            // 기록 싱크에는 키보드가 없다 — Caps 꺼짐으로 친다
            #[cfg(test)]
            MacInputSink::Recorded(_) => LockKeyStates { caps: Some(false), num: None },
        });
        let (inputs, not_converted) = self.state.convert_with_host_locks(events, now, here, host_locks);
        let not_posted = match &self.sink {
            MacInputSink::Post(source) => post_macos_inputs(*source, &inputs),
            #[cfg(test)]
            MacInputSink::Recorded(recorded) => {
                recorded.lock().unwrap_or_else(|e| e.into_inner()).extend(inputs);
                0
            }
        };
        self.dropped += (not_converted + not_posted) as u64;
        let due = self.last_reported.is_none_or(|last| now.saturating_duration_since(last) >= INJECTION_DROP_REPORT_INTERVAL);
        if self.dropped > 0 && due {
            agent_log!("input was dropped: {} events (unknown key or button, no captured display to aim the pointer at, or an event the OS did not create)", self.dropped);
            self.dropped = 0;
            self.last_reported = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: MacPointerTarget = MacPointerTarget { origin: (100.0, 50.0), size: (1512.0, 982.0) };

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down, repeat: false }
    }

    fn aimed() -> MacInputState {
        let mut state = MacInputState::new();
        state.pointer = Some(TARGET);
        state
    }

    #[test]
    fn keys_carry_the_flags_of_the_modifiers_held_on_either_side() {
        let mut state = MacInputState::new();
        let now = Instant::now();
        let (inputs, dropped) = state.convert(&[key("MetaLeft", true), key("KeyC", true), key("KeyC", false), key("ShiftRight", true), key("MetaLeft", false), key("KeyZ", true)], now, (0.0, 0.0));
        assert_eq!(dropped, 0);
        let flags: Vec<(u16, bool, u64)> = inputs.iter().map(|input| match *input {
            MacInjectedInput::Key { keycode, down, flags, .. } => (keycode, down, flags),
            _ => panic!("{input:?}"),
        }).collect();
        // kVK_Command 0x37 · kVK_ANSI_C 0x08 · kVK_RightShift 0x3c · kVK_ANSI_Z 0x06
        assert_eq!(flags, [
            (0x37, true, kCGEventFlagMaskCommand),
            (0x08, true, kCGEventFlagMaskCommand),
            (0x08, false, kCGEventFlagMaskCommand),
            (0x3c, true, kCGEventFlagMaskCommand | kCGEventFlagMaskShift),
            (0x37, false, kCGEventFlagMaskShift),
            (0x06, true, kCGEventFlagMaskShift),
        ]);
        // Mac 키보드에 없는 키 · 모르는 것은 버리고 센다
        assert_eq!(state.convert(&[key("PrintScreen", true), RemoteInputEvent::Unknown], now, (0.0, 0.0)).1, 2);
        // [한/영]은 시스템의 입력 소스 단축키가 된다
        assert_eq!(state.convert(&[RemoteInputEvent::HangulToggle], now, (0.0, 0.0)), (vec![MacInjectedInput::InputSourceShortcut], 0));
    }

    #[test]
    fn the_hangul_toggle_presses_the_input_source_shortcut_this_mac_uses() {
        let hot_key = |enabled, parameters| Some(MacSymbolicHotKey { enabled, parameters });
        let control_space = MacShortcut { keycode: 49, flags: kCGEventFlagMaskControl };
        let control_option_space = MacShortcut { keycode: 49, flags: kCGEventFlagMaskControl | kCGEventFlagMaskAlternate };
        // 건드린 적 없는 설정 · 기본값을 적어 둔 설정
        assert_eq!(mac_input_source_shortcut(None, None), Some(control_space));
        assert_eq!(mac_input_source_shortcut(hot_key(true, Some([32, 49, 262144])), None), Some(control_space));
        assert_eq!(mac_input_source_shortcut(hot_key(true, None), None), Some(control_space));
        // 다른 키로 바꿔 둔 Mac(⌘Space)
        assert_eq!(mac_input_source_shortcut(hot_key(true, Some([32, 49, 1048576])), None), Some(MacShortcut { keycode: 49, flags: kCGEventFlagMaskCommand }));
        // "이전"을 꺼 두면 "다음"으로, 둘 다 껐으면 없다 — 꺼진 단축키를 누르면 앞의 앱에 ⌃Space 가 들어간다
        assert_eq!(mac_input_source_shortcut(hot_key(false, Some([32, 49, 262144])), None), Some(control_option_space));
        assert_eq!(mac_input_source_shortcut(hot_key(false, None), hot_key(false, None)), None);
    }

    #[test]
    fn moves_land_in_points_on_the_aimed_display_and_drag_while_a_button_is_held() {
        let mut state = MacInputState::new();
        let now = Instant::now();
        // 화면을 고르기 전의 이동은 버린다
        assert_eq!(state.convert(&[RemoteInputEvent::Move { x: 0, y: 0 }], now, (0.0, 0.0)).1, 1);
        let mut state = aimed();
        let (inputs, _) = state.convert(&[
            RemoteInputEvent::Move { x: 65535, y: 65535 },
            RemoteInputEvent::Button { n: 0, down: true },
            RemoteInputEvent::Move { x: 0, y: 0 },
            RemoteInputEvent::Button { n: 0, down: false },
            RemoteInputEvent::Move { x: 0, y: 0 },
        ], now, (0.0, 0.0));
        let kinds: Vec<(u32, f64, f64)> = inputs.iter().map(|input| match *input {
            MacInjectedInput::Mouse { event_type, x, y, .. } => (event_type, x, y),
            _ => panic!("{input:?}"),
        }).collect();
        assert_eq!(kinds, [
            (kCGEventMouseMoved, 100.0 + 1511.0, 50.0 + 981.0),
            (kCGEventLeftMouseDown, 1611.0, 1031.0),
            (kCGEventLeftMouseDragged, 100.0, 50.0),
            (kCGEventLeftMouseUp, 100.0, 50.0),
            (kCGEventMouseMoved, 100.0, 50.0),
        ]);
    }

    #[test]
    fn quick_clicks_in_one_place_count_up_and_a_pause_or_a_move_starts_over() {
        let mut state = aimed();
        let t0 = Instant::now();
        let click = |state: &mut MacInputState, at: Instant, n: u8| -> Vec<i64> {
            state.convert(&[RemoteInputEvent::Button { n, down: true }, RemoteInputEvent::Button { n, down: false }], at, (0.0, 0.0)).0.iter().map(|input| match *input {
                MacInjectedInput::Mouse { clicks, .. } => clicks,
                _ => panic!(),
            }).collect()
        };
        state.convert(&[RemoteInputEvent::Move { x: 30000, y: 30000 }], t0, (0.0, 0.0));
        assert_eq!(click(&mut state, t0, 0), [1, 1]);
        assert_eq!(click(&mut state, t0 + Duration::from_millis(200), 0), [2, 2], "a double click");
        assert_eq!(click(&mut state, t0 + Duration::from_millis(400), 0), [3, 3], "a triple click selects the line");
        assert_eq!(click(&mut state, t0 + Duration::from_millis(1400), 0), [1, 1], "too late");
        assert_eq!(click(&mut state, t0 + Duration::from_millis(1500), 2), [1, 1], "another button");
        state.convert(&[RemoteInputEvent::Move { x: 40000, y: 30000 }], t0, (0.0, 0.0));
        assert_eq!(click(&mut state, t0 + Duration::from_millis(1600), 2), [1, 1], "moved away");
        // 오른쪽은 CG 버튼 1, 가운데는 2
        let (inputs, _) = state.convert(&[RemoteInputEvent::Button { n: 2, down: true }, RemoteInputEvent::Button { n: 1, down: true }], t0, (0.0, 0.0));
        let kinds: Vec<(u32, u32)> = inputs.iter().map(|input| match *input {
            MacInjectedInput::Mouse { event_type, button, .. } => (event_type, button),
            _ => panic!("{input:?}"),
        }).collect();
        assert_eq!(kinds, [(kCGEventRightMouseDown, 1), (kCGEventOtherMouseDown, 2)]);
    }

    #[test]
    fn a_button_before_any_move_presses_where_the_cursor_already_is() {
        let mut state = aimed();
        let (inputs, _) = state.convert(&[RemoteInputEvent::Button { n: 0, down: true }], Instant::now(), (321.0, 123.0));
        assert!(matches!(inputs[..], [MacInjectedInput::Mouse { x: 321.0, y: 123.0, .. }]), "{inputs:?}");
    }

    #[test]
    fn the_wheel_goes_in_lines_with_the_cgevent_sign_and_keeps_the_remainder() {
        let mut state = MacInputState::new();
        let now = Instant::now();
        // 아래로 한 칸 = CGEvent 의 -1, 오른쪽 두 칸 = -2
        assert_eq!(state.convert(&[RemoteInputEvent::Wheel { dx: 240, dy: 120 }], now, (0.0, 0.0)).0, [MacInjectedInput::Scroll { lines_y: -1, lines_x: -2 }]);
        // 트랙패드의 작은 값은 한 칸이 찰 때까지 넣지 않는다
        assert!(state.convert(&[RemoteInputEvent::Wheel { dx: 0, dy: -60 }], now, (0.0, 0.0)).0.is_empty());
        assert_eq!(state.convert(&[RemoteInputEvent::Wheel { dx: 0, dy: -60 }], now, (0.0, 0.0)).0, [MacInjectedInput::Scroll { lines_y: 1, lines_x: 0 }]);
    }

    #[test]
    fn lock_state_sets_the_caps_lock_lock_directly_and_never_num_lock() {
        let mut state = MacInputState::new();
        let now = Instant::now();
        let lock = |caps, num| RemoteInputEvent::LockState { caps, num };
        let host = Some(LockKeyStates { caps: Some(false), num: None });
        assert_eq!(state.convert_with_host_locks(&[lock(Some(false), Some(true))], now, (0.0, 0.0), host), (Vec::new(), 0));
        assert_eq!(state.convert_with_host_locks(&[lock(Some(true), Some(false)), lock(Some(true), Some(false))], now, (0.0, 0.0), host), (vec![MacInjectedInput::CapsLock { on: true }], 0));
        // 읽지 않은 묶음은 맞추지 않고 센다
        assert_eq!(state.convert(&[lock(Some(true), None)], now, (0.0, 0.0)).1, 1);
    }

    #[test]
    fn the_recording_injector_keeps_the_batch_order() {
        let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut injector = MacInputInjector::recording(std::sync::Arc::clone(&recorded));
        injector.aim_pointer_at(Some(TARGET));
        injector.inject(&[key("KeyA", true), RemoteInputEvent::Move { x: 0, y: 0 }, key("KeyA", false)]);
        let got = recorded.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert!(matches!(got[..], [MacInjectedInput::Key { down: true, .. }, MacInjectedInput::Mouse { .. }, MacInjectedInput::Key { down: false, .. }]), "{got:?}");
    }
}
