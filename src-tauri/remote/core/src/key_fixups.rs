//! 뷰어 쪽에서 키 `code` 를 손보는 두 규칙(설계서 §7.2). 둘 다 **뷰어 net** 이 건다(`gpv-remote-net` 의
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

#[cfg(test)]
mod tests {
    use super::*;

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
