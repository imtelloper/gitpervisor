//! 원격 뷰어에서 누른 Windows 키를 이 PC 가 아니라 원격 PC 로만 보낸다(DOCS/remote-desktop-design.md §7.2, 2026-12-03).
//!
//! Windows 셸은 Win 키(단독 = 시작 메뉴, Win+R · E · D …)를 WebView 보다 먼저 먹어 canvas 의 `preventDefault` 로는 못 막는다.
//! 그래서 저수준 키보드 훅으로 물리 Win 키를 가로채 그 탭에 `MetaLeft` · `MetaRight` 로 보낸다(`remote_viewer_system_keys_windows.rs`).
//! 훅은 창 없는 자식 프로세스가 건다(`remote_viewer_system_keys_hook_child_windows.rs`) — 이 앱의 창이 전경인 동안에는 같은 프로세스
//! 안에 건 LL 훅이 키를 받지 못했다(2026-12-09 VM 실측).
//! 조건은 둘로 나뉜다: (1) 훅을 거는 조건 = 어느 뷰어 창에든 보이는 탭이 제어 접속이고 일시정지가 아니다(창마다 그 탭을 적어 둔다).
//! (2) 키마다 콜백이 보는 조건 = 전경 창(`GetForegroundWindow`)이 (1)의 탭을 가진 뷰어 창의 최상위 손잡이다 — 웹뷰가 키보드 포커스를
//! 가졌든 최상위 창이 가졌든 참이다. tao 의 `is_focused` · Focused 이벤트로 판정하지 않는다: 2026-12-09 실기에서 캔버스를 클릭하면
//! (웹뷰가 포커스를 가진 평소 상태) 둘 다 "포커스 없음"이 되어 가로채기가 2초 안에 꺼지고 Win+E 가 뷰어 PC 탐색기를 띄웠다.
//! 판정 재료는 클립보드 동기화가 이미 모으는 탭 상태(`remote_viewer_clipboard.rs` — 보이는 탭 · 제어 접속)에
//! 일시정지(`remote_viewer_pause` · `remote_viewer_resume`)만 더한 것이다 — 새 IPC 는 없다.
//!
//! 삼킨 Win 이 눌린 동안 down 이 온 다른 키(R · E · D …)도 훅이 삼켜 같은 길로 보낸다(`decide_other_key`) — 두 길(훅 자식 → stdout
//! 읽기 스레드 · WebView → IPC)은 순서가 맞지 않아, Win+E 가 원격에 "Win down → Win up → E" 로 닿아 시작 메뉴 + 검색창 "e" 가 됐다
//! (2026-12-09 VM 실측). 그 키의 반복 · up 은 Win 을 먼저 뗐어도 훅 길로 간다. Win 없이 누른 키는 지금처럼 WebView 길이다.
//!
//! OS 별:
//! - **macOS 뷰어**: 할 일 없다 — 한쪽만 macOS 면 Alt ↔ Meta 를 맞바꿔(`key_fixups`) 원격의 Win 은 뷰어의 Option 이고, macOS 는
//!   Option 단독을 가로채지 않는다. 양쪽 다 macOS 면 ⌘ 그대로인데, 앱 메뉴 가속키는 `remote_viewer_menu.rs` 가 뗀다.
//! - **Linux 뷰어(GNOME)**: 미구현 — 셸이 Super 단독 · Super 조합을 먹는다. 방법은 GDK seat 키보드 grab(Wayland 는 단축키 억제
//!   요청)인데 잘못 건 grab 은 키보드를 창에 가둔다. 실기 없이 넣지 않는다.

#[cfg(windows)]
#[path = "remote_viewer_system_keys_windows.rs"]
mod platform;
#[cfg(windows)]
#[path = "remote_viewer_system_keys_hook_child_windows.rs"]
pub(crate) mod remote_viewer_win_key_hook_child;

/// 이 뷰어 창의 OS 창 손잡이를 기억한다 — 훅이 전경 창과 견준다. 창을 만든 직후(`build_remote_viewer_window`)와 lib.rs 의 Focused
/// 훅이 부른다 — 둘 다 메인 스레드라 손잡이 조회가 기다리지 않는다.
pub(crate) fn remote_viewer_system_keys_remember_window(window: &tauri::Window) {
    #[cfg(windows)]
    match window.hwnd() {
        Ok(hwnd) => platform::remember_window(window.label(), hwnd.0 as isize),
        Err(e) => log::warn!("[remote-viewer] no window handle for {} — the Windows key stays with this PC in that window: {e}", window.label()),
    }
    #[cfg(not(windows))]
    let _ = window;
}

