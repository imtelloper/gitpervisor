//! Wayland 세션의 화면 · 입력 통로: xdg-desktop-portal 의 RemoteDesktop + ScreenCast 한 세션(설계서 §6 · §7 의 Wayland 행).
//!
//! Wayland 에는 X11 의 XTEST · 루트 창 긁기 같은 "아무 클라이언트나 쓰는" 길이 없다 — 컴포지터(GNOME 의 mutter)가 포털을 거쳐
//! 사용자의 동의를 받은 세션에만 화면(PipeWire 스트림)과 입력을 연다. 호출 순서 · 옵션 · 응답 모양은 시험 VM 에서 잰 것이다
//! (Ubuntu 24.04 · GNOME 46 · xdg-desktop-portal 1.18 — `ub-wl-spike.py`).
//!
//! D-Bus 는 zbus 의 블로킹 API 로만 부른다. 세션은 그 D-Bus 연결에 묶인다 — 연결이 닫히면 포털이 세션을 닫는다(도우미가 죽어도
//! GNOME 의 "공유 중" 표시가 남지 않는다). 토큰 값 · 세션 경로는 로그에 찍지 않는다(길이만 — §11.6).

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{self, ObjectPath, OwnedObjectPath, OwnedValue, Value};

const PORTAL_DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PORTAL_OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE_DESKTOP_INTERFACE: &str = "org.freedesktop.portal.RemoteDesktop";
const SCREEN_CAST_INTERFACE: &str = "org.freedesktop.portal.ScreenCast";
const REQUEST_INTERFACE: &str = "org.freedesktop.portal.Request";
const SESSION_INTERFACE: &str = "org.freedesktop.portal.Session";
/// 세션 동안 화면이 꺼지거나 잠기지 않게 하는 요청 — 포털 연결로 부르므로 연결이 닫히면 컴포지터 쪽에서도 풀린다.
const SCREEN_SAVER_DESTINATION: &str = "org.freedesktop.ScreenSaver";
const SCREEN_SAVER_OBJECT_PATH: &str = "/org/freedesktop/ScreenSaver";
const SCREEN_SAVER_INTERFACE: &str = "org.freedesktop.ScreenSaver";

/// `SelectDevices.types` · `Start` 응답의 `devices` 비트.
pub(crate) const PORTAL_DEVICE_KEYBOARD: u32 = 1;
pub(crate) const PORTAL_DEVICE_POINTER: u32 = 2;
/// `SelectSources.types` 의 모니터.
const PORTAL_SOURCE_MONITOR: u32 = 1;
/// `SelectSources.cursor_mode` 의 "그림에 포함" — 뷰어가 커서를 따로 그리지 않는다(X11 원본이 커서를 섞는 것과 같다).
const PORTAL_CURSOR_EMBEDDED: u32 = 2;
/// `SelectDevices.persist_mode` 의 "명시적으로 끊을 때까지" — 복원 토큰을 받는다.
const PORTAL_PERSIST_UNTIL_REVOKED: u32 = 2;
/// Request 의 `Response` 코드: 0 = 성공, 1 = 사용자가 취소, 그 밖 = 다른 이유로 끝남.
const PORTAL_RESPONSE_CANCELLED: u32 = 1;

/// 복원 토큰 파일 — `$XDG_STATE_HOME` 아래(없으면 `$HOME/.local/state`).
const PORTAL_TOKEN_DIR: &str = "gitpervisor";
const PORTAL_TOKEN_FILE: &str = "remote-desktop-portal-token";

/// 포털 세션 열기가 끝난 모양.
#[derive(Debug)]
pub(crate) enum PortalOpenFailure {
    /// 호스트 앞의 사용자가 동의 창에서 취소했다.
    Cancelled,
    /// 그 밖(포털 · 인터페이스가 없는 데스크톱 · D-Bus 오류 · 받은 스트림이 쓸 수 없음).
    Failed(String),
}

