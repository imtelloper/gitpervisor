//! Linux Wayland 의 실제 백엔드(설계서 §6 · §7 의 Wayland 행): xdg-desktop-portal 의 RemoteDesktop + ScreenCast 한 세션으로
//! 화면(PipeWire → `--capture --source pipewire:`)과 입력(포털 Notify*)을 얻는다.
//!
//! 세션은 GNOME 동의 창에서 호스트 앞의 사용자가 허락해야 열린다 — 모니터를 고르는 것도 그 사용자다. 한 번 허락하면 복원 토큰으로
//! 다음 접속부터는 창 없이 열린다(`portal_linux`).

use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpv_remote_core::wire::{RemoteDisplay, RemoteInputEvent, RemotePermission};

use crate::capture_supervisor::CaptureChildSpec;
use crate::desktop_backend::{DisplayChange, ViewerCaptureBox};
use crate::inject_wayland::WaylandInputInjector;
use crate::portal_linux::{read_portal_restore_token, store_portal_restore_token, PortalOpenFailure, PortalRemoteDesktopSession};

/// 동의 창을 기다리는 시간 — net 의 승인 대기와 같은 60초(호스트 앞의 사용자가 창을 읽고 누르는 시간).
const PORTAL_CONSENT_TIMEOUT: Duration = Duration::from_secs(60);
/// 이만큼 안에 열리면(복원 토큰 · 실패) 동의 창이 뜨지 않은 것으로 본다 — 토큰으로는 0.06초에 열린다(실측).
const PORTAL_CONSENT_PROBE: Duration = Duration::from_millis(1_500);

/// 이 Linux 데스크톱 세션이 Wayland 인가 — 환경 변수만 본다. `desktop_x11::x11_display_by_session_type` 과 같은 규칙이다:
/// `XDG_SESSION_TYPE` 이 말하면 그것을 믿고, 모르면(ssh · systemd 서비스) Wayland 소켓이 있는지로 가린다. 빈 값은 없는 것과 같다.
pub(crate) fn linux_session_is_wayland(wayland_display: Option<&str>, session_type: Option<&str>) -> bool {
    match session_type.filter(|value| !value.is_empty()) {
        Some("wayland") => true,
        Some("x11") => false,
        _ => wayland_display.is_some_and(|value| !value.is_empty()),
    }
}

type PortalOpenResult = Result<(PortalRemoteDesktopSession, Option<String>), PortalOpenFailure>;

/// 포털 세션을 여는 스레드와 그 결과. 동의 창이 떠 있으면 열기가 끝나지 않는다.
struct PortalOpening {
    started: Instant,
    result: mpsc::Receiver<PortalOpenResult>,
    finished: Option<PortalOpenResult>,
}

impl PortalOpening {
    fn start() -> Self {
        let (send, result) = mpsc::channel();
        let restore_token = read_portal_restore_token();
        let spawned = std::thread::Builder::new().name("gpv-portal-open".into()).spawn(move || {
            if let Err(mpsc::SendError(Ok(_late))) = send.send(PortalRemoteDesktopSession::open(restore_token)) {
                // 기다리던 쪽이 기한을 넘겨 떠났다 — 늦게 열린 세션은 놓는 순간(drop) 닫힌다.
                agent_log!("a portal session opened after the consent wait gave up, so it is closed again");
            }
        });
        let finished = spawned.err().map(|error| Err(PortalOpenFailure::Failed(format!("the portal opening thread did not start: {error}"))));
        Self { started: Instant::now(), result, finished }
    }

    /// `until` 까지 결과를 기다린다. true = 끝났다(`finished` 에 있다).
    fn wait_until(&mut self, until: Instant) -> bool {
        if self.finished.is_some() {
            return true;
        }
        match self.result.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(result) => self.finished = Some(result),
            Err(mpsc::RecvTimeoutError::Timeout) => return false,
            Err(mpsc::RecvTimeoutError::Disconnected) => self.finished = Some(Err(PortalOpenFailure::Failed("the portal opening thread ended without an answer".to_string()))),
        }
        true
    }
}

