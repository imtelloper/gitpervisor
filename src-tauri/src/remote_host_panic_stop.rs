//! 원격 접속 긴급 끊기 전역 단축키(`Ctrl+Alt+Shift+F12` — DOCS/remote-desktop-design.md §5.4, 도입 설계 C-2).
//!
//! 세션 배너를 없앤 뒤(§5.4 D-2) 호스트 앞 사람이 원격 조작을 끊는 수단은 패널의 [끊기]뿐이었다 — 제어 세션이 마우스를 쥐고
//! 있으면 거기까지 가기 어렵다. 눌리면 패널 [끊기]와 같은 `SessionStop` 을 보낸다(내리는 변경이라 확인 없이 — 원격 주입으로
//! 눌려도 끊는 방향이라 무해하다). 뷰어가 받는 사유는 그대로 `hostStopped` 다.
//!
//! **릴리스 빌드에만 등록한다**: 전역 단축키는 프로세스 사이에서 공유라 dev 앱과 설치본이 같은 조합을 두고 늘 한쪽이 실패한다(§5.4).
//! Linux 는 플러그인(`global-hotkey`)이 X11 에서만 받는다 — Wayland 세션에서는 이 단축키가 없다(호스트도 아직 X11 만 받는다).

use gpv_remote_core::host_control_messages::{HostControlReply, HostControlRequest};
use tauri::{AppHandle, Emitter};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

use crate::i18n::text_remote;
use crate::remote_host_link::{host_net_request, remote_host_session_now};

const REMOTE_HOST_PANIC_STOP_KEY: Code = Code::F12;

fn remote_host_panic_stop_mods() -> Modifiers {
    Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT
}

/// 전역 단축키 하나가 눌렸을 때 할 일. 캡쳐(Ctrl+Shift+X) · 녹화(Ctrl+Shift+Alt+X)도 여기서 가른다 — 예전 핸들러는 ALT 여부로만
/// 갈라서, Alt 가 든 새 조합(이 F12)이 녹화로 새었다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlobalHotkeyAction {
    Capture,
    Record,
    RemoteHostPanicStop,
}

pub(crate) fn global_hotkey_action(key: Code, mods: Modifiers) -> Option<GlobalHotkeyAction> {
    let capture_mods = Modifiers::CONTROL | Modifiers::SHIFT;
    match key {
        Code::KeyX if mods == capture_mods => Some(GlobalHotkeyAction::Capture),
        Code::KeyX if mods == capture_mods | Modifiers::ALT => Some(GlobalHotkeyAction::Record),
        key if key == REMOTE_HOST_PANIC_STOP_KEY && mods == remote_host_panic_stop_mods() => Some(GlobalHotkeyAction::RemoteHostPanicStop),
        _ => None,
    }
}

/// 실패는 캡쳐 단축키와 같은 이벤트로 토스트를 띄운다 — 조용히 넘기면 "단축키가 있는데 안 눌리는" 고장이 된다.
#[cfg_attr(debug_assertions, allow(dead_code))]
pub(crate) fn register_remote_host_panic_stop(app: &AppHandle) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    match app.global_shortcut().register(Shortcut::new(Some(remote_host_panic_stop_mods()), REMOTE_HOST_PANIC_STOP_KEY)) {
        Ok(()) => log::info!("[remote] panic stop shortcut Ctrl+Alt+Shift+F12 registered"),
        Err(e) => {
            log::error!("[remote] panic stop shortcut Ctrl+Alt+Shift+F12 could not be registered: {e}");
            // 메인 창이 아직 없으면 알릴 곳이 없다 — 위 로그 줄이 남는다
            let _ = app.emit("capture://hotkey-error", text_remote::remote_panic_stop_register_failed());
        }
    }
}

/// 진행 중인 수신 세션을 끝낸다(동시에 하나 — §5.3). 단축키 핸들러는 메인 스레드라 net 의 응답을 따로 기다린다.
/// 세션이 없으면 net 을 띄우지도 묻지도 않는다 — 마지막으로 알린 세션은 net 이 살아 있을 때만 있다.
pub(crate) fn stop_remote_host_sessions_now(app: &AppHandle) {
    let Some(session) = remote_host_session_now() else {
        log::info!("[remote] panic stop shortcut pressed with no remote session");
        return;
    };
    let app = app.clone();
    std::thread::spawn(move || {
        let session_id = session.session_id;
        match host_net_request(&app, HostControlRequest::SessionStop { session_id: session_id.clone() }) {
            Ok(Ok(HostControlReply::Done)) => log::warn!("[remote] panic stop shortcut ended remote session {session_id}"),
            Ok(Ok(_)) => log::error!("[remote] panic stop: host net answered SessionStop for {session_id} with an unexpected reply"),
            Ok(Err(failure)) => log::error!("[remote] panic stop: host net refused SessionStop for {session_id}: {failure:?}"),
            Err(e) => log::error!("[remote] panic stop: SessionStop for {session_id} did not reach the host net: {e}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_registered_combination_has_its_own_action_and_f12_never_records() {
        let ctrl_shift = Modifiers::CONTROL | Modifiers::SHIFT;
        assert_eq!(global_hotkey_action(Code::KeyX, ctrl_shift), Some(GlobalHotkeyAction::Capture));
        assert_eq!(global_hotkey_action(Code::KeyX, ctrl_shift | Modifiers::ALT), Some(GlobalHotkeyAction::Record));
        // Alt 가 들었다고 녹화가 아니다 — 긴급 끊기 조합은 끊기로만 간다
        assert_eq!(global_hotkey_action(Code::F12, ctrl_shift | Modifiers::ALT), Some(GlobalHotkeyAction::RemoteHostPanicStop));
        assert_eq!(global_hotkey_action(REMOTE_HOST_PANIC_STOP_KEY, remote_host_panic_stop_mods()), Some(GlobalHotkeyAction::RemoteHostPanicStop));
        // 등록하지 않은 조합은 아무것도 하지 않는다(캡쳐로 떨어지지 않는다)
        for (key, mods) in [(Code::F12, ctrl_shift), (Code::F12, Modifiers::ALT), (Code::KeyX, Modifiers::CONTROL), (Code::KeyY, ctrl_shift)] {
            assert_eq!(global_hotkey_action(key, mods), None, "{key:?} {mods:?}");
        }
    }
}