impl From<zbus::Error> for PortalOpenFailure {
    fn from(error: zbus::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

impl From<zvariant::Error> for PortalOpenFailure {
    fn from(error: zvariant::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// 동의 창에서 고른 모니터 하나의 PipeWire 스트림.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PortalStream {
    pub(crate) node: u32,
    /// 스트림의 `size` — 논리 좌표다(입력 좌표도 이 크기 기준).
    pub(crate) size: (u32, u32),
    /// 원점(`position` (0,0))에 놓인 모니터, 그런 것이 없으면 첫 스트림. 포털은 주 모니터를 따로 알려 주지 않는다.
    pub(crate) primary: bool,
}

impl crate::display_layout::LayoutDisplayOutput for PortalStream {
    fn is_primary(&self) -> bool {
        self.primary
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn is_same_display(&self, other: &Self) -> bool {
        self.node == other.node
    }

    fn has_same_capture_source(&self, other: &Self) -> bool {
        self == other
    }
}

/// `Start` 가 허락한 것.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PortalStartGrant {
    pub(crate) devices: u32,
    /// `Start` 가 준 순서 그대로 — 그 자리가 디스플레이 번호다.
    pub(crate) streams: Vec<PortalStream>,
}

pub(crate) struct PortalRemoteDesktopSession {
    connection: Connection,
    remote_desktop: Proxy<'static>,
    screen_cast: Proxy<'static>,
    session: OwnedObjectPath,
    pub(crate) streams: Vec<PortalStream>,
    pub(crate) devices: u32,
    /// 포털이 세션을 닫았다(GNOME 상단 표시줄의 공유 중지 · 포털 종료 · 버스 끊김).
    closed: Arc<AtomicBool>,
    closing: AtomicBool,
}

/// handle_token 은 프로세스 안에서 겹치지 않으면 된다(Request 경로가 보낸이 이름별이다).
static NEXT_PORTAL_TOKEN: AtomicU32 = AtomicU32::new(0);

fn next_portal_token(kind: &str) -> String {
    format!("gpv{kind}{}_{}", std::process::id(), NEXT_PORTAL_TOKEN.fetch_add(1, Ordering::Relaxed))
}

/// 응답이 올 Request 객체의 경로 — 포털 문서의 규칙(보낸이 이름에서 ':' 를 떼고 '.' 를 '_' 로). 호출 **전에** 이 경로의 신호를
/// 구독해야 한다: 토큰으로 창 없이 열릴 때 응답은 호출이 돌아오기도 전에(0.06초) 온다.
pub(crate) fn portal_request_path(unique_name: &str, handle_token: &str) -> String {
    format!("/org/freedesktop/portal/desktop/request/{}/{handle_token}", unique_name.trim_start_matches(':').replace('.', "_"))
}

/// a{sv} 의 값은 변형(v)으로 한 겹 싸여 올 수 있다.
fn unwrap_portal_variant<'v>(value: &'v Value<'v>) -> &'v Value<'v> {
    match value {
        Value::Value(inner) => unwrap_portal_variant(inner),
        other => other,
    }
}

fn portal_result<'r>(results: &'r HashMap<String, OwnedValue>, key: &str) -> Option<&'r Value<'r>> {
    results.get(key).map(|value| unwrap_portal_variant(value))
}

/// `Start` 응답에서 복원 토큰만(다른 해석보다 먼저 저장하려고 따로 꺼낸다).
pub(crate) fn portal_restore_token(results: &HashMap<String, OwnedValue>) -> Option<String> {
    match portal_result(results, "restore_token")? {
        Value::Str(token) if !token.is_empty() => Some(token.as_str().to_string()),
        _ => None,
    }
}

/// 스트림 속성(a{sv})에서 (ii) 하나 — `size` · `position`.
fn portal_stream_pair(properties: &zvariant::Dict<'_, '_>, name: &str) -> Option<Result<(i32, i32), ()>> {
    let value = properties.iter().find_map(|(key, value)| matches!(unwrap_portal_variant(key), Value::Str(key) if key.as_str() == name).then(|| unwrap_portal_variant(value)))?;
    let Value::Structure(pair) = value else { return Some(Err(())) };
    match pair.fields() {
        [first, second] => match (unwrap_portal_variant(first), unwrap_portal_variant(second)) {
            (Value::I32(first), Value::I32(second)) => Some(Ok((*first, *second))),
            _ => Some(Err(())),
        },
        _ => Some(Err(())),
    }
}

/// (node, 크기, 원점에 놓였는가).
fn parse_portal_stream(stream: &Value<'_>) -> Result<(u32, (u32, u32), bool), String> {
    let Value::Structure(stream) = unwrap_portal_variant(stream) else { return Err("a portal stream is not a (node, properties) pair".to_string()) };
    let [node, properties] = stream.fields() else { return Err("a portal stream is not a (node, properties) pair".to_string()) };
    let (Value::U32(node), Value::Dict(properties)) = (unwrap_portal_variant(node), unwrap_portal_variant(properties)) else {
        return Err("a portal stream is not a (node, properties) pair".to_string());
    };
    let (width, height) = match portal_stream_pair(properties, "size") {
        None => return Err(format!("portal stream {node} has no size")),
        Some(Err(())) => return Err(format!("portal stream {node} has a size that is not (width, height)")),
        Some(Ok(size)) => size,
    };
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else { return Err(format!("portal stream {node} has a negative size")) };
    if width == 0 || height == 0 {
        return Err(format!("portal stream {node} is {width}x{height}"));
    }
    // 위치는 모니터 소스에만 온다 — 없거나 모양이 틀리면 주 모니터 판정에서만 빠진다.
    let at_origin = matches!(portal_stream_pair(properties, "position"), Some(Ok((0, 0))));
    Ok((*node, (width, height), at_origin))
}

/// `Start` 응답 해석. 스트림은 동의 창에서 고른 모니터마다 하나다(`multiple=true`) — 하나라도 쓸 수 없으면 세션을 받지 않는다.
pub(crate) fn parse_portal_start_results(results: &HashMap<String, OwnedValue>) -> Result<PortalStartGrant, String> {
    // 동의 창의 "Allow Remote Interaction" 스위치는 기본 꺼짐이다 — 없거나 0 이면 입력 없이 화면만 허락된 것이다.
    let devices = match portal_result(results, "devices") {
        Some(Value::U32(devices)) => *devices,
        _ => 0,
    };
    let Some(Value::Array(streams)) = portal_result(results, "streams") else { return Err("the portal granted no screen stream".to_string()) };
    let parsed = streams.iter().map(parse_portal_stream).collect::<Result<Vec<_>, _>>()?;
    if parsed.is_empty() {
        return Err("the portal granted no screen stream".to_string());
    }
    let primary = parsed.iter().position(|&(_, _, at_origin)| at_origin).unwrap_or(0);
    let streams = parsed.into_iter().enumerate().map(|(index, (node, size, _))| PortalStream { node, size, primary: index == primary }).collect();
    Ok(PortalStartGrant { devices, streams })
}

/// 복원 토큰 파일의 경로. `XDG_STATE_HOME` 은 절대 경로일 때만 쓴다(XDG 규칙 — 상대 경로는 무시한다).
pub(crate) fn portal_restore_token_path(xdg_state_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let state_home = match xdg_state_home.filter(|dir| Path::new(dir).is_absolute()) {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(home.filter(|dir| !dir.is_empty())?).join(".local/state"),
    };
    Some(state_home.join(PORTAL_TOKEN_DIR).join(PORTAL_TOKEN_FILE))
}

fn this_users_restore_token_path() -> Option<PathBuf> {
    let env = |name: &str| std::env::var(name).ok();
    portal_restore_token_path(env("XDG_STATE_HOME").as_deref(), env("HOME").as_deref())
}

/// 저장된 복원 토큰. 파일이 없는 것은 첫 접속이라 조용히 None 이다.
pub(crate) fn read_portal_restore_token() -> Option<String> {
    let Some(path) = this_users_restore_token_path() else {
        agent_log!("the portal restore token is not read: neither XDG_STATE_HOME nor HOME is set");
        return None;
    };
    match std::fs::read_to_string(&path) {
        Ok(token) => Some(token.trim().to_string()).filter(|token| !token.is_empty()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            agent_log!("the portal restore token {} could not be read, so the consent dialog shows again: {error}", path.display());
            None
        }
    }
}

/// 토큰을 쓰거나(Some) 지운다(None). 폴더 0700 · 파일 0600 — 토큰이 있으면 같은 사용자의 다른 프로그램도 창 없이 화면을 연다.
pub(crate) fn store_portal_restore_token(token: Option<&str>) {
    let Some(path) = this_users_restore_token_path() else {
        agent_log!("the portal restore token is not stored: neither XDG_STATE_HOME nor HOME is set");
        return;
    };
    let stored = match token {
        Some(token) => write_private_file(&path, token.as_bytes()),
        None => match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    };
    if let Err(error) = stored {
        agent_log!("the portal restore token {} was not {}: {error}", path.display(), if token.is_some() { "stored" } else { "removed" });
    }
}

fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let dir = path.parent().ok_or_else(|| std::io::Error::other("the token path has no folder"))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // 이미 있던 폴더 · 파일은 mode 가 걸리지 않는다 — 넓게 열려 있으면 좁힌다.
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)
}

