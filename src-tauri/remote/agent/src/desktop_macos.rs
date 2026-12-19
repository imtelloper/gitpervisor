//! macOS 의 실제 백엔드(설계서 §6 · §7 의 macOS 행, M1c 1단계 — 유인 세션): 디스플레이 열거 · `--capture` 인자 · `CGEventPost` 입력 ·
//! 세션 동안 화면 유지 · 권한 확인. 잠금(무인 접속)과 접속 중 배너 · 입력 소스 전환은 다음 단계다.

use gpv_remote_core::display_restore_file::DisplayRestoreEntry;
use gpv_remote_core::wire::{RemoteDisplay, RemoteDisplayMode, RemoteInputEvent, RemotePermission};

use crate::capture_supervisor::CaptureChildSpec;
use crate::desktop_backend::{DisplayChange, DisplayModeSet, ViewerCaptureBox};
use crate::display_layout::{current_display_id, display_output_for_id, plan_display_change, plan_display_mode_request, remote_displays_from_outputs, DisplayModeRequestPlan};
use crate::displays_macos::{change_macos_display_mode, enumerate_macos_displays, macos_display_mode_options, restore_macos_display_modes, MacDisplay};
use crate::inject_macos::{MacInputInjector, MacPointerTarget};
use crate::macos_sys::*;

fn pointer_target_of(display: &MacDisplay) -> MacPointerTarget {
    MacPointerTarget { origin: (display.bounds.origin.x, display.bounds.origin.y), size: (display.bounds.size.width, display.bounds.size.height) }
}

/// 한 디스플레이의 후보 — 뷰어가 gsc1 을 풀 수 있으면 gsc 가 앞. 주 화면과 보조 화면이 같이 쓴다.
fn macos_display_capture_child_specs(display: &MacDisplay, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
    let source = crate::native_capture::NativeCaptureSource::MacDisplay { display_id: display.id };
    let screen_codec = screen_codec.then(|| crate::capture_args::screen_codec_capture_child_spec(source, display.pixel_width, display.pixel_height, viewer_box));
    screen_codec.into_iter().chain(crate::capture_args::macos_capture_child_specs(display.id, display.pixel_width, display.pixel_height, rung, viewer_box)).collect()
}

/// 디스플레이마다 해상도 메뉴를 붙인다(원격 도입 설계서 §10-Q). 읽지 못한 디스플레이는 메뉴 없이 간다.
fn with_macos_display_modes(mut displays: Vec<RemoteDisplay>, outputs: &[MacDisplay]) -> Vec<RemoteDisplay> {
    for (display, output) in displays.iter_mut().zip(outputs) {
        display.modes = macos_display_mode_options(output.id).map(|options| options.menu).unwrap_or_default();
    }
    displays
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

/// `login.framework` 의 `SACLockScreenImmediate` — 공개 API 에는 화면을 곧바로 잠그는 길이 없다(설계서 §8-K).
type SacLockScreenImmediate = unsafe extern "C" fn() -> i32;

/// 비공개 API 라 판마다 없을 수 있다 — 찾지 못하면 조용히 None 이고 뷰어는 [잠그기]를 그리지 않는다(`can_lock`).
fn resolve_sac_lock_screen_immediate() -> Option<SacLockScreenImmediate> {
    const LOGIN_FRAMEWORK: &std::ffi::CStr = c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login";
    // SAFETY: NUL 로 끝나는 경로 · 이름을 넘긴다. 핸들은 놓지 않는다 — 받은 함수 포인터가 프로세스가 끝날 때까지 살아야 한다.
    // 기호는 인자 없이 int 를 돌려주는 C 함수다.
    unsafe {
        let handle = libc::dlopen(LOGIN_FRAMEWORK.as_ptr(), libc::RTLD_LAZY);
        if handle.is_null() {
            agent_log!("login.framework could not be opened; this Mac cannot be locked remotely");
            return None;
        }
        let symbol = libc::dlsym(handle, c"SACLockScreenImmediate".as_ptr());
        if symbol.is_null() {
            agent_log!("SACLockScreenImmediate was not found; this Mac cannot be locked remotely");
            return None;
        }
        Some(std::mem::transmute::<*mut libc::c_void, SacLockScreenImmediate>(symbol))
    }
}

/// 이 로그인 세션의 화면이 잠겼는가(`CGSSessionScreenIsLocked` — 잠기지 않았으면 키가 없다).
fn mac_session_screen_is_locked() -> bool {
    let Some(key) = OwnedCFString::new(c"CGSSessionScreenIsLocked") else { return false };
    // SAFETY: Copy 규칙의 사전을 받아 다 쓰고 놓는다. 값은 사전이 쥔 것(Get 규칙)이라 놓지 않고, 불린인지 확인하고 읽는다.
    unsafe {
        let session = CGSessionCopyCurrentDictionary();
        if session.is_null() {
            return false;
        }
        let value = CFDictionaryGetValue(session, key.0);
        let locked = !value.is_null() && CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value);
        CFRelease(session);
        locked
    }
}

