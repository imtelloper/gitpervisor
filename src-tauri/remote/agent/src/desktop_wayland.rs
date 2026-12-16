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
use crate::display_layout::{display_output_for_id, remote_displays_from_outputs};
use crate::inject_wayland::WaylandInputInjector;
use crate::portal_linux::{read_portal_restore_token, store_portal_restore_token, PortalOpenFailure, PortalRemoteDesktopSession, PortalStream};

/// 동의 창을 기다리는 시간 — net 의 승인 대기와 같은 60초(호스트 앞의 사용자가 창을 읽고 누르는 시간).
const PORTAL_CONSENT_TIMEOUT: Duration = Duration::from_secs(60);
/// 이만큼 안에 열리면(복원 토큰 · 실패) 동의 창이 뜨지 않은 것으로 본다 — 토큰으로는 0.06초에 열린다(실측).
const PORTAL_CONSENT_PROBE: Duration = Duration::from_millis(1_500);
/// 동의를 기다리는 동안 세션이 끝났는지 보는 간격 — net 은 끝난 세션의 정리 보고를 3초 기다린다.
const PORTAL_CONSENT_END_CHECK_INTERVAL: Duration = Duration::from_millis(100);

/// 주 루프가 아직 꺼내지 않은 net 메시지 중에 세션의 끝(`SessionEnd` · 링크 닫힘)이 있는가 — net 입력 스레드가 세우는 표시를 읽는다.
pub(crate) type SessionEndQueued = Box<dyn Fn() -> bool + Send>;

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

/// 포털 세션을 여는 스레드와 그 결과. 동의 창이 떠 있으면 열기가 끝나지 않는다. 끝나기 전에 놓으면(기한 · 세션 끝) 여는 연결을
/// 닫는다 — 포털이 그 연결의 요청을 거두며 GNOME 동의 창이 내려간다.
struct PortalOpening {
    started: Instant,
    result: mpsc::Receiver<PortalOpenResult>,
    finished: Option<PortalOpenResult>,
    /// 여는 스레드가 쓰는 연결의 사본. 세션이 열렸으면 세션의 것이 되어 닫지 않는다(`take_result`).
    connection: Option<zbus::blocking::Connection>,
}

impl PortalOpening {
    fn start() -> Self {
        let (send, result) = mpsc::channel();
        let connection = match zbus::blocking::Connection::session() {
            Ok(connection) => connection,
            Err(error) => {
                let failed = Err(PortalOpenFailure::Failed(format!("the session bus could not be reached: {error}")));
                return Self { started: Instant::now(), result, finished: Some(failed), connection: None };
            }
        };
        let restore_token = read_portal_restore_token();
        let thread_connection = connection.clone();
        let spawned = std::thread::Builder::new().name("gpv-portal-open".into()).spawn(move || {
            if let Err(mpsc::SendError(Ok(_late))) = send.send(PortalRemoteDesktopSession::open(thread_connection, restore_token)) {
                // 기다리던 쪽이 떠난 직후에 열렸다 — 늦게 열린 세션은 놓는 순간(drop) 닫힌다.
                agent_log!("a portal session opened after the consent wait gave up, so it is closed again");
            }
        });
        let finished = spawned.err().map(|error| Err(PortalOpenFailure::Failed(format!("the portal opening thread did not start: {error}"))));
        Self { started: Instant::now(), result, finished, connection: Some(connection) }
    }

    /// 끝나지 않는 열기(동의 창에 아무도 답하지 않는 것) — 포털 없이 기다림 · 기한 · 끊기를 잰다. 보내는 쪽을 쥐고 있어야 끝나지 않는다.
    #[cfg(test)]
    fn never_answered() -> (Self, mpsc::Sender<PortalOpenResult>) {
        let (send, result) = mpsc::channel();
        (Self { started: Instant::now(), result, finished: None, connection: None }, send)
    }