fn portal_options<'v>(entries: impl IntoIterator<Item = (&'static str, Value<'v>)>) -> HashMap<&'static str, Value<'v>> {
    entries.into_iter().collect()
}

fn no_portal_options() -> HashMap<&'static str, Value<'static>> {
    HashMap::new()
}

/// 지금 응답을 기다리는 Request 의 경로 — 동의 창이 떠 있는 동안에는 `Start` 의 것이다. 열기는 프로세스에 한 번에 하나뿐이라 자리도 하나다.
static PENDING_PORTAL_REQUEST: Mutex<Option<String>> = Mutex::new(None);

/// 응답을 기다리는 요청을 거둔다(`Request.Close` — 포털이 그 창을 닫는다). 버려진 열기가 연결을 끊기 **전에** 부른다: 창이 떠 있는 채
/// 연결만 끊으면 xdg-desktop-portal-gnome 이 한 번 죽었다(실기 2026-12-09, Ubuntu 24.04 — 화면이 꺼진 상태 · 재현은 안 됨).
pub(crate) fn withdraw_pending_portal_request(connection: &Connection) {
    let Some(request_path) = PENDING_PORTAL_REQUEST.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let closed = Proxy::new(connection, PORTAL_DESTINATION, request_path, REQUEST_INTERFACE).and_then(|proxy| proxy.call::<_, _, ()>("Close", &()));
    if let Err(error) = closed {
        agent_log!("the pending portal request could not be withdrawn (closing the connection withdraws it): {error}");
    }
}

