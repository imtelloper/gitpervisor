//! 원격 데스크톱 커맨드(DOCS/remote-desktop-design.md §9.2) — M1a 의 호스트 쪽 11개, 뷰어 쪽 저장소 5개,
//! 뷰어 창(탭)을 여는 것 1개와 그 창이 부르는 15개.
//!
//! 호스트 쪽은 호스트 net 에 그대로 넘긴다(remote_host_link.rs) — 반환 타입은 net 이 준 것(`gpv_remote_core` 의 타입)이고
//! JSON 모양이 `src/lib/ipc.ts` 의 `RemoteHost*` 와 같다. 뷰어 쪽 저장소는 GUI 데이터 폴더의 `remote-hosts.json` 이며
//! 네트워크를 타지 않는다. 뷰어 창의 15개는 부른 창의 탭(세션)에만 작용한다(remote_viewer_link.rs) — 뷰어 창이 부를 수 있는
//! 앱 커맨드는 그 15개뿐이라(`REMOTE_VIEWER_WINDOW_COMMANDS`), 여기에 뷰어 창용 커맨드를 더하면 그 목록도 같이 정한다.
//!
//! **원격에서 받은 입력을 이 PC 에 넣는 커맨드는 두지 않는다**(§2.3 원칙 3) — 그 길은 net → 도우미뿐이고,
//! lib.rs 의 구조 테스트가 이 파일의 커맨드 이름을 본다(`remote_viewer_input` 은 내 입력을 상대 PC 로 보내는 쪽이다).

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use gpv_remote_core::host_address::{
    decode_endpoint_id, decode_host_address, decode_viewer_id, encode_endpoint_id, encode_host_address, validate_relay_urls, DecodedHostAddress, HostAddressError,
    VIEWER_ID_PREFIX,
};
use gpv_remote_core::host_control_messages::{
    HostControlFailure, HostControlFailureCode, HostControlReply, HostControlRequest, RemoteApprovalDecision, RemoteAuditEntry, RemoteHostAddress,
    RemoteHostApprovalRequest, RemoteHostConfig, RemoteHostConfigPatch, RemoteHostPeer,
};
use gpv_remote_core::local_frame::GuiToViewerNetMessage;
use gpv_remote_core::logon_revoke_request::LogonRevokeRequest;
use gpv_remote_core::wire::{
    remote_peer_app_version, retain_injectable_input_events, RemoteInputEvent, RemotePermission, REMOTE_WIRE_MINOR, VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT,
};
use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, Listener, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_git_net, text_remote};
use crate::remote_host_link::{
    host_net_request, host_status_without_host_net, remote_binary_paths, remote_host_status_for_ui, wait_or_kill_remote_child, RemoteHostStatusForUi,
    REMOTE_HOST_APPROVAL_EVENT,
};
use crate::remote_viewer_screen_log::{
    log_remote_viewer_screen_event, remote_viewer_stats_codec_text, RemoteViewerScreenEvent, RemoteViewerScreenView, RemoteViewerStatsCodec,
};
use crate::remote_viewer_link::{
    is_remote_viewer_window_label, move_viewer_tab_to_new_window, place_remote_viewer_tab, remember_viewer_files_app, restore_viewer_tab_owner, viewer_files_host_name,
    viewer_net_connect, viewer_net_disconnect, viewer_net_send, viewer_net_send_for_window_view, viewer_net_send_video_mode, viewer_clipboard_view, viewer_tab_close, viewer_tab_paused, viewer_video_frames_done, viewer_window_attached, viewer_window_destroyed, RemoteViewerConnectVideo, RemoteViewerTab, RemoteViewerTarget,
    RemoteViewerWindowEvent, viewer_display_window_failed, viewer_net_release_all, viewer_net_send_input, viewer_open_display_window, viewer_view_window_attached, RemoteViewerViewWindow, ViewerDisplayWindowPlan,
};
use crate::state::AppState;
use crate::WebviewEnv;

const REMOTE_VIEWER_HOSTS_FILE: &str = "remote-hosts.json";
const REMOTE_VIEWER_HOSTS_KEY: &str = "hosts";
/// 뷰어 키(Windows·Linux — macOS 키체인은 M1c). `state::data_root` 아래라 dev·설치본·샤드가 각자 키를 갖는다(§9.7).
const REMOTE_VIEWER_KEY_FILE: &str = "remote-viewer.key";
/// Linux 뷰어 창의 웹 저장소 폴더(`state::data_root` 아래) — `isolate_remote_viewer_web_storage` 의 주석.
const REMOTE_VIEWER_LINUX_WEB_STORAGE_DIR: &str = "remote-viewer-webview";
/// `--viewer-id` 는 키 파일을 읽거나 만들고 한 줄을 찍을 뿐이다 — 이보다 오래 걸리면 걸린 것이다.
const REMOTE_VIEWER_ID_TIMEOUT: Duration = Duration::from_secs(10);

/// 뷰어가 저장해 둔 호스트(`remote-hosts.json`) — `src/lib/ipc.ts` 의 `RemoteViewerHost`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteViewerHost {
    /// 호스트 EndpointId 의 base64url — 목록의 키.
    pub host_id: String,
    /// 내가 붙인 이름 — 상대에게서 받지 않는다(§5.1).
    pub name: String,
    pub relay_urls: Vec<String>,
    pub added_at_ms: u64,
    pub last_connected_at_ms: Option<u64>,
    /// 마지막 접속 때 호스트가 알린 `HelloAck.minor` — 업데이트 전 경고(`select_remote_viewer_hosts_behind`)의 근거. 이 필드 전의 파일 · 접속한 적
    /// 없는 호스트는 None(판 모름).
    #[serde(default)]
    pub peer_minor: Option<u16>,
    /// 마지막 접속 때 호스트가 알린 앱 판(`remote_peer_app_version` 으로 거른 것) — 문구에만 쓴다. 옛 호스트는 싣지 않는다.
    #[serde(default)]
    pub peer_app: Option<String>,
}

/// 이 PC 를 먼저 올리면 닿지 못할 수 있는 저장된 호스트 — `src/lib/ipc.ts` 의 `RemoteViewerHostBehind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteViewerHostBehind {
    pub host_id: String,
    pub name: String,
    pub peer_app: Option<String>,
    pub peer_minor: Option<u16>,
    pub last_connected_at_ms: Option<u64>,
}

/// 마지막 접속 때 판이 이 PC 보다 낮았거나(minor) 판을 모르는(판을 싣기 전 판과의 접속 · 접속한 적 없음) 저장된 호스트 — 최근에 접속한 것부터, 접속한 적
/// 없는 것은 끝에. 시간 창은 두지 않는다 — 몇 달에 한 번 붙는 PC 가 바로 원격으로만 닿는 PC 다(remote-desktop-design §8.4).
fn select_remote_viewer_hosts_behind(hosts: &[RemoteViewerHost], our_minor: u16) -> Vec<RemoteViewerHostBehind> {
    let mut behind: Vec<RemoteViewerHostBehind> = hosts
        .iter()
        .filter(|host| host.peer_minor.is_none_or(|minor| minor < our_minor))
        .map(|host| RemoteViewerHostBehind {
            host_id: host.host_id.clone(),
            name: host.name.clone(),
            peer_app: host.peer_app.clone(),
            peer_minor: host.peer_minor,
            last_connected_at_ms: host.last_connected_at_ms,
        })
        .collect();
    behind.sort_by_key(|host| std::cmp::Reverse(host.last_connected_at_ms));
    behind
}

// ── 뷰어 쪽 저장소(내가 접속하는 PC) ─────────────────────────────────────────

/// 읽고-고치고-쓰기를 한 줄로 세운다 — 연달아 누른 두 변경이 서로의 결과를 덮지 않게.
static REMOTE_VIEWER_HOSTS_LOCK: Mutex<()> = Mutex::new(());

fn load_remote_viewer_hosts(app: &AppHandle) -> Vec<RemoteViewerHost> {
    // None 은 "아직 저장한 적 없음"이다 — 손상된 파일의 격리와 로그는 state::load_json 이 한다
    crate::state::load_json(app, REMOTE_VIEWER_HOSTS_FILE, REMOTE_VIEWER_HOSTS_KEY).unwrap_or_default()
}

fn save_remote_viewer_hosts(app: &AppHandle, hosts: &[RemoteViewerHost]) -> Result<(), IpcError> {
    crate::state::save_json(app, REMOTE_VIEWER_HOSTS_FILE, REMOTE_VIEWER_HOSTS_KEY, &hosts, text_remote::remote_viewer_hosts_label())
}

fn remote_now_ms() -> u64 {
    // 시계가 1970년 앞이면 0 — 시각은 목록에 보이는 표시일 뿐이다
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

/// 문장에 넣을 ID 끝자리 — 프런트의 `remoteIdTail`(끝 12자)과 같은 자리를 가리킨다.
fn remote_id_tail(id: &str) -> &str {
    let id = id.trim();
    let start = id.char_indices().rev().nth(11).map_or(0, |(at, _)| at);
    &id[start..]
}

/// 같은 호스트가 이미 있으면 이름·릴레이만 덮는다(오류 아님) — 릴레이를 옮긴 호스트의 새 주소를 다시 붙여 넣는 길이다.
fn upsert_remote_viewer_host(hosts: &mut Vec<RemoteViewerHost>, address: DecodedHostAddress, name: &str, now_ms: u64) -> RemoteViewerHost {
    let host_id = encode_endpoint_id(&address.endpoint_id);
    if let Some(known) = hosts.iter_mut().find(|host| host.host_id == host_id) {
        known.name = name.to_string();
        known.relay_urls = address.relay_urls;
        return known.clone();
    }
    let added = RemoteViewerHost { host_id, name: name.to_string(), relay_urls: address.relay_urls, added_at_ms: now_ms, last_connected_at_ms: None, peer_minor: None, peer_app: None };
    hosts.push(added.clone());
    added
}

fn edit_remote_viewer_host(hosts: &mut [RemoteViewerHost], host_id: &str, name: &str, relay_urls: Vec<String>) -> Option<RemoteViewerHost> {
    let known = hosts.iter_mut().find(|host| host.host_id == host_id)?;
    known.name = name.to_string();
    known.relay_urls = relay_urls;
    Some(known.clone())
}

/// `--viewer-id` 의 결과 → 뷰어 ID. 실패면 사유(문장 안에 들어갈 조각).
fn parse_remote_viewer_id_output(succeeded: bool, stdout: &str, stderr: &str) -> Result<String, String> {
    if !succeeded {
        return Err(stderr.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("no error output").trim().to_string());
    }
    let viewer_id = stdout.trim();
    decode_viewer_id(viewer_id).map_err(|e| e.to_string())?;
    Ok(viewer_id.to_string())
}

/// 뷰어 키 파일 — `--viewer-id` 와 `--viewer` 가 같은 파일을 읽어야 호스트에 등록한 ID 로 접속한다.
pub(crate) fn remote_viewer_key_file(app: &AppHandle) -> Result<PathBuf, IpcError> {
    crate::state::data_root(app)
        .map(|root| root.join(REMOTE_VIEWER_KEY_FILE))
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::data_folder_not_found()))
}

