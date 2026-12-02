//! 뷰어 쪽에서 키 `code` 를 손보는 규칙 셋(설계서 §7.2) — 자리 바꿈 · ⌘ keyup 보정 · macOS Caps Lock → 한/영. 모두 **뷰어 net** 이 건다(`gpv-remote-net` 의
//! `ViewerKeyFixups`) — 호스트 OS(`HelloAck`)와 이 PC 의 OS 를 둘 다 아는 곳이 거기다. GUI 는 받은 `code` 를
//! 그대로 넘긴다: 두 군데서 걸면 자리 바꿈이 두 번 일어나 원래대로 돌아간다.
//!
//! 순서: 받은 이벤트를 먼저 `MacMetaKeyupFixup` 에 넣고(뷰어의 물리 ⌘ 를 봐야 한다), 내보낼 때
//! `swap_alt_meta_key_code` 를 건다.

use crate::wire::RemoteOs;

/// 호스트와 뷰어 중 **한쪽만 macOS** 면 Alt ↔ Meta 를 맞바꾼다 — 스페이스 옆 키끼리(Alt ↔ ⌘), 그 바깥
/// 키끼리(Win/Super ↔ Option) 물리 자리가 맞는다. 자리 그대로 보내면 ⌘ 가 뷰어의 Win 키가 되는데,
/// Windows 셸과 GNOME 이 Win/Super 조합을 먼저 먹어 WebView 에 오지 않는다(Win+L 은 뷰어 PC 를 잠근다).
/// Ctrl 은 어느 방향에서도 그대로다 — 터미널의 Ctrl+C 가 뜻을 바꾸면 안 된다.
pub fn swap_alt_meta_key_code(code: &str, viewer_os: RemoteOs, host_os: RemoteOs) -> &str {
    if (viewer_os == RemoteOs::Macos) == (host_os == RemoteOs::Macos) {
        return code;
    }
    match code {
        "AltLeft" => "MetaLeft",
        "AltRight" => "MetaRight",
        "MetaLeft" => "AltLeft",
        "MetaRight" => "AltRight",
        other => other,
    }
}

fn key_code_is_modifier(code: &str) -> bool {
    matches!(code, "ShiftLeft" | "ShiftRight" | "ControlLeft" | "ControlRight" | "AltLeft" | "AltRight" | "MetaLeft" | "MetaRight")
}

/// macOS 뷰어는 ⌘ 를 누른 동안 일반 키의 keyup 을 받지 못한다(브라우저 엔진 공통의 macOS 동작) —
/// ⌘+R 뒤에 R 이 호스트에서 눌린 채로 남는다. ⌘ 가 떨어질 때 그동안 down 만 온 키의 up 을 만들어 낸다.
/// 뷰어가 macOS 일 때만 쓴다. 키 `code` 를 들고 있으므로 Debug 를 달지 않는다.
#[derive(Default)]
pub struct MacMetaKeyupFixup {
    meta_left_down: bool,
    meta_right_down: bool,
    down_without_up: Vec<String>,
}

impl MacMetaKeyupFixup {
    pub fn new() -> Self {
        Self::default()
    }

    /// 뷰어가 받은 키 이벤트를 순서대로 넣는다. 돌려주는 것은 **이 이벤트를 보낸 뒤에** up 을 합성해
    /// 보낼 `code` 들이다(뷰어의 `code` — 자리 바꿈 전).
    pub fn observe_key(&mut self, code: &str, down: bool) -> Vec<String> {
        match code {
            "MetaLeft" => self.meta_left_down = down,
            "MetaRight" => self.meta_right_down = down,
            _ if key_code_is_modifier(code) => return Vec::new(),
            _ => {
                if !down {
                    self.down_without_up.retain(|pending| pending != code);
                } else if (self.meta_left_down || self.meta_right_down) && !self.down_without_up.iter().any(|pending| pending == code) {
                    self.down_without_up.push(code.to_string());
                }
                return Vec::new();
            }
        }
        // 다른 쪽 ⌘ 가 아직 눌려 있으면 keyup 은 계속 삼켜진다 — 마지막 ⌘ 가 떨어질 때 한 번에 낸다
        if self.meta_left_down || self.meta_right_down {
            return Vec::new();
        }
        std::mem::take(&mut self.down_without_up)
    }

    /// 창 blur 로 `ReleaseAll` 을 보낸 뒤 부른다 — 창 밖에서 떨어진 ⌘ 의 keyup 은 오지 않는다.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// macOS 뷰어의 Caps Lock 한 번 = 호스트의 한/영 한 번(2026-12-02 사용자 결정). Mac 키보드에는 한/영 키가 없고 한국어 사용자는
/// Caps Lock 으로 입력 소스를 바꾸는데, 물리 키 그대로 보내면 호스트의 진짜 Caps Lock 이 켜져 영문이 대문자가 됐다(Ubuntu 실기).
/// 호스트도 macOS 면 쓰지 않는다 — Caps Lock 을 그대로 보내야 호스트 Mac 이 제 입력 소스를 바꾼다.
///
/// WebKit 은 Caps Lock 을 flagsChanged 로 만들어, 입력 소스 전환으로 쓰이는 Mac 에서는 한 번에 down · up 을 둘 다 주고 진짜 잠금으로
/// 쓰이는 Mac 에서는 켤 때 down 만 · 끌 때 up 만 준다. 어느 쪽이든 한 번 누름 = 전환 한 번이 되게, down 에서 전환하고 짝 down 이
/// 없는 up 에서만 전환한다.
#[derive(Debug, Default)]
pub struct MacCapsLockHangulToggle {
    down_seen: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MacCapsLockAction {
    /// Caps Lock 이 아니다 — 그대로 보낸다.
    PassThrough,
    /// 호스트의 한/영을 한 번 바꾼다(툴바 [한/영]과 같은 `HangulToggle`).
    HangulToggle,
    /// Caps Lock 이지만 보낼 것이 없다(짝 down 이 이미 전환했다 · 자동 반복).
    Swallow,
}

impl MacCapsLockHangulToggle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observe_key(&mut self, code: &str, down: bool) -> MacCapsLockAction {
        if code != "CapsLock" {
            return MacCapsLockAction::PassThrough;
        }
        if down {
            if std::mem::replace(&mut self.down_seen, true) {
                return MacCapsLockAction::Swallow;
            }
            return MacCapsLockAction::HangulToggle;
        }
        if std::mem::take(&mut self.down_seen) {
            return MacCapsLockAction::Swallow;
        }
        MacCapsLockAction::HangulToggle
    }

