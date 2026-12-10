//! X11 의 디스플레이 연결과 모니터 열거(RandR 1.5 `GetMonitors` — 설계서 §6.8 의 Linux X11 판).
//!
//! 좌표는 루트 창의 픽셀이다. 캡쳐(`--source x11:<x>,<y>,…`)와 XTEST 의 절대 이동이 같은 좌표를 받는다 — Windows 의 DPI
//! 가상화 같은 갈림이 없다.

use gpv_remote_core::display_restore_file::DisplayRestoreEntry;
use gpv_remote_core::pointer::DesktopPixelRect;
use gpv_remote_core::wire::RemoteDisplayMode;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyError;
use x11rb::protocol::randr::{self, ConnectionExt as _, GetScreenResourcesCurrentReply, ModeFlag, ModeInfo, MonitorInfo, Rotation, SetConfig};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::display_layout::{display_mode_menu, display_modes_to_restore, DisplayModeOptions, LayoutDisplayOutput};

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

/// RandR 모니터의 이름(아톰의 글자 — `Virtual-1` · `DP-1`) — 해상도 바꾸기의 장치 이름(복구 파일 · `DisplayModeChanged.device`, 설계서 §10-Q).
pub(crate) fn x11_monitor_name(x: &X11DisplayConnection, name_atom: u32) -> Result<String, String> {
    let reply = x.conn.get_atom_name(name_atom).map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| format!("the name of monitor atom {name_atom} on the X display {} could not be read: {error}", x.display_name))?;
    String::from_utf8(reply.name).map_err(|_| format!("the name of monitor atom {name_atom} on the X display {} is not UTF-8", x.display_name))
}

/// 모드의 주사율(mHz) — 같은 크기의 모드 중 지금 것에 가까운 것을 고르는 데만 쓴다. 0 = 모른다.
fn x11_mode_refresh_millihertz(mode: &ModeInfo) -> u64 {
    let frame = u64::from(mode.htotal) * u64::from(mode.vtotal);
    if frame == 0 {
        0
    } else {
        u64::from(mode.dot_clock) * 1000 / frame
    }
}

/// 그 출력이 받는 모드(`output_modes` — 출력이 내놓은 선호 순서) 중 걸 모드를 크기마다 하나: 지금 주사율에 가장 가까운 것, 같으면 먼저
/// 나온 것. 인터레이스 · 더블스캔은 뺀다 — 크기만 보고 고르면 화면이 깜빡이는 모드에 갈 수 있다.
fn x11_modes_by_size(screen_modes: &[ModeInfo], output_modes: &[randr::Mode], current_refresh_millihertz: u64) -> Vec<(RemoteDisplayMode, randr::Mode)> {
    let mut chosen: Vec<(RemoteDisplayMode, randr::Mode, u64)> = Vec::new();
    for &id in output_modes {
        let Some(mode) = screen_modes.iter().find(|mode| mode.id == id) else { continue };
        if mode.mode_flags.contains(ModeFlag::INTERLACE) || mode.mode_flags.contains(ModeFlag::DOUBLE_SCAN) {
            continue;
        }
        let size = RemoteDisplayMode { width: u32::from(mode.width), height: u32::from(mode.height) };
        let distance = x11_mode_refresh_millihertz(mode).abs_diff(current_refresh_millihertz);
        match chosen.iter_mut().find(|(seen, _, _)| *seen == size) {
            Some(slot) if distance < slot.2 => *slot = (size, id, distance),
            Some(_) => {}
            None => chosen.push((size, id, distance)),
        }
    }
    chosen.into_iter().map(|(size, id, _)| (size, id)).collect()
}