pub(crate) struct MacDesktop {
    input: MacInputInjector,
    /// 세션 동안 화면을 깨우는가. 출하 경로(`new`)는 언제나 true, 테스트의 `recording_inputs` 만 false 다.
    pub(crate) wakes_the_screen: bool,
    offered: Vec<MacDisplay>,
    captured: Option<MacDisplay>,
    display_kept_awake: Option<DisplayKeptAwake>,
    /// 잠그는 함수. 테스트 백엔드는 찾지도 않는다 — 이 Mac 을 잠그지 않는다.
    lock_screen: Option<SacLockScreenImmediate>,
}

impl MacDesktop {
    pub(crate) fn new() -> Self {
        Self {
            input: MacInputInjector::posting_to_os(),
            wakes_the_screen: true,
            offered: Vec::new(),
            captured: None,
            display_kept_awake: None,
            lock_screen: resolve_sac_lock_screen_immediate(),
        }
    }

    #[cfg(test)]
    pub(crate) fn recording_inputs(recorded: std::sync::Arc<std::sync::Mutex<Vec<crate::inject_macos::MacInjectedInput>>>) -> Self {
        Self { input: MacInputInjector::recording(recorded), wakes_the_screen: false, offered: Vec::new(), captured: None, display_kept_awake: None, lock_screen: None }
    }

    pub(crate) fn can_lock(&self) -> bool {
        self.lock_screen.is_some()
    }

    /// 뷰어의 [잠그기] · "끝나면 잠그기"(설계서 §8-K).
    pub(crate) fn lock_desktop(&mut self) {
        match self.lock_screen {
            // SAFETY: `resolve_sac_lock_screen_immediate` 가 찾은 인자 없는 함수다.
            Some(lock) => {
                let result = unsafe { lock() };
                agent_log!("the desktop lock was requested (SACLockScreenImmediate returned {result})");
            }
            None => agent_log!("the desktop was not locked: this Mac has no way to lock it (or this is the test backend)"),
        }
    }

    pub(crate) fn desktop_is_locked(&mut self) -> bool {
        self.lock_screen.is_some() && crate::desktop_lock::desktop_locked_within(crate::desktop_lock::DESKTOP_LOCK_CONFIRM_TIMEOUT, mac_session_screen_is_locked, std::thread::sleep)
    }

    pub(crate) fn displays(&mut self) -> Vec<RemoteDisplay> {
        self.offered = enumerate_macos_displays();
        self.captured = None;
        with_macos_display_modes(remote_displays_from_outputs(&self.offered), &self.offered)
    }

    /// 뷰어가 고른 해상도로 바꾼다(설계서 §10-Q). `display_id` = 마지막으로 알린 목록의 번호 — 그 사이 빠진 디스플레이는 거절한다. 장치 이름은
    /// 디스플레이 번호의 십진 글자. 테스트 백엔드(`recording_inputs`)는 거절한다 — 이 Mac 의 해상도를 바꾸지 않는다.
    pub(crate) fn set_display_mode(&mut self, display_id: u32, wanted: RemoteDisplayMode) -> Result<DisplayModeSet, String> {
        let offered = self.offered.get(display_id as usize).ok_or_else(|| format!("display {display_id} was never offered"))?;
        let id = enumerate_macos_displays().iter().find(|display| display.id == offered.id).map(|display| display.id).ok_or_else(|| format!("display {display_id} is gone"))?;
        let options = macos_display_mode_options(id).ok_or_else(|| format!("display {id} has no readable mode"))?;
        match plan_display_mode_request(&options, wanted) {
            DisplayModeRequestPlan::Apply => {}
            DisplayModeRequestPlan::AlreadyCurrent => return Err(format!("display {id} already runs at {}x{}", wanted.width, wanted.height)),
            DisplayModeRequestPlan::NotOffered => return Err(format!("display {id} does not offer {}x{}", wanted.width, wanted.height)),
        }
        if !self.wakes_the_screen {
            return Err("the test backend never changes this Mac's display mode".to_string());
        }
        change_macos_display_mode(id, wanted)?;
        Ok(DisplayModeSet { device: id.to_string(), from: options.current, to: wanted })
    }