pub(crate) fn saved_remote_viewer_host(app: &AppHandle, host_id: &str) -> Result<RemoteViewerHost, IpcError> {
    load_remote_viewer_hosts(app)
        .into_iter()
        .find(|host| host.host_id == host_id)
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_remote::remote_saved_host_not_found(remote_id_tail(host_id))))
}

/// 저장된 PC → 뷰어 net 의 `Start.host` 에 넣는 호스트 주소 문자열. 인코더가 릴레이 URL 의 모양(T12)을 다시 본다 —
/// 손으로 고친 remote-hosts.json 의 URL 이 검사 없이 접속에 쓰이지 않는다.
pub(crate) fn saved_remote_viewer_host_address(host: &RemoteViewerHost) -> Result<String, IpcError> {
    let unusable = |e: HostAddressError| IpcError::new(ErrorCode::InvalidUrl, text_remote::remote_saved_host_unusable(&e));
    let endpoint_id = decode_endpoint_id(&host.host_id).map_err(unusable)?;
    encode_host_address(&DecodedHostAddress { endpoint_id, relay_urls: host.relay_urls.clone() }).map_err(unusable)
}

/// 접속이 성사됐다(뷰어 net 의 `connected`) — 목록의 "마지막 접속"과 그때 호스트의 판(`HelloAck.minor` · 앱 판)을 남긴다. 실패해도 접속은
/// 그대로 간다.
pub(crate) fn mark_remote_viewer_host_connected(app: &AppHandle, host_id: &str, host_minor: u16, host_app: Option<&str>) {
    let _guard = REMOTE_VIEWER_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hosts = load_remote_viewer_hosts(app);
    // 접속해 있는 사이에 목록에서 지웠다 — 남길 항목이 없다
    let Some(host) = hosts.iter_mut().find(|host| host.host_id == host_id) else {
        return;
    };
    record_remote_viewer_host_connection(host, remote_now_ms(), host_minor, host_app);
    if let Err(e) = save_remote_viewer_hosts(app, &hosts) {
        log::warn!("[remote-viewer] could not record the connection time of …{}: {e}", remote_id_tail(host_id));
    }
}

/// 판은 지난 값과 합치지 않고 이번 접속 것으로 덮는다 — 새 판이던 호스트를 옛 판으로 되돌렸으면 경고에 다시 들어가야 한다.
fn record_remote_viewer_host_connection(host: &mut RemoteViewerHost, now_ms: u64, host_minor: u16, host_app: Option<&str>) {
    host.last_connected_at_ms = Some(now_ms);
    host.peer_minor = Some(host_minor);
    host.peer_app = remote_peer_app_version(host_app);
}

fn run_remote_viewer_id_tool(app: &AppHandle) -> Result<String, IpcError> {
    let net_exe = remote_binary_paths(app)?.net;
    let key_file = remote_viewer_key_file(app)?;
    let unavailable = |code: ErrorCode, detail: &dyn std::fmt::Display| IpcError::new(code, text_remote::remote_viewer_id_unavailable(detail));

    let mut command = Command::new(&net_exe);
    command.arg("--viewer-id").arg("--key-file").arg(&key_file).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|e| unavailable(ErrorCode::Io, &e))?;
    let Some(status) = wait_or_kill_remote_child(&mut child, REMOTE_VIEWER_ID_TIMEOUT).map_err(|e| unavailable(ErrorCode::Io, &e))? else {
        return Err(unavailable(ErrorCode::Timeout, &text_remote::remote_viewer_id_timed_out(REMOTE_VIEWER_ID_TIMEOUT.as_secs())));
    };
    // 끝난 자식의 파이프라 읽기가 막히지 않는다(출력은 한 줄이다)
    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stdout.take() {
        pipe.read_to_string(&mut stdout).map_err(|e| unavailable(ErrorCode::Io, &e))?;
    }
    if let Some(mut pipe) = child.stderr.take() {
        pipe.read_to_string(&mut stderr).map_err(|e| unavailable(ErrorCode::Io, &e))?;
    }
    parse_remote_viewer_id_output(status.success(), &stdout, &stderr).map_err(|detail| unavailable(ErrorCode::Io, &detail))
}

/// 내 뷰어 ID(`gpv-rv1:…`) — 호스트에 등록하고 릴레이 allowlist 에 넣는 값. 키가 없으면 net 이 만든다.
#[tauri::command(async)]
pub fn remote_viewer_identity(app: AppHandle) -> Result<String, IpcError> {
    static REMOTE_VIEWER_ID_CACHE: Mutex<Option<String>> = Mutex::new(None);
    // 락을 쥔 채 실행한다 — 동시에 온 두 호출이 키 파일을 각자 만들지 않게.
    let mut cached = REMOTE_VIEWER_ID_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(viewer_id) = cached.as_ref() {
        return Ok(viewer_id.clone());
    }
    let viewer_id = run_remote_viewer_id_tool(&app)?;
    *cached = Some(viewer_id.clone());
    Ok(viewer_id)
}

#[tauri::command(async)]
pub fn remote_viewer_hosts(app: AppHandle) -> Result<Vec<RemoteViewerHost>, IpcError> {
    Ok(load_remote_viewer_hosts(&app))
}

/// 업데이트 전 경고(설정 › 업데이트)가 묻는다 — 조회만 한다.
#[tauri::command(async)]
pub fn remote_viewer_hosts_behind(app: AppHandle) -> Result<Vec<RemoteViewerHostBehind>, IpcError> {
    Ok(select_remote_viewer_hosts_behind(&load_remote_viewer_hosts(&app), REMOTE_WIRE_MINOR))
}

#[tauri::command(async)]
pub fn remote_viewer_add_host(app: AppHandle, address: String, name: String) -> Result<RemoteViewerHost, IpcError> {
    let address = decode_host_address(&address).map_err(|e| IpcError::new(ErrorCode::InvalidUrl, text_remote::remote_host_address_invalid(&e)))?;
    let _guard = REMOTE_VIEWER_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hosts = load_remote_viewer_hosts(&app);
    let saved = upsert_remote_viewer_host(&mut hosts, address, name.trim(), remote_now_ms());
    save_remote_viewer_hosts(&app, &hosts)?;
    Ok(saved)
}

#[tauri::command(async)]
pub fn remote_viewer_edit_host(app: AppHandle, host_id: String, name: String, relay_urls: Vec<String>) -> Result<RemoteViewerHost, IpcError> {
    // 여기서 고친 URL 로 뷰어 net 이 접속한다 — 주소 문자열에 실려 온 것과 같은 모양 규칙(T12)을 지나야 한다
    validate_relay_urls(&relay_urls).map_err(|e| IpcError::new(ErrorCode::InvalidUrl, text_remote::remote_relay_urls_invalid(&e)))?;
    let _guard = REMOTE_VIEWER_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hosts = load_remote_viewer_hosts(&app);
    let saved = edit_remote_viewer_host(&mut hosts, &host_id, name.trim(), relay_urls)
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_remote::remote_saved_host_not_found(remote_id_tail(&host_id))))?;
    save_remote_viewer_hosts(&app, &hosts)?;
    Ok(saved)
}

#[tauri::command(async)]
pub fn remote_viewer_forget_host(app: AppHandle, host_id: String) -> Result<(), IpcError> {
    let _guard = REMOTE_VIEWER_HOSTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut hosts = load_remote_viewer_hosts(&app);
    let before = hosts.len();
    hosts.retain(|host| host.host_id != host_id);
    // 이미 없는 항목의 삭제는 성공이다 — 바라던 상태가 이미 됐다
    if hosts.len() == before {
        return Ok(());
    }
    save_remote_viewer_hosts(&app, &hosts)
}

// ── 뷰어 창(라벨 `remote-viewer-<n>`)과 그 창의 탭들 ─────────────────────────

/// 뷰어 창 하나를 만든다 — 만들어졌는지(또는 왜 못 만들었는지)까지 기다린다. 부른 쪽이 실패면 탭 묶음을 되돌린다.
/// 만드는 방법은 다른 보조 창과 같다(async 커맨드 + `run_on_main_thread` + 앱의 origin + `gpv_webview_env`).
fn build_remote_viewer_window(app: &AppHandle, label: String, url: tauri::Url, title: String) -> Result<(), IpcError> {
    let window_failed = |e: &dyn std::fmt::Display| IpcError::new(ErrorCode::Io, text_remote::remote_viewer_window_failed(e));
    let linux_web_storage = remote_viewer_linux_web_storage_dir(app)?;
    let (built_tx, built_rx) = mpsc::channel::<Result<(), String>>();
    let builder_app = app.clone();
    app.run_on_main_thread(move || {
        let builder = WebviewWindowBuilder::new(&builder_app, &label, WebviewUrl::External(url))
            .title(title)
            .inner_size(1280.0, 800.0)
            .min_inner_size(640.0, 400.0)
            .center()
            // 다른 창처럼 OS 제목줄 없이 탭 줄이 제목줄을 맡는다(흰 OS 제목줄이 어두운 앱과 따로 놀았다 — 2026-12-01 사용자). 이 창이 받는
            // 창 권한은 자기 창 끌기 · 최소화 · 최대화뿐이고(capabilities/remote-viewer.json) 닫기는 접속을 정리하는 앱 커맨드로 한다
            .decorations(false)
            .background_color(tauri::window::Color(30, 31, 34, 255))
            .gpv_webview_env();
        let built = isolate_remote_viewer_web_storage(builder, linux_web_storage).build();
        match &built {
            // Win 키 가로채기가 전경 창과 견줄 손잡이 — Focused 이벤트는 오지 않을 수 있어(2026-12-09 실기) 만들 때 기억한다
            Ok(window) => crate::remote_viewer_system_keys::remote_viewer_system_keys_remember_window(&window.as_ref().window()),
            Err(e) => log::error!("[remote-viewer] could not create the viewer window {label}: {e}"),
        }
        // 받는 쪽은 이 답을 기다리는 커맨드다 — 그쪽이 먼저 떠났으면(그럴 길이 없다) 위 로그가 남는다
        let _ = built_tx.send(built.map(drop).map_err(|e| e.to_string()));
    })
    .map_err(|e| window_failed(&e))?;
    // 이 클로저가 돌지 못하고 버려지면(앱이 끝나는 중) 보내는 쪽이 사라져 recv 가 바로 깬다
    built_rx.recv().map_err(|e| window_failed(&e))?.map_err(|e| window_failed(&e))
}

