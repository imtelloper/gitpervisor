//! Linux X11 의 실제 백엔드(설계서 §6 · §7 의 X11 행): RandR 모니터 열거 · `--capture` 캡쳐 인자 · XTEST 입력 · 화면 보호기 걷기.
//! Wayland 세션은 이 백엔드를 쓰지 않는다(포털 백엔드 `desktop_wayland` 가 맡는다) — XWayland 의 루트 창에는 X 클라이언트만 보이고
//! XTEST 입력도 X 클라이언트에만 닿는다.

use std::sync::Arc;

use gpv_remote_core::display_restore_file::DisplayRestoreEntry;
use gpv_remote_core::wire::{RemoteDisplay, RemoteDisplayMode, RemoteInputEvent};

use crate::capture_supervisor::CaptureChildSpec;
use crate::desktop_backend::{DisplayChange, DisplayModeSet, ViewerCaptureBox};
use crate::display_layout::{current_display_id, display_output_for_id, plan_display_change, plan_display_mode_request, remote_displays_from_outputs, DisplayModeRequestPlan};
use crate::displays_x11::{change_x11_display_mode, enumerate_x11_monitors, restore_x11_display_modes, x11_display_mode_menus, x11_display_mode_options, x11_monitor_name, X11DisplayConnection, X11DisplayMonitor};
use crate::inject_x11::X11InputInjector;

/// 이 Linux 데스크톱 세션에서 X11 백엔드를 쓸 수 있는가 — 환경 변수만 본다(X 서버에 붙는 것은 그다음이다). Ok = 붙을 `$DISPLAY`,
/// Err = 쓰지 않는 이유(로그에 남긴다).
pub(crate) fn x11_display_for_session(display: Option<&str>, wayland_display: Option<&str>, session_type: Option<&str>) -> Result<String, String> {
    fn set(value: Option<&str>) -> Option<&str> {
        value.filter(|value| !value.is_empty())
    }
    let chosen = x11_display_by_session_type(set(display), set(wayland_display), set(session_type))?;
    if !x11_display_is_on_this_machine(&chosen) {
        return Err(format!("DISPLAY {chosen} names an X server over the network — the helper only drives a local display (no network code in this process)"));
    }
    Ok(chosen)
}

/// 이 기계의 X 서버(유닉스 소켓)인가. `host:0` · `localhost:0` · `[::1]:0` 은 TCP 라 거른다 — x11rb 는 그런 DISPLAY 면 TCP 로 붙는데,
/// 관리자 권한으로도 도는 이 도우미에는 네트워크 코드가 없다는 것이 크레이트의 원칙이다(설계서 §3.1).
fn x11_display_is_on_this_machine(display: &str) -> bool {
    let Some((host, _)) = display.rsplit_once(':') else { return false };
    host.is_empty() || host == "unix"
}

/// `desktop_wayland::linux_session_is_wayland` 와 같은 규칙이어야 한다(그 테스트가 둘을 한 표에 견준다).
fn x11_display_by_session_type(display: Option<&str>, wayland_display: Option<&str>, session_type: Option<&str>) -> Result<String, String> {
    match (session_type, wayland_display, display) {
        (Some("wayland"), _, _) => Err("this is a Wayland session — the portal backend serves it, not X11".to_string()),
        // XDG_SESSION_TYPE 이 x11 이라고 말하면 그것을 믿는다 — 같은 기계에 남은 Wayland 소켓이 있어도 이 세션의 화면은 X 서버다.
        (Some("x11"), _, Some(display)) => Ok(display.to_string()),
        (Some("x11"), _, None) => Err("XDG_SESSION_TYPE says x11 but DISPLAY is not set".to_string()),
        // 세션 종류를 모르면(ssh · systemd 서비스 · 오래된 로그인 관리자) Wayland 소켓이 있는지로 가린다.
        (_, Some(_), _) => Err("WAYLAND_DISPLAY is set, so this looks like a Wayland session — the portal backend serves it, not X11".to_string()),
        (_, None, Some(display)) => Ok(display.to_string()),
        (_, None, None) => Err("there is no X display (DISPLAY is not set)".to_string()),
    }
}