    /// 세션이 바꾼 해상도를 되돌린다 — 세션 끝 정리의 한 단계. 테스트 백엔드는 바꾼 적이 없으니 OS 를 부르지 않는다.
    pub(crate) fn restore_display_modes(&mut self, entries: &[DisplayRestoreEntry]) {
        if self.wakes_the_screen {
            restore_macos_display_modes(entries);
        } else {
            agent_log!("display modes were not restored: the test backend never changes this Mac's display mode");
        }
    }

    pub(crate) fn capture_child_specs(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
        let displays = enumerate_macos_displays();
        let display_id = current_display_id(&self.offered, &displays, display_id);
        self.captured = display_output_for_id(&displays, display_id).copied();
        self.input.aim_pointer_at(self.captured.as_ref().map(pointer_target_of));
        let Some(display) = self.captured else { return Vec::new() };
        macos_display_capture_child_specs(&display, rung, viewer_box, screen_codec)
    }

    pub(crate) fn view_capture_child_specs(&self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
        display_output_for_id(&self.offered, display_id).map(|display| macos_display_capture_child_specs(display, rung, viewer_box, screen_codec)).unwrap_or_default()
    }

    pub(crate) fn aim_pointer_at_display(&mut self, display_id: u32) {
        if let Some(display) = display_output_for_id(&self.offered, display_id) {
            self.input.aim_pointer_at(Some(pointer_target_of(display)));
        }
    }

    pub(crate) fn snapshot_requests(&self) -> Vec<(u32, crate::native_capture::NativeCaptureArgs)> {
        crate::capture_snapshot::snapshot_requests(&self.offered, self.captured.as_ref(), |display| {
            (crate::native_capture::NativeCaptureSource::MacDisplay { display_id: display.id }, display.pixel_width, display.pixel_height)
        })
    }

    /// 다시 세는 값은 싸고(디스플레이 몇 개의 질의) 캡쳐가 쓰는 바로 그 목록이라 놓치는 변화가 없다.
    pub(crate) fn display_change(&mut self) -> Option<DisplayChange> {
        let displays = enumerate_macos_displays();
        let mut change = plan_display_change(&self.offered, &displays, self.captured.as_ref())?;
        self.captured = change.capture.display_id().and_then(|id| displays.get(id as usize).copied());
        self.input.aim_pointer_at(self.captured.as_ref().map(pointer_target_of));
        change.displays = with_macos_display_modes(change.displays, &displays);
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
        let specs = desktop.capture_child_specs(primary, 0, DEFAULT_BOX, false);
        assert_eq!(specs.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>(), ["h264_videotoolbox", "openh264"]);
        let main = enumerate_macos_displays().into_iter().find(|display| display.primary).unwrap();
        for spec in &specs {
            assert!(spec.args.windows(2).any(|pair| pair[0] == "--source" && pair[1] == format!("macos:{}", main.id)), "{:?}", spec.args);
        }
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 65535 }]);
        let corner = (main.bounds.origin.x + main.bounds.size.width - 1.0, main.bounds.origin.y + main.bounds.size.height - 1.0);
        assert!(matches!(recorded.lock().unwrap_or_else(|e| e.into_inner())[..], [MacInjectedInput::Mouse { x, y, .. }] if (x, y) == corner));
        assert_eq!(desktop.display_change(), None);
        // 시험 백엔드는 권한 창을 띄우지 않는다
        assert!(!desktop.missing_permission(RemotePermission::Control));
        // 시험 백엔드는 해상도를 바꾸지 않는다(메뉴에 있는 다른 값이어도)
        for (display_id, display) in displays.iter().enumerate() {
            if let Some(&other) = display.modes.iter().find(|mode| (mode.width, mode.height) != (display.width, display.height)) {
                assert!(desktop.set_display_mode(display_id as u32, other).unwrap_err().contains("test backend"), "display {display_id}");
            }
        }
    }
}