/// Linux 에서만 Some — 뷰어 창이 메인 창과 따로 쓸 웹 저장소 폴더. 다른 OS 는 None(incognito 로 가른다).
fn remote_viewer_linux_web_storage_dir(app: &AppHandle) -> Result<Option<PathBuf>, IpcError> {
    if !cfg!(target_os = "linux") {
        return Ok(None);
    }
    crate::state::data_root(app)
        .map(|root| Some(root.join(REMOTE_VIEWER_LINUX_WEB_STORAGE_DIR)))
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::data_folder_not_found()))
}

/// 메인 창과 origin 이 같아도 뷰어 창의 웹 저장소(localStorage · IndexedDB · 쿠키)는 따로 쓴다 — 같이 쓰면 이 창의 스크립트가 커맨드
/// 가드를 지나지 않고 메인 창의 터미널 초기 입력 예약(`gp:term-initial-input`)에 명령을 적어 실행시킨다.
///
/// Windows · macOS 는 incognito 다. 유저데이터 폴더를 따로 주지 않는 이유: macOS 는 data_directory 가 듣지 않고, WebView2 는 폴더가
/// 다르면 브라우저 프로세스도 달라져 디버그의 CDP 포트 하나에 이 창이 나오지 않고(e2e 가 못 붙는다), 창이 닫힌 뒤 디스크에 남는 것이 없다.
///
/// **Linux 는 incognito 를 쓰면 안 된다**(2026-12-02 사고 — v0.18.0 · v0.19.0 의 Linux 뷰어 창이 전부 빈 화면 "The URL can't be shown"
/// 이었고 접속도 시작되지 않았다). WebKitGTK 에서 커스텀 스킴(`tauri://` · `ipc://`)은 웹뷰가 아니라 WebContext 에 등록되는데,
/// tauri-runtime-wry 2.11.2(`lib.rs` 5188 근처)는 data_directory 로 고른 공유 WebContext 에 이미 등록된 스킴을 다시 넘기지 않는다.
/// 그런데 incognito 면 wry 0.55.1(`webkitgtk/mod.rs` 255)이 그 공유 컨텍스트 대신 새 ephemeral 컨텍스트를 만든다 — 메인 창이 먼저
/// 등록해 버린 스킴은 넘어오지 않아 새 컨텍스트에는 `tauri://` 처리기가 없다. 그래서 Linux 는 이 창만의 data_directory 로 가른다:
/// 키가 다른 WebContext 가 새로 생겨 스킴이 그 컨텍스트에 등록되고, WebsiteDataManager 의 폴더가 달라 저장소도 갈린다. 대가로 이 창들의
/// 웹 저장소는 그 폴더에 남는다(뷰어 창의 코드는 웹 저장소를 쓰지 않는다 — 남는 것은 상대가 디코더 결함으로 적은 것뿐이고, 그것을 읽는
/// 것도 다음 뷰어 창뿐이다).
fn isolate_remote_viewer_web_storage<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    linux_web_storage: Option<PathBuf>,
) -> WebviewWindowBuilder<'a, R, M> {
    match linux_web_storage {
        Some(dir) => builder.data_directory(dir),
        None => builder.incognito(true),
    }
}

/// 원격 제어 화면을 탭으로 연다(§9.3 · D-U5) — 메인 창이 부른다. 열린 뷰어 창(여럿이면 마지막으로 포커스된 것)에 새 탭으로
/// 붙고, 없으면 새 창을 만든다. 같은 PC 의 탭이 이미 있으면 새 접속 대신 그 탭을 고른다. **접속할 PC 와 요청 권한은 여기서
/// 정해져 Rust 에 남는다**: 그 창은 상대가 보낸 비트스트림을 푸는 창이라, 창의 스크립트가 접속 대상을 고를 수 있으면 안 된다.
#[tauri::command(async)]
pub fn open_remote_viewer_window(app: AppHandle, origin: String, host_id: String, want: RemotePermission) -> Result<(), IpcError> {
    let window_failed = |e: &dyn std::fmt::Display| IpcError::new(ErrorCode::Io, text_remote::remote_viewer_window_failed(e));
    let url = tauri::Url::parse(&origin).map_err(|e| window_failed(&e))?;
    // 탭의 이름은 내가 붙인 것이다(§5.1) — 상대에게서 받은 문자열이 아니다
    let host_name = saved_remote_viewer_host(&app, &host_id)?.name;
    let open_windows: Vec<String> = app.webview_windows().into_keys().filter(|label| is_remote_viewer_window_label(label)).collect();
    let placement = place_remote_viewer_tab(RemoteViewerTarget { host_id, want }, &host_name, &open_windows)?;
    let title = text_remote::remote_viewer_window_title(&placement.tab.host_name);
    if !placement.new_window {
        // 아직 만들어지는 중인 창이면 여기서 못 찾는다 — 탭은 그 창이 붙을 때 받는 목록에 있다
        if let Some(window) = app.get_webview_window(&placement.window) {
            window.set_title(&title).map_err(|e| window_failed(&e))?;
            crate::focus_window(&window);
            // 창만 올리면 웹뷰는 포커스를 받지 않는다(Windows 실기 2026-12-02) — 원격 화면에 바로 타자가 들어가지 않고, tauri-runtime-wry 는
            // 웹뷰가 하나인 창의 Focused 를 웹뷰 포커스로만 만든다. focus_window 와 같은 e2e 샤드 예외를 따른다(포커스를 훔치지 않는다)
            if !crate::is_e2e_shard_instance() {
                if let Err(e) = AsRef::<tauri::Webview>::as_ref(&window).set_focus() {
                    log::warn!("[remote-viewer] could not focus the web view of {}: {e}", placement.window);
                }
            }
        }
        return Ok(());
    }
    build_remote_viewer_window(&app, placement.window.clone(), url, title).inspect_err(|_| viewer_window_destroyed(&placement.window))
}

/// `remote_viewer_bootstrap` — 뷰어 창은 일반 커맨드를 못 부르므로 화면을 그리는 데 필요한 것을 여기서 한 번에 받는다.
/// `src/lib/ipc.ts` 의 `RemoteViewerBootstrap`. 탭 목록은 `remote_viewer_window_attach` 가 준다.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteViewerBootstrap {
    /// "ko" | "en" — `ui_language_resolved` 와 같은 판정값.
    pub ui_language: String,
    pub theme: String,
    /// 호스트에 선언하는 최대 해상도 — 뷰어 net 의 `Start` 에 싣는 값과 같아야 한다(창이 그려진 프레임 크기를 이것과 견준다).
    pub max_width: u32,
    pub max_height: u32,
}

/// 조회뿐이다(프런트 `call` 이 다시 부를 수 있다). 창이 리로드될 때마다 온다.
#[tauri::command(async)]
pub fn remote_viewer_bootstrap(state: State<'_, AppState>) -> Result<RemoteViewerBootstrap, IpcError> {
    Ok(RemoteViewerBootstrap {
        ui_language: crate::i18n::lang().code().to_string(),
        theme: state.settings.read().unwrap_or_else(|e| e.into_inner()).theme.clone(),
        max_width: VIEWER_MAX_WIDTH_DEFAULT,
        max_height: VIEWER_MAX_HEIGHT_DEFAULT,
    })
}

/// 뷰어 창의 페이지가 뜰 때 한 번 — 이 창의 탭 목록을 돌려주고, 이후 이 창에 붙는 탭은 `on_event` 로 알린다. **페이지가 접속을
/// 걸기 전에** 불러야 한다(여기서 이 창 몫의 Channel 큐를 비운다 — 앞 페이지의 것이다).
#[tauri::command(async)]
pub fn remote_viewer_window_attach(webview: tauri::Webview, on_event: Channel<RemoteViewerWindowEvent>) -> Result<Vec<RemoteViewerTab>, IpcError> {
    viewer_window_attached(&webview, on_event)
}

/// 그 탭의 접속 — 대상은 인자로 받지 않는다(메인 창이 탭을 열 때 정했다). 접속 시도를 시작하면 곧바로 돌아오고, 이후 진행은
/// `on_message` 로 간다: `[0x01][JSON ViewerNetToGuiMessage]` · `[0x02][flags][ts_ms LE][AVCC]`. 그 탭이 이미 접속해 있으면(새 창으로
/// 옮겼다 · 창이 리로드됐다) 새로 걸지 않고 이 Channel 로 갈아 탄다. `webview` 는 부른 창이다(Tauri 가 넣는다 — 인자가 아니다):
/// 그 창이 탭의 주인이어야 하고, 역압과 접속 뒤 정리가 그 창 몫의 Channel 큐를 본다.
/// `handover` = 로그온 화면 세션의 인계 뒤 다시 거는 접속(뷰어 net 이 다이얼을 짧게 끊어 다시 건다) — 없으면 일반 접속이다.
/// `video_cursor` = 영상에 커서를 그리기를 바라는가(원격 도입 설계서 §10-P — 창의 커서 선택이 "원격 모양"이면 false). 없으면 그린다.
/// `screen_codec` = 창의 화면 코덱 디코더(WASM)가 떴다 — 뷰어 net 이 호스트에 알린다. `video_mode` = 이 탭의 [동영상 모드](H.264 로 받는다).
/// 둘 다 없으면 false(지금까지의 H.264 접속)다.
#[tauri::command(async)]
pub fn remote_viewer_connect(
    webview: tauri::Webview,
    session_id: u64,
    on_message: Channel<Response>,
    handover: Option<bool>,
    video_cursor: Option<bool>,
    screen_codec: Option<bool>,
    video_mode: Option<bool>,
) -> Result<(), IpcError> {
    let video = RemoteViewerConnectVideo { hide_video_cursor: video_cursor == Some(false), screen_codec: screen_codec == Some(true), video_mode: video_mode == Some(true) };
    viewer_net_connect(webview, session_id, on_message, handover == Some(true), video)
}