/// 모드를 바꾸는 동안의 루트 크기 `(키울 크기, 맞출 크기)`(설계서 §10-Q). `crtcs` = 켜진 CRTC 의 자리 · 크기, `target` = 바꿀 것의 자리,
/// `size_range` = `GetScreenSizeRange` 의 (최소, 최대). 먼저 옛 · 새 배치를 다 담게 키우고(지금 루트는 옛 배치를 이미 담는다) CRTC 를 바꾼
/// 뒤 새 배치의 테두리로 맞춘다 — 어느 순간에도 화면보다 큰 CRTC 가 없어 CRTC 를 끄지 않아도 된다. 최소보다 작으면 최소로(xrandr 와 같다).
fn x11_root_sizes_for_mode_change(crtcs: &[DesktopPixelRect], target: usize, wanted: RemoteDisplayMode, root_now: (u16, u16), size_range: ((u16, u16), (u16, u16))) -> Result<((u16, u16), (u16, u16)), String> {
    let (mut right, mut bottom) = (0i64, 0i64);
    for (index, crtc) in crtcs.iter().enumerate() {
        let (width, height) = if index == target { (wanted.width, wanted.height) } else { (crtc.width, crtc.height) };
        right = right.max(i64::from(crtc.left) + i64::from(width));
        bottom = bottom.max(i64::from(crtc.top) + i64::from(height));
    }
    let ((min_width, min_height), (max_width, max_height)) = size_range;
    let grown = (right.max(i64::from(root_now.0)), bottom.max(i64::from(root_now.1)));
    if grown.0 > i64::from(max_width) || grown.1 > i64::from(max_height) {
        return Err(format!("the screen would have to be {}x{} but the X server allows at most {max_width}x{max_height}", grown.0, grown.1));
    }
    let fitted = (right.max(i64::from(min_width)), bottom.max(i64::from(min_height)));
    // 둘 다 최대 이하(u16)다 — 맞출 크기는 키울 크기 이하다(지금 루트가 이미 최소 이상이다)
    Ok(((grown.0 as u16, grown.1 as u16), (fitted.0 as u16, fitted.1 as u16)))
}

/// 루트 크기에 맞는 mm — 지금 DPI 를 그대로 둔다(xrandr 와 같이 세로 DPI 하나로 가로 · 세로를 잰다). `dpi_basis` = (세로 픽셀, 세로 mm).
/// 서버가 mm 를 0 으로 알렸으면 96 DPI 로 적는다.
fn x11_root_millimeters(pixels: (u16, u16), dpi_basis: (u16, u16)) -> (u32, u32) {
    let (basis_pixels, basis_millimeters) = if dpi_basis.0 == 0 || dpi_basis.1 == 0 { (960, 254) } else { (u64::from(dpi_basis.0), u64::from(dpi_basis.1)) };
    let millimeters = |side: u16| ((u64::from(side) * basis_millimeters + basis_pixels / 2) / basis_pixels) as u32;
    (millimeters(pixels.0), millimeters(pixels.1))
}

/// 해상도를 바꿀 수 있는 모니터의 CRTC 와 그 모드들.
struct X11MonitorCrtc {
    crtc: randr::Crtc,
    info: randr::GetCrtcInfoReply,
    options: DisplayModeOptions,
    /// 메뉴의 크기마다 걸 모드(`x11_modes_by_size`).
    modes: Vec<(RemoteDisplayMode, randr::Mode)>,
}

/// RandR 모니터 목록(켜진 것)과 화면 자원 — `GetScreenResourcesCurrent` 는 하드웨어를 다시 캐묻지 않아 1초 틱의 구성 변화 뒤에도 싸다.
fn read_x11_monitor_infos(x: &X11DisplayConnection) -> Result<(Vec<MonitorInfo>, GetScreenResourcesCurrentReply), ReplyError> {
    let monitors = x.conn.randr_get_monitors(x.root, true)?.reply()?.monitors;
    let resources = x.conn.randr_get_screen_resources_current(x.root)?.reply()?;
    Ok((monitors, resources))
}

