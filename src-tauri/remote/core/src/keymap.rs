//! W3C `KeyboardEvent.code` → 호스트 OS 의 물리 키 값(설계서 §7.2).
//!
//! 뷰어는 글자를 모르고 키 위치만 보낸다 — 한/영 전환과 한글 조합은 호스트의 IME 가 한다.
//!
//! 표의 출처: Chromium `ui/events/keycodes/dom/dom_code_data.inc`
//!   https://raw.githubusercontent.com/chromium/chromium/main/ui/events/keycodes/dom/dom_code_data.inc
//!   2026-11-27 에 받음(그 파일의 마지막 변경 커밋 863ae6f44a6d93d0aaa3674b0554f4a9298d5fd1, 2025-01-03).
//! 뽑은 규칙: `DOM_CODE(usb, evdev, xkb, win, mac, "code", id)` 행 가운데
//!   ① USB usage page 가 0x07(Keyboard/Keypad) ② code 문자열이 NULL 이 아님 ③ win ≠ 0 ④ evdev ≠ 0 인 것을
//!   원본 순서 그대로, 값도 그대로(win · mac · evdev 순) 옮겼다. 주석 처리된 행은 뺀다.
//!   mac 의 0xffff 는 원본의 "없음" 표시다. xkb 열은 evdev + 8 이라 싣지 않았다(X11 은 더해서 쓴다).
//!   규칙 밖에서 뺀 것은 `Power` 하나 — 무인 호스트가 꺼지면 사람이 가야 한다.
//! 값을 손으로 고치지 마라. 표를 바꾸려면 원본을 다시 받아 같은 규칙으로 뽑는다.

use crate::wire::{RemoteInputEvent, RemoteOs};

