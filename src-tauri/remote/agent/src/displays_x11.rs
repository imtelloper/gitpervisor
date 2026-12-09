//! X11 의 디스플레이 연결과 모니터 열거(RandR 1.5 `GetMonitors` — 설계서 §6.8 의 Linux X11 판).
//!
//! 좌표는 루트 창의 픽셀이다. 캡쳐(`--source x11:<x>,<y>,…`)와 XTEST 의 절대 이동이 같은 좌표를 받는다 — Windows 의 DPI
//! 가상화 같은 갈림이 없다.

use gpv_remote_core::pointer::DesktopPixelRect;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyError;
use x11rb::protocol::randr::{self, ConnectionExt as _, MonitorInfo};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::display_layout::LayoutDisplayOutput;

/// 한 X 서버(의 한 화면)에 붙은 연결.
pub(crate) struct X11DisplayConnection {
    pub(crate) conn: RustConnection,
    pub(crate) root: u32,
    /// `$DISPLAY` 그대로(`:0`) — 로그에 쓴다.
    pub(crate) display_name: String,
    /// RandR 1.5 의 `GetMonitors` 를 쓸 수 있는가. 없으면 루트 창 전체를 모니터 하나로 본다.
    randr_monitors: bool,
}

impl X11DisplayConnection {
    /// XAUTHORITY 는 환경 변수를 따른다(x11rb 가 읽는다).
    pub(crate) fn open(display_name: &str) -> Result<Self, String> {
        let (conn, screen_num) = RustConnection::connect(Some(display_name)).map_err(|error| format!("the X display {display_name} could not be reached: {error}"))?;
        let root = conn.setup().roots.get(screen_num).ok_or_else(|| format!("the X display {display_name} has no screen {screen_num}"))?.root;
        let randr_monitors = randr_answers_get_monitors(&conn, display_name);
        Ok(Self { conn, root, display_name: display_name.to_string(), randr_monitors })
    }
}

/// RandR 가 있고 1.5(모니터 목록) 이상인가. 버전 질의는 연결마다 한 번 해야 한다 — 서버는 그 연결이 말한 버전까지만 답한다.
fn randr_answers_get_monitors(conn: &RustConnection, display_name: &str) -> bool {
    match conn.extension_information(randr::X11_EXTENSION_NAME) {
        Ok(Some(_)) => {}
        Ok(None) => {
            agent_log!("the X display {display_name} has no RandR extension, so its whole screen is one display");
            return false;
        }
        Err(error) => {
            agent_log!("the RandR extension of the X display {display_name} could not be queried, so its whole screen is one display: {error}");
            return false;
        }
    }
    match conn.randr_query_version(1, 5).map_err(ReplyError::from).and_then(|cookie| cookie.reply()) {
        Ok(version) if (version.major_version, version.minor_version) >= (1, 5) => true,
        Ok(version) => {
            agent_log!("RandR {}.{} of the X display {display_name} has no monitor list, so its whole screen is one display", version.major_version, version.minor_version);
            false
        }
        Err(error) => {
            agent_log!("the RandR version of the X display {display_name} could not be read, so its whole screen is one display: {error}");
            false
        }
    }
}

/// RandR 모니터 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct X11DisplayMonitor {
    /// 모니터 이름(`DP-1` …)의 아톰 — 구성이 바뀐 뒤 "같은 디스플레이"를 찾는 열쇠(§11.3). 같은 X 서버에서 같은 이름은 언제나 같은
    /// 아톰이다. 0 = RandR 없이 루트 창 전체를 한 모니터로 본 것.
    pub(crate) name_atom: u32,
    pub(crate) root_rect: DesktopPixelRect,
    pub(crate) primary: bool,
}

impl LayoutDisplayOutput for X11DisplayMonitor {
    fn is_primary(&self) -> bool {
        self.primary
    }

    fn size(&self) -> (u32, u32) {
        (self.root_rect.width, self.root_rect.height)
    }

    fn is_same_display(&self, other: &Self) -> bool {
        self.name_atom == other.name_atom
    }