/// None = 메뉴를 싣지 않는 모니터(설계서 §10-Q): 출력이 하나가 아니다 · 그 출력에 켜진 CRTC 가 없다 · 회전 · 반사돼 있다(모드의 크기와
/// 화면의 크기가 달라 견줄 수 없다).
fn read_x11_monitor_crtc(x: &X11DisplayConnection, monitor: &MonitorInfo, resources: &GetScreenResourcesCurrentReply) -> Result<Option<X11MonitorCrtc>, ReplyError> {
    let &[output] = monitor.outputs.as_slice() else { return Ok(None) };
    let output_info = x.conn.randr_get_output_info(output, resources.config_timestamp)?.reply()?;
    if output_info.status != SetConfig::SUCCESS || output_info.crtc == x11rb::NONE {
        return Ok(None);
    }
    let info = x.conn.randr_get_crtc_info(output_info.crtc, resources.config_timestamp)?.reply()?;
    if info.status != SetConfig::SUCCESS || info.mode == x11rb::NONE || info.rotation != Rotation::ROTATE0 {
        return Ok(None);
    }
    let Some(current_mode) = resources.modes.iter().find(|mode| mode.id == info.mode) else { return Ok(None) };
    let current = RemoteDisplayMode { width: u32::from(current_mode.width), height: u32::from(current_mode.height) };
    let modes = x11_modes_by_size(&resources.modes, &output_info.modes, x11_mode_refresh_millihertz(current_mode));
    let options = DisplayModeOptions { current, menu: display_mode_menu(modes.iter().map(|&(size, _)| size), current) };
    Ok(Some(X11MonitorCrtc { crtc: output_info.crtc, info, options, modes }))
}

/// 모니터마다 해상도 메뉴(`monitors` 의 순서). 바꿀 수 없는 · 읽지 못한 모니터와 RandR 1.5 가 없는 서버는 빈 메뉴 — 뷰어가 메뉴를 그리지 않는다.
pub(crate) fn x11_display_mode_menus(x: &X11DisplayConnection, monitors: &[X11DisplayMonitor]) -> Vec<Vec<RemoteDisplayMode>> {
    let mut menus = vec![Vec::new(); monitors.len()];
    if !x.randr_monitors {
        return menus;
    }
    let (infos, resources) = match read_x11_monitor_infos(x) {
        Ok(read) => read,
        Err(error) => {
            agent_log!("the display modes of the X display {} were not read: {error}", x.display_name);
            return menus;
        }
    };
    for (menu, monitor) in menus.iter_mut().zip(monitors) {
        let Some(info) = infos.iter().find(|info| info.name == monitor.name_atom) else { continue };
        match read_x11_monitor_crtc(x, info, &resources) {
            Ok(Some(crtc)) => *menu = crtc.options.menu,
            Ok(None) => {}
            Err(error) => agent_log!("the modes of monitor atom {} on the X display {} were not read: {error}", monitor.name_atom, x.display_name),
        }
    }
    menus
}

/// 이름으로 모니터를 찾고 그 CRTC 를 읽는다. Err = 그런 모니터가 없거나 읽지 못했다. `Option` 이 None 이면 바꿀 수 없는 모니터다.
fn find_x11_monitor_crtc(x: &X11DisplayConnection, device: &str) -> Result<(MonitorInfo, GetScreenResourcesCurrentReply, Option<X11MonitorCrtc>), String> {
    if !x.randr_monitors {
        return Err(format!("the X display {} has no RandR monitor list, so monitor {device} has no modes to choose", x.display_name));
    }
    let unreadable = |error: ReplyError| format!("monitor {device} on the X display {} could not be read: {error}", x.display_name);
    // only_if_exists — 없는 이름으로 아톰을 새로 만들지 않는다(복구 파일의 이름은 믿지 않는다)
    let atom = x.conn.intern_atom(true, device.as_bytes()).map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(unreadable)?.atom;
    let (monitors, resources) = read_x11_monitor_infos(x).map_err(unreadable)?;
    let monitor = monitors.into_iter().find(|monitor| atom != x11rb::NONE && monitor.name == atom).ok_or_else(|| format!("monitor {device} is not on the X display {}", x.display_name))?;
    let crtc = read_x11_monitor_crtc(x, &monitor, &resources).map_err(unreadable)?;
    Ok((monitor, resources, crtc))
}