/// (code, Windows 스캔코드 — 상위 바이트 0xe0 = 확장 키, macOS 가상 키코드 — 0xffff = 없음, Linux evdev)
const KEYMAP_ROWS: &[(&str, u16, u16, u16)] = &[
    ("KeyA", 0x001e, 0x0000, 0x001e),
    ("KeyB", 0x0030, 0x000b, 0x0030),
    ("KeyC", 0x002e, 0x0008, 0x002e),
    ("KeyD", 0x0020, 0x0002, 0x0020),
    ("KeyE", 0x0012, 0x000e, 0x0012),
    ("KeyF", 0x0021, 0x0003, 0x0021),
    ("KeyG", 0x0022, 0x0005, 0x0022),
    ("KeyH", 0x0023, 0x0004, 0x0023),
    ("KeyI", 0x0017, 0x0022, 0x0017),
    ("KeyJ", 0x0024, 0x0026, 0x0024),
    ("KeyK", 0x0025, 0x0028, 0x0025),
    ("KeyL", 0x0026, 0x0025, 0x0026),
    ("KeyM", 0x0032, 0x002e, 0x0032),
    ("KeyN", 0x0031, 0x002d, 0x0031),
    ("KeyO", 0x0018, 0x001f, 0x0018),
    ("KeyP", 0x0019, 0x0023, 0x0019),
    ("KeyQ", 0x0010, 0x000c, 0x0010),
    ("KeyR", 0x0013, 0x000f, 0x0013),
    ("KeyS", 0x001f, 0x0001, 0x001f),
    ("KeyT", 0x0014, 0x0011, 0x0014),
    ("KeyU", 0x0016, 0x0020, 0x0016),
    ("KeyV", 0x002f, 0x0009, 0x002f),
    ("KeyW", 0x0011, 0x000d, 0x0011),
    ("KeyX", 0x002d, 0x0007, 0x002d),
    ("KeyY", 0x0015, 0x0010, 0x0015),
    ("KeyZ", 0x002c, 0x0006, 0x002c),
    ("Digit1", 0x0002, 0x0012, 0x0002),
    ("Digit2", 0x0003, 0x0013, 0x0003),
    ("Digit3", 0x0004, 0x0014, 0x0004),
    ("Digit4", 0x0005, 0x0015, 0x0005),
    ("Digit5", 0x0006, 0x0017, 0x0006),
    ("Digit6", 0x0007, 0x0016, 0x0007),
    ("Digit7", 0x0008, 0x001a, 0x0008),
    ("Digit8", 0x0009, 0x001c, 0x0009),
    ("Digit9", 0x000a, 0x0019, 0x000a),
    ("Digit0", 0x000b, 0x001d, 0x000b),
    ("Enter", 0x001c, 0x0024, 0x001c),
    ("Escape", 0x0001, 0x0035, 0x0001),
    ("Backspace", 0x000e, 0x0033, 0x000e),
    ("Tab", 0x000f, 0x0030, 0x000f),
    ("Space", 0x0039, 0x0031, 0x0039),
    ("Minus", 0x000c, 0x001b, 0x000c),
    ("Equal", 0x000d, 0x0018, 0x000d),
    ("BracketLeft", 0x001a, 0x0021, 0x001a),
    ("BracketRight", 0x001b, 0x001e, 0x001b),
    ("Backslash", 0x002b, 0x002a, 0x002b),
    ("Semicolon", 0x0027, 0x0029, 0x0027),
    ("Quote", 0x0028, 0x0027, 0x0028),
    ("Backquote", 0x0029, 0x0032, 0x0029),
    ("Comma", 0x0033, 0x002b, 0x0033),
    ("Period", 0x0034, 0x002f, 0x0034),
    ("Slash", 0x0035, 0x002c, 0x0035),
    ("CapsLock", 0x003a, 0x0039, 0x003a),
    ("F1", 0x003b, 0x007a, 0x003b),
    ("F2", 0x003c, 0x0078, 0x003c),
    ("F3", 0x003d, 0x0063, 0x003d),
    ("F4", 0x003e, 0x0076, 0x003e),
    ("F5", 0x003f, 0x0060, 0x003f),
    ("F6", 0x0040, 0x0061, 0x0040),
    ("F7", 0x0041, 0x0062, 0x0041),
    ("F8", 0x0042, 0x0064, 0x0042),
    ("F9", 0x0043, 0x0065, 0x0043),
    ("F10", 0x0044, 0x006d, 0x0044),
    ("F11", 0x0057, 0x0067, 0x0057),
    ("F12", 0x0058, 0x006f, 0x0058),
    ("PrintScreen", 0xe037, 0xffff, 0x0063),
    ("ScrollLock", 0x0046, 0xffff, 0x0046),
    ("Pause", 0x0045, 0xffff, 0x0077),
    ("Insert", 0xe052, 0x0072, 0x006e),
    ("Home", 0xe047, 0x0073, 0x0066),
    ("PageUp", 0xe049, 0x0074, 0x0068),
    ("Delete", 0xe053, 0x0075, 0x006f),
    ("End", 0xe04f, 0x0077, 0x006b),
    ("PageDown", 0xe051, 0x0079, 0x006d),
    ("ArrowRight", 0xe04d, 0x007c, 0x006a),
    ("ArrowLeft", 0xe04b, 0x007b, 0x0069),
    ("ArrowDown", 0xe050, 0x007d, 0x006c),
    ("ArrowUp", 0xe048, 0x007e, 0x0067),
    ("NumLock", 0xe045, 0x0047, 0x0045),
    ("NumpadDivide", 0xe035, 0x004b, 0x0062),
    ("NumpadMultiply", 0x0037, 0x0043, 0x0037),
    ("NumpadSubtract", 0x004a, 0x004e, 0x004a),
    ("NumpadAdd", 0x004e, 0x0045, 0x004e),
    ("NumpadEnter", 0xe01c, 0x004c, 0x0060),
    ("Numpad1", 0x004f, 0x0053, 0x004f),
    ("Numpad2", 0x0050, 0x0054, 0x0050),
    ("Numpad3", 0x0051, 0x0055, 0x0051),
    ("Numpad4", 0x004b, 0x0056, 0x004b),
    ("Numpad5", 0x004c, 0x0057, 0x004c),
    ("Numpad6", 0x004d, 0x0058, 0x004d),
    ("Numpad7", 0x0047, 0x0059, 0x0047),
    ("Numpad8", 0x0048, 0x005b, 0x0048),
    ("Numpad9", 0x0049, 0x005c, 0x0049),
    ("Numpad0", 0x0052, 0x0052, 0x0052),
    ("NumpadDecimal", 0x0053, 0x0041, 0x0053),
    ("IntlBackslash", 0x0056, 0x000a, 0x0056),
    ("ContextMenu", 0xe05d, 0x006e, 0x007f),
    ("NumpadEqual", 0x0059, 0x0051, 0x0075),
    ("F13", 0x0064, 0x0069, 0x00b7),
    ("F14", 0x0065, 0x006b, 0x00b8),
    ("F15", 0x0066, 0x0071, 0x00b9),
    ("F16", 0x0067, 0x006a, 0x00ba),
    ("F17", 0x0068, 0x0040, 0x00bb),
    ("F18", 0x0069, 0x004f, 0x00bc),
    ("F19", 0x006a, 0x0050, 0x00bd),
    ("F20", 0x006b, 0x005a, 0x00be),
    ("F21", 0x006c, 0xffff, 0x00bf),
    ("F22", 0x006d, 0xffff, 0x00c0),
    ("F23", 0x006e, 0xffff, 0x00c1),
    ("F24", 0x0076, 0xffff, 0x00c2),
    ("Help", 0xe03b, 0xffff, 0x008a),
    ("Undo", 0xe008, 0xffff, 0x0083),
    ("Cut", 0xe017, 0xffff, 0x0089),
    ("Copy", 0xe018, 0xffff, 0x0085),
    ("Paste", 0xe00a, 0xffff, 0x0087),
    ("AudioVolumeMute", 0xe020, 0x004a, 0x0071),
    ("AudioVolumeUp", 0xe030, 0x0048, 0x0073),
    ("AudioVolumeDown", 0xe02e, 0x0049, 0x0072),
    ("NumpadComma", 0x007e, 0x005f, 0x0079),
    ("IntlRo", 0x0073, 0x005e, 0x0059),
    ("KanaMode", 0x0070, 0xffff, 0x005d),
    ("IntlYen", 0x007d, 0x005d, 0x007c),
    ("Convert", 0x0079, 0xffff, 0x005c),
    ("NonConvert", 0x007b, 0xffff, 0x005e),
    ("Lang1", 0x0072, 0x0068, 0x007a),
    ("Lang2", 0x0071, 0x0066, 0x007b),
    ("Lang3", 0x0078, 0xffff, 0x005a),
    ("Lang4", 0x0077, 0xffff, 0x005b),
    ("ControlLeft", 0x001d, 0x003b, 0x001d),
    ("ShiftLeft", 0x002a, 0x0038, 0x002a),
    ("AltLeft", 0x0038, 0x003a, 0x0038),
    ("MetaLeft", 0xe05b, 0x0037, 0x007d),
    ("ControlRight", 0xe01d, 0x003e, 0x0061),
    ("ShiftRight", 0x0036, 0x003c, 0x0036),
    ("AltRight", 0xe038, 0x003d, 0x0064),
    ("MetaRight", 0xe05c, 0x0036, 0x007e),
];

