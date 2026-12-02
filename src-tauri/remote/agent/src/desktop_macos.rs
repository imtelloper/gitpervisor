//! macOS 의 실제 백엔드(설계서 §6 · §7 의 macOS 행, M1c 1단계 — 유인 세션): 디스플레이 열거 · `--capture` 인자 · `CGEventPost` 입력 ·
//! 세션 동안 화면 유지 · 권한 확인. 잠금(무인 접속)과 접속 중 배너 · 입력 소스 전환은 다음 단계다.

use gpv_remote_core::wire::{RemoteDisplay, RemoteInputEvent, RemotePermission};

use crate::capture_supervisor::CaptureChildSpec;
use crate::desktop_backend::{DisplayChange, ViewerCaptureBox};
use crate::display_layout::{current_display_id, display_output_for_id, plan_display_change, remote_displays_from_outputs};
use crate::displays_macos::{enumerate_macos_displays, MacDisplay};
use crate::inject_macos::{MacInputInjector, MacPointerTarget};
use crate::macos_sys::*;

fn pointer_target_of(display: &MacDisplay) -> MacPointerTarget {
    MacPointerTarget { origin: (display.bounds.origin.x, display.bounds.origin.y), size: (display.bounds.size.width, display.bounds.size.height) }
}

/// 세션 동안 화면이 꺼지지 않게 거는 전원 요청 — 놓으면 푼다.
struct DisplayKeptAwake(IOPMAssertionID);

impl DisplayKeptAwake {
    fn request() -> Result<Self, String> {
        let kind = OwnedCFString::new(c"PreventUserIdleDisplaySleep").ok_or("the assertion type string was not made")?;
        let name = OwnedCFString::new(c"Gitpervisor remote session").ok_or("the assertion name string was not made")?;
        let mut id = 0;
        // SAFETY: 두 문자열은 호출 동안 산다 — 결과 번호는 Drop 이 놓는다.
        let result = unsafe { IOPMAssertionCreateWithName(kind.0, kIOPMAssertionLevelOn, name.0, &mut id) };
        if result != kIOReturnSuccess {
            return Err(format!("IOPMAssertionCreateWithName returned {result:#x}"));
        }
        Ok(Self(id))
    }
}