pub(crate) fn remote_viewer_system_keys_forget_window(label: &str) {
    #[cfg(windows)]
    platform::forget_window(label);
    #[cfg(not(windows))]
    let _ = label;
}

/// 창마다 가로챈 키를 보낼 탭(창 라벨 · 탭 세션). 비었으면 가로채지 않는다(훅을 푼다). 기다리지 않는다 — 클립보드 상태 락 아래에서 부른다.
pub(crate) fn remote_viewer_system_keys_set_capturing(targets: &[(&str, u64)]) {
    #[cfg(windows)]
    platform::set_capturing(targets);
    #[cfg(not(windows))]
    let _ = targets;
}

/// 지금 전경인 뷰어 창의 라벨(전경이 뷰어 창이 아니면 None). 어느 스레드에서 불러도 된다 — 메인 스레드에 묻지 않는다.
#[cfg(windows)]
pub(crate) fn remote_viewer_system_keys_foreground_window() -> Option<String> {
    platform::foreground_viewer_window_label()
}

/// 앱 종료 정리 — 훅 자식을 내린다. 이 뒤로는 다시 띄우지 않는다.
pub(crate) fn remote_viewer_system_keys_shutdown() {
    #[cfg(windows)]
    platform::shutdown();
}

// ── 키별 장부(순수) ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteViewerWinKey {
    Left,
    Right,
}

impl RemoteViewerWinKey {
    /// 원격으로 가는 `code` — 뷰어 net 의 수식키 자리 바꿈(`key_fixups`)이 canvas 에서 온 것과 똑같이 걸린다.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Left => "MetaLeft",
            Self::Right => "MetaRight",
        }
    }
}

/// 원격으로 보낼 키 하나 — Win 자신이거나 삼킨 Win 이 눌린 동안 누른 다른 키다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RemoteViewerWinKeyPress {
    /// `KeyboardEvent.code` — Win 은 `MetaLeft` · `MetaRight`.
    pub code: &'static str,
    pub down: bool,
    pub repeat: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteViewerWinKeyVerdict {
    /// 이 PC 로 흘려보낸다(`CallNextHookEx`).
    PassThrough,
    /// 삼키고 원격으로 보낸다.
    Swallow(RemoteViewerWinKeyPress),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteViewerWinKeyHeld {
    Up,
    /// down 을 삼켰다 — 그 up 도 삼킨다(조건이 풀렸으면 흘려보낸다).
    Swallowed,
    /// down 이 이 PC 로 갔다 — up 까지 흘려보낸다. 중간에 조건이 서도 삼키면 이 PC 에 Win 이 눌린 채 남는다.
    PassedThrough,
}

/// 스캔코드 0..=0xff × 확장 여부 = 512 키의 비트 집합. 할당 없이 `Copy` — 훅 콜백이 `Cell` 로 통째로 읽고 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RemoteViewerScancodeSet([u64; 8]);

impl RemoteViewerScancodeSet {
    const EMPTY: Self = Self([0; 8]);

    /// 표에 있는 스캔코드(0x00xx · 0xe0xx)만 들어온다 — 키 하나에 비트 하나.
    fn bit(scancode: u16) -> (usize, u64) {
        let index = usize::from(scancode & 0xff) | if scancode >> 8 == 0xe0 { 0x100 } else { 0 };
        (index / 64, 1 << (index % 64))
    }

    fn contains(&self, scancode: u16) -> bool {
        let (word, mask) = Self::bit(scancode);
        self.0[word] & mask != 0
    }

    fn set(&mut self, scancode: u16, on: bool) {
        let (word, mask) = Self::bit(scancode);
        if on {
            self.0[word] |= mask;
        } else {
            self.0[word] &= !mask;
        }
    }
}

/// 왼쪽 · 오른쪽 Win 각각이 지금 어디로 눌려 있는가와, Win 이 아닌 키 각각이 어디로 눌려 있는가. 훅 자식의 훅 스레드 하나만 쓴다
/// (자식이 뜰 때마다 새로 시작한다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RemoteViewerWinKeyLedger {
    left: RemoteViewerWinKeyHeld,
    right: RemoteViewerWinKeyHeld,
    /// 삼킨 Win 이 눌린 동안 down 을 삼킨 키 — 반복 · up 도 삼킨다(Win 이 그 사이 떼졌어도).
    swallowed_keys: RemoteViewerScancodeSet,
    /// down 이 이 PC 로 간 키 — up 까지 흘려보낸다. 누른 채 Win 을 누르면 반복이 새 down 처럼 보이는데, 그것을 삼키면 이 PC 에 그 키가
    /// 눌린 채 남는다(Win 의 `PassedThrough` 와 같은 이유).
    passed_keys: RemoteViewerScancodeSet,
}

