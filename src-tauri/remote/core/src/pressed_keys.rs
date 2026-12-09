//! 세션의 눌린 키·마우스 버튼 장부(설계서 §7.2 "수식키 고착", §11.1). 쓰는 곳은 도우미다 —
//! net 이 갖고 있으면 net 이 죽었을 때 떼어 줄 주체가 사라진다.
//!
//! 장부는 **해제용일 뿐 주입 여부를 가리지 않는다.** "이미 눌린 키의 down" 을 버리면 키 반복이 죽고,
//! keyup 이 유실된 뒤에는 다음 글자가 빠진다. 그래서 `observe` 는 아무것도 돌려주지 않는다.

use crate::wire::RemoteInputEvent;

/// 키 `code` 를 들고 있으므로 Debug 를 달지 않는다.
#[derive(Default)]
pub struct PressedKeyLedger {
    key_codes: Vec<String>,
    mouse_buttons: Vec<u8>,
}

impl PressedKeyLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// 주입한 이벤트를 적는다. 주입할지 말지는 묻지 않는다.
    pub fn observe(&mut self, event: &RemoteInputEvent) {
        match event {
            RemoteInputEvent::Key { code, down, .. } => {
                self.key_codes.retain(|held| held != code);
                if *down {
                    self.key_codes.push(code.clone());
                }
            }
            RemoteInputEvent::Button { n, down } => {
                self.mouse_buttons.retain(|held| held != n);
                if *down {
                    self.mouse_buttons.push(*n);
                }
            }
            // SecureAttention 은 키가 아니라 SAS 요청이고, HangulToggle · LockState 는 도우미가 누름과 뗌을 한 묶음에 넣는다 — 눌린 채 남을 것이 없다
            RemoteInputEvent::Move { .. } | RemoteInputEvent::Wheel { .. } | RemoteInputEvent::SecureAttention | RemoteInputEvent::HangulToggle | RemoteInputEvent::LockState { .. } | RemoteInputEvent::Unknown => {}
        }
    }

    /// 눌린 것 전부의 up 이벤트(나중에 눌린 것부터) — `ReleaseAll` · 세션 종료 · net 링크 끊김 · 도우미 종료에서 주입한다.
    pub fn release_all(&mut self) -> Vec<RemoteInputEvent> {
        let buttons = self.mouse_buttons.drain(..).rev().map(|n| RemoteInputEvent::Button { n, down: false });
        let keys = self.key_codes.drain(..).rev().map(|code| RemoteInputEvent::Key { code, down: false, repeat: false });
        buttons.chain(keys).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down, repeat: false }
    }

    #[test]
    fn release_all_lifts_every_held_key_and_button() {
        let mut ledger = PressedKeyLedger::new();
        ledger.observe(&key("ControlLeft", true));
        ledger.observe(&key("ShiftLeft", true));
        ledger.observe(&key("KeyA", true));
        ledger.observe(&key("KeyA", false));
        ledger.observe(&RemoteInputEvent::Button { n: 0, down: true });
        ledger.observe(&RemoteInputEvent::Move { x: 10, y: 10 });
        // Lock 맞추기의 누름 · 뗌은 도우미가 한 묶음으로 넣는다 — 세션 끝에 뗄 것으로 남지 않는다
        ledger.observe(&RemoteInputEvent::LockState { caps: Some(true), num: Some(true) });
        let released = ledger.release_all();
        assert!(released == [RemoteInputEvent::Button { n: 0, down: false }, key("ShiftLeft", false), key("ControlLeft", false)]);
        // 한 번 뗀 것은 다시 떼지 않는다(세션 종료와 링크 끊김이 겹쳐 두 번 불려도)
        assert!(ledger.release_all().is_empty());
    }

    #[test]
    fn up_without_down_and_down_without_up_never_block_injection() {
        let mut ledger = PressedKeyLedger::new();
        // observe 는 판정을 돌려주지 않는다 — 장부를 이유로 주입을 막을 길이 없다
        let () = ledger.observe(&key("KeyZ", false));
        assert!(ledger.release_all().is_empty());
        // keyup 이 유실된 뒤의 다음 down, 그리고 키 반복
        let () = ledger.observe(&key("KeyA", true));
        let () = ledger.observe(&key("KeyA", true));
        let () = ledger.observe(&RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: true });
        let () = ledger.observe(&RemoteInputEvent::Button { n: 2, down: false });
        assert!(ledger.release_all() == [key("KeyA", false)]);
    }
}