/// 포털 요청 하나: 그 Request 의 `Response` 를 먼저 구독하고, `call` 로 메서드를 부른 뒤 응답을 기다린다.
fn await_portal_request(connection: &Connection, handle_token: &str, call: impl FnOnce() -> zbus::Result<OwnedObjectPath>) -> Result<HashMap<String, OwnedValue>, PortalOpenFailure> {
    let unique_name = connection.unique_name().ok_or_else(|| PortalOpenFailure::Failed("the session bus gave this connection no name".to_string()))?;
    let request_path = portal_request_path(unique_name.as_str(), handle_token);
    let request = Proxy::new(connection, PORTAL_DESTINATION, request_path.clone(), REQUEST_INTERFACE)?;
    let mut responses = request.receive_signal("Response")?;
    let returned = call()?;
    if returned.as_str() != request_path {
        // 0.9 이전 포털의 모양 — 그러면 응답이 다른 경로로 와서 여기서 기다리는 것은 오지 않는다(부르는 쪽의 기한이 끝낸다).
        agent_log!("the portal answers on a request path other than the documented one; this request may never finish");
    }
    *PENDING_PORTAL_REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(request_path);
    let response = responses.next();
    *PENDING_PORTAL_REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let response = response.ok_or_else(|| PortalOpenFailure::Failed("the session bus connection closed before the portal answered".to_string()))?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = response.body().deserialize()?;
    match code {
        0 => Ok(results),
        PORTAL_RESPONSE_CANCELLED => Err(PortalOpenFailure::Cancelled),
        other => Err(PortalOpenFailure::Failed(format!("the portal ended the request (response {other})"))),
    }
}