const MACOS_KEYCODE_ABSENT: u16 = 0xffff;

/// `SendInput` 의 `KEYEVENTF_SCANCODE` 에 넣는 값. `extended` 면 `KEYEVENTF_EXTENDEDKEY` 를 같이 건다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsKeyScancode {
    pub scancode: u8,
    pub extended: bool,
}

fn keymap_row(code: &str) -> Option<&'static (&'static str, u16, u16, u16)> {
    // 136행 선형 탐색 — 키 입력은 초당 수십 건이라 색인을 둘 이유가 없다.
    KEYMAP_ROWS.iter().find(|row| row.0 == code)
}

/// 호스트 net 의 주입 전 검증(§7.6)이 쓰는 기준 — 표에 없는 문자열은 버리고 센다.
pub fn key_code_is_known(code: &str) -> bool {
    keymap_row(code).is_some()
}

/// 원본 표의 Windows 값은 Chromium 이 **창 메시지**에서 읽는 (확장 비트, 스캔코드)다. 두 키는 그 표기가 `SendInput` 이 받는
/// 값과 달라 여기서 가른다 — 표는 고치지 않는다. 근거는 자판 배열 조회다(M1b, 한국어 배열의 `MapVirtualKeyW(…, MAPVK_VSC_TO_VK_EX)`
/// — 키를 실제로 넣어 본 것은 아니다): 0x45 → VK_NUMLOCK, E0 45 → 없음.
/// - `NumLock`: 표는 0xe045(창 메시지가 NumLock 에 확장 비트를 붙여 보여 준다)지만 넣는 값은 E0 없는 0x45 다.
/// - `Pause`: 표의 0x0045 를 넣으면 **NumLock 이 눌린다.** 실제 Pause 키는 E1 1D 45 를 내는데 `SendInput` 의 스캔코드로는
///   E1 접두를 넣지 못한다 → None. 스캔코드가 없을 뿐 Windows 호스트에 전달은 된다 — 도우미가 이 키만 가상 키 VK_PAUSE 로
///   넣는다(agent `inject_windows.rs`).
pub fn windows_scancode_for_key_code(code: &str) -> Option<WindowsKeyScancode> {
    match code {
        "NumLock" => Some(WindowsKeyScancode { scancode: 0x45, extended: false }),
        "Pause" => None,
        _ => keymap_row(code).map(|row| WindowsKeyScancode { scancode: (row.1 & 0xff) as u8, extended: row.1 >> 8 == 0xe0 }),
    }
}