    /// 창 blur 로 `ReleaseAll` 을 보낸 뒤 — 창 밖에서 떨어진 키의 up 은 오지 않는다.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_caps_lock_press_toggles_hangul_exactly_once_in_both_webkit_shapes() {
        use MacCapsLockAction::*;
        let mut caps = MacCapsLockHangulToggle::new();
        // 입력 소스 전환 Mac: 한 번 누름에 down · up 이 둘 다 온다
        assert_eq!([caps.observe_key("CapsLock", true), caps.observe_key("CapsLock", false)], [HangulToggle, Swallow]);
        // 진짜 잠금 Mac: 켤 때 down 만, 끌 때 up 만 온다 — 둘 다 전환 한 번씩
        assert_eq!(caps.observe_key("CapsLock", true), HangulToggle);
        assert_eq!(caps.observe_key("CapsLock", true), Swallow);
        caps.reset();
        assert_eq!(caps.observe_key("CapsLock", false), HangulToggle);
        assert_eq!([caps.observe_key("KeyA", true), caps.observe_key("ShiftLeft", false)], [PassThrough, PassThrough]);
    }

    const ALL_OS: [RemoteOs; 3] = [RemoteOs::Windows, RemoteOs::Macos, RemoteOs::Linux];

    #[test]
    fn alt_and_meta_swap_only_when_exactly_one_side_is_macos() {
        for viewer in ALL_OS {
            for host in ALL_OS {
                let one_side_mac = (viewer == RemoteOs::Macos) != (host == RemoteOs::Macos);
                let swapped = |code| swap_alt_meta_key_code(code, viewer, host);
                if one_side_mac {
                    assert_eq!([swapped("AltLeft"), swapped("AltRight"), swapped("MetaLeft"), swapped("MetaRight")], ["MetaLeft", "MetaRight", "AltLeft", "AltRight"]);
                } else {
                    assert_eq!([swapped("AltLeft"), swapped("AltRight"), swapped("MetaLeft"), swapped("MetaRight")], ["AltLeft", "AltRight", "MetaLeft", "MetaRight"]);
                }
                // Ctrl 과 나머지 키는 어느 조합에서도 그대로
                for code in ["ControlLeft", "ControlRight", "ShiftLeft", "KeyC", "Lang1"] {
                    assert_eq!(swapped(code), code, "{viewer:?} → {host:?}");
                }
            }
        }
    }

    #[test]
    fn meta_keyup_synthesizes_ups_for_keys_that_only_got_a_down() {
        let mut fixup = MacMetaKeyupFixup::new();
        // ⌘ 없이 눌린 키는 대상이 아니다
        assert!(fixup.observe_key("KeyA", true).is_empty());
        assert!(fixup.observe_key("MetaLeft", true).is_empty());
        assert!(fixup.observe_key("KeyR", true).is_empty());
        // 수식키는 합성하지 않는다(자기 keyup 이 온다)
        assert!(fixup.observe_key("ShiftLeft", true).is_empty());
        // keyup 이 실제로 온 키는 뺀다
        assert!(fixup.observe_key("KeyT", true).is_empty());
        assert!(fixup.observe_key("KeyT", false).is_empty());
        assert!(fixup.observe_key("KeyW", true).is_empty());
        assert!(fixup.observe_key("KeyW", true).is_empty());
        assert_eq!(fixup.observe_key("MetaLeft", false), ["KeyR", "KeyW"]);
        // 한 번 낸 것은 다시 내지 않는다
        assert!(fixup.observe_key("MetaLeft", true).is_empty());
        assert!(fixup.observe_key("MetaLeft", false).is_empty());

        // 양쪽 ⌘ — 마지막 것이 떨어질 때 낸다
        assert!(fixup.observe_key("MetaLeft", true).is_empty());
        assert!(fixup.observe_key("MetaRight", true).is_empty());
        assert!(fixup.observe_key("KeyQ", true).is_empty());
        assert!(fixup.observe_key("MetaLeft", false).is_empty());
        assert_eq!(fixup.observe_key("MetaRight", false), ["KeyQ"]);

        assert!(fixup.observe_key("MetaLeft", true).is_empty());
        assert!(fixup.observe_key("KeyZ", true).is_empty());
        fixup.reset();
        assert!(fixup.observe_key("MetaLeft", false).is_empty());
    }
}