impl RemoteViewerWinKeyLedger {
    pub(crate) const fn new() -> Self {
        Self {
            left: RemoteViewerWinKeyHeld::Up,
            right: RemoteViewerWinKeyHeld::Up,
            swallowed_keys: RemoteViewerScancodeSet::EMPTY,
            passed_keys: RemoteViewerScancodeSet::EMPTY,
        }
    }

    /// Win 이 아닌 키. 2026-12-09 VM 실측: Win 만 훅 길로, E 는 canvas 길로 따로 가서 원격에 "Win down → Win up → E" 로 닿아 Win+E 가
    /// 시작 메뉴 + 검색창 "e" 가 됐다 — 삼킨 Win 이 눌린 동안의 키는 Win 과 같은 길로 보내 순서를 맞춘다. `scancode` = 훅의 스캔코드
    /// (확장 키면 `0xe000 |`). 표에 없는 스캔코드는 보낼 수 없으니 먹지 않는다. 할당 · 락 · 로그 없이 끝난다.
    pub(crate) fn decide_other_key(&mut self, scancode: u16, down: bool, injected: bool, capturing: bool) -> RemoteViewerWinKeyVerdict {
        // 주입된 키는 Win 과 같은 이유로 보지도 않는다
        if injected {
            return RemoteViewerWinKeyVerdict::PassThrough;
        }
        let Some(code) = gpv_remote_core::keymap::key_code_for_windows_scancode(scancode) else {
            return RemoteViewerWinKeyVerdict::PassThrough;
        };
        let swallow = |repeat| RemoteViewerWinKeyVerdict::Swallow(RemoteViewerWinKeyPress { code, down, repeat });
        if self.swallowed_keys.contains(scancode) {
            if capturing {
                if !down {
                    self.swallowed_keys.set(scancode, false);
                }
                return swallow(down);
            }
            // 조건이 풀렸다 — Win 규칙과 같다: up 은 이 PC 로 흘려보내고(원격은 blur 의 release_all 이 뗀다), 반복은 이 PC 가 처음 보는
            // down 이 되니 그 up 까지 흘려보낸다
            self.swallowed_keys.set(scancode, false);
            self.passed_keys.set(scancode, down);
            return RemoteViewerWinKeyVerdict::PassThrough;
        }
        let win_swallowed = self.left == RemoteViewerWinKeyHeld::Swallowed || self.right == RemoteViewerWinKeyHeld::Swallowed;
        if down && capturing && win_swallowed && !self.passed_keys.contains(scancode) {
            self.swallowed_keys.set(scancode, true);
            return swallow(false);
        }
        self.passed_keys.set(scancode, down);
        RemoteViewerWinKeyVerdict::PassThrough
    }