/// 역조회 — Windows 뷰어의 Win 키 훅(`KBDLLHOOKSTRUCT` 의 스캔코드 · 확장 비트)이 Win 과 같이 누른 키를 code 로 바꾼다. 표의
/// Windows 열 표기(상위 바이트 0xe0 = 확장 키) 그대로 찾는다 — `windows_scancode_for_key_code` 의 NumLock · Pause 보정은 넣는 쪽 얘기라
/// 여기엔 없다. 같은 값이 여러 행이면 첫 행(지금은 없다 — 테스트가 열마다 값이 겹치지 않음을 본다).
pub fn key_code_for_windows_scancode(scancode: u16) -> Option<&'static str> {
    KEYMAP_ROWS.iter().find(|row| row.1 == scancode).map(|row| row.0)
}

/// 표에 있어도 Mac 키보드에 없는 키(PrintScreen·Pause·변환 등)는 None 이다.
pub fn macos_keycode_for_key_code(code: &str) -> Option<u16> {
    keymap_row(code).map(|row| row.2).filter(|keycode| *keycode != MACOS_KEYCODE_ABSENT)
}

/// evdev 키코드. 포털 `NotifyKeyboardKeycode` 는 이 값을, XTEST 는 여기에 8 을 더한 값을 받는다.
pub fn evdev_keycode_for_key_code(code: &str) -> Option<u16> {
    keymap_row(code).map(|row| row.3)
}

/// 뷰어가 보낸 `repeat` keydown 을 호스트가 주입하는가(§7.2).
/// Windows `SendInput`·macOS `CGEventPost` 로 넣은 키는 스스로 반복되지 않아 그대로 넣어야 하고,
/// Wayland·X11 은 포커스를 가진 클라이언트가 스스로 반복하므로 넣으면 두 배가 된다.
pub fn host_injects_key_repeat(host_os: RemoteOs) -> bool {
    match host_os {
        RemoteOs::Windows | RemoteOs::Macos => true,
        RemoteOs::Linux => false,
    }
}