pub(crate) struct X11Desktop {
    x: Arc<X11DisplayConnection>,
    input: X11InputInjector,
    /// 세션 동안 X 서버의 화면 보호기를 걷는가(`keep_screen_awake`). 출하 경로(`connect`)는 언제나 true, 테스트의 `recording_inputs`
    /// 만 false 다 — 테스트가 지금 쓰고 있는 화면의 화면 보호기를 건드리지 않게 한다.
    pub(crate) wakes_the_screen: bool,
    /// 뷰어(net)에 마지막으로 알린 목록 — net 이 쓰는 디스플레이 번호는 이 목록의 자리다(§11.3).
    offered: Vec<X11DisplayMonitor>,
    /// 지금 캡쳐 · 포인터가 가리키는 모니터. None = 이 세션에서 아직 잡지 않았다.
    captured: Option<X11DisplayMonitor>,
}

impl X11Desktop {
    pub(crate) fn connect(display_name: &str) -> Result<Self, String> {
        let x = Arc::new(X11DisplayConnection::open(display_name)?);
        let input = X11InputInjector::sending_to(Arc::clone(&x));
        Ok(Self { x, input, wakes_the_screen: true, offered: Vec::new(), captured: None })
    }

    /// 넣을 입력을 `recorded` 에 모으기만 하고 화면 보호기를 건드리지 않는 백엔드 — 모니터 열거는 그 X 서버를 읽는다(읽기만 한다).
    #[cfg(test)]
    pub(crate) fn recording_inputs(display_name: &str, recorded: Arc<std::sync::Mutex<Vec<crate::inject_x11::X11InjectedInput>>>) -> Result<Self, String> {
        let x = Arc::new(X11DisplayConnection::open(display_name)?);
        Ok(Self { x, input: X11InputInjector::recording(recorded), wakes_the_screen: false, offered: Vec::new(), captured: None })
    }

    pub(crate) fn displays(&mut self) -> Vec<RemoteDisplay> {
        self.offered = enumerate_x11_monitors(&self.x);
        self.captured = None;
        self.with_display_modes(remote_displays_from_outputs(&self.offered), &self.offered)
    }

    /// 모니터마다 해상도 메뉴를 붙인다(원격 도입 설계서 §10-Q). 바꿀 수 없는 모니터는 메뉴 없이 간다.
    fn with_display_modes(&self, mut displays: Vec<RemoteDisplay>, monitors: &[X11DisplayMonitor]) -> Vec<RemoteDisplay> {
        for (display, menu) in displays.iter_mut().zip(x11_display_mode_menus(&self.x, monitors)) {
            display.modes = menu;
        }
        displays
    }

    /// 뷰어가 고른 해상도로 바꾼다(설계서 §10-Q). `display_id` = 마지막으로 알린 목록의 번호. 값은 방금 다시 센 그 모니터의 메뉴에 있어야
    /// 한다. 테스트 백엔드(`recording_inputs`)는 거절한다 — 지금 쓰고 있는 화면의 해상도를 바꾸지 않는다.
    pub(crate) fn set_display_mode(&mut self, display_id: u32, wanted: RemoteDisplayMode) -> Result<DisplayModeSet, String> {
        let offered = self.offered.get(display_id as usize).ok_or_else(|| format!("display {display_id} was never offered"))?;
        let device = x11_monitor_name(&self.x, offered.name_atom)?;
        let options = x11_display_mode_options(&self.x, &device).ok_or_else(|| format!("monitor {device} has no readable mode"))?;
        match plan_display_mode_request(&options, wanted) {
            DisplayModeRequestPlan::Apply => {}
            DisplayModeRequestPlan::AlreadyCurrent => return Err(format!("monitor {device} already runs at {}x{}", wanted.width, wanted.height)),
            DisplayModeRequestPlan::NotOffered => return Err(format!("monitor {device} does not offer {}x{}", wanted.width, wanted.height)),
        }
        if !self.wakes_the_screen {
            return Err("the test backend never changes this display's mode".to_string());
        }
        let from = change_x11_display_mode(&self.x, &device, wanted)?;
        Ok(DisplayModeSet { device, from, to: wanted })
    }

