//! X11 의 세션 배너(설계서 §5.4 · T7): 세션 내내 주 모니터 위쪽 가운데에 떠 있는 override-redirect 창 — "원격 접속 중 — 이름 · 권한 [끊기]".
//!
//! - override-redirect: 창 관리자가 장식 · 배치 · 포커스를 맡지 않는다. 포커스를 가져가지 않는다(입력 포커스를 청하지 않는다).
//! - "항상 위"라는 속성이 X11 에는 없다 — 감시가 1초마다 이 창 위에 쌓인 보이는 창이 배너 자리와 겹치는지 보고, 겹치면 맨 위로
//!   다시 올린다(`StackMode::Above`). 같은 X 서버의 클라이언트는 누구나 이 창을 숨기고 옮기고 덮고 없앨 수 있다(§10) — Windows 와
//!   같이 감시가 되돌리고, 되돌려지지 않으면 세션을 끊는다.
//! - 감시가 못 보는 것: 합성 관리자(compositor)가 X 쌓임 순서와 다르게 그리는 것(그놈 셸의 개요 화면 · 자기 오버레이). 그 그림은
//!   X 창 목록에 없다. **실기 미실측**: 실제 그놈 · KDE 세션에서 배너가 보이는 모양과 헛된 끊김.
//! - 화면 캡쳐에서 빼지 않는다: 원격 쪽도 같은 배너를 본다(Windows 와 같다).
//!
//! 창은 주 스레드가 만들고, 이벤트(다시 그리기 · [끊기] 클릭 · 창이 없어짐)는 배너 전용 연결을 기다리는 스레드가 처리한다. 주
//! 스레드는 같은 연결로 감시(읽기)와 복구 요청을 한다 — x11rb 의 연결은 스레드 사이에 나눠 쓸 수 있다.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpv_remote_core::pointer::DesktopPixelRect;
use gpv_remote_core::wire::RemotePermission;
use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeGCAux, Char2b, ClipOrdering, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, MapState, PropMode, Rectangle, StackMode,
    WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::banner_layout::{
    session_banner_desktop_rect, session_banner_layout, session_banner_watch_action, SessionBannerClientRect, SessionBannerLayout, SessionBannerObservation, SessionBannerWatchAction,
    SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END,
};
use crate::banner_text::{session_banner_disconnect_button, session_banner_label, SessionBannerLanguage};

/// 내릴 때 이벤트 스레드가 끝나기를 기다리는 시간 — Windows 판과 같은 이유로 짧다(캡쳐 정지 대기와 합쳐 net 의 3초 안).
const SESSION_BANNER_LOWER_TIMEOUT: Duration = Duration::from_millis(500);

/// X 서버의 글꼴 이름. 코어 글꼴은 어느 X 서버에나 있다(Xft · fontconfig 는 x11rb 로 그릴 수 없다). 18px misc-fixed 둘을 섞는다:
/// 라틴 글꼴(9×18)에는 한글이 없고 한국어 글꼴(18×18ko)은 모든 글자가 한 칸 폭이라 라틴 글자가 성기다. `fixed` 는 서버에 늘 있는
/// 별칭이다 — 위의 것이 없을 때 쓴다.
const SESSION_BANNER_LATIN_FONTS: [&str; 2] = ["-misc-fixed-bold-r-normal--18-*-*-*-c-90-iso10646-1", "fixed"];
const SESSION_BANNER_KOREAN_FONT: &str = "-misc-fixed-medium-r-normal-ko-18-*-*-*-*-*-iso10646-1";
/// `ImageText16` 한 번에 그릴 수 있는 글자 수.
const IMAGE_TEXT16_MAX_CHARS: usize = 255;

// Windows 판과 같은 색(붉은 바탕 · 흰 글자, 버튼은 뒤집은 색). X 의 색 성분은 16비트다.
const SESSION_BANNER_BACKGROUND_RGB16: (u16, u16, u16) = (0xb0b0, 0x1e1e, 0x1e1e);