    /// 캡쳐 인자(`--source x11:`)를 정하는 것은 자리와 크기다.
    fn has_same_capture_source(&self, other: &Self) -> bool {
        self.root_rect == other.root_rect
    }
}

/// `GetMonitors` 의 답 → 목록. 주 모니터는 정확히 하나로 맞춘다: 지정된 것이 없으면(`xrandr --primary` 를 한 적 없는 구성) 첫
/// 모니터다 — 뷰어는 주 모니터를 첫 화면으로 고른다. 거울 모드(같은 사각형의 모니터 둘)는 둘 다 남긴다 —
/// 어느 쪽을 잡아도 같은 화면이다.
fn x11_monitors_from_randr(monitors: &[MonitorInfo]) -> Vec<X11DisplayMonitor> {
    let mut found: Vec<X11DisplayMonitor> = monitors
        .iter()
        .filter(|monitor| monitor.width > 0 && monitor.height > 0)
        .map(|monitor| X11DisplayMonitor {
            name_atom: monitor.name,
            root_rect: DesktopPixelRect { left: i32::from(monitor.x), top: i32::from(monitor.y), width: u32::from(monitor.width), height: u32::from(monitor.height) },
            primary: monitor.primary,
        })
        .collect();
    let primary_index = found.iter().position(|monitor| monitor.primary).unwrap_or(0);
    for (index, monitor) in found.iter_mut().enumerate() {
        monitor.primary = index == primary_index;
    }
    found
}