pub(crate) struct WaylandDesktop {
    /// 출하 경로(`new`)는 true, 테스트의 `recording_inputs` 만 false 다 — 포털(실제 화면 · 동의 창)을 건드리지 않는다.
    opens_portal: bool,
    session: Option<Arc<PortalRemoteDesktopSession>>,
    /// 세션을 여는 중(동의 창이 떠 있을 수 있다).
    opening: Option<PortalOpening>,
    input: WaylandInputInjector,
    /// 이 세션에서 호스트 앞의 사용자가 동의 창을 취소했다.
    refused_by_host: bool,
}

impl WaylandDesktop {
    /// D-Bus 에는 아직 붙지 않는다 — 세션이 시작될 때(`displays`) 연다.
    pub(crate) fn new() -> Self {
        Self { opens_portal: true, session: None, opening: None, input: WaylandInputInjector::not_connected(), refused_by_host: false }
    }

    /// 포털 없이 넣을 입력을 `recorded` 에 모으는 백엔드 — 변환 · 권한 판정을 실제 화면 없이 잰다. 키보드 · 포인터를 다 허락받은 세션처럼 군다.
    #[cfg(test)]
    pub(crate) fn recording_inputs(stream_size: (u32, u32), recorded: Arc<std::sync::Mutex<Vec<crate::inject_wayland::WaylandInjectedInput>>>) -> Self {
        use crate::portal_linux::{PORTAL_DEVICE_KEYBOARD, PORTAL_DEVICE_POINTER};
        let input = WaylandInputInjector::recording(stream_size, PORTAL_DEVICE_KEYBOARD | PORTAL_DEVICE_POINTER, recorded);
        Self { opens_portal: false, session: None, opening: None, input, refused_by_host: false }
    }

    fn live_session(&self) -> Option<&Arc<PortalRemoteDesktopSession>> {
        self.session.as_ref().filter(|session| !session.is_closed())
    }

    /// 세션이 아직 없으면 여는 스레드를 띄우고 잠깐(`PORTAL_CONSENT_PROBE`) 기다린다. true = 아직 안 끝났다 — 호스트 화면에 동의 창이
    /// 떠 있다(세션 가드가 뷰어에 알린다). 결과는 `displays` 가 이어서 받는다.
    pub(crate) fn awaiting_local_consent(&mut self) -> bool {
        if !self.opens_portal || self.live_session().is_some() {
            return false;
        }
        let opening = self.opening.get_or_insert_with(PortalOpening::start);
        !opening.wait_until(Instant::now() + PORTAL_CONSENT_PROBE)
    }

    /// 포털 세션의 스트림 하나. 세션이 없으면 열고 동의를 기다린다 — 이 호출이 주 스레드를 막는 동안 net 은 3초 뒤
    /// (`AGENT_READY_TIMEOUT_MS`) 빈 목록으로 진행하고, 뒤늦게 나간 `Displays` 는 net 이 세션 도중의 목록 변경으로 받아 뷰어에 넘긴다.
    /// 그동안 쌓인 `CaptureStart` 는 이 호출이 끝난 뒤에 처리된다.
    ///
    /// ponytail: 동의 창이 떠 있는 동안 뷰어가 끊으면 이 호출이 net 의 세션 종료를 못 받아, net 이 6초 뒤 도우미를 죽여서 끝난다
    /// (동의 창은 D-Bus 연결이 끊기며 닫힌다 — 실기 2026-12-09). 깔끔히 끝내려면 목록을 기다리지 않고 1초 점검에서 뒤늦게 보내야 한다.
    pub(crate) fn displays(&mut self) -> Vec<RemoteDisplay> {
        self.refused_by_host = false;
        if !self.opens_portal {
            return self.input.stream_size().map(|(width, height)| vec![RemoteDisplay { id: 0, width, height, primary: true, modes: Vec::new() }]).unwrap_or_default();
        }
        if self.session.as_ref().is_some_and(|session| session.is_closed()) {
            self.drop_session();
        }
        if self.session.is_none() {
            self.finish_opening();
        }
        match &self.session {
            Some(session) => vec![RemoteDisplay { id: 0, width: session.stream_size.0, height: session.stream_size.1, primary: true, modes: Vec::new() }],
            None => Vec::new(),
        }
    }