    fn take_result(mut self) -> Option<PortalOpenResult> {
        let result = self.finished.take();
        if matches!(result, Some(Ok(_))) {
            // 연결은 이제 세션의 것이다 — 여기서 닫으면 막 열린 세션이 닫힌다.
            self.connection = None;
        }
        result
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

impl Drop for PortalOpening {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            crate::portal_linux::withdraw_pending_portal_request(&connection);
            if let Err(error) = connection.close() {
                agent_log!("the session bus connection of an abandoned portal opening could not be closed (the consent dialog stays until this process exits): {error}");
            }
        }
    }
}

pub(crate) struct WaylandDesktop {
    /// 출하 경로(`new`)는 true, 테스트의 `recording_inputs` 만 false 다 — 포털(실제 화면 · 동의 창)을 건드리지 않는다.
    opens_portal: bool,
    session: Option<Arc<PortalRemoteDesktopSession>>,
    /// 열린 세션의 스트림(동의 창에서 고른 모니터들) — 그 자리가 디스플레이 번호다.
    streams: Vec<PortalStream>,
    /// 세션을 여는 중(동의 창이 떠 있을 수 있다).
    opening: Option<PortalOpening>,
    input: WaylandInputInjector,
    /// 이 세션에서 호스트 앞의 사용자가 동의 창을 취소했다.
    refused_by_host: bool,
    /// 이 세션에서 동의 창에 기한 안에 아무도 답하지 않았다.
    consent_timed_out: bool,
    consent_timeout: Duration,
    session_end_queued: SessionEndQueued,
    /// 화면을 켜 두는 요청을 이 세션에서 걸어 보았다 — 실패해도 1초마다 다시 부르지 않는다.
    screen_saver_inhibit_tried: bool,
    screen_saver_cookie: Option<u32>,
}

impl WaylandDesktop {
    /// D-Bus 에는 아직 붙지 않는다 — 세션이 시작될 때(`displays`) 연다.
    pub(crate) fn new(session_end_queued: SessionEndQueued) -> Self {
        Self::with_input(true, WaylandInputInjector::not_connected(), Vec::new(), session_end_queued)
    }

    /// 포털 없이 넣을 입력을 `recorded` 에 모으는 백엔드 — 변환 · 권한 판정을 실제 화면 없이 잰다. 키보드 · 포인터를 다 허락받은 세션처럼 군다.
    #[cfg(test)]
    pub(crate) fn recording_inputs(streams: Vec<PortalStream>, recorded: Arc<std::sync::Mutex<Vec<crate::inject_wayland::WaylandInjectedInput>>>) -> Self {
        use crate::portal_linux::{PORTAL_DEVICE_KEYBOARD, PORTAL_DEVICE_POINTER};
        let input = WaylandInputInjector::recording(PORTAL_DEVICE_KEYBOARD | PORTAL_DEVICE_POINTER, recorded);
        Self::with_input(false, input, streams, Box::new(|| false))
    }