impl PortalRemoteDesktopSession {
    /// 세션을 열고 화면 · 입력을 허락받는다. 블로킹이다 — 처음에는 호스트 화면에 GNOME 동의 창이 뜨고 사용자가 누를 때까지
    /// 돌아오지 않는다(부르는 쪽이 스레드 + 기한으로 감싼다). 연결은 부르는 쪽이 만들어 사본을 쥔다 — 기다림을 버릴 때 그 사본을
    /// 닫으면 이 호출이 끝나고 동의 창이 내려간다. 새 복원 토큰은 받자마자 파일에 쓰고 돌려준다.
    pub(crate) fn open(connection: Connection, restore_token: Option<String>) -> Result<(Self, Option<String>), PortalOpenFailure> {
        let remote_desktop = Proxy::new(&connection, PORTAL_DESTINATION, PORTAL_OBJECT_PATH, REMOTE_DESKTOP_INTERFACE)?;
        let screen_cast = Proxy::new(&connection, PORTAL_DESTINATION, PORTAL_OBJECT_PATH, SCREEN_CAST_INTERFACE)?;

        let token = next_portal_token("create");
        let session_token = next_portal_token("session");
        let created = await_portal_request(&connection, &token, || {
            let options = portal_options([("handle_token", Value::from(token.as_str())), ("session_handle_token", Value::from(session_token.as_str()))]);
            remote_desktop.call("CreateSession", &(options,))
        })?;
        let session = match portal_result(&created, "session_handle") {
            // 문서는 o 라고 하지만 1.18 은 s 로 보낸다(실측).
            Some(Value::Str(path)) => OwnedObjectPath::try_from(path.as_str().to_string())?,
            Some(Value::ObjectPath(path)) => OwnedObjectPath::from(path.clone()),
            _ => return Err(PortalOpenFailure::Failed("CreateSession answered without a session handle".to_string())),
        };
        // 여기부터 실패하면 세션을 닫는다 — 열린 채 남으면 포털 쪽 세션이 이 연결이 닫힐 때까지 산다.
        let opened = Self::select_and_start(&connection, &remote_desktop, &screen_cast, &session, restore_token);
        let (grant, new_token) = match opened {
            Ok(opened) => opened,
            Err(failure) => {
                close_portal_session(&connection, &session);
                return Err(failure);
            }
        };
        let closed = Arc::new(AtomicBool::new(false));
        if let Err(error) = watch_portal_session_closed(&connection, &session, Arc::clone(&closed)) {
            close_portal_session(&connection, &session);
            return Err(PortalOpenFailure::Failed(format!("the portal session's Closed signal could not be watched: {error}")));
        }
        let PortalStartGrant { devices, streams } = grant;
        Ok((Self { connection, remote_desktop, screen_cast, session, streams, devices, closed, closing: AtomicBool::new(false) }, new_token))
    }