    /// 훅 콜백 안에서 부른다 — 할당 · 락 · 로그 없이 끝나야 한다. `capturing` = 지금 가로챌 조건이 서 있고 전경 창이 그 뷰어 창이다.
    pub(crate) fn decide(&mut self, key: RemoteViewerWinKey, down: bool, injected: bool, capturing: bool) -> RemoteViewerWinKeyVerdict {
        // 주입된 키는 보지도 않는다 — 이 PC 가 자기 자신에 접속하면 호스트 도우미가 넣은 Win 을 다시 가로채 보내는 고리가 된다.
        // 그때의 "원격"은 이 PC 라 시작 메뉴가 뜨는 것이 맞다
        if injected {
            return RemoteViewerWinKeyVerdict::PassThrough;
        }
        let held = match key {
            RemoteViewerWinKey::Left => &mut self.left,
            RemoteViewerWinKey::Right => &mut self.right,
        };
        let swallow = |repeat| RemoteViewerWinKeyVerdict::Swallow(RemoteViewerWinKeyPress { code: key.code(), down, repeat });
        match (*held, down) {
            (RemoteViewerWinKeyHeld::Up, true) if capturing => {
                *held = RemoteViewerWinKeyHeld::Swallowed;
                swallow(false)
            }
            (RemoteViewerWinKeyHeld::Swallowed, true) if capturing => swallow(true),
            // 조건이 풀린 뒤의 자동 반복은 이 PC 가 처음 보는 down 이 된다 — 그 up 도 흘려보내야 짝이 맞는다
            (_, true) => {
                *held = RemoteViewerWinKeyHeld::PassedThrough;
                RemoteViewerWinKeyVerdict::PassThrough
            }
            (RemoteViewerWinKeyHeld::Swallowed, false) => {
                *held = RemoteViewerWinKeyHeld::Up;
                // 조건이 풀렸으면 흘려보낸다 — 원격 쪽은 창이 blur 때 보내는 release_all 이 뗀다
                if capturing {
                    swallow(false)
                } else {
                    RemoteViewerWinKeyVerdict::PassThrough
                }
            }
            (_, false) => {
                *held = RemoteViewerWinKeyHeld::Up;
                RemoteViewerWinKeyVerdict::PassThrough
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RemoteViewerWinKey::{Left, Right};
    use RemoteViewerWinKeyVerdict::PassThrough;

    fn sent(key: RemoteViewerWinKey, down: bool, repeat: bool) -> RemoteViewerWinKeyVerdict {
        sent_code(key.code(), down, repeat)
    }

    fn sent_code(code: &'static str, down: bool, repeat: bool) -> RemoteViewerWinKeyVerdict {
        RemoteViewerWinKeyVerdict::Swallow(RemoteViewerWinKeyPress { code, down, repeat })
    }

    const KEY_E: u16 = 0x0012;
    const ARROW_RIGHT: u16 = 0xe04d;
    const NUMPAD_6: u16 = 0x004d;

    #[test]
    fn win_e_goes_to_the_remote_on_one_path_in_order() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, true));
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, true), sent_code("KeyE", false, false));
        assert_eq!(ledger.decide(Left, false, false, true), sent(Left, false, false));
        assert_eq!(ledger, RemoteViewerWinKeyLedger::new());
        // 오른쪽 Win 도 같다
        assert_eq!(ledger.decide(Right, true, false, true), sent(Right, true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, false));
    }

    #[test]
    fn a_key_without_a_swallowed_win_passes() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, true), PassThrough);
        // Win 이 이 PC 로 간 채라면(삼키지 않았다) 그 조합도 이 PC 의 것이다
        assert_eq!(ledger.decide(Left, true, false, false), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, true), PassThrough);
        // 조건 없이도 삼키지 않는다
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, false), PassThrough);
    }

    #[test]
    fn a_key_up_after_win_was_released_is_still_swallowed() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, false));
        assert_eq!(ledger.decide(Left, false, false, true), sent(Left, false, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, true));
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, true), sent_code("KeyE", false, false));
        assert_eq!(ledger, RemoteViewerWinKeyLedger::new());
    }

    #[test]
    fn a_key_pressed_before_win_passes_until_its_up() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), PassThrough);
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        // 누른 채 온 자동 반복 — 삼키면 이 PC 에 E 가 눌린 채 남는다
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, true), PassThrough);
        // 뗀 뒤 다시 누르면 Win 과 같은 길이다
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, false));
    }

    #[test]
    fn extended_and_plain_keys_with_the_same_scancode_are_kept_apart() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide_other_key(NUMPAD_6, true, false, true), PassThrough);
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide_other_key(ARROW_RIGHT, true, false, true), sent_code("ArrowRight", true, false));
        // 숫자패드 6 은 Win 전에 이 PC 로 눌렸다 — 화살표를 삼킨 것과 섞이지 않는다
        assert_eq!(ledger.decide_other_key(NUMPAD_6, true, false, true), PassThrough);
        assert_eq!(ledger.decide_other_key(NUMPAD_6, false, false, true), PassThrough);
        assert_eq!(ledger.decide_other_key(ARROW_RIGHT, false, false, true), sent_code("ArrowRight", false, false));
        assert_eq!(ledger.decide_other_key(NUMPAD_6, true, false, true), sent_code("Numpad6", true, false));
    }

    #[test]
    fn injected_and_unknown_other_keys_pass_and_do_not_touch_the_ledger() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        let before = ledger;
        assert_eq!(ledger.decide_other_key(KEY_E, true, true, true), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, false, true, true), PassThrough);
        // 표에 없는 스캔코드(0 · AltGr 의 가짜 Ctrl 처럼 한 바이트를 넘는 값을 콜백이 0 으로 접은 것)는 보낼 수 없다 — 먹지 않는다
        assert_eq!(ledger.decide_other_key(0, true, false, true), PassThrough);
        assert_eq!(ledger.decide_other_key(0, false, false, true), PassThrough);
        assert_eq!(ledger, before);
        // 물리 E 를 삼킨 채 주입된 E up 이 와도 물리 up 의 짝은 남는다
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, false, true, true), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, true), sent_code("KeyE", false, false));
    }

    #[test]
    fn a_swallowed_other_key_whose_condition_ends_lets_its_repeat_and_up_reach_this_pc() {
        // up 만 흘려보낸다
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, false), PassThrough);
        assert_eq!(ledger.decide(Left, false, false, false), PassThrough);
        assert_eq!(ledger, RemoteViewerWinKeyLedger::new());
        // 반복이 먼저 오면 그것이 이 PC 의 down 이 되고 up 도 이 PC 로 간다 — 조건이 다시 서고 Win 이 눌려 있어도
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), sent_code("KeyE", true, false));
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, false), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, true, false, true), PassThrough);
        assert_eq!(ledger.decide_other_key(KEY_E, false, false, true), PassThrough);
    }

    #[test]
    fn a_win_press_while_capturing_goes_to_the_remote_with_its_auto_repeat_and_up() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, true));
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, true));
        assert_eq!(ledger.decide(Left, false, false, true), sent(Left, false, false));
        // 다음 누름은 다시 처음부터다
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(RemoteViewerWinKey::Left.code(), "MetaLeft");
        assert_eq!(RemoteViewerWinKey::Right.code(), "MetaRight");
    }

    #[test]
    fn injected_keys_pass_and_do_not_touch_the_ledger() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, true, true), PassThrough);
        assert_eq!(ledger.decide(Left, false, true, true), PassThrough);
        assert_eq!(ledger, RemoteViewerWinKeyLedger::new());
        // 물리 키를 삼킨 채 주입된 up 이 와도 물리 up 의 짝은 남는다
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide(Left, false, true, true), PassThrough);
        assert_eq!(ledger.decide(Left, false, false, true), sent(Left, false, false));
    }

    #[test]
    fn nothing_is_swallowed_without_the_condition() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Right, true, false, false), PassThrough);
        assert_eq!(ledger.decide(Right, false, false, false), PassThrough);
        // 짝 없는 up 은 그냥 흘려보낸다
        assert_eq!(ledger.decide(Right, false, false, true), PassThrough);
    }

    #[test]
    fn a_key_whose_down_reached_this_pc_keeps_passing_until_its_up_even_if_capturing_starts() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, false), PassThrough);
        // 눌린 채 뷰어 창이 앞으로 왔다 — 반복도 up 도 이 PC 로 간다(삼키면 이 PC 에 Win 이 눌린 채 남는다)
        assert_eq!(ledger.decide(Left, true, false, true), PassThrough);
        assert_eq!(ledger.decide(Left, false, false, true), PassThrough);
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
    }

    #[test]
    fn a_swallowed_key_whose_condition_ends_lets_its_repeat_and_up_reach_this_pc() {
        // up 만 흘려보낸다
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide(Left, false, false, false), PassThrough);
        assert_eq!(ledger, RemoteViewerWinKeyLedger::new());
        // 반복이 먼저 오면 그것이 이 PC 의 down 이 되고 up 도 이 PC 로 간다 — 조건이 다시 서도
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide(Left, true, false, false), PassThrough);
        assert_eq!(ledger.decide(Left, false, false, true), PassThrough);
    }

    #[test]
    fn both_win_keys_are_kept_apart() {
        let mut ledger = RemoteViewerWinKeyLedger::new();
        assert_eq!(ledger.decide(Left, true, false, true), sent(Left, true, false));
        assert_eq!(ledger.decide(Right, true, false, true), sent(Right, true, false));
        assert_eq!(ledger.decide(Left, false, false, true), sent(Left, false, false));
        assert_eq!(ledger.decide(Right, true, false, true), sent(Right, true, true));
        assert_eq!(ledger.decide(Right, false, false, false), PassThrough);
        assert_eq!(ledger, RemoteViewerWinKeyLedger::new());
    }

    /// 훅을 다시 걸 때 두 훅이 잠깐 겹친다 — 새 훅이 먼저 불리고, 그 훅이 흘려보낸 키만 옛 훅이 같은 장부로 한 번 더 본다.
    /// 흘려보낸 판정은 두 번 봐도 같아야 한다(삼킨 키는 새 훅에서 끝나 옛 훅에 닿지 않는다).
    #[test]
    fn a_key_the_new_hook_passed_through_gets_the_same_verdict_from_the_old_hook() {
        // 시작 장부: 빈 것 · Win 을 삼킨 것 · Win 이 이 PC 로 간 것 · Win 과 E 를 삼킨 것 · E 가 이 PC 로 간 것
        let mut starts = vec![RemoteViewerWinKeyLedger::new()];
        for capturing in [true, false] {
            let mut ledger = RemoteViewerWinKeyLedger::new();
            ledger.decide(Left, true, false, capturing);
            starts.push(ledger);
        }
        let mut ledger = RemoteViewerWinKeyLedger::new();
        ledger.decide(Left, true, false, true);
        ledger.decide_other_key(KEY_E, true, false, true);
        starts.push(ledger);
        let mut ledger = RemoteViewerWinKeyLedger::new();
        ledger.decide_other_key(KEY_E, true, false, true);
        starts.push(ledger);
        // 같은 장부로 같은 키를 한 번 본다 — None = Win, Some = 그 스캔코드
        fn decide_once(ledger: &mut RemoteViewerWinKeyLedger, other: Option<u16>, down: bool, injected: bool, capturing: bool) -> RemoteViewerWinKeyVerdict {
            match other {
                None => ledger.decide(Left, down, injected, capturing),
                Some(scancode) => ledger.decide_other_key(scancode, down, injected, capturing),
            }
        }
        let mut checked = 0;
        for start in starts {
            for other in [None, Some(KEY_E), Some(0)] {
                for down in [true, false] {
                    for injected in [true, false] {
                        for capturing in [true, false] {
                            let mut ledger = start;
                            if decide_once(&mut ledger, other, down, injected, capturing) != PassThrough {
                                continue;
                            }
                            let after_new_hook = ledger;
                            let case = format!("start {start:?}, key {other:?}, down {down}, injected {injected}, capturing {capturing}");
                            assert_eq!(decide_once(&mut ledger, other, down, injected, capturing), PassThrough, "{case}");
                            assert_eq!(ledger, after_new_hook, "{case}");
                            checked += 1;
                        }
                    }
                }
            }
        }
        // 흘려보내는 경우가 하나도 없으면 이 테스트는 아무것도 재지 않는다
        assert!(checked > 60, "only {checked} pass-through cases");
    }

    /// 훅 콜백은 PC 전체의 키 입력 경로다 — 막히면 모든 키가 늦는다(2026-11-06 tao 키보드 교착이 앱을 90분 멈췄다).
    #[test]
    fn the_hook_callback_never_blocks() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("remote_viewer_system_keys_hook_child_windows.rs");
        let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n");
        let head = "extern \"system\" fn remote_viewer_system_keys_hook_proc(";
        let start = src.find(head).expect("훅 콜백을 찾지 못했다 — 이름이 바뀌었으면 이 테스트도 고쳐라");
        let body = &src[start..start + src[start..].find("\n}\n").expect("콜백 끝")];
        // 블로킹 send 만 잡는다 — try_send 는 넘치면 실패하고 돌아온다
        let body_without_try_send = body.replace("try_send(", "");
        // 일부는 조각내 이어 붙인다 — 소스 전체를 훑는 다른 구조 테스트가 이 줄을 위반으로 잡지 않게
        let forbidden = [".lock(".to_string(), "log::".into(), format!("print{}", "ln!"), "invoke".into(), "send(".into(), format!("Vec{}", "::"), "format!".into(), "String".into()];
        for needle in &forbidden {
            assert!(!body_without_try_send.contains(needle.as_str()), "훅 콜백에 막힐 수 있는 `{needle}` 가 있다:\n{body}");
        }
        assert!(body.contains("try_send("), "콜백이 쓰기 스레드로 넘기는 길(try_send)이 안 보인다 — 검사가 엉뚱한 곳을 보고 있다");
        assert!(body.contains("CallNextHookEx"), "콜백이 다음 훅으로 넘기지 않는다");
    }
}