/// 그 이름의 모니터의 지금 해상도와 메뉴 — 읽기만 한다. None = 그런 모니터가 없거나 읽지 못했다(로그에 남긴다). 바꿀 수 없는 모니터는 빈 메뉴.
pub(crate) fn x11_display_mode_options(x: &X11DisplayConnection, device: &str) -> Option<DisplayModeOptions> {
    match find_x11_monitor_crtc(x, device) {
        Ok((_, _, Some(crtc))) => Some(crtc.options),
        Ok((monitor, _, None)) => Some(DisplayModeOptions { current: RemoteDisplayMode { width: u32::from(monitor.width), height: u32::from(monitor.height) }, menu: Vec::new() }),
        Err(problem) => {
            agent_log!("{problem}");
            None
        }
    }
}

/// `GrabServer` 의 짝 — 어느 길로 빠져나가도(Err 포함) 놓는다. 잡힌 채로 두면 그 X 서버의 다른 클라이언트가 전부 멈춘다.
struct X11ServerGrab<'a>(&'a X11DisplayConnection);

impl<'a> X11ServerGrab<'a> {
    fn start(x: &'a X11DisplayConnection) -> Result<Self, String> {
        let grabbing = |error: ReplyError| format!("the X display {} could not be grabbed: {error}", x.display_name);
        let cookie = x.conn.grab_server().map_err(|error| grabbing(error.into()))?;
        // 요청이 나갔으면 답을 보기 전에 짝을 만든다 — 확인이 실패해도 놓는 요청은 나간다
        let grab = Self(x);
        cookie.check().map_err(grabbing)?;
        Ok(grab)
    }
}

impl Drop for X11ServerGrab<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.0.conn.ungrab_server().map(|_| ()).and_then(|()| self.0.conn.flush()) {
            agent_log!("the X display {} could not be ungrabbed: {error}", self.0.display_name);
        }
    }
}

/// 그 모니터를 그 해상도로 바꾸고 바꾸기 전 해상도를 돌려준다(설계서 §10-Q). 서버를 잡은 채로(그 사이 다른 클라이언트가 배치를 바꾸지
/// 못하게) 다시 읽은 값으로 ① 루트를 키우고 ② CRTC 의 모드만 바꾸고(자리 · 회전 · 출력은 그대로) ③ 루트를 새 배치에 맞춘다. 다른 모니터의
/// 자리는 옮기지 않는다(xrandr `--output X --mode M` 과 같다). **테스트는 테스트만의 Xvfb 에서만 부른다 — 지금 쓰는 화면에서는 부르지 않는다.**
pub(crate) fn change_x11_display_mode(x: &X11DisplayConnection, device: &str, wanted: RemoteDisplayMode) -> Result<RemoteDisplayMode, String> {
    let _grab = X11ServerGrab::start(x)?;
    let (_, resources, crtc) = find_x11_monitor_crtc(x, device)?;
    let crtc = crtc.ok_or_else(|| format!("monitor {device} cannot change its mode (it is not one output on an unrotated CRTC)"))?;
    let &(_, mode) = crtc.modes.iter().find(|(size, _)| *size == wanted).ok_or_else(|| format!("monitor {device} does not offer {}x{}", wanted.width, wanted.height))?;
    let failed = |step: &str, error: ReplyError| format!("monitor {device} did not change to {}x{}: {step} failed: {error}", wanted.width, wanted.height);
    let rect_of = |info: &randr::GetCrtcInfoReply| DesktopPixelRect { left: i32::from(info.x), top: i32::from(info.y), width: u32::from(info.width), height: u32::from(info.height) };
    // 켜진 CRTC 전부 — 새 루트는 다른 모니터도 담아야 한다
    let (mut rects, mut target) = (Vec::new(), 0);
    for &id in &resources.crtcs {
        if id == crtc.crtc {
            target = rects.len();
            rects.push(rect_of(&crtc.info));
            continue;
        }
        let info = x.conn.randr_get_crtc_info(id, resources.config_timestamp).map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| failed("reading the other CRTCs", error))?;
        if info.mode != x11rb::NONE {
            rects.push(rect_of(&info));
        }
    }
    let range = x.conn.randr_get_screen_size_range(x.root).map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| failed("GetScreenSizeRange", error))?;
    let root = x.conn.get_geometry(x.root).map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| failed("reading the screen size", error))?;
    let root_now = (root.width, root.height);
    let (grown, fitted) = x11_root_sizes_for_mode_change(&rects, target, wanted, root_now, ((range.min_width, range.min_height), (range.max_width, range.max_height))).map_err(|problem| format!("monitor {device} did not change to {}x{}: {problem}", wanted.width, wanted.height))?;
    // 연결할 때 받은 화면 값이다 — 세션이 바꾼 크기에도 DPI 를 그대로 두게 적으므로 그 뒤에도 같은 DPI 를 말한다
    let dpi_basis = x.conn.setup().roots.iter().find(|screen| screen.root == x.root).map_or((0, 0), |screen| (screen.height_in_pixels, screen.height_in_millimeters));
    let set_root = |size: (u16, u16)| {
        let (mm_width, mm_height) = x11_root_millimeters(size, dpi_basis);
        x.conn.randr_set_screen_size(x.root, size.0, size.1, mm_width, mm_height).map_err(ReplyError::from).and_then(|cookie| cookie.check())
    };
    let undo_grow = || {
        if grown != root_now {
            if let Err(error) = set_root(root_now) {
                agent_log!("the X display {} was left at {}x{} instead of {}x{}: {error}", x.display_name, grown.0, grown.1, root_now.0, root_now.1);
            }
        }
    };
    if grown != root_now {
        set_root(grown).map_err(|error| failed("growing the screen", error))?;
    }
    let applied = x.conn.randr_set_crtc_config(crtc.crtc, x11rb::CURRENT_TIME, resources.config_timestamp, crtc.info.x, crtc.info.y, mode, crtc.info.rotation, &crtc.info.outputs).map_err(ReplyError::from).and_then(|cookie| cookie.reply());
    match applied {
        Ok(reply) if reply.status == SetConfig::SUCCESS => {}
        Ok(reply) => {
            undo_grow();
            return Err(format!("monitor {device} did not change to {}x{}: SetCrtcConfig answered {:?}", wanted.width, wanted.height, reply.status));
        }
        Err(error) => {
            undo_grow();
            return Err(failed("SetCrtcConfig", error));
        }
    }
    if fitted != grown {
        set_root(fitted).map_err(|error| failed("fitting the screen to the new layout", error))?;
    }
    Ok(crtc.options.current)
}