    fn finish_opening(&mut self) {
        let opening = self.opening.get_or_insert_with(PortalOpening::start);
        if !opening.wait_until(opening.started + PORTAL_CONSENT_TIMEOUT) {
            agent_log!("no one answered the screen sharing consent dialog within {} s; the session has no screen", PORTAL_CONSENT_TIMEOUT.as_secs());
            // 받는 쪽을 놓는다 — 그 뒤에 열린 세션은 여는 스레드가 닫는다.
            self.opening = None;
            return;
        }
        let result = self.opening.take().and_then(|opening| opening.finished);
        match result {
            Some(Ok((session, new_token))) => {
                agent_log!(
                    "portal session opened: {}x{} stream, devices {:#x}, restore token {}",
                    session.stream_size.0,
                    session.stream_size.1,
                    session.devices,
                    new_token.map_or_else(|| "not given".to_string(), |token| format!("renewed ({} chars)", token.len()))
                );
                let session = Arc::new(session);
                self.input = WaylandInputInjector::sending_to(Arc::clone(&session));
                self.session = Some(session);
            }
            Some(Err(PortalOpenFailure::Cancelled)) => {
                agent_log!("the host user declined the screen sharing consent dialog");
                self.refused_by_host = true;
            }
            Some(Err(PortalOpenFailure::Failed(reason))) => agent_log!("no portal session (screen capture and input on Wayland need xdg-desktop-portal's RemoteDesktop): {reason}"),
            None => agent_log!("the portal opening finished without a result"),
        }
    }

    fn drop_session(&mut self) {
        if let Some(session) = self.session.take() {
            session.close();
        }
        self.input = WaylandInputInjector::not_connected();
    }