    /// 세션이 바꾼 해상도를 되돌린다 — 세션 끝 정리의 한 단계. 테스트 백엔드는 바꾼 적이 없으니 X 서버를 건드리지 않는다.
    pub(crate) fn restore_display_modes(&mut self, entries: &[DisplayRestoreEntry]) {
        if self.wakes_the_screen {
            restore_x11_display_modes(&self.x, entries);
        } else {
            agent_log!("display modes were not restored: the test backend never changes this display's mode");
        }
    }

    /// 후보는 도우미 자신의 `--capture`(OpenH264) 하나다 — 뷰어가 gsc1 을 풀 수 있으면 그 앞에 gsc. 비어 있으면 잡을 모니터가 없다.
    pub(crate) fn capture_child_specs(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
        let monitors = enumerate_x11_monitors(&self.x);
        let display_id = current_display_id(&self.offered, &monitors, display_id);
        self.captured = display_output_for_id(&monitors, display_id).copied();
        self.input.aim_pointer_at(self.captured.map(|monitor| monitor.root_rect));
        let Some(monitor) = self.captured else { return Vec::new() };
        let openh264 = crate::capture_args::x11_capture_child_spec(monitor.root_rect, rung, viewer_box);
        let screen_codec = screen_codec.then(|| {
            let rect = monitor.root_rect;
            let source = crate::native_capture::NativeCaptureSource::X11 { left: rect.left.max(0) as u32, top: rect.top.max(0) as u32, width: rect.width, height: rect.height };
            crate::capture_args::screen_codec_capture_child_spec(source, rect.width, rect.height, viewer_box)
        });
        screen_codec.into_iter().chain([openh264]).collect()
    }