/// 세션 끝 정리 · `--restore-displays` 가 부른다. 되돌릴 것만 고르는 판정은 `display_layout::display_modes_to_restore`. X11 의 변경은
/// Windows 와 달리 저절로 돌아오지 않는다 — 이 길과 복구 파일이 유일한 안전망이다.
pub(crate) fn restore_x11_display_modes(x: &X11DisplayConnection, entries: &[DisplayRestoreEntry]) {
    for entry in display_modes_to_restore(entries, |device| x11_display_mode_options(x, device)) {
        match change_x11_display_mode(x, &entry.device, entry.mode()) {
            Ok(was) => agent_log!("monitor {} on the X display {} was restored to {}x{} (it ran at {}x{})", entry.device, x.display_name, entry.width, entry.height, was.width, was.height),
            Err(problem) => agent_log!("{problem}"),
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

    fn x11_mode(id: u32, width: u16, height: u16, refresh_hz: u32) -> ModeInfo {
        // 주사율만 맞추면 된다 — 고르기는 dot_clock / (htotal × vtotal) 만 본다
        ModeInfo { id, width, height, dot_clock: refresh_hz * 1000 * 1000, htotal: 1000, vtotal: 1000, ..ModeInfo::default() }
    }

    fn size(width: u32, height: u32) -> RemoteDisplayMode {
        RemoteDisplayMode { width, height }
    }

    #[test]
    fn one_mode_per_size_is_chosen_nearest_to_the_current_refresh_rate() {
        let interlaced = ModeInfo { mode_flags: ModeFlag::INTERLACE, ..x11_mode(7, 1920, 1080, 60) };
        let double_scan = ModeInfo { mode_flags: ModeFlag::DOUBLE_SCAN, ..x11_mode(8, 640, 480, 60) };
        let screen_modes = [x11_mode(1, 1920, 1080, 60), x11_mode(2, 1920, 1080, 144), x11_mode(3, 1280, 720, 50), x11_mode(4, 1280, 720, 75), x11_mode(5, 1280, 720, 70), x11_mode(9, 800, 600, 60), interlaced, double_scan];
        // 출력이 내놓은 선호 순서 — 9 는 그 출력이 받지 않는 모드다
        let output_modes = [2, 1, 3, 4, 5, 7, 8, 99];
        assert_eq!(x11_modes_by_size(&screen_modes, &output_modes, 60_000), [(size(1920, 1080), 1), (size(1280, 720), 3)]);
        // 144Hz 로 돌고 있으면 같은 크기의 144Hz 를 고른다 · 거리가 같으면(70 · 75 는 72.5 에서 같다) 먼저 나온 것
        assert_eq!(x11_modes_by_size(&screen_modes, &output_modes, 144_000)[0], (size(1920, 1080), 2));
        assert_eq!(x11_modes_by_size(&screen_modes, &[5, 4], 72_500), [(size(1280, 720), 5)]);
        assert_eq!(x11_modes_by_size(&screen_modes, &[4, 5], 72_500), [(size(1280, 720), 4)]);
        // 인터레이스 · 더블스캔만 있는 크기는 메뉴에 오르지 않는다
        assert!(x11_modes_by_size(&screen_modes, &[7, 8], 60_000).is_empty());
        assert_eq!(x11_mode_refresh_millihertz(&ModeInfo::default()), 0);
    }

    #[test]
    fn the_screen_grows_to_hold_both_layouts_then_fits_the_new_one() {
        let rect = |left, top, width, height| DesktopPixelRect { left, top, width, height };
        let range = ((320, 200), (8192, 8192));
        // 하나뿐인 모니터를 줄인다: 지금 크기 그대로 두고 바꾼 뒤 줄인다
        assert_eq!(x11_root_sizes_for_mode_change(&[rect(0, 0, 1280, 720)], 0, size(800, 600), (1280, 720), range), Ok(((1280, 720), (800, 600))));
        // 키운다: 먼저 키우고 그대로
        assert_eq!(x11_root_sizes_for_mode_change(&[rect(0, 0, 800, 600)], 0, size(1920, 1080), (800, 600), range), Ok(((1920, 1080), (1920, 1080))));
        // 왼쪽 모니터를 키운다 — 오른쪽 모니터는 옮기지 않으니 겹쳐도 테두리는 오른쪽 것이 정한다
        let side_by_side = [rect(0, 0, 1280, 720), rect(1280, 0, 1920, 1080)];
        assert_eq!(x11_root_sizes_for_mode_change(&side_by_side, 0, size(1600, 900), (3200, 1080), range), Ok(((3200, 1080), (3200, 1080))));
        // 오른쪽 모니터를 키우면 루트가 넓어지고, 줄이면 좁아진다
        assert_eq!(x11_root_sizes_for_mode_change(&side_by_side, 1, size(2560, 1440), (3200, 1080), range), Ok(((3840, 1440), (3840, 1440))));
        assert_eq!(x11_root_sizes_for_mode_change(&side_by_side, 1, size(1024, 768), (3200, 1080), range), Ok(((3200, 1080), (2304, 768))));
        // 최대를 넘으면 거절 · 최소보다 작으면 최소로
        assert!(x11_root_sizes_for_mode_change(&side_by_side, 1, size(7680, 4320), (3200, 1080), range).unwrap_err().contains("at most 8192x8192"));
        assert_eq!(x11_root_sizes_for_mode_change(&[rect(0, 0, 800, 600)], 0, size(160, 120), (800, 600), range), Ok(((800, 600), (320, 200))));
    }

    #[test]
    fn the_root_size_in_millimeters_keeps_the_current_dpi() {
        // 1080 픽셀 = 286mm (≈96 DPI)
        assert_eq!(x11_root_millimeters((1920, 1080), (1080, 286)), (508, 286));
        assert_eq!(x11_root_millimeters((800, 600), (1080, 286)), (212, 159));
        // 서버가 mm 를 모른다고 하면 96 DPI
        assert_eq!(x11_root_millimeters((960, 480), (0, 0)), (254, 127));
        assert_eq!(x11_root_millimeters((960, 480), (720, 0)), (254, 127));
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