/// 상대 PC 로 보낼 내 입력 묶음. 창이 이미 걸렀지만 개수·모양을 다시 거른다 — 그 창의 스크립트는 믿지 않는다.
/// 수식키 자리 바꿈(Alt↔Meta)과 macOS ⌘ keyup 보정은 뷰어 net 이 한다 — 여기서도 걸면 두 번 걸려 원래대로 돌아간다.
#[tauri::command(async)]
pub fn remote_viewer_input(webview: tauri::Webview, session_id: u64, events: Vec<RemoteInputEvent>) -> Result<(), IpcError> {
    let (events, dropped) = retain_injectable_input_events(events);
    if dropped > 0 {
        // 호스트가 주입하지 않는 키(매핑 없는 code)는 평소에도 온다 — 건수만 남긴다
        log::debug!("[remote-viewer] dropped {dropped} input events the host would not inject");
    }
    if events.is_empty() {
        return Ok(());
    }
    viewer_net_send_input(webview.label(), session_id, events)
}

/// `src/lib/ipc.ts` 의 `RemoteViewerLastDrawnFrame`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteViewerLastDrawnFrame {
    pub run_id: u32,
    pub ts_ms: u32,
}

/// 창이 다 처리한 Channel 메시지의 바이트 — 역압의 재료다(§6.5). 영상(종류 2)은 디코드·표시를 끝냈거나 버렸을 때, JSON(종류 1)은
/// 받았을 때 센다(읽지 못해 버린 것도). `bytes` 의 단위는 종류를 가리지 않고 Channel 메시지의 전체 길이(종류 바이트 포함)다 —
/// 창이 돌려주지 않은 메시지는 상한에 영구히 남는다. 닫힌 탭 · 끝난 접속이어도 오류가 아니다(늦은 보고).
#[tauri::command(async)]
pub fn remote_viewer_frames_done(
    webview: tauri::Webview,
    session_id: u64,
    bytes: u64,
    last_drawn: Option<RemoteViewerLastDrawnFrame>,
    decode_queue: u32,
) -> Result<(), IpcError> {
    viewer_video_frames_done(webview.label(), session_id, bytes, last_drawn.map(|frame| (frame.run_id, frame.ts_ms)), decode_queue)
}

/// 뷰어 창이 10초마다 알리는 측정(툴바의 그 숫자) — 앱 로그에 한 줄 남긴다. 뷰어 창에는 로그 플러그인 권한이 없어(capabilities/
/// remote-viewer.json) 이 통로로만 남는다. 글이 아니라 숫자만 받는다 — 창이 로그에 임의의 줄을 쓰지 못하게.
#[tauri::command(async)]
pub fn remote_viewer_video_stats(
    webview: tauri::Webview,
    session_id: u64,
    fps: f32,
    kbps: u32,
    width: u32,
    height: u32,
    decode_ms: Option<f32>,
    lag_ms: Option<u32>,
    lag_avg_ms: Option<u32>,
    webgl: bool,
    input_echo_ms: Option<u32>,
    input_echo_max_ms: Option<u32>,
    input_echo_count: u32,
    codec: Option<RemoteViewerStatsCodec>,
    screen_simd: Option<bool>,
    screen_failures: u32,
    screen_stalls: u32,
) -> Result<(), IpcError> {
    let or_dash = |value: Option<String>| value.unwrap_or_else(|| "-".to_owned());
    log::info!(
        "[remote-viewer] video stats ({}, session #{session_id}): {fps:.1} fps, {kbps} kbps, {width}x{height} via {}, {}, decode {} ms, drawn lag avg +{} ms max +{} ms, input echo median {} ms max {} ms ({input_echo_count} samples)",
        webview.label(),
        if webgl { "webgl" } else { "2d canvas" },
        remote_viewer_stats_codec_text(codec, screen_simd, screen_failures, screen_stalls),
        or_dash(decode_ms.map(|ms| format!("{ms:.1}"))),
        or_dash(lag_avg_ms.map(|ms| ms.to_string())),
        or_dash(lag_ms.map(|ms| ms.to_string())),
        or_dash(input_echo_ms.map(|ms| ms.to_string())),
        or_dash(input_echo_max_ms.map(|ms| ms.to_string())),
    );
    Ok(())
}

/// 뷰어 창의 화면 코덱 사건(디코드 실패 · 멎음 · 그림 잃음 · 포기) — 장마다가 아니라 사건 때만 온다. 줄 모양 · 상한은 `remote_viewer_screen_log`.
/// `session_id` 는 창이 댄 값이라 탭 소유와 대조하지 않는다(`remote_viewer_video_stats` 와 같다 — 상태를 안 바꾸고 줄만 남긴다). 줄의 귀속은
/// webview 가 준 `window=` 를 기준으로 읽는다.
#[tauri::command(async)]
pub fn remote_viewer_screen_event(webview: tauri::Webview, session_id: u64, view: RemoteViewerScreenView, event: RemoteViewerScreenEvent) -> Result<(), IpcError> {
    log_remote_viewer_screen_event(webview.label(), session_id, view, &event);
    Ok(())
}

#[tauri::command(async)]
pub fn remote_viewer_release_all(webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    viewer_net_release_all(webview.label(), session_id)
}

/// 그 탭의 다른 모니터를 새 창(보조 화면)으로 연다 — 같은 접속 안에서 호스트가 그 모니터를 따로 캡쳐해 보낸다(승인 · 배너는 하나).
/// 그 모니터의 창이 이미 있으면 그 창을 올린다. `display_number` 는 창 제목에 쓰는 순번(1부터)이다 — 숫자라 창이 꾸밀 것이 없다.
#[tauri::command(async)]
pub fn remote_viewer_open_display_window(app: AppHandle, webview: tauri::Webview, session_id: u64, display_id: u32, display_number: u32) -> Result<(), IpcError> {
    match viewer_open_display_window(webview.label(), session_id, display_id, display_number)? {
        ViewerDisplayWindowPlan::Existing(label) => {
            if let Some(window) = app.get_webview_window(&label) {
                crate::focus_window(&window);
            }
            Ok(())
        }
        ViewerDisplayWindowPlan::New { label, host_name } => {
            let mut url = main_window_app_url(&app)?;
            // 페이지가 탭 창 대신 보조 화면으로 뜨게 한다 — 무엇을 볼지는 붙을 때 Rust 가 라벨로 정한다(이 표시는 꾸며도 얻는 것이 없다)
            url.set_query(Some("remoteView=1"));
            let title = text_remote::remote_viewer_display_window_title(&host_name, display_number);
            build_remote_viewer_window(&app, label.clone(), url, title).inspect_err(|_| viewer_display_window_failed(&label))
        }
    }
}

/// 보조 화면 창의 페이지가 뜰 때 — 자기 세션 · 화면 번호 · 모니터를 받고, 영상은 `on_message` 로 받는다(주 창의 접속 Channel 과 같은 모양).
/// 보조 창이 아닌 창이 부르면 NotFound 다 — 그 페이지는 일반 뷰어 창으로 뜬다.
#[tauri::command(async)]
pub fn remote_viewer_view_attach(webview: tauri::Webview, on_message: Channel<Response>) -> Result<RemoteViewerViewWindow, IpcError> {
    viewer_view_window_attached(&webview, on_message)
}

#[tauri::command(async)]
pub fn remote_viewer_pause(webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    viewer_tab_paused(webview.label(), session_id, true)?;
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::Pause)
}

/// 호스트는 새 캡쳐 run(새 runId 의 VideoHeader + 키프레임)으로 답한다 — 창의 디코더 오류 복구 · 숨었던 탭이 다시 보일 때도 pause → resume 이다.
#[tauri::command(async)]
pub fn remote_viewer_resume(webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    viewer_tab_paused(webview.label(), session_id, false)?;
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::Resume)
}

#[tauri::command(async)]
pub fn remote_viewer_select_display(webview: tauri::Webview, session_id: u64, display_id: u32) -> Result<(), IpcError> {
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::SelectDisplay { display_id })
}

/// 모니터 고르기 카드의 축소 화면을 청한다 — 답은 모니터마다 `DisplayThumbnail` 메시지로 그 탭의 채널에 온다.
#[tauri::command(async)]
pub fn remote_viewer_display_thumbnails(webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::DisplayThumbnails)
}

/// 그 탭의 원격 PC 를 지금 잠근다(원격 도입 설계서 §8-K). 제어 세션이 아니면 뷰어 net 이 보내지 않고 호스트 net 도 버린다. 3초 안의
/// 거듭된 요청은 호스트 net 이 버린다.
#[tauri::command(async)]
pub fn remote_viewer_lock_host(webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::LockHost)
}

/// "끝나면 잠그기" — 켜 두면 이 세션이 어떻게 끝나든(망 끊김 · 유휴 끊김 · 긴급 중지 포함) 원격 PC 의 도우미가 잠근다.
#[tauri::command(async)]
pub fn remote_viewer_lock_on_end(webview: tauri::Webview, session_id: u64, on: bool) -> Result<(), IpcError> {
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::LockOnEnd { on })
}

/// 그 탭의 원격 PC 모니터 해상도를 바꾼다(원격 도입 설계서 §8-N). 제어 세션이 아니면 뷰어 net 이 보내지 않고, 3초 안의 거듭된 요청 ·
/// 그 모니터 메뉴에 없는 값은 호스트가 거절해 실패 알림으로 돌아온다. 세션이 끝나면 원래 해상도로 돌아간다.
#[tauri::command(async)]
pub fn remote_viewer_set_display_mode(webview: tauri::Webview, session_id: u64, display_id: u32, width: u32, height: u32) -> Result<(), IpcError> {
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::SetDisplayMode { display_id, width, height })
}

/// 세션 도중 커서 선택을 바꿨다(원격 도입 설계서 §10-P) — `on` = 영상에 커서를 그린다. 제어 세션이 아니면 뷰어 net 이 보내지 않고 호스트
/// net 도 버린다(보기 전용은 언제나 그린다). 호스트는 캡처를 새 값으로 다시 띄운다.
#[tauri::command(async)]
pub fn remote_viewer_video_cursor(webview: tauri::Webview, session_id: u64, on: bool) -> Result<(), IpcError> {
    viewer_net_send(webview.label(), session_id, &GuiToViewerNetMessage::VideoCursor { on })
}