    pub(crate) fn view_capture_child_specs(&self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<CaptureChildSpec> {
        display_output_for_id(&self.offered, display_id).map(|monitor| vec![crate::capture_args::x11_capture_child_spec(monitor.root_rect, rung, viewer_box)]).unwrap_or_default()
    }

    pub(crate) fn aim_pointer_at_display(&mut self, display_id: u32) {
        if let Some(monitor) = display_output_for_id(&self.offered, display_id) {
            self.input.aim_pointer_at(Some(monitor.root_rect));
        }
    }

    pub(crate) fn snapshot_requests(&self) -> Vec<(u32, crate::native_capture::NativeCaptureArgs)> {
        crate::capture_snapshot::snapshot_requests(&self.offered, self.captured.as_ref(), |monitor| {
            let rect = monitor.root_rect;
            // 루트 창 좌표는 0 이상이다 — RandR 모니터는 루트 창 안에 있다(`x11_capture_child_spec` 과 같다).
            (crate::native_capture::NativeCaptureSource::X11 { left: rect.left.max(0) as u32, top: rect.top.max(0) as u32, width: rect.width, height: rect.height }, rect.width, rect.height)
        })
    }

    /// RandR 를 다시 세는 값은 왕복 한 번이라 1초 틱에 싸고, 캡쳐가 쓰는 바로 그 목록이라 놓치는 변화가 없다(RRScreenChangeNotify
    /// 이벤트를 기다리지 않는 까닭 — Windows 가 WM_DISPLAYCHANGE 대신 DXGI 를 다시 세는 것과 같다).
    pub(crate) fn display_change(&mut self) -> Option<DisplayChange> {
        let monitors = enumerate_x11_monitors(&self.x);
        let mut change = plan_display_change(&self.offered, &monitors, self.captured.as_ref())?;
        self.captured = change.capture.display_id().and_then(|id| monitors.get(id as usize).copied());
        self.input.aim_pointer_at(self.captured.map(|monitor| monitor.root_rect));
        change.displays = self.with_display_modes(change.displays, &monitors);
        self.offered = monitors;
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

    /// X 서버의 화면 보호기를 걷고 유휴 시간을 0 으로 되돌린다(`ForceScreenSaver(Reset)`) — 1초마다 불리므로 세션 동안 다시 뜨지
    /// 않는다. 데스크톱 환경의 잠금(gnome-screensaver · light-locker)은 별도 프로그램이라 걷지 않는다: 잠금은 자식 모드가 넘지 못한다(§11.2).
    pub(crate) fn keep_screen_awake(&mut self) {
        if !self.wakes_the_screen {
            return;
        }
        if let Err(error) = x11rb::protocol::xproto::ConnectionExt::force_screen_saver(&self.x.conn, x11rb::protocol::xproto::ScreenSaver::RESET).map(|_| ()).and_then(|()| x11rb::connection::Connection::flush(&self.x.conn)) {
            agent_log!("the X screen saver could not be reset: {error}");
        }
    }

    /// 뷰어의 [잠그기] · "끝나면 잠그기"(설계서 §8-K) — logind 로 세션을 잠근다. 테스트 백엔드는 지금 쓰고 있는 화면을 잠그지 않는다.
    pub(crate) fn lock_desktop(&mut self) {
        if self.wakes_the_screen {
            crate::desktop_lock::lock_linux_session();
        } else {
            agent_log!("the desktop was not locked: the test backend never locks this session");
        }
    }

    pub(crate) fn desktop_is_locked(&mut self) -> bool {
        self.wakes_the_screen
            && crate::desktop_lock::desktop_locked_within(crate::desktop_lock::DESKTOP_LOCK_CONFIRM_TIMEOUT, crate::desktop_lock::linux_session_is_locked, std::thread::sleep)
    }
}

/// 테스트만의 X 서버: Xvfb 를 띄워 그 위에서 열거 · 캡쳐 · 입력을 잰다 — 지금 누가 쓰고 있을 수 있는 화면(`$DISPLAY`)을
/// 건드리지 않는다. 화면 번호는 Xvfb 가 비어 있는 것을 골라 알려 준다(`-displayfd`) — 겹쳐 도는 테스트끼리 부딪히지 않는다.
#[cfg(test)]
pub(crate) struct XvfbForTest {
    process: std::process::Child,
    pub(crate) display_name: String,
}

#[cfg(test)]
impl XvfbForTest {
    /// None = 이 기계에 Xvfb 가 없다(테스트는 SKIPPED 를 찍고 끝낸다).
    pub(crate) fn start(test_name: &str, width: u32, height: u32) -> Option<Self> {
        use std::io::{BufRead, BufReader};
        use std::os::fd::{FromRawFd, OwnedFd};
        let mut fds = [0; 2];
        // CLOEXEC 없이 만든다 — 쓰는 쪽을 Xvfb 가 물려받아야 한다.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0, "pipe failed: {}", std::io::Error::last_os_error());
        let (read_end, write_end) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let spawned = std::process::Command::new("Xvfb")
            .args(["-displayfd", &fds[1].to_string(), "-screen", "0", &format!("{width}x{height}x24"), "-nolisten", "tcp", "-noreset"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        drop(write_end);
        let process = match spawned {
            Ok(process) => process,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                println!("SKIPPED {test_name}: no Xvfb on this machine");
                return None;
            }
            Err(error) => panic!("Xvfb did not start: {error}"),
        };
        let mut display_number = String::new();
        BufReader::new(std::fs::File::from(read_end)).read_line(&mut display_number).expect("Xvfb did not report its display number");
        let display_number = display_number.trim();
        assert!(!display_number.is_empty(), "Xvfb exited before reporting its display number");
        Some(Self { process, display_name: format!(":{display_number}") })
    }
}

#[cfg(test)]
impl Drop for XvfbForTest {
    fn drop(&mut self) {
        // SIGTERM 이어야 Xvfb 가 /tmp/.X11-unix/X<n> 소켓과 /tmp/.X<n>-lock 을 지우고 끝난다(SIGKILL 은 남긴다).
        unsafe { libc::kill(self.process.id() as libc::pid_t, libc::SIGTERM) };
        let give_up_at = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while matches!(self.process.try_wait(), Ok(None)) && std::time::Instant::now() < give_up_at {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // 기한 안에 끝나지 않았으면 죽인다. 이미 끝났으면 죽일 것이 없다 — 거두기만 하면 된다.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inject_x11::X11InjectedInput;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, WindowClass};
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;

    #[test]
    fn only_an_x11_session_with_a_display_gets_the_x11_backend() {
        let choose = |display, wayland, session| x11_display_for_session(display, wayland, session);
        assert_eq!(choose(Some(":0"), None, Some("x11")), Ok(":0".to_string()));
        // 이 서버(:0)에 ssh 로 들어와 DISPLAY 만 준 경우 — 세션 종류가 tty 다
        assert_eq!(choose(Some(":0"), None, Some("tty")), Ok(":0".to_string()));
        assert_eq!(choose(Some(":1"), None, None), Ok(":1".to_string()));
        // XWayland 의 DISPLAY 가 있어도 Wayland 세션이다 — 화면을 잡으면 X 클라이언트만 보인다
        assert!(choose(Some(":0"), Some("wayland-0"), Some("wayland")).unwrap_err().contains("Wayland session"));
        assert!(choose(Some(":0"), Some("wayland-0"), None).unwrap_err().contains("WAYLAND_DISPLAY"));
        // 세션이 x11 이라고 말하면 남은 Wayland 소켓은 보지 않는다
        assert_eq!(choose(Some(":0"), Some("wayland-0"), Some("x11")), Ok(":0".to_string()));
        assert!(choose(None, None, Some("x11")).unwrap_err().contains("DISPLAY is not set"));
        assert!(choose(None, None, None).unwrap_err().contains("no X display"));
        // 빈 값은 없는 것과 같다
        assert!(choose(Some(""), Some(""), Some("")).unwrap_err().contains("no X display"));
        // 네트워크 너머의 X 서버는 받지 않는다 — 로컬 소켓 꼴만
        assert_eq!(choose(Some(":0.0"), None, Some("x11")), Ok(":0.0".to_string()));
        assert_eq!(choose(Some("unix:1"), None, None), Ok("unix:1".to_string()));
        for remote in ["host:0", "localhost:0", "10.0.0.5:10.0", "[::1]:0", "0"] {
            assert!(choose(Some(remote), None, Some("x11")).unwrap_err().contains("only drives a local display"), "{remote}");
        }
    }

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    #[test]
    fn a_virtual_x_server_offers_its_screen_and_the_capture_aims_input_at_it() {
        let Some(xvfb) = XvfbForTest::start("a_virtual_x_server_offers_its_screen_and_the_capture_aims_input_at_it", 1280, 720) else { return };
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let mut desktop = X11Desktop::recording_inputs(&xvfb.display_name, Arc::clone(&recorded)).unwrap();
        assert_eq!(desktop.displays(), [RemoteDisplay { id: 0, width: 1280, height: 720, primary: true, modes: Vec::new() }]);
        // 캡쳐 전의 이동은 버려진다
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 65535 }]);
        assert!(recorded.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
        let specs = desktop.capture_child_specs(0, 0, DEFAULT_BOX, false);
        assert_eq!(specs.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>(), ["openh264"]);
        assert!(specs[0].args.windows(2).any(|pair| pair[0] == "--source" && pair[1] == "x11:0,0,1280x720"), "{:?}", specs[0].args);
        // 사라진 번호는 주 모니터로 간다
        assert_eq!(desktop.capture_child_specs(7, 0, DEFAULT_BOX, false)[0].args, specs[0].args);
        desktop.inject(&[RemoteInputEvent::Move { x: 65535, y: 65535 }]);
        assert_eq!(recorded.lock().unwrap_or_else(|e| e.into_inner()).as_slice(), [X11InjectedInput::Motion { x: 1279, y: 719 }]);
        // 구성이 그대로면 할 일이 없다
        assert_eq!(desktop.display_change(), None);
    }

    /// Xvfb 의 출력은 모드가 하나뿐이다 — 테스트가 `RRCreateMode` + `RRAddOutputMode` 로 작은 모드를 하나 붙인다.
    fn add_mode_to_the_only_output(display_name: &str, width: u16, height: u16) {
        use x11rb::protocol::randr::{ConnectionExt as _, ModeInfo};
        let x = X11DisplayConnection::open(display_name).unwrap();
        let resources = x.conn.randr_get_screen_resources_current(x.root).unwrap().reply().unwrap();
        let &[output] = resources.outputs.as_slice() else { panic!("Xvfb has outputs {:?}", resources.outputs) };
        let name = format!("{width}x{height}_gpv_test");
        // 60Hz 근처의 아무 타이밍 — Xvfb 는 타이밍을 보지 않는다
        let mode = ModeInfo { width, height, dot_clock: 40_000_000, htotal: width + 256, vtotal: height + 28, name_len: name.len() as u16, ..ModeInfo::default() };
        let created = x.conn.randr_create_mode(x.root, mode, name.as_bytes()).unwrap().reply().unwrap().mode;
        x.conn.randr_add_output_mode(output, created).unwrap().check().unwrap();
    }

    fn root_size(display_name: &str) -> (u16, u16) {
        let x = X11DisplayConnection::open(display_name).unwrap();
        let root = x.conn.get_geometry(x.root).unwrap().reply().unwrap();
        (root.width, root.height)
    }

    /// 해상도 바꾸기의 X11 길 전체(설계서 §10-Q) — 테스트만의 가상 서버에서만 바꾼다(지금 쓰는 화면은 읽지도 않는다).
    #[test]
    fn a_virtual_x_server_changes_a_monitor_mode_and_restores_it() {
        use crate::desktop_backend::DesktopBackend;
        let Some(xvfb) = XvfbForTest::start("a_virtual_x_server_changes_a_monitor_mode_and_restores_it", 1280, 720) else { return };
        add_mode_to_the_only_output(&xvfb.display_name, 800, 600);
        let (big, small) = (RemoteDisplayMode { width: 1280, height: 720 }, RemoteDisplayMode { width: 800, height: 600 });

        // 테스트 백엔드는 메뉴는 싣지만 바꾸지 않는다
        let mut recording = DesktopBackend::X11(X11Desktop::recording_inputs(&xvfb.display_name, Arc::new(Mutex::new(Vec::new()))).unwrap());
        assert_eq!(recording.displays()[0].modes, [big, small]);
        assert!(recording.set_display_mode(0, small).unwrap_err().contains("test backend"));
        assert_eq!(root_size(&xvfb.display_name), (1280, 720));

        let mut backend = DesktopBackend::X11(X11Desktop::connect(&xvfb.display_name).unwrap());
        let displays = backend.displays();
        assert_eq!(displays, [RemoteDisplay { id: 0, width: 1280, height: 720, primary: true, modes: vec![big, small] }]);
        assert!(backend.capture_child_specs(0, 0, DEFAULT_BOX, false)[0].args.contains(&"x11:0,0,1280x720".to_string()));
        // 메뉴에 없는 값 · 지금 값 · 알린 적 없는 번호는 거절한다
        assert!(backend.set_display_mode(0, RemoteDisplayMode { width: 640, height: 480 }).unwrap_err().contains("does not offer"));
        assert!(backend.set_display_mode(0, big).unwrap_err().contains("already runs"));
        assert!(backend.set_display_mode(3, small).unwrap_err().contains("never offered"));

        let set = backend.set_display_mode(0, small).unwrap();
        println!("  monitor {} changed from {:?} to {:?}", set.device, set.from, set.to);
        assert_eq!((set.from, set.to), (big, small));
        assert_eq!(root_size(&xvfb.display_name), (800, 600));
        // 1초 감시가 같은 모니터의 크기 변화를 보고 캡쳐를 새 크기로 다시 띄운다(메뉴는 새 지금 값을 담는다)
        let change = backend.display_change().expect("the mode change was not noticed");
        assert_eq!(change.capture, crate::desktop_backend::DisplayChangeCapture::Restart { display_id: 0 });
        assert_eq!(change.displays, [RemoteDisplay { id: 0, width: 800, height: 600, primary: true, modes: vec![big, small] }]);
        assert!(backend.capture_child_specs(0, 0, DEFAULT_BOX, false)[0].args.contains(&"x11:0,0,800x600".to_string()));

        // 테스트 백엔드의 되돌리기는 X 서버를 건드리지 않는다
        let originals = [DisplayRestoreEntry { device: set.device.clone(), width: 1280, height: 720 }];
        recording.restore_display_modes(&originals);
        assert_eq!(root_size(&xvfb.display_name), (800, 600));
        // 세션 끝의 되돌리기 — 처음 크기로
        backend.restore_display_modes(&originals);
        assert_eq!(root_size(&xvfb.display_name), (1280, 720));
        assert_eq!(backend.display_change().map(|change| change.displays), Some(vec![RemoteDisplay { id: 0, width: 1280, height: 720, primary: true, modes: vec![big, small] }]));
        // 이미 돌아와 있으면 아무 일도 없다 · 없는 모니터는 건너뛴다
        backend.restore_display_modes(&[DisplayRestoreEntry { device: "NO-SUCH-MONITOR".into(), width: 800, height: 600 }, originals[0].clone()]);
        assert_eq!(root_size(&xvfb.display_name), (1280, 720));
    }

    /// 이 테스트만의 창 하나에 입력을 넣고 그 창이 받았는지 본다. 창은 override-redirect 라 창 관리자가 옮기지 않는다. 키는 키보드
    /// 포커스로 가므로 포커스를 이 창에 준 뒤에만 넣고, 끝나면 포인터 · 포커스를 되돌린다.
    fn real_input_reaches_a_window_of_this_test(display_name: &str) {
        use crate::inject_x11::X11InputInjector;
        use crate::displays_x11::enumerate_x11_monitors;
        const WINDOW_OFFSET: i16 = 200;
        const WINDOW_SIZE: (u16, u16) = (240, 160);
        const STEP_TIMEOUT: Duration = Duration::from_millis(500);

        let (watcher, screen_num) = RustConnection::connect(Some(display_name)).unwrap();
        let root = watcher.setup().roots[screen_num].root;
        let x = Arc::new(X11DisplayConnection::open(display_name).unwrap());
        let primary = enumerate_x11_monitors(&x).into_iter().find(|monitor| monitor.primary).expect("no primary monitor").root_rect;
        let pointer_before = watcher.query_pointer(root).unwrap().reply().unwrap();
        let focus_before = watcher.get_input_focus().unwrap().reply().unwrap().focus;

        let window = watcher.generate_id().unwrap();
        let events = EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
        let (left, top) = (primary.left as i16 + WINDOW_OFFSET, primary.top as i16 + WINDOW_OFFSET);
        watcher
            .create_window(0, window, root, left, top, WINDOW_SIZE.0, WINDOW_SIZE.1, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().override_redirect(1).background_pixel(0).event_mask(events))
            .unwrap()
            .check()
            .unwrap();
        watcher.map_window(window).unwrap();
        watcher.set_input_focus(InputFocus::PARENT, window, 0u32).unwrap().check().unwrap();

        /// 실패해도 창을 없애고 포인터 · 포커스를 되돌린다.
        struct Restore<'a> {
            watcher: &'a RustConnection,
            window: u32,
            root: u32,
            pointer: (i16, i16),
            focus: u32,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                // 되돌리기의 실패는 테스트의 결론을 바꾸지 않는다 — 원래의 실패가 보이게 둔다.
                let _ = self.watcher.warp_pointer(0u32, self.root, 0, 0, 0, 0, self.pointer.0, self.pointer.1);
                let _ = self.watcher.set_input_focus(InputFocus::POINTER_ROOT, self.focus, 0u32);
                let _ = self.watcher.destroy_window(self.window);
                let _ = self.watcher.flush();
            }
        }
        let _restore = Restore { watcher: &watcher, window, root, pointer: (pointer_before.root_x, pointer_before.root_y), focus: focus_before };

        let mut seen: Vec<Event> = Vec::new();
        let collect_until = |done: &dyn Fn(&[Event]) -> bool, seen: &mut Vec<Event>| {
            let give_up_at = Instant::now() + STEP_TIMEOUT;
            while !done(seen) && Instant::now() < give_up_at {
                while let Some(event) = watcher.poll_for_event().unwrap() {
                    seen.push(event);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        let mut injector = X11InputInjector::sending_to(Arc::clone(&x));
        injector.aim_pointer_at(Some(primary));
        let center = (i32::from(WINDOW_OFFSET) + i32::from(WINDOW_SIZE.0) / 2, i32::from(WINDOW_OFFSET) + i32::from(WINDOW_SIZE.1) / 2);
        let normalized = |pixel: i32, extent: u32| ((i64::from(pixel) * 65535 + i64::from(extent - 1) / 2) / i64::from(extent - 1)) as u16;
        injector.inject(&[RemoteInputEvent::Move { x: normalized(center.0, primary.width), y: normalized(center.1, primary.height) }]);
        collect_until(&|seen| seen.iter().any(|event| matches!(event, Event::MotionNotify(_))), &mut seen);
        let landed = seen.iter().rev().find_map(|event| match event {
            Event::MotionNotify(moved) => Some((i32::from(moved.event_x), i32::from(moved.event_y))),
            _ => None,
        });
        let landed = landed.expect("the injected move did not reach the test window");
        println!("  aimed at ({}, {}) of the window, landed at {landed:?}", center.0 - i32::from(WINDOW_OFFSET), center.1 - i32::from(WINDOW_OFFSET));
        assert!((landed.0 - (center.0 - i32::from(WINDOW_OFFSET))).abs() <= 1 && (landed.1 - (center.1 - i32::from(WINDOW_OFFSET))).abs() <= 1, "landed at {landed:?}");

        // 왼쪽 클릭 · 오른쪽 클릭 · 아래로 한 칸 · 뒤로 버튼
        seen.clear();
        injector.inject(&[
            RemoteInputEvent::Button { n: 0, down: true },
            RemoteInputEvent::Button { n: 0, down: false },
            RemoteInputEvent::Button { n: 2, down: true },
            RemoteInputEvent::Button { n: 2, down: false },
            RemoteInputEvent::Wheel { dx: 0, dy: 120 },
            RemoteInputEvent::Button { n: 3, down: true },
            RemoteInputEvent::Button { n: 3, down: false },
        ]);
        let pressed = |seen: &[Event]| seen.iter().filter_map(|event| if let Event::ButtonPress(press) = event { Some(press.detail) } else { None }).collect::<Vec<_>>();
        collect_until(&|seen| pressed(seen).len() >= 4, &mut seen);
        assert_eq!(pressed(&seen), [1, 3, 5, 8], "the injected buttons did not reach the test window");

        // 글자를 찍지 않는 키: 왼쪽 Shift · 오른쪽 화살표 · 오른쪽 Ctrl. 반복은 넣지 않는다.
        seen.clear();
        let key = |code: &str, down, repeat| RemoteInputEvent::Key { code: code.into(), down, repeat };
        injector.inject(&[
            key("ShiftLeft", true, false),
            key("ShiftLeft", true, true),
            key("ShiftLeft", false, false),
            key("ArrowRight", true, false),
            key("ArrowRight", false, false),
            key("ControlRight", true, false),
            key("ControlRight", false, false),
        ]);
        let keys = |seen: &[Event]| {
            seen.iter()
                .filter_map(|event| match event {
                    Event::KeyPress(press) => Some((true, press.detail)),
                    Event::KeyRelease(release) => Some((false, release.detail)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        collect_until(&|seen| keys(seen).len() >= 6, &mut seen);
        assert_eq!(keys(&seen), [(true, 50), (false, 50), (true, 114), (false, 114), (true, 105), (false, 105)], "the injected keys did not reach the test window");
    }

    #[test]
    fn real_input_reaches_a_window_on_a_virtual_x_server() {
        let Some(xvfb) = XvfbForTest::start("real_input_reaches_a_window_on_a_virtual_x_server", 1280, 720) else { return };
        real_input_reaches_a_window_of_this_test(&xvfb.display_name);
    }

    /// 지금 쓰는 X 화면에 실제 입력을 넣는다 — **사용자가 허락했을 때만**:
    /// `DISPLAY=:0 XAUTHORITY=/run/user/1000/gdm/Xauthority cargo test -p gpv-remote-agent -- --ignored --nocapture real_input_reaches_a_window_on_the_real`
    #[test]
    #[ignore = "injects real input — run only with the user's go-ahead"]
    fn real_input_reaches_a_window_on_the_real_x_display() {
        real_input_reaches_a_window_of_this_test(&std::env::var("DISPLAY").expect("set DISPLAY (and XAUTHORITY) to the X display to inject into"));
    }
}