    /// 후보는 PipeWire 스트림 하나다(`display_id` 는 0 뿐 — 모니터는 동의 창에서 사용자가 골랐다). 세션이 없거나 닫혔으면 빈 목록.
    pub(crate) fn capture_child_specs(&mut self, _display_id: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<CaptureChildSpec> {
        let Some(session) = self.live_session() else { return Vec::new() };
        let (node, (width, height)) = (session.stream_node, session.stream_size);
        let session = Arc::clone(session);
        vec![crate::capture_args::pipewire_capture_child_spec(node, width, height, rung, viewer_box, Arc::new(move || session.open_pipewire_remote()))]
    }

    /// 세션 도중에 모니터를 바꾸는 길이 없다 — 스트림은 동의 창에서 고른 그 모니터다.
    pub(crate) fn display_change(&mut self) -> Option<DisplayChange> {
        None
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

    /// 제어 세션인데 동의 창의 원격 조작 스위치를 켜지 않아 키보드나 포인터가 빠졌다. 그런 허락이 토큰으로 기억되면 다음 접속에도
    /// 창 없이 입력이 막힌다 — 토큰을 지워 다음에는 다시 묻게 한다.
    pub(crate) fn missing_permission(&mut self, permission: RemotePermission) -> bool {
        if permission != RemotePermission::Control || !self.input.lacks_control_devices() {
            return false;
        }
        if self.opens_portal {
            agent_log!("the portal session grants no remote input, so the restore token is removed and the next connection asks again");
            store_portal_restore_token(None);
        }
        true
    }

    /// 아무것도 하지 않는다: 포털로 넣는 입력은 컴포지터가 사용자 활동으로 친다(제어 세션은 화면이 꺼지지 않는다). 보기 전용 세션의
    /// 화면 꺼짐은 막지 않는다 — 실기 미실측.
    pub(crate) fn keep_screen_awake(&mut self) {}

    /// arboard 는 XWayland(`DISPLAY`)로 붙는다 — mutter 가 X 클립보드를 Wayland 클립보드와 잇는다(실기 2026-12-09: 뷰어 → 호스트 확인, 반대 방향은 미실측).
    pub(crate) fn host_clipboard_access(&self) -> Option<crate::host_clipboard::HostClipboardAccess> {
        let has_xwayland = std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty());
        (self.opens_portal && has_xwayland).then_some(crate::host_clipboard::HostClipboardAccess::Os)
    }

    /// 세션 정리: 포털 세션을 닫는다(GNOME 의 공유 표시가 내려간다). 다음 세션은 토큰으로 다시 연다.
    pub(crate) fn finish_desktop_session(&mut self) {
        self.drop_session();
    }

    /// 호스트 앞의 사용자가 공유를 멈췄다(동의 창 취소 · 상단 표시줄의 공유 중지).
    pub(crate) fn host_stopped_sharing(&self) -> bool {
        self.refused_by_host || self.session.as_ref().is_some_and(|session| session.is_closed())
    }

    /// 뷰어의 [잠그기] · "끝나면 잠그기"(설계서 §8-K) — 포털에는 잠그는 길이 없어 X11 과 같이 logind 로 잠근다. 테스트 백엔드는 잠그지 않는다.
    pub(crate) fn lock_desktop(&mut self) {
        if self.opens_portal {
            crate::desktop_lock::lock_linux_session();
        } else {
            agent_log!("the desktop was not locked: the test backend never locks this session");
        }
    }

    pub(crate) fn desktop_is_locked(&mut self) -> bool {
        self.opens_portal
            && crate::desktop_lock::desktop_locked_within(crate::desktop_lock::DESKTOP_LOCK_CONFIRM_TIMEOUT, crate::desktop_lock::linux_session_is_locked, std::thread::sleep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inject_wayland::WaylandInjectedInput;
    use std::sync::Mutex;

    #[test]
    fn the_wayland_check_agrees_with_the_x11_backends_refusal() {
        // X11 백엔드가 Wayland 라서 거절하는 세션이 정확히 이 백엔드가 맡는 세션이다 — 어긋나면 어느 쪽도 맡지 않거나 둘 다 맡는다
        let mut checked = 0;
        for wayland in [None, Some(""), Some("wayland-0")] {
            for session_type in [None, Some(""), Some("wayland"), Some("x11"), Some("tty")] {
                let refused_by_x11 = crate::desktop_x11::x11_display_for_session(Some(":0"), wayland, session_type).is_err();
                assert_eq!(linux_session_is_wayland(wayland, session_type), refused_by_x11, "{wayland:?} {session_type:?}");
                checked += 1;
            }
        }
        assert_eq!(checked, 15);
        assert!(linux_session_is_wayland(Some("wayland-0"), None));
        assert!(linux_session_is_wayland(None, Some("wayland")));
        assert!(!linux_session_is_wayland(Some("wayland-0"), Some("x11")));
        assert!(!linux_session_is_wayland(Some(""), Some("tty")));
    }

    #[test]
    fn the_test_backend_offers_its_stream_and_aims_moves_at_it() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut desktop = WaylandDesktop::recording_inputs((1600, 900), Arc::clone(&recorded));
        assert!(!desktop.awaiting_local_consent(), "the test backend never opens a portal");
        assert_eq!(desktop.displays(), [RemoteDisplay { id: 0, width: 1600, height: 900, primary: true, modes: Vec::new() }]);
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 0 }, RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false }]);
        desktop.release_inputs(&[RemoteInputEvent::Key { code: "KeyA".into(), down: false, repeat: false }]);
        assert_eq!(
            recorded.lock().unwrap_or_else(|e| e.into_inner()).as_slice(),
            [WaylandInjectedInput::Motion { x: 1599.0, y: 0.0 }, WaylandInjectedInput::Keycode { evdev: 30, press: true }, WaylandInjectedInput::Keycode { evdev: 30, press: false }]
        );
        assert_eq!(desktop.display_change(), None);
        assert!(desktop.host_clipboard_access().is_none(), "the test backend leaves this PC's clipboard alone");
        assert!(!desktop.host_stopped_sharing());
        // 포털 세션이 없으면 띄울 캡쳐도 없다
        assert!(desktop.capture_child_specs(0, 0, ViewerCaptureBox { max_width: 3840, max_height: 2160 }).is_empty());
    }

    #[test]
    fn a_control_session_without_granted_input_asks_for_permission() {
        use crate::portal_linux::PORTAL_DEVICE_POINTER;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut both = WaylandDesktop::recording_inputs((1600, 900), Arc::clone(&recorded));
        assert!(!both.missing_permission(RemotePermission::Control));
        let mut pointer_only = WaylandDesktop::recording_inputs((1600, 900), Arc::clone(&recorded));
        pointer_only.input = WaylandInputInjector::recording((1600, 900), PORTAL_DEVICE_POINTER, recorded);
        assert!(pointer_only.missing_permission(RemotePermission::Control));
        // 보기 전용 세션은 입력이 필요 없다
        assert!(!pointer_only.missing_permission(RemotePermission::View));
        // 세션이 안 열린 백엔드는 판정할 것이 없다(noDisplay 가 따로 간다)
        assert!(!WaylandDesktop::new().missing_permission(RemotePermission::Control));
    }

    /// 실제 포털 세션: 동의 창 없이(복원 토큰) 열리는지, PipeWire 프레임이 오는지, 포털 입력이 화면을 바꾸는지. **지금 로그인된
    /// 화면의 포인터를 움직인다** — 시험 VM 에서만: `ub-wl-sync.ps1 -Mode test -Filter a_real_portal_session -Ignored`
    #[test]
    #[ignore = "opens a real portal session — run only in the test VM"]
    fn a_real_portal_session_streams_frames_and_takes_pointer_moves() {
        use crate::capture_pipewire::PipeWireCaptureSource;
        use crate::native_capture::{CaptureBgraSource, NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
        use crate::portal_linux::PORTAL_DEVICE_POINTER;
        let mut desktop = WaylandDesktop::new();
        let started = Instant::now();
        let awaiting = desktop.awaiting_local_consent();
        println!("  consent probe: awaiting {awaiting} after {:?}", started.elapsed());
        let displays = desktop.displays();
        println!("  displays {displays:?} after {:?}", started.elapsed());
        assert!(!awaiting, "the consent dialog showed — the restore token in ~/.local/state/gitpervisor is missing or used up");
        assert_eq!(displays.len(), 1, "no portal session");
        let session = Arc::clone(desktop.session.as_ref().expect("a session after displays()"));
        println!("  stream node {} size {:?} devices {:#x}", session.stream_node, session.stream_size, session.devices);
        assert_ne!(session.devices & PORTAL_DEVICE_POINTER, 0, "the portal did not grant the pointer");

        let viewer_box = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
        let (width, height) = crate::capture_args::software_encoder_frame_size(session.stream_size.0, session.stream_size.1, 0, viewer_box);
        let request = NativeCaptureArgs { source: NativeCaptureSource::PipeWire { node_id: session.stream_node }, encoder: NativeCaptureEncoder::OpenH264, width, height, fps: 30, max_kbps: 8000, source_fd: None };
        let pipewire = session.open_pipewire_remote().expect("OpenPipeWireRemote");
        let mut source = PipeWireCaptureSource::open(session.stream_node, pipewire, &request).unwrap_or_else(|code| panic!("the PipeWire source did not open: exit code {code}"));
        let (mut frames, mut step) = (0, 0u32);
        let give_up_at = Instant::now() + Duration::from_secs(15);
        let first_frame_at = loop {
            assert!(Instant::now() < give_up_at, "only {frames} frames within 15 s");
            // 화면이 바뀌어야 프레임이 온다 — 포털로 포인터를 움직인다(가운데 근처를 오간다)
            step += 1;
            let x = (20_000 + (step * 1_500) % 20_000) as u16;
            desktop.inject(&[RemoteInputEvent::Move { x, y: 30_000 }]);
            if let Some(frame) = source.next_frame(Instant::now() + Duration::from_millis(100)).expect("the PipeWire source ended") {
                assert_eq!(frame.len(), width as usize * height as usize * 4);
                assert!(frame.iter().any(|&byte| byte != frame[0]), "frame {frames} is one flat value");
                frames += 1;
                if frames >= 5 {
                    break started.elapsed();
                }
            }
        };
        println!("  {frames} frames of {width}x{height} (fifth after {first_frame_at:?} from the start)");
        drop(source);
        desktop.finish_desktop_session();
        assert!(desktop.session.is_none() && !desktop.host_stopped_sharing());
    }
}