/// 부른 창(주인 창 · 보조 화면 창)의 화면 코덱 실행의 다음 장을 청한다 — `drawn` = 그 실행에서 그렸거나 버린 장 수, `up_to` = 모두 합쳐 이만큼까지 받겠다. 둘 다 누계다.
/// `viewer_ms` = 마지막으로 끝낸 장이 창에 닿아 그려지기까지. 지난 실행 · H.264 실행의 것은 호스트가 버리고, 넘긴 장에 맞춰 자른다.
#[tauri::command(async)]
pub fn remote_viewer_screen_request(webview: tauri::Webview, session_id: u64, run_id: u32, drawn: u32, up_to: u32, viewer_ms: u32) -> Result<(), IpcError> {
    viewer_net_send_for_window_view(webview.label(), session_id, |view| GuiToViewerNetMessage::ScreenRequest { view, run_id, drawn, up_to, viewer_ms })
}

/// 화면 코덱 실행의 화면을 처음부터 다시 청한다(디코더가 어긋났다 · [새로 고침]). 호스트는 1초에 한 번만 따른다.
#[tauri::command(async)]
pub fn remote_viewer_screen_reset(webview: tauri::Webview, session_id: u64, run_id: u32) -> Result<(), IpcError> {
    viewer_net_send_for_window_view(webview.label(), session_id, |view| GuiToViewerNetMessage::ScreenReset { view, run_id })
}

/// 이 탭의 [동영상 모드] — `on` 이면 호스트가 H.264 로, 아니면 화면 코덱으로 다시 띄운다(화면 코덱을 알린 접속만 바뀐다). 보기 전용 세션도 된다.
#[tauri::command(async)]
pub fn remote_viewer_video_mode(webview: tauri::Webview, session_id: u64, on: bool) -> Result<(), IpcError> {
    viewer_net_send_video_mode(webview.label(), session_id, on)
}

/// 그 탭의 접속만 끊는다(탭은 남는다 — 끊김 화면 · 다시 접속). 접속이 없어도 성공이다. 돌아온 시점에는 뷰어 net 이 사라져 있다 —
/// 바로 이어지는 connect 가 깨끗이 시작한다.
#[tauri::command(async)]
pub fn remote_viewer_disconnect(webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    viewer_net_disconnect(webview.label(), session_id)
}

/// 클립보드 텍스트 자동 동기화(§7.7)의 조건 — 이 탭이 지금 보이는가(창에서 고른 탭이고 창이 숨지 않았다) · 탭의 토글이 켜졌는가.
/// 보낼지는 Rust 가 창의 포커스 · 제어 접속과 함께 정한다(remote_viewer_clipboard.rs). 그 탭의 주인 창만 부를 수 있다.
#[tauri::command(async)]
pub fn remote_viewer_clipboard_sync(app: AppHandle, webview: tauri::Webview, session_id: u64, visible: bool, enabled: bool) -> Result<(), IpcError> {
    viewer_clipboard_view(webview.label(), session_id, visible, enabled)?;
    // 폴링이 창 수준 포커스를 읽을 앱 손잡이 — 대상이 되려면 그 탭의 창이 먼저 여기를 불러야 하므로 그 전에는 쓸 일이 없다
    crate::remote_viewer_clipboard::remember_viewer_clipboard_app(&app);
    Ok(())
}

/// 탭 닫기 = 그 접속 끊기. 이미 닫힌 탭이면 성공이다.
#[tauri::command(async)]
pub fn remote_viewer_close_tab(webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    viewer_tab_close(webview.label(), session_id)
}

/// 탭을 새 뷰어 창으로 띄운다 — 접속을 끊지 않고 승인도 다시 받지 않는다. 새 창이 그 세션에 새 Channel 로 붙고(`remote_viewer_connect`)
/// 영상은 키프레임부터 다시 받는다. 성공 답을 받은 뒤에 부른 창이 그 탭을 지운다. 새 창의 주소는 부른 창의 것이 아니라 메인 창의
/// origin 이다 — 부른 창의 스크립트가 자기 주소를 바꿔 두었을 수 있다.
#[tauri::command(async)]
pub fn remote_viewer_move_tab_to_new_window(app: AppHandle, webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    let url = main_window_app_url(&app)?;
    let caller = webview.label().to_string();
    let (window, tab) = move_viewer_tab_to_new_window(&caller, session_id)?;
    let title = text_remote::remote_viewer_window_title(&tab.host_name);
    build_remote_viewer_window(&app, window.clone(), url, title).inspect_err(|_| restore_viewer_tab_owner(session_id, &window, &caller))
}