    fn with_input(opens_portal: bool, input: WaylandInputInjector, streams: Vec<PortalStream>, session_end_queued: SessionEndQueued) -> Self {
        Self {
            opens_portal,
            session: None,
            streams,
            opening: None,
            input,
            refused_by_host: false,
            consent_timed_out: false,
            consent_timeout: PORTAL_CONSENT_TIMEOUT,
            session_end_queued,
            screen_saver_inhibit_tried: false,
            screen_saver_cookie: None,
        }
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

    /// 동의 창에서 고른 모니터마다 하나(포털 스트림). 세션이 없으면 열고 동의를 기다린다 — 이 호출이 주 스레드를 막는 동안 net 은
    /// 3초 뒤(`AGENT_READY_TIMEOUT_MS`) 빈 목록으로 진행하고, 뒤늦게 나간 `Displays` 는 net 이 세션 도중의 목록 변경으로 받아 뷰어에
    /// 넘긴다. 그동안 쌓인 `CaptureStart` 는 이 호출이 끝난 뒤에 처리된다. 기다리는 동안 세션이 끝나면(뷰어가 끊음) 곧바로 빈 목록으로
    /// 돌아온다 — 주 루프가 이어서 그 끝을 꺼내 정리한다.
    pub(crate) fn displays(&mut self) -> Vec<RemoteDisplay> {
        self.refused_by_host = false;
        self.consent_timed_out = false;
        if self.opens_portal {
            if self.session.as_ref().is_some_and(|session| session.is_closed()) {
                self.drop_session();
            }
            if self.session.is_none() {
                self.finish_opening();
            }
        }
        remote_displays_from_outputs(&self.streams)
    }

    fn finish_opening(&mut self) {
        let opening = self.opening.get_or_insert_with(PortalOpening::start);
        let give_up_at = opening.started + self.consent_timeout;
        loop {
            if opening.wait_until((Instant::now() + PORTAL_CONSENT_END_CHECK_INTERVAL).min(give_up_at)) {
                break;
            }
            if (self.session_end_queued)() {
                agent_log!("the session ended while the screen sharing consent dialog was up, so the dialog is withdrawn");
                // 놓으면 여는 연결이 닫혀 동의 창이 내려간다(`PortalOpening` 의 drop).
                self.opening = None;
                return;
            }
            if Instant::now() >= give_up_at {
                agent_log!("no one answered the screen sharing consent dialog within {} s; the session ends", self.consent_timeout.as_secs());
                self.consent_timed_out = true;
                self.opening = None;
                return;
            }
        }
        let result = self.opening.take().and_then(PortalOpening::take_result);
        match result {
            Some(Ok((session, new_token))) => {
                let sizes: Vec<String> = session.streams.iter().map(|stream| format!("{}x{}", stream.size.0, stream.size.1)).collect();
                agent_log!(
                    "portal session opened: {} streams ({}), devices {:#x}, restore token {}",
                    sizes.len(),
                    sizes.join(", "),
                    session.devices,
                    new_token.map_or_else(|| "not given".to_string(), |token| format!("renewed ({} chars)", token.len()))
                );
                let session = Arc::new(session);
                self.streams = session.streams.clone();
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
            if let Some(cookie) = self.screen_saver_cookie.take() {
                if let Err(error) = session.uninhibit_screen_saver(cookie) {
                    agent_log!("the request to keep the screen awake was not withdrawn (closing the portal connection withdraws it): {error}");
                }
            }
            session.close();
        }
        self.screen_saver_cookie = None;
        self.screen_saver_inhibit_tried = false;
        self.streams.clear();
        self.input = WaylandInputInjector::not_connected();
    }

    /// 후보는 그 디스플레이의 PipeWire 스트림 하나다. 없는 번호는 주 모니터로 간다(X11 과 같다). 포인터도 이 스트림을 가리킨다.
    /// 세션이 없거나 닫혔으면 빈 목록.
    pub(crate) fn capture_child_specs(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
        let stream = display_output_for_id(&self.streams, display_id).copied();
        self.input.aim_pointer_at(stream);
        let (Some(stream), Some(session)) = (stream, self.live_session()) else { return Vec::new() };
        let session = Arc::clone(session);
        let source_fd: crate::capture_supervisor::CaptureSourceFdOpener = Arc::new(move || session.open_pipewire_remote());
        // gsc 도 같은 스트림을 잡는다 — 띄울 때마다 새 PipeWire 연결을 여는 것도 같다
        let screen_codec = screen_codec.then(|| CaptureChildSpec {
            source_fd: Some(Arc::clone(&source_fd)),
            ..crate::capture_args::screen_codec_capture_child_spec(crate::native_capture::NativeCaptureSource::PipeWire { node_id: stream.node }, stream.size.0, stream.size.1, viewer_box)
        });
        let openh264 = crate::capture_args::pipewire_capture_child_spec(stream.node, stream.size.0, stream.size.1, rung, viewer_box, source_fd);
        screen_codec.into_iter().chain([openh264]).collect()
    }

    /// ponytail: 세션 도중의 모니터 구성 변경(꽂고 뽑기 · 해상도)은 따라가지 않는다 — 스트림은 동의 창에서 고른 그대로다. 따라가려면
    /// 스트림의 끝(PipeWire)을 보고 포털 세션을 다시 열어야 한다.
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

    /// 세션이 열린 뒤 한 번: 화면이 꺼지거나 잠기지 않게 요청한다(`org.freedesktop.ScreenSaver.Inhibit`). 보기 전용 세션은 입력이
    /// 없어 호스트가 유휴 시간 뒤 화면을 끄고 잠근다. 세션이 열리기 전(동의를 기다리는 중)에는 걸 연결이 없다 — 다음 1초 점검이 건다.
    pub(crate) fn keep_screen_awake(&mut self) {
        if self.screen_saver_inhibit_tried {
            return;
        }
        let Some(session) = self.live_session().cloned() else { return };
        self.screen_saver_inhibit_tried = true;
        match session.inhibit_screen_saver() {
            Ok(cookie) => self.screen_saver_cookie = Some(cookie),
            Err(error) => agent_log!("the screen is not kept awake during this session (this desktop has no org.freedesktop.ScreenSaver?): {error}"),
        }
    }

    /// arboard 는 XWayland(`DISPLAY`)로 붙는다 — mutter 가 X 클립보드를 Wayland 클립보드와 잇는다(실기 2026-12-09: 양방향 확인).
    pub(crate) fn host_clipboard_access(&self) -> Option<crate::host_clipboard::HostClipboardAccess> {
        let has_xwayland = std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty());
        (self.opens_portal && has_xwayland).then_some(crate::host_clipboard::HostClipboardAccess::Os)
    }

    /// 세션 정리: 화면 켜 두기를 풀고 포털 세션을 닫는다(GNOME 의 공유 표시가 내려간다). 다음 세션은 토큰으로 다시 연다.
    pub(crate) fn finish_desktop_session(&mut self) {
        self.opening = None;
        self.drop_session();
    }

    /// 호스트 앞의 사용자가 공유를 멈췄다(동의 창 취소 · 상단 표시줄의 공유 중지).
    pub(crate) fn host_stopped_sharing(&self) -> bool {
        self.refused_by_host || self.session.as_ref().is_some_and(|session| session.is_closed())
    }

    /// 이 세션의 동의 창에 기한 안에 아무도 답하지 않았다(`displays` 가 정한다).
    pub(crate) fn host_consent_timed_out(&self) -> bool {
        self.consent_timed_out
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

    fn stream(node: u32, size: (u32, u32), primary: bool) -> PortalStream {
        PortalStream { node, size, primary }
    }

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    #[test]
    fn the_test_backend_offers_its_stream_and_aims_moves_at_it() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut desktop = WaylandDesktop::recording_inputs(vec![stream(63, (1600, 900), true)], Arc::clone(&recorded));
        assert!(!desktop.awaiting_local_consent(), "the test backend never opens a portal");
        assert_eq!(desktop.displays(), [RemoteDisplay { id: 0, width: 1600, height: 900, primary: true, modes: Vec::new() }]);
        // 화면을 잡기 전의 이동은 기준 스트림이 없어 버린다(X11 과 같다)
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 0 }]);
        // 포털 세션이 없으면 띄울 캡쳐도 없다 — 그래도 포인터는 그 스트림을 가리킨다
        assert!(desktop.capture_child_specs(0, 0, DEFAULT_BOX, false).is_empty());
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 0 }, RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false }]);
        desktop.release_inputs(&[RemoteInputEvent::Key { code: "KeyA".into(), down: false, repeat: false }]);
        assert_eq!(
            recorded.lock().unwrap_or_else(|e| e.into_inner()).as_slice(),
            [WaylandInjectedInput::Motion { stream: 63, x: 1599.0, y: 0.0 }, WaylandInjectedInput::Keycode { evdev: 30, press: true }, WaylandInjectedInput::Keycode { evdev: 30, press: false }]
        );
        assert_eq!(desktop.display_change(), None);
        assert!(desktop.host_clipboard_access().is_none(), "the test backend leaves this PC's clipboard alone");
        assert!(!desktop.host_stopped_sharing());
        assert!(!desktop.host_consent_timed_out());
    }

    #[test]
    fn each_chosen_monitor_is_a_display_and_the_pointer_follows_the_captured_one() {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let take_recorded = || std::mem::take(&mut *recorded.lock().unwrap_or_else(|e| e.into_inner()));
        let streams = vec![stream(71, (1280, 1024), false), stream(72, (1920, 1080), true)];
        let mut desktop = WaylandDesktop::recording_inputs(streams.clone(), Arc::clone(&recorded));
        assert_eq!(desktop.displays(), [RemoteDisplay { id: 0, width: 1280, height: 1024, primary: false, modes: Vec::new() }, RemoteDisplay { id: 1, width: 1920, height: 1080, primary: true, modes: Vec::new() }]);
        let corner = [RemoteInputEvent::Move { x: 65535, y: 65535 }];
        desktop.capture_child_specs(0, 0, DEFAULT_BOX, false);
        desktop.inject(&corner);
        assert_eq!(take_recorded(), [WaylandInjectedInput::Motion { stream: 71, x: 1279.0, y: 1023.0 }]);
        // 뷰어가 툴바에서 다른 모니터로 바꿨다 — 같은 자리가 그 스트림의 좌표로 간다
        desktop.capture_child_specs(1, 0, DEFAULT_BOX, false);
        desktop.inject(&corner);
        assert_eq!(take_recorded(), [WaylandInjectedInput::Motion { stream: 72, x: 1919.0, y: 1079.0 }]);
        // 없는 번호는 주 모니터로 간다
        desktop.capture_child_specs(9, 0, DEFAULT_BOX, false);
        desktop.inject(&corner);
        assert_eq!(take_recorded(), [WaylandInjectedInput::Motion { stream: 72, x: 1919.0, y: 1079.0 }]);
        // 캡쳐 인자는 그 디스플레이의 node 를 잡는다
        let source_of = |display_id: u32| {
            let chosen = display_output_for_id(&streams, display_id).copied().unwrap();
            let spec = crate::capture_args::pipewire_capture_child_spec(chosen.node, chosen.size.0, chosen.size.1, 0, DEFAULT_BOX, Arc::new(|| Err("no portal in this test".to_string())));
            spec.args.windows(2).find(|pair| pair[0] == "--source").map(|pair| pair[1].clone()).unwrap_or_default()
        };
        assert_eq!([source_of(0), source_of(1), source_of(9)], ["pipewire:71", "pipewire:72", "pipewire:72"]);
    }

    #[test]
    fn a_consent_dialog_no_one_answers_ends_the_session_and_is_withdrawn() {
        let mut desktop = WaylandDesktop::new(Box::new(|| false));
        desktop.consent_timeout = Duration::from_millis(300);
        let (opening, _never_sends) = PortalOpening::never_answered();
        desktop.opening = Some(opening);
        let started = Instant::now();
        desktop.finish_opening();
        assert!(started.elapsed() >= Duration::from_millis(300), "{:?}", started.elapsed());
        assert!(desktop.host_consent_timed_out());
        // 기다림을 버렸다 — 여는 연결이 닫히고(동의 창이 내려가고) 세션도 화면도 없다
        assert!(desktop.opening.is_none() && desktop.session.is_none() && desktop.streams.is_empty());
        assert!(!desktop.host_stopped_sharing(), "no one declined — it is a separate reason");
    }

    #[test]
    fn a_session_end_while_the_consent_dialog_is_up_stops_the_wait_at_once() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ended = Arc::new(AtomicBool::new(false));
        let ended_in_backend = Arc::clone(&ended);
        let mut desktop = WaylandDesktop::new(Box::new(move || ended_in_backend.load(Ordering::SeqCst)));
        let (opening, _never_sends) = PortalOpening::never_answered();
        desktop.opening = Some(opening);
        // 뷰어가 0.3초 뒤에 끊는다 — 기한(60초)까지 기다리지 않는다
        let viewer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            ended.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        desktop.finish_opening();
        viewer.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2), "the wait went on for {:?}", started.elapsed());
        assert!(desktop.opening.is_none() && desktop.session.is_none());
        assert!(!desktop.host_consent_timed_out() && !desktop.host_stopped_sharing(), "the session ends for the viewer's reason");
    }

    #[test]
    fn a_control_session_without_granted_input_asks_for_permission() {
        use crate::portal_linux::PORTAL_DEVICE_POINTER;
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut both = WaylandDesktop::recording_inputs(vec![stream(63, (1600, 900), true)], Arc::clone(&recorded));
        assert!(!both.missing_permission(RemotePermission::Control));
        let mut pointer_only = WaylandDesktop::recording_inputs(vec![stream(63, (1600, 900), true)], Arc::clone(&recorded));
        pointer_only.input = WaylandInputInjector::recording(PORTAL_DEVICE_POINTER, recorded);
        assert!(pointer_only.missing_permission(RemotePermission::Control));
        // 보기 전용 세션은 입력이 필요 없다
        assert!(!pointer_only.missing_permission(RemotePermission::View));
        // 세션이 안 열린 백엔드는 판정할 것이 없다(noDisplay 가 따로 간다)
        assert!(!WaylandDesktop::new(Box::new(|| false)).missing_permission(RemotePermission::Control));
    }

    /// 실제 포털 세션: 동의 창 없이(복원 토큰) 열리는지, PipeWire 프레임이 오는지, 포털 입력이 화면을 바꾸는지. **지금 로그인된
    /// 화면의 포인터를 움직인다** — 시험 VM 에서만: `ub-wl-sync.ps1 -Mode test -Filter a_real_portal_session -Ignored`
    #[test]
    #[ignore = "opens a real portal session — run only in the test VM"]
    fn a_real_portal_session_streams_frames_and_takes_pointer_moves() {
        use crate::capture_pipewire::PipeWireCaptureSource;
        use crate::native_capture::{CaptureBgraSource, NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
        use crate::portal_linux::PORTAL_DEVICE_POINTER;
        let mut desktop = WaylandDesktop::new(Box::new(|| false));
        let started = Instant::now();
        let awaiting = desktop.awaiting_local_consent();
        println!("  consent probe: awaiting {awaiting} after {:?}", started.elapsed());
        let displays = desktop.displays();
        println!("  displays {displays:?} after {:?}", started.elapsed());
        assert!(!awaiting, "the consent dialog showed — the restore token in ~/.local/state/gitpervisor is missing or used up");
        assert!(!displays.is_empty(), "no portal session");
        let session = Arc::clone(desktop.session.as_ref().expect("a session after displays()"));
        println!("  streams {:?} devices {:#x}", session.streams, session.devices);
        assert_ne!(session.devices & PORTAL_DEVICE_POINTER, 0, "the portal did not grant the pointer");

        let viewer_box = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
        let primary = displays.iter().find(|display| display.primary).expect("a primary display").id;
        let stream = session.streams[primary as usize];
        // 포인터가 그 스트림을 가리키게 한다(캡쳐 자식은 띄우지 않고 아래에서 원본을 직접 연다)
        assert_eq!(desktop.capture_child_specs(primary, 0, viewer_box, false).len(), 1);
        let (width, height) = crate::capture_args::software_encoder_frame_size(stream.size.0, stream.size.1, 0, viewer_box);
        let request = NativeCaptureArgs { source: NativeCaptureSource::PipeWire { node_id: stream.node }, encoder: NativeCaptureEncoder::OpenH264, width, height, fps: 30, max_kbps: 8000, source_fd: None, no_cursor: false };
        let pipewire = session.open_pipewire_remote().expect("OpenPipeWireRemote");
        let mut source = PipeWireCaptureSource::open(stream.node, pipewire, &request).unwrap_or_else(|code| panic!("the PipeWire source did not open: exit code {code}"));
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