/// 지금 켜져 있는 모니터. 실패는 로그에 남기고 빈 목록을 돌려준다 — 세션 가드가 `HostNotice { noDisplay }` 를 낸다.
pub(crate) fn enumerate_x11_monitors(x: &X11DisplayConnection) -> Vec<X11DisplayMonitor> {
    if x.randr_monitors {
        // get_active = 켜진 출력이 있는 모니터만.
        return match x.conn.randr_get_monitors(x.root, true).map_err(ReplyError::from).and_then(|cookie| cookie.reply()) {
            Ok(reply) => x11_monitors_from_randr(&reply.monitors),
            Err(error) => {
                agent_log!("the monitors of the X display {} were not enumerated: {error}", x.display_name);
                Vec::new()
            }
        };
    }
    match x.conn.get_geometry(x.root).map_err(ReplyError::from).and_then(|cookie| cookie.reply()) {
        Ok(root) => vec![X11DisplayMonitor { name_atom: 0, root_rect: DesktopPixelRect { left: 0, top: 0, width: u32::from(root.width), height: u32::from(root.height) }, primary: true }],
        Err(error) => {
            agent_log!("the screen size of the X display {} was not read: {error}", x.display_name);
            Vec::new()
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::desktop_backend::DisplayChangeCapture;
    use crate::display_layout::{plan_display_change, remote_displays_from_outputs};
    use gpv_remote_core::wire::RemoteDisplay;

    pub(crate) fn randr_monitor(name: u32, primary: bool, x: i16, y: i16, width: u16, height: u16) -> MonitorInfo {
        MonitorInfo { name, primary, automatic: true, x, y, width, height, width_in_millimeters: 0, height_in_millimeters: 0, outputs: Vec::new() }
    }

    #[test]
    fn exactly_one_monitor_is_primary_even_when_randr_names_none() {
        // 이 서버(:0)의 실제 구성: 거울 모드의 FHD 둘 · 주 모니터 지정됨
        let mirrored = x11_monitors_from_randr(&[randr_monitor(501, true, 0, 0, 1920, 1080), randr_monitor(502, false, 0, 0, 1920, 1080)]);
        assert_eq!(
            remote_displays_from_outputs(&mirrored),
            [RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true, modes: Vec::new() }, RemoteDisplay { id: 1, width: 1920, height: 1080, primary: false, modes: Vec::new() }]
        );
        // 지정된 주 모니터가 없다 → 첫 모니터. 둘 이상 → 첫째만
        let unnamed = x11_monitors_from_randr(&[randr_monitor(7, false, 1920, 0, 2560, 1440), randr_monitor(8, false, 0, 0, 1920, 1080)]);
        assert_eq!(unnamed.iter().map(|monitor| monitor.primary).collect::<Vec<_>>(), [true, false]);
        let doubled = x11_monitors_from_randr(&[randr_monitor(7, false, 0, 0, 800, 600), randr_monitor(8, true, 800, 0, 800, 600), randr_monitor(9, true, 1600, 0, 800, 600)]);
        assert_eq!(doubled.iter().map(|monitor| monitor.primary).collect::<Vec<_>>(), [false, true, false]);
        // 크기 0 인 모니터(꺼진 출력의 잔재)는 잡을 화면이 없다
        assert_eq!(x11_monitors_from_randr(&[randr_monitor(7, true, 0, 0, 0, 1080), randr_monitor(8, false, 0, 0, 1280, 720)]).len(), 1);
        assert!(x11_monitors_from_randr(&[]).is_empty());
        // 좌표는 루트 창의 것 그대로
        assert_eq!(unnamed[0].root_rect, DesktopPixelRect { left: 1920, top: 0, width: 2560, height: 1440 });
    }

    #[test]
    fn a_layout_change_follows_the_monitor_by_its_name() {
        use DisplayChangeCapture::{Keep, Move, Restart};
        let before = x11_monitors_from_randr(&[randr_monitor(501, true, 0, 0, 1920, 1080), randr_monitor(502, false, 1920, 0, 2560, 1440)]);
        // 왼쪽 모니터를 뽑아 오른쪽이 원점으로 왔다 — 같은 이름이지만 캡쳐의 자리가 바뀌었다
        let unplugged = x11_monitors_from_randr(&[randr_monitor(502, true, 0, 0, 2560, 1440)]);
        assert_eq!(plan_display_change(&before, &unplugged, Some(&before[1])).map(|change| change.capture), Some(Restart { display_id: 0 }));
        assert_eq!(plan_display_change(&before, &unplugged, Some(&before[0])).map(|change| change.capture), Some(Move { display_id: 0 }));
        // 주 모니터만 바꿨다 — 사각형이 그대로라 돌던 캡쳐도 그대로
        let new_primary = x11_monitors_from_randr(&[randr_monitor(501, false, 0, 0, 1920, 1080), randr_monitor(502, true, 1920, 0, 2560, 1440)]);
        assert_eq!(plan_display_change(&before, &new_primary, Some(&before[1])).map(|change| change.capture), Some(Keep { display_id: 1 }));
        assert_eq!(plan_display_change(&before, &before, Some(&before[1])), None);
    }

    /// 실제 X 서버를 읽는다(읽기만 한다 — 화면도 입력도 건드리지 않는다). `DISPLAY` 가 없으면 잴 것이 없다.
    #[test]
    fn the_x_display_in_the_environment_has_exactly_one_primary_monitor() {
        let Some(display_name) = std::env::var("DISPLAY").ok().filter(|name| !name.is_empty()) else {
            println!("SKIPPED the_x_display_in_the_environment_has_exactly_one_primary_monitor: no DISPLAY");
            return;
        };
        let x = X11DisplayConnection::open(&display_name).unwrap();
        let started = std::time::Instant::now();
        let monitors = enumerate_x11_monitors(&x);
        // 세션 동안 1초마다 다시 센다(§11.3) — 그 비용을 남긴다
        println!("  {} monitors on {display_name} (RandR monitor list: {}), enumerated in {:?}", monitors.len(), x.randr_monitors, started.elapsed());
        for monitor in &monitors {
            println!("    atom {}: {:?} primary={}", monitor.name_atom, monitor.root_rect, monitor.primary);
        }
        assert_eq!(enumerate_x11_monitors(&x), monitors, "the monitor layout changed while the test ran");
        assert_eq!(monitors.iter().filter(|monitor| monitor.primary).count(), 1, "{monitors:?}");
    }
}