impl Drop for DisplayKeptAwake {
    fn drop(&mut self) {
        // SAFETY: `request` 가 받은 번호를 한 번 놓는다.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

/// 화면이 이미 꺼졌거나 화면 보호기가 떠 있으면 사용자 활동으로 깨운다(켜진 화면에는 아무 일도 없다). 1초마다 부른다.
fn declare_user_activity() {
    let Some(name) = OwnedCFString::new(c"Gitpervisor remote session") else { return };
    let mut id = 0;
    // SAFETY: 문자열은 호출 동안 산다. 0 = kIOPMUserActiveLocal. 받은 번호는 OS 가 시간이 지나면 스스로 푼다 — 같은 번호를 다시 넘기면
    // 새로 만들지 않고 늘린다지만, 매번 새로 받아도 쌓이지 않게 바로 놓는다.
    unsafe {
        if IOPMAssertionDeclareUserActivity(name.0, 0, &mut id) == kIOReturnSuccess {
            IOPMAssertionRelease(id);
        }
    }
}

pub(crate) struct MacDesktop {
    input: MacInputInjector,
    /// 세션 동안 화면을 깨우는가. 출하 경로(`new`)는 언제나 true, 테스트의 `recording_inputs` 만 false 다.
    pub(crate) wakes_the_screen: bool,
    offered: Vec<MacDisplay>,
    captured: Option<MacDisplay>,
    display_kept_awake: Option<DisplayKeptAwake>,
}

impl MacDesktop {
    pub(crate) fn new() -> Self {
        Self { input: MacInputInjector::posting_to_os(), wakes_the_screen: true, offered: Vec::new(), captured: None, display_kept_awake: None }
    }

    #[cfg(test)]
    pub(crate) fn recording_inputs(recorded: std::sync::Arc<std::sync::Mutex<Vec<crate::inject_macos::MacInjectedInput>>>) -> Self {
        Self { input: MacInputInjector::recording(recorded), wakes_the_screen: false, offered: Vec::new(), captured: None, display_kept_awake: None }
    }

    pub(crate) fn displays(&mut self) -> Vec<RemoteDisplay> {
        self.offered = enumerate_macos_displays();
        self.captured = None;
        remote_displays_from_outputs(&self.offered)
    }

    pub(crate) fn capture_child_specs(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<CaptureChildSpec> {
        let displays = enumerate_macos_displays();
        let display_id = current_display_id(&self.offered, &displays, display_id);
        self.captured = display_output_for_id(&displays, display_id).copied();
        self.input.aim_pointer_at(self.captured.as_ref().map(pointer_target_of));
        let Some(display) = self.captured else { return Vec::new() };
        vec![crate::capture_args::macos_capture_child_spec(display.id, display.pixel_width, display.pixel_height, rung, viewer_box)]
    }

    /// 다시 세는 값은 싸고(디스플레이 몇 개의 질의) 캡쳐가 쓰는 바로 그 목록이라 놓치는 변화가 없다.
    pub(crate) fn display_change(&mut self) -> Option<DisplayChange> {
        let displays = enumerate_macos_displays();
        let change = plan_display_change(&self.offered, &displays, self.captured.as_ref())?;
        self.captured = change.capture.display_id().and_then(|id| displays.get(id as usize).copied());
        self.input.aim_pointer_at(self.captured.as_ref().map(pointer_target_of));
        self.offered = displays;
        Some(change)
    }

    pub(crate) fn inject(&mut self, events: &[RemoteInputEvent]) {
        self.input.inject(events);
    }

    pub(crate) fn release_inputs(&mut self, up_events: &[RemoteInputEvent]) {
        if !up_events.is_empty() {
            agent_log!("releasing {} held keys and mouse buttons", up_events.len());
        }
        self.input.inject(up_events);
    }

    pub(crate) fn keep_screen_awake(&mut self) {
        if !self.wakes_the_screen {
            return;
        }
        declare_user_activity();
        if self.display_kept_awake.is_none() {
            match DisplayKeptAwake::request() {
                Ok(kept) => self.display_kept_awake = Some(kept),
                Err(error) => agent_log!("the display could not be kept awake for the session: {error}"),
            }
        }
    }

    pub(crate) fn finish_desktop_session(&mut self) {
        self.display_kept_awake = None;
    }

    /// 세션에 빠진 권한이 있는가. 있으면 OS 의 허용 창을 띄운다(한 번 거절한 권한은 OS 가 다시 묻지 않는다 — 시스템 설정 › 개인정보
    /// 보호 및 보안에서 Gitpervisor 를 켠다). 보기 전용 세션에는 손쉬운 사용이 필요 없다.
    pub(crate) fn missing_permission(&mut self, permission: RemotePermission) -> bool {
        if !self.wakes_the_screen {
            return false;
        }
        let screen = !screen_capture_is_allowed();
        let input = permission == RemotePermission::Control && !input_injection_is_allowed();
        if screen || input {
            agent_log!("missing macOS permission: screen recording {}, accessibility {} — asking the user", if screen { "no" } else { "yes" }, if input { "no" } else { "yes" });
            ask_for_missing_permissions(screen, input);
        }
        screen || input
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inject_macos::MacInjectedInput;
    use std::sync::{Arc, Mutex};

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    #[test]
    fn this_macs_main_display_is_offered_and_the_capture_aims_input_at_it_in_points() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut desktop = MacDesktop::recording_inputs(Arc::clone(&recorded));
        let displays = desktop.displays();
        let primary = displays.iter().find(|display| display.primary).expect("no primary display").id;
        // 캡쳐 전의 이동은 버려진다
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 65535 }]);
        assert!(recorded.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
        let specs = desktop.capture_child_specs(primary, 0, DEFAULT_BOX);
        assert_eq!(specs.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>(), ["openh264"]);
        let main = enumerate_macos_displays().into_iter().find(|display| display.primary).unwrap();
        assert!(specs[0].args.windows(2).any(|pair| pair[0] == "--source" && pair[1] == format!("macos:{}", main.id)), "{:?}", specs[0].args);
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 65535 }]);
        let corner = (main.bounds.origin.x + main.bounds.size.width - 1.0, main.bounds.origin.y + main.bounds.size.height - 1.0);
        assert!(matches!(recorded.lock().unwrap_or_else(|e| e.into_inner())[..], [MacInjectedInput::Mouse { x, y, .. }] if (x, y) == corner));
        assert_eq!(desktop.display_change(), None);
        // 시험 백엔드는 권한 창을 띄우지 않는다
        assert!(!desktop.missing_permission(RemotePermission::Control));
    }
}