/// 뷰어 창이 여는 새 창의 주소 — 부른 창의 것이 아니라 메인 창의 origin 이다(부른 창의 스크립트가 자기 주소를 바꿔 두었을 수 있다).
fn main_window_app_url(app: &AppHandle) -> Result<tauri::Url, IpcError> {
    let window_failed = |e: &dyn std::fmt::Display| IpcError::new(ErrorCode::Io, text_remote::remote_viewer_window_failed(e));
    let main = app.get_webview_window("main").ok_or_else(|| window_failed(&"the main window is gone"))?;
    let mut url = main.url().map_err(|e| window_failed(&e))?;
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// 그 탭의 원격 PC 파일 창을 연다(DOCS/remote-file-transfer-design.md §7 R-K9) — 뷰어 창이 아니라 별도 문서 창(`doc-fm-rd-<sessionId>`)이다:
/// 뷰어 창은 악성 호스트의 영상을 푸는 곳이라 거기에 로컬 파일 커맨드를 열지 않는다. 그 탭의 주인 창만, 호스트가 파일을 허락한
/// 접속(제어 세션 · `HelloAck.files`)에서만 연다. 같은 세션의 창이 이미 있으면 그 창을 올린다(문서 창의 싱글턴). 크기는 메인 창의
/// `openFileManagerWindow`(src/lib/floating.ts)와 같다.
#[tauri::command(async)]
pub fn remote_viewer_open_files(app: AppHandle, webview: tauri::Webview, session_id: u64) -> Result<(), IpcError> {
    let host_name = viewer_files_host_name(Some(webview.label()), session_id)?;
    remember_viewer_files_app(&app);
    let url = main_window_app_url(&app)?;
    crate::open_doc_window_now(&app, format!("fm-rd-{session_id}"), host_name, url.to_string(), Some((1240.0, 780.0)))
        .map_err(|e| IpcError::new(ErrorCode::Io, text_remote::remote_viewer_window_failed(&e)))
}

/// 뷰어 창을 닫는다. 창 플러그인의 close 를 그 창에 주지 않으려고 둔 커맨드다(그 권한은 라벨 인자로 메인 창도 닫는다).
/// 뷰어 창이 부르면 **그 창만**, 다른 창(메인 · e2e 정리)이 부르면 뷰어 창 전부를 닫는다 — 누가 불러도 닫히는 것은 뷰어 창뿐이다.
/// 그 창들의 탭(접속)은 Destroyed 훅이 끝낸다.
#[tauri::command(async)]
pub fn remote_viewer_close_window(app: AppHandle, webview: tauri::Webview) -> Result<(), IpcError> {
    let close_failed = |e: tauri::Error| IpcError::new(ErrorCode::Io, text_remote::remote_viewer_window_close_failed(&e));
    if is_remote_viewer_window_label(webview.label()) {
        return webview.window().close().map_err(close_failed);
    }
    for (label, window) in app.webview_windows() {
        if is_remote_viewer_window_label(&label) {
            window.close().map_err(close_failed)?;
        }
    }
    Ok(())
}

// ── 호스트 쪽(이 PC 를 받게 하기) — 전부 호스트 net 으로 간다 ────────────────

/// net 이 코드로 거절한 요청을 프런트가 그대로 보이는 오류로 바꾼다. 코드 이름은 `ErrorCode` 와 맞춰져 있고,
/// 대응이 없는 `InvalidViewerId` 는 "모양이 틀린 주소 문자열"인 `InvalidUrl` 로 보낸다.
fn host_control_failure_to_ipc_error(failure: HostControlFailure) -> IpcError {
    // 뷰어 ID 는 51자라 문장에 통째로 넣지 않는다 — 화면의 기기 행과 같은 끝자리로 가리킨다
    let target = failure.target.as_deref().map(|target| {
        if target.starts_with(VIEWER_ID_PREFIX) {
            format!("…{}", remote_id_tail(target))
        } else {
            target.to_string()
        }
    });
    let target = target.as_deref();
    let (code, message) = match failure.code {
        HostControlFailureCode::NotFound => (ErrorCode::NotFound, text_remote::remote_host_request_not_found(target)),
        HostControlFailureCode::AlreadyExists => (ErrorCode::AlreadyExists, text_remote::remote_host_request_already_exists(target)),
        HostControlFailureCode::Busy => (ErrorCode::Busy, text_remote::remote_host_request_busy().to_string()),
        HostControlFailureCode::PermissionDenied => (ErrorCode::PermissionDenied, text_remote::remote_host_request_permission_denied(target)),
        HostControlFailureCode::Unsupported => (ErrorCode::Unsupported, text_remote::remote_host_request_unsupported().to_string()),
        HostControlFailureCode::InvalidViewerId => (ErrorCode::InvalidUrl, text_remote::remote_host_request_invalid_viewer_id(target)),
        HostControlFailureCode::InvalidRelayUrl => (ErrorCode::InvalidUrl, text_remote::remote_host_request_invalid_relay_url(target)),
        HostControlFailureCode::Io => (ErrorCode::Io, text_remote::remote_host_request_io_failed(target)),
    };
    IpcError::new(code, message)
}

fn host_net_reply(app: &AppHandle, request: HostControlRequest) -> Result<HostControlReply, IpcError> {
    host_net_request(app, request)?.map_err(host_control_failure_to_ipc_error)
}

/// 응답 변형이 요청과 맞지 않는다 — 타입으로 묶여 있지 않아 커맨드마다 본다. 조용히 기본값을 돌려주지 않는다.
fn unexpected_host_net_reply(request: &str) -> IpcError {
    IpcError::new(ErrorCode::Network, text_remote::remote_host_net_unexpected_reply(request))
}

fn host_net_done(app: &AppHandle, request: HostControlRequest, request_name: &str) -> Result<(), IpcError> {
    match host_net_reply(app, request)? {
        HostControlReply::Done => Ok(()),
        _ => Err(unexpected_host_net_reply(request_name)),
    }
}

fn host_net_saved_peer(app: &AppHandle, request: HostControlRequest, request_name: &str) -> Result<RemoteHostPeer, IpcError> {
    match host_net_reply(app, request)? {
        HostControlReply::Peer { peer } => Ok(peer),
        _ => Err(unexpected_host_net_reply(request_name)),
    }
}

/// 저장된 값이 아니라 지금 실제 상태 — 설정의 상태 줄이 2초마다 묻는다.
#[tauri::command(async)]
pub fn remote_host_status(app: AppHandle) -> Result<RemoteHostStatusForUi, IpcError> {
    if let Some(status) = host_status_without_host_net(&app)? {
        return Ok(status);
    }
    if let Some(status) = crate::remote_host_link::host_status_while_logon_lease_starting(&app)? {
        return Ok(status);
    }
    match host_net_reply(&app, HostControlRequest::Status) {
        Ok(HostControlReply::Status { status }) => Ok(remote_host_status_for_ui(status)),
        Ok(_) => Err(unexpected_host_net_reply("Status")),
        // 이 조회가 처음으로 net 을 띄우다 승격 거부를 만났을 수 있다(앱 시작의 띄우기보다 먼저 온 조회)
        Err(failure) => host_status_without_host_net(&app)?.ok_or(failure),
    }
}

#[tauri::command(async)]
pub fn remote_host_config_get(app: AppHandle) -> Result<RemoteHostConfig, IpcError> {
    match host_net_reply(&app, HostControlRequest::ConfigGet)? {
        HostControlReply::Config { config } => Ok(config),
        _ => Err(unexpected_host_net_reply("ConfigGet")),
    }
}

/// 준 필드만 바꾼다(빠진 필드 = 그대로, `relayUrls: []` = 지움). 켬/끔의 정본은 net 의 host.json 이다(§9.4).
#[tauri::command(async)]
pub fn remote_host_config_set(app: AppHandle, patch: RemoteHostConfigPatch) -> Result<(), IpcError> {
    let turns_reception_off = patch.enabled == Some(false);
    let turns_reception_on = patch.enabled == Some(true);
    host_net_done(&app, HostControlRequest::ConfigSet { patch }, "ConfigSet")?;
    // 받기를 켰다 — 소프트웨어 인코더(Cisco OpenH264)가 없으면 뒤에서 받는다. 켜기는 그것을 기다리지 않는다
    if turns_reception_on {
        crate::remote_openh264_codec::sync_cisco_openh264_in_background(&app);
    }
    // 받기 끄기는 로그온 화면까지 끈다(remote-logon-screen §3.3 내리는 변경) — 다시 켜면 [다시 맞추기](승격)가 사본을 새로 쓴다
    if turns_reception_off {
        crate::remote_logon_lease::propagate_logon_revoke(LogonRevokeRequest::Disable);
    }
    Ok(())
}

/// 설정 › 원격의 Cisco OpenH264 줄.
#[tauri::command(async)]
pub fn remote_openh264_status(app: AppHandle) -> Result<crate::remote_openh264_codec::RemoteOpenh264Status, IpcError> {
    crate::remote_openh264_codec::cisco_openh264_status(&app)
}

/// [지금 받기] · [다시 시도] — 받기가 끝날 때까지 기다린다(뒤에서 받는 중이면 그것을).
#[tauri::command(async)]
pub async fn remote_openh264_fetch(app: AppHandle) -> Result<crate::remote_openh264_codec::RemoteOpenh264Status, IpcError> {
    crate::remote_openh264_codec::fetch_cisco_openh264(&app).await?;
    crate::remote_openh264_codec::cisco_openh264_status(&app)
}

#[tauri::command(async)]
pub fn remote_host_address(app: AppHandle) -> Result<RemoteHostAddress, IpcError> {
    match host_net_reply(&app, HostControlRequest::Address)? {
        HostControlReply::Address { address } => {
            crate::remote_logon_lease::note_host_address(&address);
            Ok(address)
        }
        _ => Err(unexpected_host_net_reply("Address")),
    }
}

#[tauri::command(async)]
pub fn remote_host_peers(app: AppHandle) -> Result<Vec<RemoteHostPeer>, IpcError> {
    match host_net_reply(&app, HostControlRequest::Peers)? {
        HostControlReply::Peers { peers } => Ok(peers),
        _ => Err(unexpected_host_net_reply("Peers")),
    }
}

#[tauri::command(async)]
pub fn remote_host_peer_add(app: AppHandle, viewer_id: String, name: String, allow_control: bool) -> Result<RemoteHostPeer, IpcError> {
    host_net_saved_peer(&app, HostControlRequest::PeerAdd { viewer_id, name, allow_control }, "PeerAdd")
}

/// `logon_access`: None = 그대로. 켜기는 host.json 에만 적는다 — 서비스 사본에 넣는 것은 UI 가 이어서 부르는 승격 `enable` · `refresh` 다
/// (remote-logon-screen §3.3). 꺼지면(직접 끄기 · 바로 접속 · 제어 끄기에 묶여 꺼짐) 사본에서도 뺀다.
#[tauri::command(async)]
pub fn remote_host_peer_update(app: AppHandle, viewer_id: String, name: String, allow_control: bool, auto_approve: bool, logon_access: Option<bool>) -> Result<RemoteHostPeer, IpcError> {
    let had_logon_access = crate::remote_logon_lease::host_peer_had_logon_access(&app, &viewer_id);
    let peer = host_net_saved_peer(&app, HostControlRequest::PeerUpdate { viewer_id, name, allow_control, auto_approve, logon_access }, "PeerUpdate")?;
    if had_logon_access && !peer.logon_access {
        crate::remote_logon_lease::propagate_logon_revoke(LogonRevokeRequest::RevokePeer { viewer_id: peer.viewer_id.clone() });
    }
    Ok(peer)
}

#[tauri::command(async)]
pub fn remote_host_peer_remove(app: AppHandle, viewer_id: String) -> Result<(), IpcError> {
    let had_logon_access = crate::remote_logon_lease::host_peer_had_logon_access(&app, &viewer_id);
    host_net_done(&app, HostControlRequest::PeerRemove { viewer_id: viewer_id.clone() }, "PeerRemove")?;
    if had_logon_access {
        crate::remote_logon_lease::propagate_logon_revoke(LogonRevokeRequest::RevokePeer { viewer_id });
    }
    Ok(())
}

/// 승인 창의 응답. 제어를 꺼 둔 기기에 대한 `control` 은 net 이 거절한다 — 화면의 버튼 숨김에 기대지 않는다.
#[tauri::command(async)]
pub fn remote_host_session_decide(app: AppHandle, request_id: String, decision: RemoteApprovalDecision, remember: bool) -> Result<(), IpcError> {
    host_net_done(&app, HostControlRequest::SessionDecide { request_id, decision, remember }, "SessionDecide")
}

#[tauri::command(async)]
pub fn remote_host_session_stop(app: AppHandle, session_id: String) -> Result<(), IpcError> {
    host_net_done(&app, HostControlRequest::SessionStop { session_id }, "SessionStop")
}

#[tauri::command(async)]
pub fn remote_host_audit_tail(app: AppHandle, limit: u32) -> Result<Vec<RemoteAuditEntry>, IpcError> {
    match host_net_reply(&app, HostControlRequest::AuditTail { limit })? {
        HostControlReply::Audit { entries } => Ok(entries),
        _ => Err(unexpected_host_net_reply("AuditTail")),
    }
}

/// 같은 기기의 승인 요청 알림 사이 최소 간격 — 접속과 끊기를 되풀이하는 기기가 알림과 스레드를 요청 수만큼 만들지 못하게 한다.
/// 값은 가정이다: 토스트 하나가 떠 있는 시간(Windows 기본 약 7초)보다 길어 같은 기기의 알림이 겹쳐 쌓이지 않고, 호스트 net 이
/// 거절 · 시간 초과 뒤 그 기기를 묶는 30초(`APPROVAL_COOLDOWN_AFTER_REJECT_MS`)보다 짧아 그 뒤의 재요청은 가리지 않는다.
const REMOTE_APPROVAL_NOTIFICATION_MIN_INTERVAL: Duration = Duration::from_secs(10);

/// 이 기기의 요청을 지금 알려도 되는가 — 된다면 알린 것으로 적는다. `last_shown` 에는 간격 안에 알린 기기만 남는다.
fn remote_approval_notification_is_due(last_shown: &mut HashMap<String, Instant>, viewer_id: &str, now: Instant) -> bool {
    last_shown.retain(|_, shown_at| now.duration_since(*shown_at) < REMOTE_APPROVAL_NOTIFICATION_MIN_INTERVAL);
    if last_shown.contains_key(viewer_id) {
        return false;
    }
    last_shown.insert(viewer_id.to_string(), now);
    true
}

/// 승인 요청이 오면 OS 알림을 띄운다(§5.4) — 앱이 뒤에 있으면 메인 창의 승인 모달을 못 보고, 호스트 net 이 60초 뒤
/// 스스로 거절한다. 링크가 프런트로 보내는 이벤트를 Rust 에서도 듣는다(payload 가 같다). setup 에서 한 번 부른다.
pub(crate) fn notify_remote_host_approval_requests(app: &AppHandle) {
    let listener_app = app.clone();
    let last_shown = Mutex::new(HashMap::<String, Instant>::new());
    app.listen(REMOTE_HOST_APPROVAL_EVENT, move |event| match serde_json::from_str::<Option<RemoteHostApprovalRequest>>(event.payload()) {
        // 이 콜백은 이벤트를 낸 스레드(호스트 net 의 응답을 나르는 읽기 스레드)에서 돈다 — 창 포커스 조회와 토스트(COM)로 붙잡지 않는다
        Ok(Some(request)) => {
            // 스레드를 만들기 전에 거른다. 메인 창을 보고 있어 띄우지 않은 요청도 알린 것으로 친다 — 포커스는 저 스레드에서만 묻는다
            if !remote_approval_notification_is_due(&mut last_shown.lock().unwrap_or_else(|e| e.into_inner()), &request.viewer_id, Instant::now()) {
                log::debug!("[remote] approval request notification skipped — this device was notified less than {}s ago", REMOTE_APPROVAL_NOTIFICATION_MIN_INTERVAL.as_secs());
                return;
            }
            let app = listener_app.clone();
            std::thread::spawn(move || show_remote_approval_notification(&app, &request.name));
        }
        // 미결 요청이 사라졌다(응답 · 시간 초과 · 상대가 끊음)
        Ok(None) => {}
        Err(e) => log::warn!("[remote] the approval event payload is not an approval request: {e}"),
    });
}

fn show_remote_approval_notification(app: &AppHandle, device_name: &str) {
    // 샤드 테스트 앱의 가짜 승인 요청이 사용자 화면에 알림을 띄우지 않게 한다
    if crate::is_e2e_shard_instance() {
        return;
    }
    // 메인 창을 보고 있으면 승인 모달이 이미 눈앞에 있다. 포커스를 못 물으면 안 보고 있는 것으로 친다(알림이 한 번 더 뜰 뿐이다)
    if app.get_webview_window("main").is_some_and(|main| main.is_focused().unwrap_or(false)) {
        return;
    }
    let (title, body) = (text_remote::remote_approval_notification_title(), text_remote::remote_approval_notification_body(device_name));
    // Windows 는 앱 아이콘이 붙는 직접 토스트(notifications.rs), 그 밖은 알림 플러그인 — 프런트의 알림과 같은 갈래다
    #[cfg(windows)]
    let shown = crate::notifications::notify_os(app.clone(), title.to_string(), body);
    #[cfg(not(windows))]
    let shown = {
        use tauri_plugin_notification::NotificationExt;
        app.notification().builder().title(title).body(body).show()
    };
    match shown {
        Ok(()) => log::info!("[remote] approval request notification shown"),
        Err(e) => log::warn!("[remote] could not show the approval request notification: {e}"),
    }
}

#[cfg(test)]
mod tests {
    /// Linux 뷰어 창은 incognito 가 아니라 따로 둔 data_directory 로 저장소를 가른다(`isolate_remote_viewer_web_storage` 주석의
    /// 2026-12-02 사고). Linux 에서 도는 e2e 가 없어 Windows 의 테스트는 이 조합을 잡지 못한다 — 소스를 읽어 단언한다.
    #[test]
    fn the_linux_viewer_window_isolates_storage_with_its_own_data_directory_not_incognito() {
        let source = include_str!("remote.rs");
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let body_of = |name: &str| -> &str {
            let start = production.find(&format!("fn {name}")).unwrap_or_else(|| panic!("{name} is gone"));
            let end = start + production[start..].find("\n}\n").expect("end of the fn");
            &production[start..end]
        };
        let incognito = format!(".incog{}(", "nito");
        // incognito 는 격리 함수의 "Linux 가 아닐 때" 갈래 한 곳뿐이다 — 창 만들기에 직접 붙이면 Linux 가 다시 빈 화면이 된다
        assert_eq!(production.matches(&incognito).count(), 1, "incognito is set somewhere other than isolate_remote_viewer_web_storage");
        let isolate = body_of("isolate_remote_viewer_web_storage");
        assert!(isolate.contains(&format!("None => builder{incognito}true)")), "{isolate}");
        assert!(isolate.contains("Some(dir) => builder.data_directory(dir)"), "{isolate}");
        let build = body_of("build_remote_viewer_window");
        assert!(build.contains("isolate_remote_viewer_web_storage(builder, linux_web_storage)"), "{build}");
        assert!(build.contains("remote_viewer_linux_web_storage_dir(app)?"), "{build}");
        let dir = body_of("remote_viewer_linux_web_storage_dir");
        assert!(dir.contains("cfg!(target_os = \"linux\")") && dir.contains("REMOTE_VIEWER_LINUX_WEB_STORAGE_DIR"), "{dir}");
    }

    use super::*;
    use gpv_remote_core::host_address::{encode_host_address, encode_viewer_id, ENDPOINT_ID_BYTES};

    fn decoded_address(seed: u8, relay_urls: &[&str]) -> DecodedHostAddress {
        DecodedHostAddress { endpoint_id: [seed; ENDPOINT_ID_BYTES], relay_urls: relay_urls.iter().map(|url| url.to_string()).collect() }
    }

    #[test]
    fn viewer_hosts_are_keyed_by_host_id_and_re_adding_overwrites_name_and_relays() {
        let mut hosts = Vec::new();
        let office = upsert_remote_viewer_host(&mut hosts, decoded_address(1, &["https://relay.example.com"]), "office", 1_000);
        let home = upsert_remote_viewer_host(&mut hosts, decoded_address(2, &[]), "home", 2_000);
        assert_eq!(office.host_id, encode_endpoint_id(&[1; ENDPOINT_ID_BYTES]));
        assert_eq!((office.added_at_ms, office.last_connected_at_ms), (1_000, None));
        assert_ne!(office.host_id, home.host_id);
        assert_eq!(hosts, [office.clone(), home.clone()]);

        // 같은 호스트의 주소를 다시 붙여 넣으면 항목이 늘지 않고, 이름·릴레이만 바뀌며 시각은 남는다
        hosts[0].last_connected_at_ms = Some(1_500);
        let moved = upsert_remote_viewer_host(&mut hosts, decoded_address(1, &["https://new-relay.example.com"]), "office (new relay)", 9_000);
        assert_eq!(hosts.len(), 2);
        assert_eq!(moved, hosts[0]);
        assert_eq!((moved.name.as_str(), moved.relay_urls.as_slice()), ("office (new relay)", ["https://new-relay.example.com".to_string()].as_slice()));
        assert_eq!((moved.added_at_ms, moved.last_connected_at_ms), (1_000, Some(1_500)));

        let renamed = edit_remote_viewer_host(&mut hosts, &home.host_id, "home pc", vec!["https://relay.example.org".into()]).unwrap();
        assert_eq!(renamed, hosts[1]);
        assert_eq!((renamed.name.as_str(), renamed.added_at_ms), ("home pc", 2_000));
        assert_eq!(hosts[0], moved, "editing one host must not touch another");
        assert_eq!(edit_remote_viewer_host(&mut hosts, "no-such-host", "x", vec![]), None);
    }

    // 아래 JSON 은 `src/lib/ipc.ts` 의 `RemoteViewerHost` 다 — 필드를 바꾸면 TS 타입도 같은 커밋에서 바꾼다.
    #[test]
    fn viewer_host_keeps_the_json_shape_of_the_ipc_ts_type() {
        let host = RemoteViewerHost { host_id: "AAAA".into(), name: "office".into(), relay_urls: vec!["https://relay.example.com".into()], added_at_ms: 1_700_000_000_000, last_connected_at_ms: None, peer_minor: None, peer_app: None };
        // peerMinor · peerApp 전의 remote-hosts.json 줄은 둘 다 None(판 모름)으로 읽힌다
        let before_peer_version = r#"{"hostId":"AAAA","name":"office","relayUrls":["https://relay.example.com"],"addedAtMs":1700000000000,"lastConnectedAtMs":null}"#;
        assert_eq!(serde_json::from_str::<RemoteViewerHost>(before_peer_version).unwrap(), host);
        let json = r#"{"hostId":"AAAA","name":"office","relayUrls":["https://relay.example.com"],"addedAtMs":1700000000000,"lastConnectedAtMs":null,"peerMinor":null,"peerApp":null}"#;
        assert_eq!(serde_json::to_string(&host).unwrap(), json);
        let connected = RemoteViewerHost { last_connected_at_ms: Some(5), peer_minor: Some(1), peer_app: Some("0.30.0".into()), ..host };
        let json = serde_json::to_string(&connected).unwrap();
        assert!(json.ends_with(r#""lastConnectedAtMs":5,"peerMinor":1,"peerApp":"0.30.0"}"#), "{json}");
        assert_eq!(serde_json::from_str::<RemoteViewerHost>(&json).unwrap(), connected);
        let behind = RemoteViewerHostBehind { host_id: "AAAA".into(), name: "office".into(), peer_app: None, peer_minor: Some(0), last_connected_at_ms: Some(5) };
        assert_eq!(serde_json::to_string(&behind).unwrap(), r#"{"hostId":"AAAA","name":"office","peerApp":null,"peerMinor":0,"lastConnectedAtMs":5}"#);
    }

    /// 업데이트 전 경고에 넣을 호스트 — 판이 이 PC 보다 낮았거나 모르는 것만(접속한 적 없는 것도 판 모름), 최근에 접속한 것부터.
    #[test]
    fn remote_viewer_hosts_behind_are_older_or_unknown_most_recent_first() {
        let host = |name: &str, last_connected_at_ms: Option<u64>, peer_minor: Option<u16>| RemoteViewerHost {
            host_id: name.to_string(),
            name: name.to_string(),
            relay_urls: Vec::new(),
            added_at_ms: 1,
            last_connected_at_ms,
            peer_minor,
            peer_app: peer_minor.map(|minor| format!("0.{minor}.0")),
        };
        let hosts = [
            host("never", None, None),
            host("old-r0", Some(10), None),
            host("v029", Some(30), Some(0)),
            host("same", Some(40), Some(1)),
            host("newer", Some(50), Some(2)),
            host("v029-recent", Some(60), Some(0)),
        ];
        let names = |our_minor| select_remote_viewer_hosts_behind(&hosts, our_minor).into_iter().map(|host| host.name).collect::<Vec<_>>();
        assert_eq!(names(1), ["v029-recent", "v029", "old-r0", "never"]);
        assert_eq!(names(2), ["v029-recent", "same", "v029", "old-r0", "never"]);
        assert_eq!(names(0), ["old-r0", "never"]);
        let first = &select_remote_viewer_hosts_behind(&hosts, 1)[0];
        assert_eq!((first.peer_minor, first.peer_app.as_deref(), first.last_connected_at_ms), (Some(0), Some("0.0.0"), Some(60)));
        assert!(select_remote_viewer_hosts_behind(&[], 1).is_empty());
    }

    /// 접속할 때마다 그 접속의 판으로 덮는다 — 경고 목록(`select_remote_viewer_hosts_behind`)의 재료다.
    #[test]
    fn a_connection_records_the_hosts_own_minor_and_app_and_overwrites_the_last_one() {
        let mut host = RemoteViewerHost {
            host_id: "AAAA".into(),
            name: "office".into(),
            relay_urls: Vec::new(),
            added_at_ms: 1,
            last_connected_at_ms: None,
            peer_minor: None,
            peer_app: None,
        };
        record_remote_viewer_host_connection(&mut host, 10, 1, Some("0.30.0"));
        assert_eq!((host.last_connected_at_ms, host.peer_minor, host.peer_app.as_deref()), (Some(10), Some(1), Some("0.30.0")));
        assert!(select_remote_viewer_hosts_behind(std::slice::from_ref(&host), 1).is_empty());
        // 같은 호스트가 옛 판(앱 판을 싣지 않는 v0.29.0 이하)으로 돌아왔다 — 새 판 기록이 남지 않는다
        record_remote_viewer_host_connection(&mut host, 20, 0, None);
        assert_eq!((host.last_connected_at_ms, host.peer_minor, host.peer_app.as_deref()), (Some(20), Some(0), None));
        assert_eq!(select_remote_viewer_hosts_behind(std::slice::from_ref(&host), 1).len(), 1);
        // 판 글자가 아닌 앱 판은 남기지 않는다
        record_remote_viewer_host_connection(&mut host, 30, 1, Some("0.30.0\r\n<b>"));
        assert_eq!((host.peer_minor, host.peer_app), (Some(1), None));
    }

    #[test]
    fn a_saved_host_becomes_the_address_string_the_viewer_net_decodes() {
        let saved = |host_id: &str, relay_urls: &[&str]| RemoteViewerHost {
            host_id: host_id.to_string(),
            name: "office".into(),
            relay_urls: relay_urls.iter().map(|url| url.to_string()).collect(),
            added_at_ms: 1,
            last_connected_at_ms: None,
            peer_minor: None,
            peer_app: None,
        };
        let host_id = encode_endpoint_id(&[9; ENDPOINT_ID_BYTES]);
        let address = saved_remote_viewer_host_address(&saved(&host_id, &["https://relay.example.com"])).unwrap();
        // 뷰어 net 은 Start.host 를 decode_host_address 로 푼다 — 저장할 때 받은 것과 같은 호스트·릴레이가 나와야 한다
        assert_eq!(decode_host_address(&address), Ok(decoded_address(9, &["https://relay.example.com"])));

        // 손으로 고친 remote-hosts.json: 릴레이 URL 이 규칙 밖이거나 hostId 가 키가 아니면 뷰어 net 을 띄우기 전에 거절한다
        for unusable in [saved(&host_id, &["http://relay.example.com"]), saved(&host_id, &["https://10.0.0.1:8443"]), saved("not-a-host-key", &[]), saved("", &[])] {
            assert_eq!(saved_remote_viewer_host_address(&unusable).map_err(|e| e.code), Err(ErrorCode::InvalidUrl), "{unusable:?}");
        }
    }

    // 아래 JSON 은 `src/lib/ipc.ts` 의 `RemoteViewerBootstrap` · `RemoteViewerTab` · `RemoteViewerWindowEvent` · `RemoteViewerLastDrawnFrame` 이다 — 바꾸면 TS 타입도 같은 커밋에서 바꾼다.
    #[test]
    fn viewer_window_types_keep_the_json_shape_of_the_ipc_ts_types() {
        let bootstrap = RemoteViewerBootstrap { ui_language: "ko".into(), theme: "darcula".into(), max_width: 3840, max_height: 2160 };
        assert_eq!(serde_json::to_string(&bootstrap).unwrap(), r#"{"uiLanguage":"ko","theme":"darcula","maxWidth":3840,"maxHeight":2160}"#);
        let tab = RemoteViewerTab { session_id: 7, host_name: "office".into(), want: RemotePermission::Control, video_mode: true };
        assert_eq!(serde_json::to_string(&tab).unwrap(), r#"{"sessionId":7,"hostName":"office","want":"control","videoMode":true}"#);
        assert_eq!(
            serde_json::to_string(&RemoteViewerWindowEvent::FocusTab { tab }).unwrap(),
            r#"{"type":"focusTab","tab":{"sessionId":7,"hostName":"office","want":"control","videoMode":true}}"#
        );
        assert_eq!(
            serde_json::to_string(&RemoteViewerWindowEvent::ClipboardTooLarge { session_id: 7, bytes: 200_000 }).unwrap(),
            r#"{"type":"clipboardTooLarge","sessionId":7,"bytes":200000}"#
        );
        let drawn: Option<RemoteViewerLastDrawnFrame> = serde_json::from_str(r#"{"runId":3,"tsMs":41250}"#).unwrap();
        assert_eq!(drawn.map(|frame| (frame.run_id, frame.ts_ms)), Some((3, 41_250)));
        // 첫 프레임을 그리기 전에는 null 이 온다
        assert!(serde_json::from_str::<Option<RemoteViewerLastDrawnFrame>>("null").unwrap().is_none());
    }

    #[test]
    fn id_tail_is_the_last_twelve_characters_like_the_frontend() {
        let viewer_id = encode_viewer_id(&[7; ENDPOINT_ID_BYTES]);
        assert_eq!(remote_id_tail(&viewer_id), &viewer_id[viewer_id.len() - 12..]);
        assert_eq!(remote_id_tail(&format!("  {viewer_id}\r\n")), &viewer_id[viewer_id.len() - 12..]);
        assert_eq!(remote_id_tail("short"), "short");
        assert_eq!(remote_id_tail(""), "");
        // 글자 경계에서 자른다 — 바이트로 자르면 한글 이름이 섞인 대상에서 패닉한다
        assert_eq!(remote_id_tail("가나다라마바사아자차카타파하"), "다라마바사아자차카타파하");
    }

    #[test]
    fn viewer_id_tool_output_must_be_a_viewer_id() {
        let viewer_id = encode_viewer_id(&[7; ENDPOINT_ID_BYTES]);
        assert_eq!(parse_remote_viewer_id_output(true, &format!("{viewer_id}\r\n"), ""), Ok(viewer_id.clone()));
        // 성공으로 끝났어도 뷰어 ID 가 아닌 출력은 받지 않는다(호스트 주소 · 빈 출력 · 잡음)
        let host_address = encode_host_address(&decoded_address(7, &[])).unwrap();
        assert!(parse_remote_viewer_id_output(true, &host_address, "").is_err());
        assert!(parse_remote_viewer_id_output(true, "", "").is_err());
        assert!(parse_remote_viewer_id_output(true, &format!("warning\n{viewer_id}\n"), "").is_err());
        // 실패면 stderr 의 마지막 줄이 사유다 — stdout 에 무엇이 찍혔든 쓰지 않는다
        assert_eq!(parse_remote_viewer_id_output(false, &viewer_id, "starting\nkey file is not writable\n\n"), Err("key file is not writable".to_string()));
        assert_eq!(parse_remote_viewer_id_output(false, "", ""), Err("no error output".to_string()));
    }

    #[test]
    fn approval_notifications_are_spaced_per_device() {
        let (desk, laptop) = (encode_viewer_id(&[7; ENDPOINT_ID_BYTES]), encode_viewer_id(&[8; ENDPOINT_ID_BYTES]));
        let mut last_shown = HashMap::new();
        let start = Instant::now();
        let just_before = REMOTE_APPROVAL_NOTIFICATION_MIN_INTERVAL - Duration::from_millis(1);
        assert!(remote_approval_notification_is_due(&mut last_shown, &desk, start));
        // 접속 → 끊기 → 재접속을 되풀이하는 기기: 요청은 매번 오지만 알림은 간격당 한 번이다
        for nth in 1..=1_000u64 {
            assert!(!remote_approval_notification_is_due(&mut last_shown, &desk, start + Duration::from_millis(nth)), "{nth}");
        }
        assert!(!remote_approval_notification_is_due(&mut last_shown, &desk, start + just_before));
        // 다른 기기의 요청은 그 기기 때문에 묻히지 않는다
        assert!(remote_approval_notification_is_due(&mut last_shown, &laptop, start + just_before));
        // 간격은 마지막으로 **띄운** 알림부터 잰다 — 막힌 요청이 간격을 늘리지 않는다
        assert!(remote_approval_notification_is_due(&mut last_shown, &desk, start + REMOTE_APPROVAL_NOTIFICATION_MIN_INTERVAL));
        // 표에는 간격 안에 알린 기기만 남는다
        assert!(remote_approval_notification_is_due(&mut last_shown, &desk, start + REMOTE_APPROVAL_NOTIFICATION_MIN_INTERVAL * 3));
        assert_eq!(last_shown.len(), 1);
    }

    #[test]
    fn host_net_failure_codes_map_to_ipc_error_codes_with_the_target_in_the_message() {
        let viewer_id = encode_viewer_id(&[7; ENDPOINT_ID_BYTES]);
        let tail = &viewer_id[viewer_id.len() - 12..];
        let error_of = |code, target: Option<&str>| host_control_failure_to_ipc_error(HostControlFailure { code, target: target.map(str::to_string) });

        for (code, expected) in [
            (HostControlFailureCode::NotFound, ErrorCode::NotFound),
            (HostControlFailureCode::AlreadyExists, ErrorCode::AlreadyExists),
            (HostControlFailureCode::Busy, ErrorCode::Busy),
            (HostControlFailureCode::PermissionDenied, ErrorCode::PermissionDenied),
            (HostControlFailureCode::Unsupported, ErrorCode::Unsupported),
            (HostControlFailureCode::InvalidViewerId, ErrorCode::InvalidUrl),
            (HostControlFailureCode::InvalidRelayUrl, ErrorCode::InvalidUrl),
            (HostControlFailureCode::Io, ErrorCode::Io),
        ] {
            let error = error_of(code, None);
            assert_eq!(error.code, expected, "{code:?}");
            assert!(!error.message.is_empty(), "{code:?}");
        }

        // 기기는 끝자리로, 그 밖의 대상(URL · 파일 이름)은 그대로 가리킨다
        let already = error_of(HostControlFailureCode::AlreadyExists, Some(&viewer_id));
        assert!(already.message.ends_with(&format!(": …{tail}")), "{}", already.message);
        assert!(!already.message.contains(&viewer_id));
        let bad_url = error_of(HostControlFailureCode::InvalidRelayUrl, Some("http://relay.example.com"));
        assert!(bad_url.message.ends_with(": http://relay.example.com"), "{}", bad_url.message);
        let no_file = error_of(HostControlFailureCode::Io, Some("host.json"));
        assert!(no_file.message.ends_with(": host.json"), "{}", no_file.message);
    }
}