/// Caps Lock · Num Lock 의 켜짐(설계서 rustdesk-adoption §8 L). None = 모른다 · 맞추지 않는다 — 와이어의 `LockState` 와 호스트가 읽은
/// 상태(macOS 호스트에는 Num Lock 이 없다)를 같은 모양으로 담는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LockKeyStates {
    pub caps: Option<bool>,
    pub num: Option<bool>,
}

impl LockKeyStates {
    /// 같은 묶음에서 앞서 넣은 Lock 키 누름을 반영한다. 호스트는 묶음을 넣기 **전에** 한 번 읽는데, [CapsLock 누름 · 뗌, LockState]
    /// 가 한 묶음으로 오면 읽은 값에는 그 누름이 없어 맞추기가 한 번 더 뒤집는다. 반복 keydown 은 켜짐을 바꾸지 않는다(OS 는 뗀 키의
    /// 새 누름에서만 뒤집는다). macOS 는 키 이벤트로 뒤집히지 않아 이것을 쓰지 않는다.
    pub fn note_injected_key(&mut self, code: &str, down: bool, repeat: bool) {
        if !down || repeat {
            return;
        }
        let flip = |state: &mut Option<bool>| *state = state.map(|on| !on);
        match code {
            "CapsLock" => flip(&mut self.caps),
            "NumLock" => flip(&mut self.num),
            _ => {}
        }
    }
}

/// 뷰어가 원하는 켜짐(`wanted`)에 맞추려고 호스트가 눌렀다 뗄 Lock 키 `code` 들. 둘 다 아는 것만, 다를 때만 — 같은데 누르면 맞던 것이
/// 어긋난다. 세션이 끝날 때 되돌리지 않는다(원격 사용자가 친 결과다).
pub fn lock_keys_to_toggle(host: LockKeyStates, wanted: LockKeyStates) -> Vec<&'static str> {
    let differs = |host: Option<bool>, wanted: Option<bool>| matches!((host, wanted), (Some(host), Some(wanted)) if host != wanted);
    let mut codes = Vec::new();
    if differs(host.caps, wanted.caps) {
        codes.push("CapsLock");
    }
    if differs(host.num, wanted.num) {
        codes.push("NumLock");
    }
    codes
}