    fn select_and_start(connection: &Connection, remote_desktop: &Proxy<'static>, screen_cast: &Proxy<'static>, session: &OwnedObjectPath, restore_token: Option<String>) -> Result<(PortalStartGrant, Option<String>), PortalOpenFailure> {
        let token = next_portal_token("devices");
        await_portal_request(connection, &token, || {
            let mut options = portal_options([
                ("handle_token", Value::from(token.as_str())),
                ("types", Value::U32(PORTAL_DEVICE_KEYBOARD | PORTAL_DEVICE_POINTER)),
                ("persist_mode", Value::U32(PORTAL_PERSIST_UNTIL_REVOKED)),
            ]);
            if let Some(restore_token) = &restore_token {
                options.insert("restore_token", Value::from(restore_token.as_str()));
            }
            remote_desktop.call("SelectDevices", &(session, options))
        })?;
        let token = next_portal_token("sources");
        await_portal_request(connection, &token, || {
            let options = portal_options([
                ("handle_token", Value::from(token.as_str())),
                ("types", Value::U32(PORTAL_SOURCE_MONITOR)),
                ("multiple", Value::Bool(true)),
                ("cursor_mode", Value::U32(PORTAL_CURSOR_EMBEDDED)),
            ]);
            screen_cast.call("SelectSources", &(session, options))
        })?;
        let token = next_portal_token("start");
        let started = await_portal_request(connection, &token, || {
            let options = portal_options([("handle_token", Value::from(token.as_str()))]);
            remote_desktop.call("Start", &(session, "", options))
        })?;
        // 토큰은 1회용이다 — 다른 해석보다 먼저 저장한다(여기서 잃으면 다음 접속에 동의 창이 다시 뜬다). 없으면 옛 것은 이미 썼으니 지운다.
        let new_token = portal_restore_token(&started);
        store_portal_restore_token(new_token.as_deref());
        let grant = parse_portal_start_results(&started).map_err(PortalOpenFailure::Failed)?;
        Ok((grant, new_token))
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// 캡쳐 자식(gst)에 줄 PipeWire 연결. 한 세션에서 여러 번 열 수 있다(매번 새 fd — 실측).
    pub(crate) fn open_pipewire_remote(&self) -> Result<OwnedFd, String> {
        let fd: zvariant::OwnedFd = self.screen_cast.call("OpenPipeWireRemote", &(&self.session, no_portal_options())).map_err(|error| format!("OpenPipeWireRemote failed: {error}"))?;
        Ok(OwnedFd::from(fd))
    }

    /// 입력은 왕복을 기다리지 않는다(초당 수백 건). 실패는 부르는 쪽이 세어 로그에 남긴다.
    fn notify(&self, method: &'static str, body: &(impl zbus::export::serde::Serialize + zvariant::DynamicType)) -> Result<(), String> {
        self.remote_desktop.call_noreply(method, body).map_err(|error| format!("{method} failed: {error}"))
    }

    /// 좌표는 그 스트림(`stream` = node)의 `size` 기준이다.
    pub(crate) fn notify_pointer_motion_absolute(&self, stream: u32, x: f64, y: f64) -> Result<(), String> {
        self.notify("NotifyPointerMotionAbsolute", &(&self.session, no_portal_options(), stream, x, y))
    }

    pub(crate) fn notify_pointer_button(&self, evdev_button: i32, pressed: bool) -> Result<(), String> {
        self.notify("NotifyPointerButton", &(&self.session, no_portal_options(), evdev_button, u32::from(pressed)))
    }

    pub(crate) fn notify_pointer_axis_discrete(&self, axis: u32, steps: i32) -> Result<(), String> {
        self.notify("NotifyPointerAxisDiscrete", &(&self.session, no_portal_options(), axis, steps))
    }

    pub(crate) fn notify_keyboard_keycode(&self, evdev_keycode: i32, pressed: bool) -> Result<(), String> {
        self.notify("NotifyKeyboardKeycode", &(&self.session, no_portal_options(), evdev_keycode, u32::from(pressed)))
    }

    pub(crate) fn notify_keyboard_keysym(&self, keysym: i32, pressed: bool) -> Result<(), String> {
        self.notify("NotifyKeyboardKeysym", &(&self.session, no_portal_options(), keysym, u32::from(pressed)))
    }

    /// 화면이 꺼지거나 잠기지 않게 한다. 돌려주는 쿠키로 `uninhibit_screen_saver` 를 부른다.
    pub(crate) fn inhibit_screen_saver(&self) -> Result<u32, String> {
        let proxy = Proxy::new(&self.connection, SCREEN_SAVER_DESTINATION, SCREEN_SAVER_OBJECT_PATH, SCREEN_SAVER_INTERFACE).map_err(|error| error.to_string())?;
        proxy.call("Inhibit", &("Gitpervisor", "A remote desktop session is viewing this screen")).map_err(|error| format!("Inhibit failed: {error}"))
    }

    pub(crate) fn uninhibit_screen_saver(&self, cookie: u32) -> Result<(), String> {
        let proxy = Proxy::new(&self.connection, SCREEN_SAVER_DESTINATION, SCREEN_SAVER_OBJECT_PATH, SCREEN_SAVER_INTERFACE).map_err(|error| error.to_string())?;
        proxy.call::<_, _, ()>("UnInhibit", &(cookie,)).map_err(|error| format!("UnInhibit failed: {error}"))
    }

    /// 세션을 닫는다(GNOME 의 공유 표시가 내려간다). 두 번째부터는 아무것도 하지 않는다.
    pub(crate) fn close(&self) {
        if self.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        close_portal_session(&self.connection, &self.session);
        // 연결을 닫아야 Closed 를 기다리는 스레드가 끝난다(그 스레드가 연결의 사본을 쥐고 있어 drop 만으로는 닫히지 않는다).
        if let Err(error) = self.connection.clone().close() {
            agent_log!("the session bus connection of the portal session could not be closed: {error}");
        }
    }
}

impl Drop for PortalRemoteDesktopSession {
    // 세션 정리를 거치지 않고 놓인 경우(동의를 기다리다 기한을 넘긴 뒤에 열린 세션 등) — 열린 채 남기지 않는다.
    fn drop(&mut self) {
        self.close();
    }
}

fn close_portal_session(connection: &Connection, session: &ObjectPath<'_>) {
    let closed = Proxy::new(connection, PORTAL_DESTINATION, session.to_owned(), SESSION_INTERFACE).and_then(|proxy| proxy.call::<_, _, ()>("Close", &()));
    match closed {
        Ok(()) => {}
        // 포털이 먼저 닫은 세션(동의 창 취소 · 상단 표시줄의 공유 중지)은 객체가 이미 없다 — 닫힌 것이다. 그 오류 글에는 세션 경로가
        // 실려 있어 로그로 옮기지 않는다(실기 2026-12-09: 두 경로 모두 이 오류가 났다).
        Err(zbus::Error::MethodError(name, _, _)) if matches!(name.as_str(), "org.freedesktop.DBus.Error.UnknownMethod" | "org.freedesktop.DBus.Error.UnknownObject") => {}
        // 연결이 이미 끊겼다 — 버려진 열기(동의 창 무응답 · 대기 중 뷰어 이탈)가 연결을 닫았고, 포털은 그 순간 세션을 닫는다.
        Err(zbus::Error::InputOutput(_)) => {}
        Err(error) => agent_log!("the portal session could not be closed (the portal closes it when this connection ends): {error}"),
    }
}

/// 세션의 `Closed` 신호를 듣는 스레드 하나 — 신호가 오거나 연결이 끝나면 `closed` 를 세운다.
fn watch_portal_session_closed(connection: &Connection, session: &ObjectPath<'_>, closed: Arc<AtomicBool>) -> Result<(), String> {
    let proxy = Proxy::new(connection, PORTAL_DESTINATION, session.to_owned(), SESSION_INTERFACE).map_err(|error| error.to_string())?;
    let mut signals = proxy.receive_signal("Closed").map_err(|error| error.to_string())?;
    std::thread::Builder::new()
        .name("gpv-portal-closed".into())
        .spawn(move || {
            // 신호든 연결 끝이든 이 세션으로는 더 할 수 있는 것이 없다.
            let _ = signals.next();
            closed.store(true, Ordering::SeqCst);
        })
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_path_follows_the_senders_unique_name() {
        assert_eq!(portal_request_path(":1.117", "gpvstart7"), "/org/freedesktop/portal/desktop/request/1_117/gpvstart7");
        assert_eq!(portal_request_path(":1.2.3", "t"), "/org/freedesktop/portal/desktop/request/1_2_3/t");
        // 같은 프로세스의 토큰은 겹치지 않고 경로 한 칸에 들어가는 글자만 쓴다
        let (first, second) = (next_portal_token("start"), next_portal_token("start"));
        assert_ne!(first, second);
        assert!(first.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'), "{first}");
    }

    #[test]
    fn the_token_file_lives_under_xdg_state_home_or_home() {
        let path = |state: Option<&str>, home: Option<&str>| portal_restore_token_path(state, home).map(|path| path.display().to_string());
        assert_eq!(path(Some("/var/state"), Some("/home/u")).as_deref(), Some("/var/state/gitpervisor/remote-desktop-portal-token"));
        // 비었거나 상대 경로인 XDG_STATE_HOME 은 없는 것과 같다
        for ignored in [None, Some(""), Some("relative/state")] {
            assert_eq!(path(ignored, Some("/home/u")).as_deref(), Some("/home/u/.local/state/gitpervisor/remote-desktop-portal-token"), "{ignored:?}");
        }
        assert_eq!(path(None, None), None);
        assert_eq!(path(None, Some("")), None);
    }

    fn owned(value: Value<'_>) -> OwnedValue {
        OwnedValue::try_from(value).unwrap()
    }

    fn start_results(devices: Option<u32>, streams: Option<Value<'static>>, token: Option<&str>) -> HashMap<String, OwnedValue> {
        let mut results = HashMap::new();
        if let Some(devices) = devices {
            results.insert("devices".to_string(), owned(Value::U32(devices)));
        }
        if let Some(streams) = streams {
            results.insert("streams".to_string(), owned(streams));
        }
        if let Some(token) = token {
            results.insert("restore_token".to_string(), owned(Value::from(token)));
        }
        results
    }

    fn stream(node: u32, properties: Vec<(&'static str, Value<'static>)>) -> (u32, HashMap<String, Value<'static>>) {
        (node, properties.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
    }

    #[test]
    fn the_start_answer_yields_the_stream_size_node_and_devices() {
        let streams = Value::from(vec![stream(63, vec![("size", Value::from((1600i32, 900i32))), ("position", Value::from((0i32, 0i32))), ("source_type", Value::U32(1))])]);
        let results = start_results(Some(3), Some(streams), Some("0d9c2a3e-token"));
        assert_eq!(parse_portal_start_results(&results), Ok(PortalStartGrant { devices: 3, streams: vec![PortalStream { node: 63, size: (1600, 900), primary: true }] }));
        assert_eq!(portal_restore_token(&results).as_deref(), Some("0d9c2a3e-token"));
        // 동의 창에서 원격 조작 스위치를 켜지 않았다 — devices 가 0 이거나 없다
        let screen_only = start_results(None, Some(Value::from(vec![stream(5, vec![("size", Value::from((1920i32, 1080i32)))])])), None);
        assert_eq!(parse_portal_start_results(&screen_only).map(|grant| grant.devices), Ok(0));
        assert_eq!(portal_restore_token(&screen_only), None);
    }

    #[test]
    fn every_chosen_monitor_becomes_a_stream_in_the_order_given() {
        // 왼쪽에 둔 보조 모니터가 먼저 왔다 — 주 모니터는 원점에 놓인 쪽이다
        let streams = Value::from(vec![
            stream(71, vec![("size", Value::from((1280i32, 1024i32))), ("position", Value::from((-1280i32, 0i32))), ("source_type", Value::U32(1))]),
            stream(72, vec![("size", Value::from((1920i32, 1080i32))), ("position", Value::from((0i32, 0i32))), ("source_type", Value::U32(1))]),
        ]);
        let grant = parse_portal_start_results(&start_results(Some(3), Some(streams), None)).unwrap();
        assert_eq!(grant.streams, [PortalStream { node: 71, size: (1280, 1024), primary: false }, PortalStream { node: 72, size: (1920, 1080), primary: true }]);
        // 원점에 놓인 것이 없으면(위치가 오지 않았다) 첫 스트림이 주 모니터다
        let unplaced = Value::from(vec![stream(5, vec![("size", Value::from((800i32, 600i32)))]), stream(6, vec![("size", Value::from((1024i32, 768i32))), ("position", Value::from((800i32, 0i32)))])]);
        assert_eq!(parse_portal_start_results(&start_results(None, Some(unplaced), None)).unwrap().streams.iter().map(|stream| stream.primary).collect::<Vec<_>>(), [true, false]);
        // 하나라도 쓸 수 없으면 받지 않는다 — 어느 번호가 어느 모니터인지 어긋난다
        let one_broken = Value::from(vec![stream(5, vec![("size", Value::from((800i32, 600i32)))]), stream(6, vec![("position", Value::from((800i32, 0i32)))])]);
        assert!(parse_portal_start_results(&start_results(None, Some(one_broken), None)).unwrap_err().contains("portal stream 6 has no size"));
    }

    #[test]
    fn a_start_answer_without_a_usable_stream_is_refused() {
        let no_streams: Vec<(u32, HashMap<String, Value<'static>>)> = Vec::new();
        assert!(parse_portal_start_results(&start_results(Some(3), None, None)).unwrap_err().contains("no screen stream"));
        assert!(parse_portal_start_results(&start_results(Some(3), Some(Value::from(no_streams)), None)).unwrap_err().contains("no screen stream"));
        let sizeless = Value::from(vec![stream(9, vec![("position", Value::from((0i32, 0i32)))])]);
        assert!(parse_portal_start_results(&start_results(Some(3), Some(sizeless), None)).unwrap_err().contains("has no size"));
        let empty = Value::from(vec![stream(9, vec![("size", Value::from((0i32, 900i32)))])]);
        assert!(parse_portal_start_results(&start_results(Some(3), Some(empty), None)).unwrap_err().contains("0x900"));
        let negative = Value::from(vec![stream(9, vec![("size", Value::from((-1i32, 900i32)))])]);
        assert!(parse_portal_start_results(&start_results(Some(3), Some(negative), None)).unwrap_err().contains("negative"));
        // 빈 토큰은 토큰이 아니다
        assert_eq!(portal_restore_token(&start_results(None, None, Some(""))), None);
    }
}