/// 도우미는 GUI 의 설정을 읽지 않는다(GUI 없이도 뜬다) — 로캘 환경 변수를 POSIX 의 우선순위(LC_ALL > LC_MESSAGES > LANG)로 읽는다.
pub(crate) fn x11_session_banner_language(lc_all: Option<&str>, lc_messages: Option<&str>, lang: Option<&str>) -> SessionBannerLanguage {
    let locale = [lc_all, lc_messages, lang].into_iter().flatten().find(|value| !value.is_empty()).unwrap_or("");
    if locale.starts_with("ko") {
        SessionBannerLanguage::Korean
    } else {
        SessionBannerLanguage::English
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BannerGlyphFont {
    Latin,
    Korean,
}

/// 한국어 글꼴로 그릴 글자: 한글 자모 · 호환 자모 · 음절과 CJK 문장 부호 · 한자 · 전각.
fn banner_glyph_font(character: char) -> BannerGlyphFont {
    match u32::from(character) {
        0x1100..=0x11ff | 0x3000..=0x303f | 0x3130..=0x318f | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef => BannerGlyphFont::Korean,
        _ => BannerGlyphFont::Latin,
    }
}

/// 같은 글꼴로 그릴 글자들의 묶음(`ImageText16` 한 번 분량). 한국어 글꼴이 없으면 전부 라틴 글꼴이다 — 한글은 빈칸으로 나온다.
/// 기본 다국어 평면 밖의 글자(이모지)는 코어 글꼴의 2바이트 글자로 실을 수 없어 '?' 로 바꾼다.
fn banner_text_runs(text: &str, korean_font_available: bool) -> Vec<(BannerGlyphFont, Vec<Char2b>)> {
    let mut runs: Vec<(BannerGlyphFont, Vec<Char2b>)> = Vec::new();
    for character in text.chars() {
        let font = if korean_font_available { banner_glyph_font(character) } else { BannerGlyphFont::Latin };
        let code = u16::try_from(u32::from(character)).unwrap_or(u16::from(b'?'));
        let glyph = Char2b { byte1: (code >> 8) as u8, byte2: (code & 0xff) as u8 };
        match runs.last_mut() {
            Some((run_font, glyphs)) if *run_font == font && glyphs.len() < IMAGE_TEXT16_MAX_CHARS => glyphs.push(glyph),
            _ => runs.push((font, vec![glyph])),
        }
    }
    runs
}

/// (위에 쌓인 보이는 창이 배너 자리와 겹치지 않는가, 배너 자리 한가운데를 덮는 창이 없는가). `windows_above` = 쌓임 순서에서 배너보다
/// 위에 있는 보이는 창들의 사각형(루트 창 좌표).
fn x11_banner_coverage(expected: DesktopPixelRect, windows_above: &[DesktopPixelRect]) -> (bool, bool) {
    let intersects = |a: &DesktopPixelRect| {
        i64::from(a.left) < i64::from(expected.left) + i64::from(expected.width)
            && i64::from(expected.left) < i64::from(a.left) + i64::from(a.width)
            && i64::from(a.top) < i64::from(expected.top) + i64::from(expected.height)
            && i64::from(expected.top) < i64::from(a.top) + i64::from(a.height)
    };
    let (center_x, center_y) = (i64::from(expected.left) + i64::from(expected.width / 2), i64::from(expected.top) + i64::from(expected.height / 2));
    let contains_center = |a: &DesktopPixelRect| {
        (i64::from(a.left)..i64::from(a.left) + i64::from(a.width)).contains(&center_x) && (i64::from(a.top)..i64::from(a.top) + i64::from(a.height)).contains(&center_y)
    };
    (!windows_above.iter().any(intersects), !windows_above.iter().any(contains_center))
}

/// 글꼴 하나로 그릴 글자 묶음과 그 폭.
struct MeasuredRun {
    font: u32,
    glyphs: Vec<Char2b>,
    width: i32,
}

/// 이벤트 스레드가 다시 그릴 때 쓰는 것.
struct SessionBannerPaint {
    window: u32,
    text_gc: u32,
    fill_gc: u32,
    background_pixel: u32,
    foreground_pixel: u32,
    layout: SessionBannerLayout,
    label: Vec<MeasuredRun>,
    button: Vec<MeasuredRun>,
    baseline: i16,
}

/// 배너를 둘 자리 = 주 모니터 ∩ 작업 영역(`_NET_WORKAREA`). 그놈의 위쪽 막대 자리에 두면 보이기는 해도 클릭은 그놈 셸이 가져간다 —
/// 합성 오버레이 창 위의 셸 무대가 그 영역의 입력을 받는다(2026-11-30 Ubuntu 22.04 Xorg 실기: [끊기]가 먹지 않았다). 창 관리자가 작업
/// 영역을 알리지 않으면(Xvfb 등) 모니터 전체다.
fn x11_session_banner_area(conn: &RustConnection, root: u32, primary: DesktopPixelRect) -> DesktopPixelRect {
    let work_area = || -> Option<DesktopPixelRect> {
        let atom = conn.intern_atom(true, b"_NET_WORKAREA").ok()?.reply().ok()?.atom;
        if atom == 0 {
            return None;
        }
        let reply = conn.get_property(false, root, atom, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok()?;
        let values: Vec<u32> = reply.value32()?.collect();
        let [left, top, width, height] = values[..] else { return None };
        Some(DesktopPixelRect { left: left as i32, top: top as i32, width, height })
    };
    session_banner_area_within_work_area(primary, work_area())
}

/// 겹치는 부분. 작업 영역이 없거나 주 모니터와 겹치지 않으면(작업 영역이 다른 모니터에만 걸친 배치) 모니터 그대로다.
fn session_banner_area_within_work_area(monitor: DesktopPixelRect, work_area: Option<DesktopPixelRect>) -> DesktopPixelRect {
    let Some(work) = work_area else { return monitor };
    let left = monitor.left.max(work.left);
    let top = monitor.top.max(work.top);
    let right = (monitor.left + monitor.width as i32).min(work.left + work.width as i32);
    let bottom = (monitor.top + monitor.height as i32).min(work.top + work.height as i32);
    if right <= left || bottom <= top {
        return monitor;
    }
    DesktopPixelRect { left, top, width: (right - left) as u32, height: (bottom - top) as u32 }
}

pub(crate) struct SessionBannerX11 {
    conn: Arc<RustConnection>,
    root: u32,
    window: u32,
    pub(crate) layout: SessionBannerLayout,
    /// 배너를 둘 주 모니터(루트 창 좌표). 감시가 다시 센 값으로 바꾼다 — 그 순간 모니터를 세지 못했으면 마지막 값을 쓴다.
    primary: DesktopPixelRect,
    events_thread: std::thread::JoinHandle<()>,
    wrong_checks: u32,
}

impl SessionBannerX11 {
    /// 배너를 주 모니터(`primary`, 루트 창 좌표)에 띄우고, 보이는 것을 확인한 뒤 돌아온다. `peer_name` 은 정리된(`sanitize_peer_text`)
    /// 이름이다. `on_disconnect_clicked` 는 이벤트 스레드에서 불린다 — 주 루프에 이벤트를 넣기만 해야 한다.
    pub(crate) fn raise(display_name: &str, primary: DesktopPixelRect, peer_name: &str, permission: RemotePermission, on_disconnect_clicked: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let x_error = |what: &str, error: &dyn std::fmt::Display| format!("the session banner on the X display {display_name}: {what} failed: {error}");
        let (conn, screen_num) = RustConnection::connect(Some(display_name)).map_err(|error| x_error("connecting", &error))?;
        let conn = Arc::new(conn);
        let screen = conn.setup().roots.get(screen_num).ok_or_else(|| format!("the X display {display_name} has no screen {screen_num}"))?.clone();
        let primary = x11_session_banner_area(&conn, screen.root, primary);

        let latin_font = open_first_font(&conn, &SESSION_BANNER_LATIN_FONTS).map_err(|error| x_error("opening a font", &error))?;
        let korean_font = open_first_font(&conn, &[SESSION_BANNER_KOREAN_FONT]).ok();
        let language = match (x11_session_banner_language(env_value("LC_ALL").as_deref(), env_value("LC_MESSAGES").as_deref(), env_value("LANG").as_deref()), korean_font) {
            // 한글을 그릴 글꼴이 없으면 빈칸 배너가 된다 — 읽히는 영어로 낸다.
            (SessionBannerLanguage::Korean, None) => SessionBannerLanguage::English,
            (language, _) => language,
        };
        let font_of = |glyph_font| match (glyph_font, korean_font) {
            (BannerGlyphFont::Korean, Some(korean)) => korean,
            _ => latin_font,
        };
        let measure = |text: &str| -> Result<Vec<MeasuredRun>, ReplyError> {
            banner_text_runs(text, korean_font.is_some())
                .into_iter()
                .map(|(glyph_font, glyphs)| {
                    let font = font_of(glyph_font);
                    let width = conn.query_text_extents(font, &glyphs)?.reply()?.overall_width;
                    Ok(MeasuredRun { font, glyphs, width })
                })
                .collect()
        };
        let label = measure(&session_banner_label(language, peer_name, permission)).map_err(|error| x_error("measuring the label", &error))?;
        let button = measure(session_banner_disconnect_button(language)).map_err(|error| x_error("measuring the button", &error))?;
        let latin_metrics = conn.query_text_extents(latin_font, &[]).map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| x_error("reading font metrics", &error))?;

        // ponytail: 96 DPI 고정. X11 의 배율(Xft.dpi · 그놈의 정수 배율)을 읽지 않는다 — HiDPI 화면에서 배너가 작게 나오면 그 값을 읽는다.
        let text_width = |runs: &[MeasuredRun]| runs.iter().map(|run| run.width).sum::<i32>();
        let layout = session_banner_layout(96, text_width(&label), text_width(&button), primary.width as i32);
        let place = session_banner_desktop_rect(layout.width, layout.height, primary);
        let font_height = i32::from(latin_metrics.font_ascent) + i32::from(latin_metrics.font_descent);
        let baseline = ((layout.height - font_height) / 2 + i32::from(latin_metrics.font_ascent)) as i16;

        let (red, green, blue) = SESSION_BANNER_BACKGROUND_RGB16;
        let background_pixel = conn.alloc_color(screen.default_colormap, red, green, blue).map_err(ReplyError::from).and_then(|cookie| cookie.reply()).map_err(|error| x_error("allocating the color", &error))?.pixel;
        let foreground_pixel = screen.white_pixel;

        let created = || -> Result<(u32, u32, u32), Box<dyn std::error::Error>> {
            let window = conn.generate_id()?;
            // BUTTON_PRESS 도 고른다 — 누름을 고른 창이 뗌까지 포인터를 잡아(암묵적 잡기) 뗌이 배너로 온다. 그놈에서 [끊기]가 먹지 않던 실제
            // 원인은 이것이 아니라 위쪽 막대 자리였다(x11_session_banner_area).
            let events = EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::STRUCTURE_NOTIFY;
            let attributes = CreateWindowAux::new().override_redirect(1).background_pixel(background_pixel).event_mask(events);
            let (width, height) = (place.width as u16, place.height as u16);
            conn.create_window(0, window, screen.root, place.left as i16, place.top as i16, width, height, 0, WindowClass::INPUT_OUTPUT, 0, &attributes)?.check()?;
            // 시험과 사람이(`xwininfo -tree`) 배너 창을 찾는 이름 — Windows 의 창 클래스와 같다.
            let class = format!("{0}\0{0}\0", crate::AGENT_SESSION_BANNER_WINDOW_CLASS);
            conn.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLASS, AtomEnum::STRING, class.as_bytes())?;
            let text_gc = conn.generate_id()?;
            conn.create_gc(text_gc, window, &CreateGCAux::new().font(latin_font).graphics_exposures(0))?;
            let fill_gc = conn.generate_id()?;
            conn.create_gc(fill_gc, window, &CreateGCAux::new().graphics_exposures(0))?;
            conn.map_window(window)?;
            conn.configure_window(window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
            // 앞의 요청이 전부 처리됐는지 이 왕복 하나로 확인한다.
            if conn.get_window_attributes(window)?.reply()?.map_state != MapState::VIEWABLE {
                return Err("the banner window is not viewable after mapping it".into());
            }
            Ok((window, text_gc, fill_gc))
        };
        let (window, text_gc, fill_gc) = created().map_err(|error| x_error("creating the window", &error))?;

        let paint = SessionBannerPaint { window, text_gc, fill_gc, background_pixel, foreground_pixel, layout, label, button, baseline };
        let events_conn = Arc::clone(&conn);
        let events_thread = std::thread::Builder::new()
            .name("gpv-agent-session-banner".into())
            .spawn(move || run_session_banner_events(&events_conn, &paint, on_disconnect_clicked.as_ref()))
            .map_err(|error| {
                // 이벤트 스레드 없이는 [끊기]가 닿지 않는다 — 띄운 창을 남기지 않는다. 연결이 끊기면 창도 없어지지만 먼저 치운다.
                let _ = conn.destroy_window(window).map(|cookie| cookie.ignore_error());
                let _ = conn.flush();
                x_error("starting the banner event thread", &error)
            })?;
        Ok(Self { conn, root: screen.root, window, layout, primary, events_thread, wrong_checks: 0 })
    }

    fn observe(&self, expected: DesktopPixelRect) -> SessionBannerObservation {
        match x11_banner_observation(&self.conn, self.root, self.window, expected) {
            Ok(observed) => observed,
            Err(error) => {
                // 연결이 끊겼다 — 창을 되돌릴 길이 없다.
                agent_log!("the session banner could not be observed: {error}");
                SessionBannerObservation::WindowGone
            }
        }
    }

    /// 감시 한 번(§5.4 배너 감시): 어긋나 있으면 되돌려 놓는다. true = 되돌려지지 않는다, 세션을 끊어야 한다. `primary_now` 는 방금 센
    /// 주 모니터다 — 해상도 · 주 모니터가 바뀌면 배너가 새 자리로 옮겨 간다.
    pub(crate) fn watch(&mut self, primary_now: Option<DesktopPixelRect>) -> bool {
        if let Some(primary) = primary_now {
            self.primary = x11_session_banner_area(&self.conn, self.root, primary);
        }
        let expected = session_banner_desktop_rect(self.layout.width, self.layout.height, self.primary);
        let observed = self.observe(expected);
        let (action, wrong_checks) = session_banner_watch_action(observed, expected, self.wrong_checks);
        self.wrong_checks = wrong_checks;
        match action {
            SessionBannerWatchAction::Keep => false,
            SessionBannerWatchAction::Restore => {
                agent_log!("the session banner is not in view ({observed:?}, expected at {expected:?}); restoring it — check {wrong_checks} of {SESSION_BANNER_WRONG_CHECKS_BEFORE_SESSION_END}");
                let placement = ConfigureWindowAux::new().x(expected.left).y(expected.top).width(expected.width).height(expected.height).stack_mode(StackMode::ABOVE);
                let restored = self.conn.map_window(self.window).and_then(|_| self.conn.configure_window(self.window, &placement)).and_then(|_| self.conn.flush());
                if let Err(error) = restored {
                    agent_log!("the session banner could not be asked to come back: {error}");
                }
                false
            }
            SessionBannerWatchAction::EndSession => {
                agent_log!("the session banner could not be kept in view ({observed:?}) after {wrong_checks} checks in a row");
                true
            }
        }
    }

    /// 배너를 내린다 — 세션 종료 정리만 부른다.
    pub(crate) fn lower(self) {
        let destroyed = self.conn.destroy_window(self.window).and_then(|cookie| {
            cookie.ignore_error();
            self.conn.flush()
        });
        // 연결이 이미 끊겼으면 창도 같이 없어졌다(X 서버는 끊긴 클라이언트의 창을 지운다).
        if let Err(error) = destroyed {
            agent_log!("the session banner was not asked to close: {error}");
        }
        let give_up_at = Instant::now() + SESSION_BANNER_LOWER_TIMEOUT;
        while !self.events_thread.is_finished() && Instant::now() < give_up_at {
            std::thread::sleep(Duration::from_millis(2));
        }
        if !self.events_thread.is_finished() {
            agent_log!("the session banner event thread did not end within {SESSION_BANNER_LOWER_TIMEOUT:?}; it goes away with this process");
        } else if self.events_thread.join().is_err() {
            agent_log!("the session banner event thread panicked");
        }
    }

    #[cfg(test)]
    fn expected_rect(&self) -> DesktopPixelRect {
        session_banner_desktop_rect(self.layout.width, self.layout.height, self.primary)
    }

    /// 지금 제자리에 보이는가(감시가 "그대로 둔다"고 할 상태인가).
    #[cfg(test)]
    fn is_in_view(&self) -> bool {
        let expected = self.expected_rect();
        session_banner_watch_action(self.observe(expected), expected, 0).0 == SessionBannerWatchAction::Keep
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// 이름 목록에서 서버가 여는 첫 글꼴.
fn open_first_font(conn: &RustConnection, names: &[&str]) -> Result<u32, String> {
    let mut failures = Vec::new();
    for name in names {
        let font = conn.generate_id().map_err(|error| error.to_string())?;
        match conn.open_font(font, name.as_bytes()).map_err(ReplyError::from).and_then(|cookie| cookie.check()) {
            Ok(()) => return Ok(font),
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }
    Err(failures.join("; "))
}

fn x11_banner_observation(conn: &RustConnection, root: u32, window: u32, expected: DesktopPixelRect) -> Result<SessionBannerObservation, ReplyError> {
    let attributes = match conn.get_window_attributes(window)?.reply() {
        Ok(attributes) => attributes,
        // BadWindow — 누가 창을 없앴다.
        Err(ReplyError::X11Error(_)) => return Ok(SessionBannerObservation::WindowGone),
        Err(error) => return Err(error),
    };
    let geometry = conn.get_geometry(window)?.reply()?;
    let position = conn.translate_coordinates(window, root, 0, 0)?.reply()?;
    let rect = DesktopPixelRect { left: i32::from(position.dst_x), top: i32::from(position.dst_y), width: u32::from(geometry.width), height: u32::from(geometry.height) };
    let stacking = conn.query_tree(root)?.reply()?.children;
    let (topmost, center_hit_is_banner) = match stacking.iter().position(|child| *child == window) {
        // 루트 창의 자식이 아니다 — 누가 다른 창 밑으로 옮겼다(그 창에 잘려 보인다).
        None => (false, false),
        Some(index) => {
            // 쌓임 순서는 아래에서 위로다. 위에 있는 창들의 질의를 먼저 다 보내고 답을 모은다(왕복 한 번).
            let cookies = stacking[index + 1..].iter().map(|above| Ok((conn.get_window_attributes(*above)?, conn.get_geometry(*above)?))).collect::<Result<Vec<_>, ConnectionError>>()?;
            let mut visible_above = Vec::new();
            for (attributes_cookie, geometry_cookie) in cookies {
                // 그 사이에 사라진 창은 아무것도 덮지 않는다. 입력 전용 창은 그려지지 않는다.
                let (Ok(above), Ok(above_geometry)) = (attributes_cookie.reply(), geometry_cookie.reply()) else { continue };
                if above.map_state == MapState::VIEWABLE && above.class == WindowClass::INPUT_OUTPUT {
                    let border = u32::from(above_geometry.border_width) * 2;
                    visible_above.push(DesktopPixelRect {
                        left: i32::from(above_geometry.x),
                        top: i32::from(above_geometry.y),
                        width: u32::from(above_geometry.width) + border,
                        height: u32::from(above_geometry.height) + border,
                    });
                }
            }
            x11_banner_coverage(expected, &visible_above)
        }
    };
    Ok(SessionBannerObservation::Present { visible: attributes.map_state == MapState::VIEWABLE, rect, topmost, center_hit_is_banner })
}

fn run_session_banner_events(conn: &RustConnection, paint: &SessionBannerPaint, on_disconnect_clicked: &(dyn Fn() + Send + Sync)) {
    loop {
        let event = match conn.wait_for_event() {
            Ok(event) => event,
            Err(error) => {
                // 감시가 다음 틱에 창을 못 찾아 세션을 끝낸다.
                agent_log!("the session banner lost its X connection: {error}");
                return;
            }
        };
        match event {
            Event::Expose(exposed) if exposed.window == paint.window && exposed.count == 0 => {
                if let Err(error) = paint_session_banner(conn, paint) {
                    agent_log!("the session banner was not drawn: {error}");
                }
            }
            Event::ButtonRelease(released) if released.event == paint.window && released.detail == 1 => {
                if paint.layout.button.contains(i32::from(released.event_x), i32::from(released.event_y)) {
                    on_disconnect_clicked();
                }
            }
            Event::DestroyNotify(destroyed) if destroyed.window == paint.window => return,
            // 주 스레드가 확인하지 않고 보낸 복구 요청의 실패가 여기로 온다.
            Event::Error(error) => agent_log!("the session banner got an X error: {error:?}"),
            _ => {}
        }
    }
}

fn x11_rectangle(rect: &SessionBannerClientRect) -> Rectangle {
    Rectangle { x: rect.left as i16, y: rect.top as i16, width: (rect.right - rect.left).max(0) as u16, height: (rect.bottom - rect.top).max(0) as u16 }
}

fn paint_session_banner(conn: &RustConnection, paint: &SessionBannerPaint) -> Result<(), ConnectionError> {
    let layout = &paint.layout;
    let whole = Rectangle { x: 0, y: 0, width: layout.width as u16, height: layout.height as u16 };
    conn.change_gc(paint.fill_gc, &ChangeGCAux::new().foreground(paint.background_pixel))?;
    conn.poly_fill_rectangle(paint.window, paint.fill_gc, &[whole])?;
    conn.change_gc(paint.fill_gc, &ChangeGCAux::new().foreground(paint.foreground_pixel))?;
    conn.poly_fill_rectangle(paint.window, paint.fill_gc, &[x11_rectangle(&layout.button)])?;
    // 문구는 자기 자리 밖(버튼)으로 넘치지 않게 자른다. 화면보다 긴 문구는 잘린 채 끝난다(Windows 는 말줄임표를 붙인다).
    let draw = |runs: &[MeasuredRun], area: &SessionBannerClientRect, mut x: i32, foreground: u32, background: u32| -> Result<(), ConnectionError> {
        conn.set_clip_rectangles(ClipOrdering::UNSORTED, paint.text_gc, 0, 0, &[x11_rectangle(area)])?;
        for run in runs {
            conn.change_gc(paint.text_gc, &ChangeGCAux::new().font(run.font).foreground(foreground).background(background))?;
            conn.image_text16(paint.window, paint.text_gc, x as i16, paint.baseline, &run.glyphs)?;
            x += run.width;
        }
        Ok(())
    };
    draw(&paint.label, &layout.label, layout.label.left, paint.foreground_pixel, paint.background_pixel)?;
    let button_text_width: i32 = paint.button.iter().map(|run| run.width).sum();
    let button_text_left = layout.button.left + (layout.button.right - layout.button.left - button_text_width) / 2;
    draw(&paint.button, &layout.button, button_text_left, paint.background_pixel, paint.foreground_pixel)?;
    conn.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_stays_inside_the_work_area_so_the_gnome_top_bar_does_not_swallow_its_clicks() {
        let rect = |left, top, width, height| DesktopPixelRect { left, top, width, height };
        let monitor = rect(0, 0, 1920, 1080);
        // 이 실기 서버의 그놈: 왼쪽 독 48 · 위쪽 막대 27
        assert_eq!(session_banner_area_within_work_area(monitor, Some(rect(48, 27, 1872, 1053))), rect(48, 27, 1872, 1053));
        assert_eq!(session_banner_area_within_work_area(monitor, None), monitor);
        // 두 모니터에 걸친 작업 영역 — 주 모니터 몫만
        assert_eq!(session_banner_area_within_work_area(rect(1920, 0, 2560, 1440), Some(rect(0, 32, 4480, 1408))), rect(1920, 32, 2560, 1408));
        // 겹치지 않으면 모니터 그대로
        assert_eq!(session_banner_area_within_work_area(monitor, Some(rect(1920, 0, 1920, 1080))), monitor);
    }

    #[test]
    fn the_banner_language_follows_the_posix_locale_order() {
        use SessionBannerLanguage::{English, Korean};
        assert_eq!(x11_session_banner_language(None, None, Some("ko_KR.UTF-8")), Korean);
        assert_eq!(x11_session_banner_language(None, None, Some("en_US.UTF-8")), English);
        // LC_ALL 이 LANG 을 이긴다 · 빈 값은 없는 것과 같다
        assert_eq!(x11_session_banner_language(Some("C"), None, Some("ko_KR.UTF-8")), English);
        assert_eq!(x11_session_banner_language(Some(""), Some("ko_KR.UTF-8"), Some("en_US.UTF-8")), Korean);
        assert_eq!(x11_session_banner_language(None, None, None), English);
    }

    #[test]
    fn hangul_goes_to_the_korean_font_and_the_rest_to_the_latin_one() {
        let fonts = |text: &str, korean| banner_text_runs(text, korean).into_iter().map(|(font, glyphs)| (font, glyphs.len())).collect::<Vec<_>>();
        use BannerGlyphFont::{Korean, Latin};
        // "원격 접속 중 — desk · 제어": 한글 · 공백과 문장 부호(라틴 글꼴에 있다) · 영문이 번갈아 온다
        assert_eq!(
            fonts("원격 접속 중 — desk · 제어", true),
            [(Korean, 2), (Latin, 1), (Korean, 2), (Latin, 1), (Korean, 1), (Latin, 10), (Korean, 2)]
        );
        // 한국어 글꼴이 없으면 한 묶음
        assert_eq!(fonts("원격 접속 중", false), [(Latin, 7)]);
        // 2바이트 글자: 'A' = 00 41, '가' = AC 00. 평면 밖 글자는 '?'
        let glyphs = |text| banner_text_runs(text, true).into_iter().flat_map(|(_, glyphs)| glyphs).map(|glyph| (glyph.byte1, glyph.byte2)).collect::<Vec<_>>();
        assert_eq!(glyphs("A가\u{1F600}"), [(0x00, 0x41), (0xac, 0x00), (0x00, b'?')]);
        // 한 번에 그릴 수 있는 글자 수에서 묶음을 나눈다
        assert_eq!(fonts(&"a".repeat(300), true), [(Latin, 255), (Latin, 45)]);
    }

    #[test]
    fn windows_stacked_above_the_banner_count_only_where_they_overlap_it() {
        let banner = DesktopPixelRect { left: 764, top: 0, width: 392, height: 36 };
        assert_eq!(x11_banner_coverage(banner, &[]), (true, true));
        // 다른 모니터의 창 · 배너 아래쪽에 붙은 창(겹치지 않는다)
        assert_eq!(x11_banner_coverage(banner, &[DesktopPixelRect { left: 1920, top: 0, width: 800, height: 600 }, DesktopPixelRect { left: 0, top: 36, width: 1920, height: 1044 }]), (true, true));
        // 모서리만 덮는 알림 창 — 맨 위는 아니지만 가운데는 보인다(감시가 맨 위로 되돌린다)
        assert_eq!(x11_banner_coverage(banner, &[DesktopPixelRect { left: 1100, top: 0, width: 300, height: 100 }]), (false, true));
        // 화면 전체를 덮는 창
        assert_eq!(x11_banner_coverage(banner, &[DesktopPixelRect { left: 0, top: 0, width: 1920, height: 1080 }]), (false, false));
    }
}

/// 실제 X 서버에 배너를 띄우는 시험 — 이 테스트의 Xvfb 에서는 기본으로 돌고, 지금 쓰는 화면에서는 사용자가 허락했을 때만 돈다.
#[cfg(test)]
mod x_server_tests {
    use super::*;
    use crate::displays_x11::{enumerate_x11_monitors, X11DisplayConnection};
    use crate::inject_x11::X11InputInjector;
    use gpv_remote_core::wire::RemoteInputEvent;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 다른 클라이언트의 요청이 처리될 때까지 기다린다(왕복 하나).
    fn sync(conn: &RustConnection) {
        conn.get_input_focus().unwrap().reply().unwrap();
    }

    fn the_session_banner_stays_in_view_and_only_its_button_disconnects(display_name: &str) {
        let x = Arc::new(X11DisplayConnection::open(display_name).unwrap());
        let primary = enumerate_x11_monitors(&x).into_iter().find(|monitor| monitor.primary).expect("no primary monitor").root_rect;
        let clicks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&clicks);
        let started = Instant::now();
        let mut banner = SessionBannerX11::raise(display_name, primary, "M1d 자동 시험", RemotePermission::Control, Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }))
        .unwrap();
        let rect = banner.expected_rect();
        println!("  banner raised in {:?}: {}x{} at ({}, {}) on a primary monitor {primary:?}", started.elapsed(), rect.width, rect.height, rect.left, rect.top);
        // 자리 = 주 모니터 ∩ 작업 영역의 위쪽 가운데(그놈의 위쪽 막대 아래)
        let area = banner.primary;
        println!("  banner area (monitor ∩ work area): {area:?}");
        assert!(area.left >= primary.left && area.top >= primary.top && area.width <= primary.width && area.height <= primary.height, "the banner area {area:?} is outside the monitor {primary:?}");
        assert_eq!(rect.top, area.top);
        assert!(((rect.left - area.left) * 2 + rect.width as i32 - area.width as i32).abs() <= 1, "the banner is not centered: {rect:?} on {area:?}");
        assert!(banner.is_in_view(), "the banner is covered or out of place right after it came up");
        assert!(!banner.watch(Some(primary)));

        if let (Some(png), Some(ffmpeg)) = (std::env::var_os("GPV_REMOTE_TEST_BANNER_PNG"), std::env::var_os("GPV_REMOTE_TEST_FFMPEG")) {
            // 글꼴 · 색을 사람이 눈으로 보려고 남기는 한 장(배너 자리만).
            let saved = std::process::Command::new(ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "x11grab", "-video_size", &format!("{}x{}", rect.width, rect.height), "-i", &format!("{display_name}+{},{}", rect.left, rect.top), "-frames:v", "1"])
                .arg(&png)
                .status()
                .unwrap();
            assert!(saved.success(), "the banner screenshot was not saved");
        }

        let (other, screen_num) = RustConnection::connect(Some(display_name)).unwrap();
        let other_root = other.setup().roots[screen_num].root;
        let window = banner.window;
        let cover = other.generate_id().unwrap();
        let disturbances: [(&str, &dyn Fn()); 3] = [
            ("unmapped", &|| drop(other.unmap_window(window).unwrap())),
            ("moved", &|| drop(other.configure_window(window, &ConfigureWindowAux::new().x(0).y(300)).unwrap())),
            ("covered", &|| {
                let attributes = CreateWindowAux::new().override_redirect(1).background_pixel(0);
                other.create_window(0, cover, other_root, rect.left as i16, rect.top as i16, rect.width as u16, rect.height as u16, 0, WindowClass::INPUT_OUTPUT, 0, &attributes).unwrap();
                other.map_window(cover).unwrap();
            }),
        ];
        for (what, disturb) in disturbances {
            disturb();
            sync(&other);
            assert!(!banner.is_in_view(), "the banner still counts as in view after being {what}");
            // 한 번 어긋난 것으로는 세션을 끊지 않는다 — 되돌린다
            assert!(!banner.watch(Some(primary)), "the session ended when the banner was {what} once");
            let restoring = Instant::now();
            while !banner.is_in_view() {
                assert!(restoring.elapsed() < Duration::from_secs(1), "the banner did not come back after being {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
            println!("  banner {what}: back in view {:?} after the watch", restoring.elapsed());
        }
        other.destroy_window(cover).unwrap();
        sync(&other);

        // 클릭은 XTEST 로 — 문구 위는 아무 일도 없고 [끊기] 위만 끊는다. 포인터는 제자리로 돌린다.
        let pointer_before = other.query_pointer(other_root).unwrap().reply().unwrap();
        let mut injector = X11InputInjector::sending_to(Arc::clone(&x));
        injector.aim_pointer_at(Some(primary));
        let normalized = |pixel: i32, extent: u32| ((i64::from(pixel) * 65535 + i64::from(extent - 1) / 2) / i64::from(extent - 1)) as u16;
        let mut click_at = |(client_x, client_y): (i32, i32)| {
            let (on_monitor_x, on_monitor_y) = (rect.left - primary.left + client_x, rect.top - primary.top + client_y);
            injector.inject(&[
                RemoteInputEvent::Move { x: normalized(on_monitor_x, primary.width), y: normalized(on_monitor_y, primary.height) },
                RemoteInputEvent::Button { n: 0, down: true },
                RemoteInputEvent::Button { n: 0, down: false },
            ]);
        };
        click_at(banner.layout.label.center());
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(clicks.load(Ordering::SeqCst), 0, "a click on the label asked to disconnect");
        click_at(banner.layout.button.center());
        let clicked = Instant::now();
        let under = other.query_pointer(other_root).unwrap().reply().unwrap();
        println!("  after the click: pointer at ({}, {}) over child {:#x} · banner window {:#x} at {:?} · button {:?}", under.root_x, under.root_y, under.child, window, rect, banner.layout.button);
        while clicks.load(Ordering::SeqCst) == 0 {
            assert!(clicked.elapsed() < Duration::from_secs(1), "a click on the disconnect button did not reach the session");
            std::thread::sleep(Duration::from_millis(5));
        }
        other.warp_pointer(0u32, other_root, 0, 0, 0, 0, pointer_before.root_x, pointer_before.root_y).unwrap();
        sync(&other);
        println!("  the disconnect button answered {:?} after the click", clicked.elapsed());
        assert!(banner.is_in_view(), "the banner left its place after the clicks");

        // 내리면 창이 없어진다
        banner.lower();
        sync(&other);
        assert!(other.get_window_attributes(window).unwrap().reply().is_err(), "the banner window is still there after lowering it");

        // 누가 배너를 없애면 다음 감시가 세션을 끊는다
        let mut banner = SessionBannerX11::raise(display_name, primary, "desk", RemotePermission::View, Arc::new(|| {})).unwrap();
        other.destroy_window(banner.window).unwrap();
        sync(&other);
        assert!(banner.watch(Some(primary)), "a destroyed banner did not end the session");
        banner.lower();
    }

    #[test]
    fn the_session_banner_on_a_virtual_x_server_stays_in_view_and_only_its_button_disconnects() {
        let Some(xvfb) = crate::desktop_x11::XvfbForTest::start("the_session_banner_on_a_virtual_x_server_stays_in_view_and_only_its_button_disconnects", 1280, 720) else { return };
        the_session_banner_stays_in_view_and_only_its_button_disconnects(&xvfb.display_name);
    }

    /// 지금 쓰는 X 화면에 배너를 띄우고 XTEST 로 클릭한다 — **사용자가 허락했을 때만**:
    /// `DISPLAY=:0 XAUTHORITY=/run/user/1000/gdm/Xauthority cargo test -p gpv-remote-agent -- --ignored --nocapture the_real_session_banner_on_x11`
    #[test]
    #[ignore = "shows a window and injects real clicks — run only with the user's go-ahead"]
    fn the_real_session_banner_on_x11_stays_in_view_and_only_its_button_disconnects() {
        the_session_banner_stays_in_view_and_only_its_button_disconnects(&std::env::var("DISPLAY").expect("set DISPLAY (and XAUTHORITY) to the X display to show the banner on"));
    }
}
