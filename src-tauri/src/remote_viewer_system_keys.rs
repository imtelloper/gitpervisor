//! 원격 뷰어에서 누른 Windows 키를 이 PC 가 아니라 원격 PC 로만 보낸다(DOCS/remote-desktop-design.md §7.2, 2026-12-03).
//!
//! Windows 셸은 Win 키(단독 = 시작 메뉴, Win+R · E · D …)를 WebView 보다 먼저 먹어 canvas 의 `preventDefault` 로는 못 막는다.
//! 그래서 **가로챌 조건이 섰을 때만** 저수준 키보드 훅으로 물리 Win 키를 가로채 그 탭에 `MetaLeft` · `MetaRight` 로 보낸다
//! (`remote_viewer_system_keys_windows.rs`). 조건 = 포커스를 가진 뷰어 창에서 보이는 탭이 제어 접속이고 일시정지가 아니다.
//! 판정 재료는 클립보드 동기화가 이미 모으는 탭 상태(`remote_viewer_clipboard.rs` — 창 포커스 · 보이는 탭 · 제어 접속)에
//! 일시정지(`remote_viewer_pause` · `remote_viewer_resume`)만 더한 것이다 — 새 IPC 는 없다.
//!
//! Win 이 눌린 동안의 다른 키(R · E · D …)는 지금처럼 WebView → `remote_viewer_input` 으로 간다: Win down 을 삼켜 이 PC 의 키 상태에
//! Win 이 없으니 셸은 R 을 단축키로 보지 않고 뷰어 창에 평범한 R 로 준다 → canvas 가 KeyR 을 보낸다 → 원격에서는 앞서 간 MetaLeft 가
//! 눌린 채라 Win+R 이 된다. 두 길(훅 → 전송 스레드 · WebView → IPC)은 순서를 맞추지 않는다 — 훅 길이 한 프레임 이상 빨라 누를 때는
//! Meta 가 먼저 닿지만, 뗄 때는 Meta up 이 R up 보다 먼저 닿을 수 있다(원격의 단축키는 누를 때 서므로 결과는 같다).
//!
//! OS 별:
//! - **macOS 뷰어**: 할 일 없다 — 한쪽만 macOS 면 Alt ↔ Meta 를 맞바꿔(`key_fixups`) 원격의 Win 은 뷰어의 Option 이고, macOS 는
//!   Option 단독을 가로채지 않는다. 양쪽 다 macOS 면 ⌘ 그대로인데, 앱 메뉴 가속키는 `remote_viewer_menu.rs` 가 뗀다.
//! - **Linux 뷰어(GNOME)**: 미구현 — 셸이 Super 단독 · Super 조합을 먹는다. 방법은 GDK seat 키보드 grab(Wayland 는 단축키 억제
//!   요청)인데 잘못 건 grab 은 키보드를 창에 가둔다. 실기 없이 넣지 않는다.

#[cfg(windows)]
#[path = "remote_viewer_system_keys_windows.rs"]
mod platform;

/// 이 뷰어 창의 OS 창 손잡이를 기억한다 — 훅이 전경 창과 견준다. lib.rs 의 Focused(true) 훅이 부른다(그때는 메인 스레드라
/// 손잡이 조회가 기다리지 않는다).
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

/// 가로챌 대상(창 라벨 · 탭 세션)을 정한다. None = 가로채지 않는다(훅을 푼다). 기다리지 않는다 — 클립보드 상태 락 아래에서 부른다.
pub(crate) fn remote_viewer_system_keys_set_capturing(target: Option<(&str, u64)>) {
    #[cfg(windows)]
    platform::set_capturing(target);
    #[cfg(not(windows))]
    let _ = target;
}

/// 앱 종료 정리 — 훅을 풀고 그 스레드를 끝낸다. 이 뒤로는 다시 걸지 않는다.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RemoteViewerWinKeyPress {
    pub key: RemoteViewerWinKey,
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

/// 왼쪽 · 오른쪽 Win 각각이 지금 어디로 눌려 있는가. 훅 스레드 하나만 쓴다(훅이 걸릴 때마다 새로 시작한다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RemoteViewerWinKeyLedger {
    left: RemoteViewerWinKeyHeld,
    right: RemoteViewerWinKeyHeld,
}

impl RemoteViewerWinKeyLedger {
    pub(crate) const fn new() -> Self {
        Self { left: RemoteViewerWinKeyHeld::Up, right: RemoteViewerWinKeyHeld::Up }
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
        let swallow = |repeat| RemoteViewerWinKeyVerdict::Swallow(RemoteViewerWinKeyPress { key, down, repeat });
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
        RemoteViewerWinKeyVerdict::Swallow(RemoteViewerWinKeyPress { key, down, repeat })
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

    /// 훅 콜백은 PC 전체의 키 입력 경로다 — 막히면 모든 키가 늦는다(2026-11-06 tao 키보드 교착이 앱을 90분 멈췄다).
    #[test]
    fn the_hook_callback_never_blocks() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("remote_viewer_system_keys_windows.rs");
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
        assert!(body.contains("try_send("), "콜백이 전송 스레드로 넘기는 길(try_send)이 안 보인다 — 검사가 엉뚱한 곳을 보고 있다");
        assert!(body.contains("CallNextHookEx"), "콜백이 다음 훅으로 넘기지 않는다");
    }
}