/// 호스트의 Lock 켜짐을 읽어야 하는 묶음인가 — 읽기는 OS 를 부르므로 `LockState` 가 든 묶음에서만 한다.
pub fn input_batch_has_lock_state(events: &[RemoteInputEvent]) -> bool {
    events.iter().any(|event| matches!(event, RemoteInputEvent::LockState { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn only_lock_keys_whose_state_differs_on_both_known_sides_are_toggled() {
        let state = |caps, num| LockKeyStates { caps, num };
        assert!(lock_keys_to_toggle(state(Some(false), Some(true)), state(Some(false), Some(true))).is_empty());
        assert_eq!(lock_keys_to_toggle(state(Some(false), Some(true)), state(Some(true), Some(true))), ["CapsLock"]);
        assert_eq!(lock_keys_to_toggle(state(Some(true), Some(true)), state(Some(false), Some(false))), ["CapsLock", "NumLock"]);
        // 모르는 쪽(macOS 호스트의 Num Lock · 지운 Caps Lock)은 누르지 않는다
        assert!(lock_keys_to_toggle(state(Some(false), None), state(Some(false), Some(true))).is_empty());
        assert!(lock_keys_to_toggle(state(Some(false), Some(false)), state(None, None)).is_empty());
        // 맞추기에 쓰는 두 키는 표에 있다(Windows 스캔코드 · X11 키코드가 나온다)
        assert!(["CapsLock", "NumLock"].iter().all(|code| key_code_is_known(code) && windows_scancode_for_key_code(code).is_some()));
    }

    #[test]
    fn a_fresh_lock_key_press_earlier_in_the_batch_flips_the_state_read_before_it() {
        let mut host = LockKeyStates { caps: Some(false), num: None };
        host.note_injected_key("CapsLock", true, false);
        assert_eq!(host, LockKeyStates { caps: Some(true), num: None });
        // 뗌 · 반복 · 다른 키 · 모르는 켜짐은 그대로다
        host.note_injected_key("CapsLock", false, false);
        host.note_injected_key("CapsLock", true, true);
        host.note_injected_key("KeyA", true, false);
        host.note_injected_key("NumLock", true, false);
        assert_eq!(host, LockKeyStates { caps: Some(true), num: None });
    }

    #[test]
    fn three_os_tables_cover_the_same_code_set() {
        let codes: BTreeSet<&str> = KEYMAP_ROWS.iter().map(|row| row.0).collect();
        assert_eq!(codes.len(), KEYMAP_ROWS.len(), "같은 code 가 두 번 있다");
        assert_eq!(KEYMAP_ROWS.len(), 136);

        let mut without_macos = Vec::new();
        for code in &codes {
            // Pause 는 SendInput 의 스캔코드로 넣을 수 없는 유일한 키다(`windows_scancode_for_key_code`) — 도우미가 VK_PAUSE 로 넣는다.
            // 다른 키가 여기서 빠지면 도우미에 특례가 없어 Windows 호스트에서 버려진다
            assert_eq!(windows_scancode_for_key_code(code).is_some_and(|w| w.scancode != 0), *code != "Pause", "{code}: Windows 값");
            assert!(evdev_keycode_for_key_code(code).is_some_and(|e| e != 0), "{code}: evdev 값이 없다");
            if macos_keycode_for_key_code(code).is_none() {
                without_macos.push(*code);
            }
        }
        // Mac 키보드에 없는 키는 이 목록이 전부다 — 여기에 없는 키가 macOS 에서만 빠지면 표를 잘못 옮긴 것이다
        assert_eq!(
            without_macos,
            [
                "Convert", "Copy", "Cut", "F21", "F22", "F23", "F24", "Help", "KanaMode", "Lang3", "Lang4", "NonConvert", "Paste",
                "Pause", "PrintScreen", "ScrollLock", "Undo",
            ]
        );

        // 한 OS 안에서 두 code 가 같은 값으로 가면 한쪽 키가 다른 키로 눌린다
        for column in 1..=3 {
            let values: Vec<u16> = KEYMAP_ROWS
                .iter()
                .map(|row| [row.1, row.2, row.3][column - 1])
                .filter(|value| !(column == 2 && *value == MACOS_KEYCODE_ABSENT))
                .collect();
            assert_eq!(values.iter().collect::<BTreeSet<_>>().len(), values.len(), "열 {column} 에 같은 값이 두 번 있다");
        }

        // 한국어·일본어 키보드의 키
        for code in ["Lang1", "Lang2", "IntlRo", "IntlYen", "IntlBackslash", "Convert", "NonConvert", "KanaMode"] {
            assert!(key_code_is_known(code), "{code}");
        }
        assert_eq!(windows_scancode_for_key_code("Lang1"), Some(WindowsKeyScancode { scancode: 0x72, extended: false }));
        assert_eq!(macos_keycode_for_key_code("Lang1"), Some(0x68));
        assert_eq!(evdev_keycode_for_key_code("Lang1"), Some(0x7a));
        // kVK_ANSI_A 는 0 이다 — "없음"과 헷갈리면 A 가 안 눌린다
        assert_eq!(macos_keycode_for_key_code("KeyA"), Some(0));
    }

    #[test]
    fn extended_keys_carry_the_e0_flag() {
        let scancode = |code| windows_scancode_for_key_code(code).unwrap();
        // 같은 스캔코드를 확장 여부만으로 가르는 쌍
        assert_eq!(scancode("ArrowUp"), WindowsKeyScancode { scancode: 0x48, extended: true });
        assert_eq!(scancode("Numpad8"), WindowsKeyScancode { scancode: 0x48, extended: false });
        assert_eq!(scancode("NumpadEnter"), WindowsKeyScancode { scancode: 0x1c, extended: true });
        assert_eq!(scancode("Enter"), WindowsKeyScancode { scancode: 0x1c, extended: false });
        assert_eq!(scancode("ControlRight"), WindowsKeyScancode { scancode: 0x1d, extended: true });
        assert_eq!(scancode("ControlLeft"), WindowsKeyScancode { scancode: 0x1d, extended: false });
        assert_eq!(scancode("AltRight"), WindowsKeyScancode { scancode: 0x38, extended: true });
        assert_eq!(scancode("MetaLeft"), WindowsKeyScancode { scancode: 0x5b, extended: true });
        assert_eq!(scancode("Delete"), WindowsKeyScancode { scancode: 0x53, extended: true });
        assert_eq!(scancode("NumpadDecimal"), WindowsKeyScancode { scancode: 0x53, extended: false });
        // 표의 값(0xe045 · 0x0045)과 SendInput 이 받는 값이 다른 쌍 — 표대로 넣으면 Pause 가 NumLock 을 누른다
        assert_eq!(scancode("NumLock"), WindowsKeyScancode { scancode: 0x45, extended: false });
        assert_eq!(windows_scancode_for_key_code("Pause"), None);
        assert!(key_code_is_known("Pause"), "Pause 는 표에 있다 — 호스트 net 이 버리지 않는다(Windows 도우미는 VK_PAUSE 로 넣는다)");
        // 0x45 를 내는 code 는 NumLock 하나뿐이다
        assert!(KEYMAP_ROWS.iter().all(|row| row.0 == "NumLock" || windows_scancode_for_key_code(row.0) != Some(WindowsKeyScancode { scancode: 0x45, extended: false })));
    }

    #[test]
    fn strings_outside_the_table_map_to_none() {
        for code in ["", "keya", "KeyA ", "Unidentified", "Fn", "Power", "Sleep", "BrowserBack", "a"] {
            assert!(!key_code_is_known(code), "{code:?}");
            assert_eq!(windows_scancode_for_key_code(code), None);
            assert_eq!(macos_keycode_for_key_code(code), None);
            assert_eq!(evdev_keycode_for_key_code(code), None);
        }
    }

    #[test]
    fn a_windows_scancode_maps_back_to_its_code() {
        assert_eq!(key_code_for_windows_scancode(0x0012), Some("KeyE"));
        assert_eq!(key_code_for_windows_scancode(0xe04d), Some("ArrowRight"));
        // 같은 스캔코드를 확장 비트로만 가르는 짝
        assert_eq!(key_code_for_windows_scancode(0x004d), Some("Numpad6"));
        for code in ["KeyE", "ArrowRight", "MetaLeft", "MetaRight"] {
            let w = windows_scancode_for_key_code(code).unwrap();
            let scancode = u16::from(w.scancode) | if w.extended { 0xe000 } else { 0 };
            assert_eq!(key_code_for_windows_scancode(scancode), Some(code), "{code}");
        }
        for scancode in [0x0000, 0x00ff, 0xe000, 0x0112] {
            assert_eq!(key_code_for_windows_scancode(scancode), None, "{scancode:#x}");
        }
    }

    #[test]
    fn key_repeat_is_injected_on_windows_and_macos_and_dropped_on_linux() {
        assert!(host_injects_key_repeat(RemoteOs::Windows));
        assert!(host_injects_key_repeat(RemoteOs::Macos));
        assert!(!host_injects_key_repeat(RemoteOs::Linux));
    }
}
