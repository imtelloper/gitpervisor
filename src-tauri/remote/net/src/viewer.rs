//! `--viewer` 모드(설계서 §4.5, §6.5, §8.5): 세션 하나를 하고 끝난다. GUI 는 화면을 그리고 키를 잡을 뿐이고,
//! QUIC 은 이 프로세스에만 있다 — 터미널과 비밀번호를 쥔 GUI 의 메모리에 인터넷 바이트가 닿지 않는다.
//!
//! 호스트는 믿지 않는다. 영상 스트림의 해상도는 머리의 숫자가 아니라 avcC 의 SPS 로 재고, 프레임마다 NAL 사슬을 걸어
//! 파라미터 세트가 끼어 있으면 끊는다(M0 V4 — `core::avc` 머리 주석).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpv_remote_core::avc::{avc_stream_shape, check_avcc_frame_carries_no_parameter_sets};
use gpv_remote_core::host_address::decode_host_address;
use gpv_remote_core::key_fixups::{swap_alt_meta_key_code, MacCapsLockAction, MacCapsLockHangulToggle, MacMetaKeyupFixup};
use gpv_remote_core::link_health::{ViewerLinkHealth, ViewerLinkHealthTracker, VIEWER_PING_INTERVAL_MS};
use gpv_remote_core::local_frame::{encode_local_video_frame, encode_local_view_video_frame, GuiToViewerNetMessage, LocalFrameKind, RemoteViewerDisconnectReason, RemoteViewerLinkState, ViewerNetToGuiMessage};
use gpv_remote_core::peer_text::{sanitize_peer_text, PEER_TEXT_MAX_CHARS};
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::{
    clipboard_text_is_sendable, decode_video_frame_meta, remote_extra_view_is_valid, remote_peer_app_version, REMOTE_EXTRA_VIEWS_MAX, RemoteHostNoticeKind, video_frame_payload_len, HostToViewerMessage, RemoteConnectionPath, RemoteCursorImage, RemoteDisplay, RemoteDisplayThumbnail, RemoteHostNotice, RemoteInputEvent, RemoteOs, RemotePermission, RemoteScreenProfile, retain_sane_display_modes,
    RemoteSessionEndReason, RemoteVideoStreamHeader, ViewerToHostMessage, REMOTE_ALPN, REMOTE_WIRE_MINOR, SCREEN_STREAM_HEADER_MAX_BYTES, VIDEO_ACK_INTERVAL_MS, VIDEO_FRAME_META_BYTES,
    WIRE_LEN_PREFIX_BYTES,
};
use gpv_screen_codec::{screen_stream_codec_name, screen_stream_size, SCREEN_CODEC_LARGE_BLOCK_NAME, SCREEN_CODEC_NAME, SCREEN_CODEC_VIDEO_NAME};
use iroh::endpoint::{ConnectError, ConnectingError, Connection, ConnectionError, RecvStream, TransportErrorCode};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayUrl, Watcher as _};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::sync::mpsc;

use crate::conn_log::{conn_log_value, conn_path_detail, conn_path_name, conn_stats_detail, RemoteConnLog, CONN_STATS_LOG_INTERVAL_MS};
use crate::host_session::close_after_last_message;
use crate::net_endpoint::{bind_remote_endpoint, close_remote_endpoint, load_or_create_secret_key_file, relay_map_from_urls, secret_key_from_text, selected_connection_path, RelayCertificateTrust};
use crate::viewer_files::ViewerFileSession;
use crate::remote_frame_io::{decode_local_json_message, local_json_frame, open_local_link, read_control_message, read_frame_prefix, read_local_frame, write_control_message, write_frame_bytes, LocalLinkOpenError};
use crate::{REMOTE_NET_EXIT_FAILURE, REMOTE_NET_EXIT_OK, REMOTE_NET_EXIT_VERSION_MISMATCH};

/// iroh 의 `connect()` 는 릴레이 거절 · 릴레이 불통 · 호스트 없음을 가리지 않고 30초 뒤 "timed out" 하나로 끝난다(M0 N5).
/// 그래서 기한은 여기서 재고, 원인은 릴레이 상태에서 읽는다.
pub const VIEWER_CONNECT_TIMEOUT_MS: u64 = 20_000;
/// 인계 재접속(`ViewerStart.handover`)의 다이얼 하나에 주는 시간. 인계 공백에는 새 호스트 net 이 아직 릴레이에 없어 Initial 이
/// 버려지고, 한 다이얼 안의 재전송은 PTO 지수 백오프로 벌어진다 — 로컬 릴레이에서 호스트를 늦게 띄워 재면 다이얼 시작 뒤 4.4 · 7.6 ·
/// 11.8초에만 닿았다(relay_session 의 `a_handover_reconnect_…`). 그래서 호스트가 선 뒤에도 수 초를 더 기다렸다(0.95.13 VM: Bye →
/// 첫 화면 13초, quic 12.2초). 버리고 새로 걸면 PTO 가 처음부터 다시 시작한다.
const VIEWER_HANDOVER_DIAL_ATTEMPT_MS: u64 = 2_000;
/// 인계 재접속에서 다이얼을 버리고 새로 거는 횟수 — 앞 10초만 끊는다.
const VIEWER_HANDOVER_REDIALS_MAX: u32 = 5;
const VIEWER_RELAY_STATUS_POLL_MS: u64 = 250;
/// 경로 폴링 틱 — 링크 상태의 `Ping` 도 이 틱에 얹는다.
const VIEWER_PATH_POLL_MS: u64 = VIEWER_PING_INTERVAL_MS;
/// GUI 로 가는 프레임 대기열. 영상 프레임이 4MiB 까지라 깊게 두지 않는다 — 차면 QUIC 읽기가 멈추고 호스트 송신이 막힌다(역압).
const VIEWER_GUI_QUEUE_FRAMES: usize = 8;
const VIEWER_HOST_MESSAGE_QUEUE: usize = 64;
/// 호스트가 고른 때에 GUI 로 가는 JSON 을 세는 창(`HostTimedGuiMessageWindow`).
const VIEWER_HOST_TIMED_WINDOW_MS: u64 = 10_000;
/// 창 하나에 받는 `HostNotice` · `PinRequired`. 알림은 호스트의 상태가 바뀔 때(승격 창 · 보안 데스크톱 · 인코더 교체) 한 건씩
/// 온다 — 창을 빠르게 오가도 초당 몇 건이다.
pub const VIEWER_HOST_NOTICES_PER_WINDOW_MAX: u32 = 50;
/// 창 하나에 받는 `CursorShape`(input-1 1단계) — 알림과 따로 센다. 호스트는 초당 10건까지만 보낸다(창당 100건).
pub const VIEWER_HOST_CURSOR_SHAPES_PER_WINDOW_MAX: u32 = 150;
/// 축소 화면은 호스트가 3초에 한 번 · 모니터마다 한 장 보낸다 — 모니터 16개를 쉬지 않고 청해도 넘지 않는 값.
pub const VIEWER_HOST_DISPLAY_THUMBNAILS_PER_WINDOW_MAX: u32 = 64;
/// 창 하나에 받는 영상 실행(= 영상 머리). 실행은 호스트가 캡쳐 자식을 다시 띄울 때 시작한다: 인코더 재시도가 0.2~2초 백오프로
/// 후보마다 2회 · 마지막 후보 5회, 품질 단 변경이 2초 간격, 뷰어가 청한 재개가 그 위에 얹힌다 — 겹쳐도 10초에 스물 남짓이다.
const VIEWER_VIDEO_RUNS_PER_WINDOW_MAX: u32 = 30;

pub struct ViewerNetOptions {
    pub app_version: String,
    pub key_file: PathBuf,
    pub relay_trust: RelayCertificateTrust,
}

/// 수식키 자리 바꿈과 macOS ⌘ 보정(§7.2). 호스트 OS(`HelloAck`)와 이 PC 의 OS 를 둘 다 아는 곳이 뷰어 net 이다.
pub struct ViewerKeyFixups {
    viewer_os: RemoteOs,
    host_os: RemoteOs,
    mac_meta_keyups: MacMetaKeyupFixup,
    mac_caps_lock: MacCapsLockHangulToggle,
}

impl ViewerKeyFixups {
    pub fn new(viewer_os: RemoteOs, host_os: RemoteOs) -> Self {
        Self { viewer_os, host_os, mac_meta_keyups: MacMetaKeyupFixup::new(), mac_caps_lock: MacCapsLockHangulToggle::new() }
    }

    pub fn apply(&mut self, events: Vec<RemoteInputEvent>) -> Vec<RemoteInputEvent> {
        let caps_lock_is_hangul = self.viewer_os == RemoteOs::Macos && self.host_os != RemoteOs::Macos;
        let mut fixed = Vec::with_capacity(events.len());
        for event in events {
            if let RemoteInputEvent::LockState { caps, num } = event {
                // Caps Lock 이 한/영인 조합에서는 뷰어의 Caps Lock 켜짐이 뜻이 없다(그 키는 HangulToggle 로 갔다) — 맞추면 호스트가
                // 대문자가 된다. Mac 키보드에는 Num Lock 이 없어 WebKit 이 주는 값은 뜻이 없다.
                let caps = if caps_lock_is_hangul { None } else { caps };
                let num = if self.viewer_os == RemoteOs::Macos { None } else { num };
                if caps.is_some() || num.is_some() {
                    fixed.push(RemoteInputEvent::LockState { caps, num });
                }
                continue;
            }
            let RemoteInputEvent::Key { code, down, repeat } = event else {
                fixed.push(event);
                continue;
            };
            if caps_lock_is_hangul {
                match self.mac_caps_lock.observe_key(&code, down) {
                    MacCapsLockAction::PassThrough => {}
                    MacCapsLockAction::HangulToggle => {
                        fixed.push(RemoteInputEvent::HangulToggle);
                        continue;
                    }
                    MacCapsLockAction::Swallow => continue,
                }
            }
            // ⌘ 를 누른 동안 macOS 뷰어는 일반 키의 keyup 을 받지 못한다 — ⌘ 가 떨어질 때 대신 만들어 보낸다
            let synthesized_ups = if self.viewer_os == RemoteOs::Macos { self.mac_meta_keyups.observe_key(&code, down) } else { Vec::new() };
            fixed.push(RemoteInputEvent::Key { code: swap_alt_meta_key_code(&code, self.viewer_os, self.host_os).to_string(), down, repeat });
            fixed.extend(synthesized_ups.iter().map(|code| RemoteInputEvent::Key { code: swap_alt_meta_key_code(code, self.viewer_os, self.host_os).to_string(), down: false, repeat: false }));
        }
        fixed
    }

    /// `ReleaseAll` 뒤 — 창 밖에서 떨어진 ⌘ 의 keyup 은 오지 않는다.
    pub fn forget_held_keys(&mut self) {
        self.mac_meta_keyups.reset();
        self.mac_caps_lock.reset();
    }
}

fn connection_error_of(error: &ConnectError) -> Option<&ConnectionError> {
    match error {
        ConnectError::Connection { source, .. } => Some(source),
        ConnectError::Connecting { source: ConnectingError::ConnectionError { source, .. }, .. } => Some(source),
        _ => None,
    }
}

/// 호스트가 핸드셰이크 전에 거절했는가(= 이 기기가 호스트의 페어 목록에 없다 — 사전 필터의 refuse).
fn host_refused_before_handshake(error: &ConnectError) -> bool {
    matches!(connection_error_of(error), Some(ConnectionError::ConnectionClosed(close)) if close.error_code == TransportErrorCode::CONNECTION_REFUSED)
}

/// 호스트의 릴레이가 이 기기를 받아 주지 않는가(allowlist — §11.1).
fn relay_refuses_this_viewer(endpoint: &Endpoint) -> bool {
    endpoint.home_relay_status().get().iter().any(|status| status.auth_denied_reason().is_some())
}

/// 상대가 준 문구는 제어·양방향 제어 문자를 지우고 잘라서 넘긴다(§8.3). 판 알림의 `detail` 은 판 글자만 남긴다 — 창이 "v{판}" 으로 그린다.
fn sanitized_host_notice(notice: RemoteHostNotice) -> RemoteHostNotice {
    let detail = match notice.kind {
        RemoteHostNoticeKind::HostOutdated | RemoteHostNoticeKind::ViewerOutdated => remote_peer_app_version(notice.detail.as_deref()),
        _ => notice.detail.map(|detail| sanitize_peer_text(&detail, PEER_TEXT_MAX_CHARS)),
    };
    RemoteHostNotice { kind: notice.kind, detail }
}

/// 호스트 판(`HelloAck.minor`)이 이 뷰어와 다르면 창에 띄울 알림 — 와이어로 오지 않고 뷰어 net 이 붙인다. 판이 낮아도 끊지 않는다:
/// 끊으면 먼저 올린 뷰어가 원격으로만 닿는 옛 호스트에 들어가 그 PC 를 올릴 길이 사라진다(remote-desktop-design §8.4). minor 는 상대가
/// 알아야 하는 것이 바뀔 때만 오르므로 패치마다 뜨지 않는다. `host_app` = 걸러 낸 호스트 앱 판(옛 호스트는 없다).
fn remote_peer_version_notice(host_minor: u16, host_app: Option<&str>) -> Option<RemoteHostNotice> {
    let kind = match host_minor.cmp(&REMOTE_WIRE_MINOR) {
        std::cmp::Ordering::Less => RemoteHostNoticeKind::HostOutdated,
        std::cmp::Ordering::Greater => RemoteHostNoticeKind::ViewerOutdated,
        std::cmp::Ordering::Equal => return None,
    };
    Some(RemoteHostNotice { kind, detail: host_app.map(str::to_string) })
}

/// 연결 오류를 로그에 적을 문구. QUIC 의 닫기 프레임에는 상대가 고른 사유 문구가 실리고 오류의 Display 가 그것을 그대로 잇는다 —
/// 줄바꿈이 든 문구는 GUI 가 줄 단위로 옮겨 적는 이 프로세스의 stderr 에 가짜 로그 줄을 만든다.
fn connect_failure_log_text(error: &dyn std::fmt::Display) -> String {
    sanitize_peer_text(&error.to_string(), PEER_TEXT_MAX_CHARS)
}

/// 호스트가 고른 때에 GUI 로 가는 JSON(`HostNotice` · `PinRequired` · 영상 머리)의 창당 건수. 이 메시지들은 영상의 역압 밖이라,
/// 묶지 않으면 호스트가 터미널을 쥔 GUI 의 이벤트 루프와 메모리를 회선 속도로 채운다. 넘긴 호스트는 규약 위반으로 끊는다.
struct HostTimedGuiMessageWindow {
    max_per_window: u32,
    window_started_ms: u64,
    in_window: u32,
}

impl HostTimedGuiMessageWindow {
    fn new(max_per_window: u32) -> Self {
        Self { max_per_window, window_started_ms: 0, in_window: 0 }
    }

    fn admit(&mut self, now_ms: u64) -> bool {
        if now_ms.saturating_sub(self.window_started_ms) >= VIEWER_HOST_TIMED_WINDOW_MS {
            self.window_started_ms = now_ms;
            self.in_window = 0;
        }
        self.in_window = self.in_window.saturating_add(1);
        self.in_window <= self.max_per_window
    }
}

/// 호스트의 제어 메시지 하나를 어떻게 다룰지.
#[derive(Debug, PartialEq, Eq)]
enum ViewerHostMessageAction {
    AskPin { attempts_left: u8 },
    End(RemoteViewerDisconnectReason),
    Connect { minor: u16, app: Option<String>, permission: RemotePermission, host_os: RemoteOs, displays: Vec<RemoteDisplay>, notices: Vec<RemoteHostNotice>, files: bool, auto_approved: bool, can_lock: bool },
    ShowNotice(RemoteHostNotice),
    ShowDisplays { displays: Vec<RemoteDisplay>, capture_display_id: Option<u32> },
    ReplyPong { nonce: u32 },
    /// 이 뷰어가 보낸 `Ping` 의 답 — 링크 상태(`link_health`)의 재료.
    HeardPong { nonce: u32 },
    /// 호스트의 클립보드 텍스트를 GUI 에 넘긴다(§7.7) — 제어 세션 · 상한 안인 것.
    ApplyClipboard(Redacted<String>),
    /// 호스트가 제어 세션을 보기 전용으로 낮췄다(session-7).
    LowerToView,
    /// 호스트 커서 모양을 창에 넘긴다 — 제어 세션 · 검사를 지난 픽셀만(`route_host_cursor_shape`).
    /// `hidden` = 원격 커서가 숨었다(§10-P) — 이때 `image` 는 없다.
    ShowCursorShape { id: u32, image: Option<RemoteCursorImage>, hidden: bool },
    /// 모니터 하나의 축소 화면을 창에 넘긴다 — 검사를 지난 픽셀만(`route_host_display_thumbnail`).
    ShowDisplayThumbnail { display_id: u32, image: Option<RemoteDisplayThumbnail> },
    /// 보조 화면이 끝났다(모니터를 새 창으로) — 그 창이 끝을 보인다.
    ShowViewEnded { view: u8 },
    Ignore,
}

/// 호스트의 `DisplayThumbnail` — 따로 센다(`VIEWER_HOST_DISPLAY_THUMBNAILS_PER_WINDOW_MAX`). 픽셀은 호스트가 보낸 것이라 크기 · 길이 ·
/// base64 가 틀리면 그림 없이 넘긴다(창은 그 카드의 기다림을 끝내고 모양만 그린다). 연결 전에는 받지 않는다.
fn route_host_display_thumbnail(granted: Option<RemotePermission>, display_id: u32, image: Option<RemoteDisplayThumbnail>, to_gui: &mut HostTimedGuiMessageWindow, now_ms: u64) -> ViewerHostMessageAction {
    use ViewerHostMessageAction as Action;
    if granted.is_none() {
        return Action::Ignore;
    }
    if !to_gui.admit(now_ms) {
        return Action::End(RemoteViewerDisconnectReason::ProtocolViolation);
    }
    Action::ShowDisplayThumbnail { display_id, image: image.filter(|image| image.rgb_bytes().is_some()) }
}

/// 호스트의 `CursorShape` — 알림과 따로 센다(`VIEWER_HOST_CURSOR_SHAPES_PER_WINDOW_MAX`). 뷰어 창에 닿는 픽셀은 호스트가 보낸 것이라
/// 크기 · 핫스팟 · 길이 · base64 가 하나라도 틀리면 넘기지 않는다. 제어 세션에서만 받는다(보기 전용은 뷰어 포인터를 쓰지 않는다).
fn route_host_cursor_shape(granted: Option<RemotePermission>, id: u32, image: Option<RemoteCursorImage>, hidden: bool, to_gui: &mut HostTimedGuiMessageWindow, now_ms: u64) -> ViewerHostMessageAction {
    use ViewerHostMessageAction as Action;
    if granted != Some(RemotePermission::Control) {
        return Action::Ignore;
    }
    // 틀린 것도 센다 — 틀린 모양을 쏟아내는 호스트도 끊는다
    if !to_gui.admit(now_ms) {
        return Action::End(RemoteViewerDisconnectReason::ProtocolViolation);
    }
    // 숨음에 픽셀이 붙어 와도 창에는 넘기지 않는다 — 숨음과 모양을 함께 받는 창이 없게
    if hidden {
        return Action::ShowCursorShape { id, image: None, hidden: true };
    }
    if image.as_ref().is_some_and(|image| image.rgba_bytes().is_none()) {
        return Action::Ignore;
    }
    Action::ShowCursorShape { id, image, hidden: false }
}

/// 호스트는 믿지 않는다 — 승인 전이든 세션 중이든 호스트의 제어 메시지는 이 함수를 지난다. `granted` = `HelloAck` 가 알린 권한(받기 전이면 None).
fn route_host_message(granted: Option<RemotePermission>, message: HostToViewerMessage, to_gui: &mut HostTimedGuiMessageWindow, now_ms: u64) -> ViewerHostMessageAction {
    use ViewerHostMessageAction as Action;
    let connected = granted.is_some();
    let mut within_limit = |shown: Action| if to_gui.admit(now_ms) { shown } else { Action::End(RemoteViewerDisconnectReason::ProtocolViolation) };
    // 해상도 메뉴(§8-N)는 창에 그대로 그려진다 — 지어낸 크기 · 끝없는 목록을 넘기지 않는다
    let sane_displays = |mut displays: Vec<RemoteDisplay>| {
        retain_sane_display_modes(&mut displays);
        displays
    };
    match message {
        HostToViewerMessage::PinRequired { attempts_left } => within_limit(Action::AskPin { attempts_left }),
        HostToViewerMessage::Denied { reason } => Action::End(RemoteViewerDisconnectReason::Denied { reason }),
        HostToViewerMessage::Bye { reason } => Action::End(RemoteViewerDisconnectReason::Bye { reason }),
        // 보기 전용 세션에 files 를 실어 온 호스트는 규약을 어긴 것이다 — 그 값을 믿지 않는다(GUI 의 파일 버튼이 켜지지 않게)
        HostToViewerMessage::HelloAck { minor, app, permission, host_os, displays, notices, files, auto_approved, can_lock } if !connected => {
            let app = remote_peer_app_version(app.as_deref());
            let version_notice = remote_peer_version_notice(minor, app.as_deref());
            Action::Connect {
                minor,
                app,
                permission,
                host_os,
                displays: sane_displays(displays),
                notices: version_notice.into_iter().chain(notices.into_iter().map(sanitized_host_notice)).collect(),
                files: files && permission == RemotePermission::Control,
                auto_approved,
                // 잠그기도 제어 세션만(§8-K) — 보기 전용 세션에 [잠그기]를 그리지 않는다
                can_lock: can_lock && permission == RemotePermission::Control,
            }
        }
        // 연결 전의 알림은 버린다 — 아직 승인하지도 받지도 않은 세션의 상태를 화면에 올릴 이유가 없다
        HostToViewerMessage::HostNotice(notice) if connected => within_limit(Action::ShowNotice(sanitized_host_notice(notice))),
        // 모니터 구성 변경(§11.3)도 호스트가 고른 때에 오는 것이라 알림과 같은 건수에 친다
        HostToViewerMessage::Displays { displays, capture_display_id } if connected => within_limit(Action::ShowDisplays { displays: sane_displays(displays), capture_display_id }),
        // 보조 화면의 끝도 호스트가 고른 때에 온다 — 같은 건수. 범위 밖 번호는 창이 없으니 버린다
        HostToViewerMessage::ViewEnded { view } if connected && remote_extra_view_is_valid(view) => within_limit(Action::ShowViewEnded { view }),
        HostToViewerMessage::Ping { nonce } => Action::ReplyPong { nonce },
        HostToViewerMessage::Pong { nonce } => Action::HeardPong { nonce },
        // 호스트가 고른 때에 오는 것이라 알림과 같은 건수에 친다. 보기 전용 세션 · 상한 밖은 버린다(호스트가 보내지 말았어야 한다)
        HostToViewerMessage::ClipboardText { text } if granted == Some(RemotePermission::Control) && clipboard_text_is_sendable(text.expose()) => {
            within_limit(Action::ApplyClipboard(text))
        }
        // 낮추는 것만 받는다 — 세션 도중 권한을 올리는 길은 없다(§5.7). 이미 보기 전용이면 할 것이 없다
        HostToViewerMessage::PermissionChanged { permission: RemotePermission::View } if granted == Some(RemotePermission::Control) => Action::LowerToView,
        // Granted 뒤에는 HelloAck 가 온다 · 두 번째 HelloAck · 연결 전의 HostNotice · 보기 전용 세션의 클립보드 · 모르는 type
        _ => Action::Ignore,
    }
}

/// GUI 로 가는 것은 전부 이 대기열 하나를 지난다 — 상태와 영상의 순서가 섞이지 않고, GUI 가 읽기를 멈추면 여기서부터 막힌다.
#[derive(Clone)]
pub(crate) struct ViewerGuiSink(mpsc::Sender<Vec<u8>>);

/// GUI 가 떠났다(stdout 이 닫혔다).
pub(crate) struct ViewerGuiGone;

impl ViewerGuiSink {
    async fn send_frame(&self, frame: std::io::Result<Vec<u8>>) -> Result<(), ViewerGuiGone> {
        match frame {
            Ok(frame) => self.0.send(frame).await.map_err(|_| ViewerGuiGone),
            Err(e) => {
                // 이 빌드가 만든 메시지가 프레임에 들지 않는다 — 상대 탓이 아니라 버그다. 그 한 건만 버린다
                eprintln!("remote-net: a frame for the GUI could not be built: {e}");
                Ok(())
            }
        }
    }

    pub(crate) async fn message(&self, message: &ViewerNetToGuiMessage) -> Result<(), ViewerGuiGone> {
        self.send_frame(local_json_frame(message)).await
    }

    /// 대기열이 차 있으면 기다리지 않고 버린다(Ok(false)). 세션 루프가 여기서 GUI 를 기다리면 그동안 GUI 가 보낸 입력을 읽지
    /// 못하고, 입력 대기열이 넘쳐 키를 떼는 입력이 버려진다 — 버려도 다음에 다시 보낼 수 있는 것(경로 표시)만 이것으로 보낸다.
    pub(crate) fn offer_message(&self, message: &ViewerNetToGuiMessage) -> Result<bool, ViewerGuiGone> {
        match local_json_frame(message) {
            Ok(frame) => match self.0.try_send(frame) {
                Ok(()) => Ok(true),
                Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
                Err(mpsc::error::TrySendError::Closed(_)) => Err(ViewerGuiGone),
            },
            Err(e) => {
                // `send_frame` 과 같다 — 이 빌드의 버그라 그 한 건만 버린다
                eprintln!("remote-net: a frame for the GUI could not be built: {e}");
                Ok(false)
            }
        }
    }

    async fn state(&self, state: RemoteViewerLinkState) -> Result<(), ViewerGuiGone> {
        self.message(&ViewerNetToGuiMessage::State { state }).await
    }
}

/// 링크 상태가 바뀌었으면 GUI 에 알린다. 기다리지 않는다(`offer_message`) — 못 넣었으면 다음 틱이 다시 낸다.
fn offer_viewer_link_health(sink: &ViewerGuiSink, link_health: &mut ViewerLinkHealthTracker, now_ms: u64) -> Result<(), ViewerGuiGone> {
    let Some(health) = link_health.report_due(now_ms) else { return Ok(()) };
    let message = match health {
        ViewerLinkHealth::Ok { rtt_ms } => ViewerNetToGuiMessage::LinkHealth { rtt_ms: Some(rtt_ms), unstable: false },
        ViewerLinkHealth::Unstable { .. } => ViewerNetToGuiMessage::LinkHealth { rtt_ms: None, unstable: true },
    };
    if sink.offer_message(&message)? {
        link_health.note_reported(health, now_ms);
    }
    Ok(())
}

/// `VideoAck` 에 실을 `(run, last_ts_ms, decode_queue)` — GUI 가 **그린** 프레임이다(B-4 video-2): 넘긴 것으로 Ack 하면 GUI 의 디코더가
/// 밀려도 호스트 사다리가 모른다. `forwarded` = GUI 에 넘긴 마지막 프레임, `drawn` = GUI 의 마지막 `VideoDrawn`.
fn viewer_video_ack(forwarded: Option<(u32, u32)>, drawn: Option<(u32, u32, u32)>) -> Option<(u32, u32, u32)> {
    let (run_id, forwarded_ts) = forwarded?;
    match drawn {
        // 시작 직후 — GUI 가 아직 한 장도 그렸다고 알리지 않았다
        None => Some((run_id, forwarded_ts, 0)),
        // 넘긴 것보다 앞설 수는 없다 — 창이 부풀린 값으로 호스트를 속이지 못하게
        Some((drawn_run, drawn_ts, decode_queue)) if drawn_run == run_id => Some((run_id, drawn_ts.min(forwarded_ts), decode_queue)),
        // 새 실행을 넘기기 시작했는데 그 실행에서 그린 것은 아직 없다 — 지난 실행의 Ack 는 호스트가 버리므로 보내지 않는다
        Some(_) => None,
    }
}

/// 마지막으로 GUI 에 넘긴 프레임 — GUI 가 그린 것(`VideoDrawn`)이 오기 전 `VideoAck` 의 대체이자 그린 것의 상한(`viewer_video_ack`).
#[derive(Default)]
struct ViewerVideoProgress {
    latest: Mutex<Option<(u32, u32)>>,
    /// GUI 에 넘긴 영상 프레임 수 — 세션 루프가 틱마다 견줘 "호스트에서 받았다"를 링크 상태에 넣는다.
    frames_forwarded: AtomicU64,
    /// 접속 단계 로그(첫 영상 머리 · 첫 키프레임). 테스트는 None.
    conn_log: Option<RemoteConnLog>,
    /// 위 두 단계를 이미 적었는가 — bit0 머리, bit1 키프레임.
    firsts_logged: AtomicU8,
}

const VIEWER_FIRST_HEADER_LOGGED: u8 = 1;
const VIEWER_FIRST_KEYFRAME_LOGGED: u8 = 2;

impl ViewerVideoProgress {
    fn logging(conn_log: RemoteConnLog) -> Self {
        Self { conn_log: Some(conn_log), ..Self::default() }
    }

    /// 이 세션에서 처음일 때만 한 줄 남긴다.
    fn log_first(&self, bit: u8, stage: &str, detail: impl FnOnce() -> String) {
        let Some(conn_log) = self.conn_log else { return };
        if self.firsts_logged.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            conn_log.stage(stage, &detail());
        }
    }

    fn set(&self, run_and_ts: Option<(u32, u32)>) {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = run_and_ts;
    }

    fn note_forwarded(&self, run_and_ts: (u32, u32)) {
        self.set(Some(run_and_ts));
        self.frames_forwarded.fetch_add(1, Ordering::Relaxed);
    }

    fn frames_forwarded(&self) -> u64 {
        self.frames_forwarded.load(Ordering::Relaxed)
    }

    fn get(&self) -> Option<(u32, u32)> {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner())
    }
}

enum ViewerVideoEnd {
    /// 호스트가 규약을 어겼다 — 해상도·프레임 상한 초과, 프레임 안의 파라미터 세트.
    Violation,
    GuiGone,
    ConnectionEnded,
}

enum ViewerVideoRunEnd {
    /// 스트림이 끝났거나 호스트가 reset 했다 — 다음 실행을 기다린다.
    StreamOver,
    Violation,
    GuiGone,
}

fn video_violation(what: &dyn std::fmt::Display) -> ViewerVideoRunEnd {
    eprintln!("remote-net: host broke the video protocol, disconnecting: {what}");
    ViewerVideoRunEnd::Violation
}

/// 실행 스트림의 머리. Err = 끝(스트림이 머리 전에 끝났거나 규약 위반).
async fn read_video_run_header(stream: &mut (impl AsyncRead + Unpin)) -> Result<RemoteVideoStreamHeader, ViewerVideoRunEnd> {
    match read_control_message(stream).await {
        Ok(Some(header)) => Ok(header),
        Ok(None) => Err(ViewerVideoRunEnd::StreamOver),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Err(video_violation(&e)),
        // reset 됐거나 연결이 끝났다
        Err(_) => Err(ViewerVideoRunEnd::StreamOver),
    }
}


/// GUI 의 화면 당김을 와이어 메시지로 — 주 화면은 옛 메시지 그대로, 보조 화면은 화면 번호를 단 새 메시지다(옛 호스트가 주 화면 요청으로
/// 잘못 읽지 않고 버리게). None = 범위 밖 번호 — 앱이 창 라벨로 정한 번호라 앱 결함이다.
fn viewer_screen_pull_to_host(pull: &GuiToViewerNetMessage) -> Option<ViewerToHostMessage> {
    match *pull {
        GuiToViewerNetMessage::ScreenRequest { view: 0, run_id, drawn, up_to, viewer_ms } => Some(ViewerToHostMessage::ScreenRequest { run_id, drawn, up_to, viewer_ms }),
        GuiToViewerNetMessage::ScreenRequest { view, run_id, drawn, up_to, viewer_ms } if remote_extra_view_is_valid(view) => {
            Some(ViewerToHostMessage::ViewScreenRequest { view, run_id, drawn, up_to, viewer_ms })
        }
        GuiToViewerNetMessage::ScreenReset { view: 0, run_id } => Some(ViewerToHostMessage::ScreenReset { run_id }),
        GuiToViewerNetMessage::ScreenReset { view, run_id } if remote_extra_view_is_valid(view) => Some(ViewerToHostMessage::ViewScreenReset { view, run_id }),
        _ => None,
    }
}

/// 이 뷰어가 받는 화면 코덱 이름 — `Hello.screen_codecs` 로 알리는 것과 받는 것이 이 목록 하나다. 창의 디코더는 gsc3 도 풀지만 그것을 보내는 [화면] 단계가
/// 아직 없어(도우미의 `SCREEN_CODEC_LARGE_BLOCK_STEPS` 가 비어 있다) 시험 빌드만 알린다: 알리는 판이 나가는 날부터 그 이름의 문법을 못 바꾼다(설계서 §4.6).
const VIEWER_SCREEN_CODECS: &[&str] =
    if cfg!(feature = "local-test-relay") { &[SCREEN_CODEC_NAME, SCREEN_CODEC_VIDEO_NAME, SCREEN_CODEC_LARGE_BLOCK_NAME] } else { &[SCREEN_CODEC_NAME, SCREEN_CODEC_VIDEO_NAME] };

/// 머리가 말하는 실행이 이 뷰어가 받을 수 있는 것인지 — 받을 수 있으면 GUI 에 넘길 크기와, H.264 면 프레임 검사에 쓸 NAL 길이 바이트 수.
/// 크기는 호스트가 적은 숫자가 아니라 avcC 의 SPS · 화면 코덱의 스트림 머리에서 읽는다. `screen_codec_announced` = `Hello.screen_codecs` 로
/// 알렸다 — 알리지 않은 화면 코덱 실행은 규약 위반이다.
fn viewer_video_run_shape(header: &RemoteVideoStreamHeader, max_width: u32, max_height: u32, screen_codec_announced: bool) -> Result<((u32, u32), Option<usize>), String> {
    let (size, nal_length_bytes) = match &header.screen {
        Some(_) if !screen_codec_announced => return Err("a screen codec run this viewer never announced".into()),
        Some(_) if !header.avcc.is_empty() => return Err("a screen codec run that also carries an avcC".into()),
        Some(screen) if !VIEWER_SCREEN_CODECS.contains(&screen.codec.as_str()) => {
            return Err(format!("a screen codec run of {:?}", sanitize_peer_text(&screen.codec, PEER_TEXT_MAX_CHARS)))
        }
        Some(screen) => {
            let stream_header = screen.stream_header_bytes().map_err(|e| e.to_string())?;
            if stream_header.len() > SCREEN_STREAM_HEADER_MAX_BYTES {
                return Err(format!("a {}-byte screen codec header, over {SCREEN_STREAM_HEADER_MAX_BYTES}", stream_header.len()));
            }
            let size = screen_stream_size(&stream_header).map_err(|e| e.to_string())?;
            // 창은 이름으로 디코더를 고르지 않는다(머리가 프로필을 말한다) — 이름과 머리가 다르면 통계 · 로그가 다른 형식을 적는다
            let named = screen_stream_codec_name(&stream_header).map_err(|e| e.to_string())?;
            if named != screen.codec {
                return Err(format!("a {} screen codec run whose stream header is {named}", screen.codec));
            }
            ((size.width, size.height), None)
        }
        None => {
            let shape = header.avcc_bytes().map_err(|e| e.to_string()).and_then(|avcc| avc_stream_shape(&avcc).map_err(|e| e.to_string()))?;
            if !shape.picture.fits_viewer_limit(max_width, max_height) {
                return Err(format!("stream of {}x{} (coded {}x{}) exceeds the declared {max_width}x{max_height}", shape.picture.width, shape.picture.height, shape.picture.coded_width, shape.picture.coded_height));
            }
            ((shape.picture.width, shape.picture.height), Some(shape.nal_length_bytes))
        }
    };
    let sized = RemoteVideoStreamHeader { width: size.0, height: size.1, ..header.clone() };
    if !sized.fits_viewer_limit(max_width, max_height) {
        return Err(format!("stream of {}x{} exceeds the declared {max_width}x{max_height}", size.0, size.1));
    }
    Ok((size, nal_length_bytes))
}

/// 머리를 읽은 실행 하나를 GUI 로 옮긴다. 주 화면(`header.view` 0)은 로컬 `Video`, 보조 화면은 `ViewVideo` 로.
#[allow(clippy::too_many_arguments)]
async fn forward_one_video_run(
    stream: &mut (impl AsyncRead + Unpin),
    header: RemoteVideoStreamHeader,
    sink: &ViewerGuiSink,
    max_width: u32,
    max_height: u32,
    screen_codec_announced: bool,
    progress: &ViewerVideoProgress,
    run_starts: &mut HostTimedGuiMessageWindow,
    now_ms: u64,
) -> ViewerVideoRunEnd {
    let violation = video_violation;
    let view = header.view;
    let ((width, height), nal_length_bytes) = match viewer_video_run_shape(&header, max_width, max_height, screen_codec_announced) {
        Ok(shape) => shape,
        Err(e) => return violation(&e),
    };
    if !run_starts.admit(now_ms) {
        return violation(&format_args!("more than {VIEWER_VIDEO_RUNS_PER_WINDOW_MAX} video runs within {VIEWER_HOST_TIMED_WINDOW_MS} ms"));
    }
    // GUI 에는 호스트가 적은 숫자가 아니라 SPS · 화면 코덱 머리에서 읽은 크기를 넘긴다
    let header = RemoteVideoStreamHeader { width, height, ..header };
    let run_id = header.run_id;
    progress.set(None);
    progress.log_first(VIEWER_FIRST_HEADER_LOGGED, "first-video-header", || {
        let codec = header.screen.as_ref().map_or("h264", |screen| screen.codec.as_str());
        format!("run={run_id} size={}x{} fps={} rung={} boost={} codec={codec}", header.width, header.height, header.fps, header.rung, header.boost)
    });
    if sink.message(&ViewerNetToGuiMessage::VideoHeader(header)).await.is_err() {
        return ViewerVideoRunEnd::GuiGone;
    }
    loop {
        let Ok(Some(len_prefix)) = read_frame_prefix::<_, WIRE_LEN_PREFIX_BYTES>(stream).await else { return ViewerVideoRunEnd::StreamOver };
        let payload_len = match video_frame_payload_len(len_prefix) {
            Ok(payload_len) => payload_len,
            Err(e) => return violation(&e),
        };
        // 고정부 5바이트 + AVCC — 로컬 Video 프레임의 본문과 같은 모양이라 그대로 넘긴다
        let mut frame = vec![0u8; VIDEO_FRAME_META_BYTES + payload_len];
        if stream.read_exact(&mut frame).await.is_err() {
            return ViewerVideoRunEnd::StreamOver;
        }
        // 화면 코덱의 장은 창의 디코더가 검사한다 — 어긋나면 초기화를 청할 뿐 파라미터 세트로 디코더를 바꿀 길이 없다
        if let Some(nal_length_bytes) = nal_length_bytes {
            if let Err(e) = check_avcc_frame_carries_no_parameter_sets(&frame[VIDEO_FRAME_META_BYTES..], nal_length_bytes) {
                return violation(&e);
            }
        }
        let (keyframe, ts_ms) = decode_video_frame_meta([frame[0], frame[1], frame[2], frame[3], frame[4]]);
        let local = if view == 0 { encode_local_video_frame(&frame) } else { encode_local_view_video_frame(view, &frame) };
        if sink.send_frame(local.map_err(crate::remote_frame_io::invalid_frame_data)).await.is_err() {
            return ViewerVideoRunEnd::GuiGone;
        }
        progress.note_forwarded((run_id, ts_ms));
        if keyframe {
            progress.log_first(VIEWER_FIRST_KEYFRAME_LOGGED, "first-keyframe", || format!("run={run_id} bytes={}", frame.len()));
        }
    }
}

/// 화면 하나(주 화면 · 보조 화면)의 실행을 차례로 GUI 에 옮긴다 — 인코더 실행 1회가 스트림 하나다(§8.1). 앞의 실행보다 번호가 작은
/// 실행은 늦게 머리가 읽힌 지난 것이라 버린다(머리 읽기는 스트림마다 따로 돈다).
async fn forward_view_runs(
    mut runs: mpsc::UnboundedReceiver<(RecvStream, RemoteVideoStreamHeader)>,
    sink: ViewerGuiSink,
    (max_width, max_height): (u32, u32),
    screen_codec_announced: bool,
    progress: Arc<ViewerVideoProgress>,
    started: tokio::time::Instant,
) -> ViewerVideoRunEnd {
    let mut run_starts = HostTimedGuiMessageWindow::new(VIEWER_VIDEO_RUNS_PER_WINDOW_MAX);
    let mut last_run = None;
    while let Some((mut stream, header)) = runs.recv().await {
        if last_run.is_some_and(|last| header.run_id <= last) {
            continue;
        }
        last_run = Some(header.run_id);
        match forward_one_video_run(&mut stream, header, &sink, max_width, max_height, screen_codec_announced, &progress, &mut run_starts, started.elapsed().as_millis() as u64).await {
            ViewerVideoRunEnd::StreamOver => {}
            end => return end,
        }
    }
    ViewerVideoRunEnd::StreamOver
}

/// 호스트가 여는 단방향 스트림을 받아 머리의 화면 번호대로 나눈다. 화면마다 실행은 차례로, 화면끼리는 따로 돈다 — 보조 화면(모니터를
/// 새 창으로)의 실행이 주 화면 실행을 막지 않게. VideoAck 의 재료(`progress`)는 주 화면 것만 센다.
async fn forward_video_streams(conn: Connection, sink: ViewerGuiSink, max_width: u32, max_height: u32, screen_codec_announced: bool, progress: Arc<ViewerVideoProgress>) -> ViewerVideoEnd {
    let started = tokio::time::Instant::now();
    // 이 함수가 끝나면(세션 루프가 끊으면) 머리 읽기 · 화면 태스크도 같이 거둔다
    let mut tasks = tokio::task::JoinSet::new();
    let (headed_tx, mut headed_rx) = mpsc::unbounded_channel::<Result<(RecvStream, RemoteVideoStreamHeader), ViewerVideoRunEnd>>();
    let (ended_tx, mut ended_rx) = mpsc::unbounded_channel::<ViewerVideoRunEnd>();
    let mut views: Vec<Option<mpsc::UnboundedSender<(RecvStream, RemoteVideoStreamHeader)>>> = (0..=REMOTE_EXTRA_VIEWS_MAX).map(|_| None).collect();
    loop {
        tokio::select! {
            accepted = conn.accept_uni() => {
                let Ok(mut stream) = accepted else { return ViewerVideoEnd::ConnectionEnded };
                let headed_tx = headed_tx.clone();
                tasks.spawn(async move {
                    let headed = read_video_run_header(&mut stream).await.map(|header| (stream, header));
                    // 받는 쪽이 끝났으면 세션이 끝난 것이다
                    let _session_over = headed_tx.send(headed);
                });
            }
            Some(headed) = headed_rx.recv() => {
                let (stream, header) = match headed {
                    Ok(headed) => headed,
                    Err(ViewerVideoRunEnd::StreamOver) => continue,
                    Err(ViewerVideoRunEnd::Violation) => return ViewerVideoEnd::Violation,
                    Err(ViewerVideoRunEnd::GuiGone) => return ViewerVideoEnd::GuiGone,
                };
                let Some(slot) = views.get_mut(usize::from(header.view)) else {
                    video_violation(&format_args!("a video run for view {} past the {REMOTE_EXTRA_VIEWS_MAX} extra views", header.view));
                    return ViewerVideoEnd::Violation;
                };
                let worker = slot.get_or_insert_with(|| {
                    let (runs_tx, runs) = mpsc::unbounded_channel();
                    // 보조 화면은 Ack 를 보내지 않는다 — 그 진행은 따로 센다(버린다)
                    let view_progress = if header.view == 0 { progress.clone() } else { Arc::new(ViewerVideoProgress::default()) };
                    let (sink, ended_tx) = (sink.clone(), ended_tx.clone());
                    tasks.spawn(async move {
                        let end = forward_view_runs(runs, sink, (max_width, max_height), screen_codec_announced, view_progress, started).await;
                        let _session_over = ended_tx.send(end);
                    });
                    runs_tx
                });
                // 화면 태스크가 이미 끝났으면(위반 · GUI 떠남) 그 끝이 곧 아래 갈래로 온다
                let _worker_gone = worker.send((stream, header));
            }
            Some(end) = ended_rx.recv() => match end {
                ViewerVideoRunEnd::StreamOver => {}
                ViewerVideoRunEnd::Violation => return ViewerVideoEnd::Violation,
                ViewerVideoRunEnd::GuiGone => return ViewerVideoEnd::GuiGone,
            },
        }
    }
}

/// GUI 가 보낸 프레임을 채널로 옮긴다. stdin 이 끝나거나 읽히지 않는 것이 오면 채널이 닫힌다 — 받는 쪽은 그것을 `Stop` 으로 본다.
fn spawn_viewer_gui_reader<R: AsyncRead + Send + Unpin + 'static>(mut reader: R) -> mpsc::Receiver<GuiToViewerNetMessage> {
    let (messages_tx, messages_rx) = mpsc::channel(VIEWER_HOST_MESSAGE_QUEUE);
    tokio::spawn(async move {
        loop {
            let message = match read_local_frame(&mut reader).await {
                Ok(Some((LocalFrameKind::Json, body))) => match decode_local_json_message::<GuiToViewerNetMessage>(&body) {
                    Ok(message) => message,
                    Err(e) => {
                        eprintln!("remote-net: GUI sent a frame that is not a viewer command: {e}");
                        break;
                    }
                },
                Ok(Some((LocalFrameKind::Video | LocalFrameKind::ViewVideo, _))) => {
                    eprintln!("remote-net: GUI sent a video frame to the viewer net");
                    break;
                }
                Ok(None) => break,
                Err(e) => {
                    eprintln!("remote-net: GUI link read failed: {e}");
                    break;
                }
            };
            if messages_tx.send(message).await.is_err() {
                break;
            }
        }
    });
    messages_rx
}

fn spawn_host_message_reader(mut control_rx: RecvStream) -> mpsc::Receiver<HostToViewerMessage> {
    let (messages_tx, messages_rx) = mpsc::channel(VIEWER_HOST_MESSAGE_QUEUE);
    tokio::spawn(async move {
        while let Ok(Some(message)) = read_control_message::<_, HostToViewerMessage>(&mut control_rx).await {
            if messages_tx.send(message).await.is_err() {
                break;
            }
        }
    });
    messages_rx
}

struct ViewerStart {
    host: String,
    /// 이 앱의 판 — `Hello.app` 으로 알린다.
    app_version: String,
    want: RemotePermission,
    max_width: u32,
    max_height: u32,
    viewer_key: Option<Redacted<String>>,
    handover: bool,
    hide_video_cursor: bool,
    screen_codec: bool,
    /// `Hello.video_mode` — 화면 코덱 실패 안전망(H.264 로 받는다).
    h264_fallback: bool,
    screen_profile: RemoteScreenProfile,
}

/// 인계 재접속에서 `redials` 번 다시 건 다이얼을 언제 버릴지(그 다이얼을 건 때부터 ms). None = 전체 기한까지 둔다 — 핸드셰이크에
/// 2초 넘게 걸리는 느린 중계에서 끝까지 끊기만 하면 한 번도 붙지 못하므로, 마지막 다이얼은 남은 10초를 다 쓴다.
fn viewer_handover_dial_attempt_ms(redials: u32) -> Option<u64> {
    (redials < VIEWER_HANDOVER_REDIALS_MAX).then_some(VIEWER_HANDOVER_DIAL_ATTEMPT_MS)
}

fn viewer_hello(start: &ViewerStart) -> ViewerToHostMessage {
    // 파일 기능은 늘 청한다 — 되는지는 호스트가 권한으로 정한다(HelloAck.files). 영상 커서 숨김은 제어를 청할 때만 싣는다(§10-P —
    // 보기 전용은 뷰어 포인터를 쓰지 않는다. 호스트도 제어 권한이 난 세션에서만 따른다)
    let hide_video_cursor = start.hide_video_cursor && start.want == RemotePermission::Control;
    let screen_codecs = if start.screen_codec { VIEWER_SCREEN_CODECS.iter().map(|name| name.to_string()).collect() } else { Vec::new() };
    ViewerToHostMessage::Hello { minor: REMOTE_WIRE_MINOR, app: Some(start.app_version.clone()), want: start.want, max_width: start.max_width, max_height: start.max_height, want_files: true, hide_video_cursor, screen_codecs, video_mode: start.h264_fallback, screen_codec_views: start.screen_codec, screen_profile: Some(start.screen_profile) }
}

/// 시작조차 못 한 경우(주소 문자열 · 키 · 소켓). GUI 가 이미 검증한 값들이라 여기 오면 설치·환경 문제다 — 종료 코드로 알린다.
struct ViewerSetupFailure(String);

async fn run_viewer_session(
    options: &ViewerNetOptions,
    start: ViewerStart,
    gui_messages: &mut mpsc::Receiver<GuiToViewerNetMessage>,
    sink: &ViewerGuiSink,
) -> Result<(), ViewerSetupFailure> {
    let conn_log = RemoteConnLog::viewer();
    let address = decode_host_address(&start.host).map_err(|e| ViewerSetupFailure(format!("host address is not usable: {e}")))?;
    let secret_key = match &start.viewer_key {
        // macOS 의 키체인에서 온 키 — 파일은 건드리지 않는다
        Some(text) => secret_key_from_text(text.expose()).ok_or_else(|| ViewerSetupFailure("viewer key given by the GUI is not a device key".into()))?,
        None => load_or_create_secret_key_file(&options.key_file).map_err(|e| ViewerSetupFailure(format!("viewer key file {} is unusable: {e}", options.key_file.display())))?,
    };
    let host_id = EndpointId::from_bytes(&address.endpoint_id).map_err(|_| ViewerSetupFailure("host address does not carry a valid host key".into()))?;
    let mut host_addr = EndpointAddr::new(host_id);
    for url in &address.relay_urls {
        let relay_url: RelayUrl = url.parse().map_err(|_| ViewerSetupFailure(format!("relay URL {url} is not usable")))?;
        host_addr = host_addr.with_relay_url(relay_url);
    }
    let relay_map = relay_map_from_urls(&address.relay_urls).map_err(|url| ViewerSetupFailure(format!("relay URL {url} is not usable")))?;
    // 접속마다 엔드포인트를 새로 만든다(§4.5): 이 세션의 릴레이 맵이 "그 호스트의 릴레이"가 되고, 세션 티켓이 다음 접속으로 넘어가지 않는다
    let endpoint = bind_remote_endpoint(secret_key, relay_map, false, false, options.relay_trust).await.map_err(|e| ViewerSetupFailure(format!("endpoint could not be bound: {e}")))?;
    conn_log.stage("bind", "");
    let reason = viewer_connect_and_run(&endpoint, host_addr, &start, gui_messages, sink, conn_log).await;
    conn_log.stage("end", &format!("reason={}", conn_log_value(&reason)));
    // 끊긴 사유는 엔드포인트를 닫기 **전에** 알린다. 닫기는 연결이 있었으면 기한(1초)을 거의 다 쓴다(실제 프로세스 실측) —
    // 그 뒤에 알리면 거절·호스트 종료 안내가 화면에 1초 늦게 뜬다. GUI 가 이미 떠났으면 알릴 곳이 없다
    let _gui_gone = sink.state(RemoteViewerLinkState::Disconnected { reason }).await;
    close_remote_endpoint(endpoint).await;
    Ok(())
}

async fn viewer_connect_and_run(
    endpoint: &Endpoint,
    host_addr: EndpointAddr,
    start: &ViewerStart,
    gui_messages: &mut mpsc::Receiver<GuiToViewerNetMessage>,
    sink: &ViewerGuiSink,
    conn_log: RemoteConnLog,
) -> RemoteViewerDisconnectReason {
    use RemoteViewerDisconnectReason as Reason;
    let mut relay_logged = false;
    let mut log_relay_once = |endpoint: &Endpoint| {
        if !relay_logged && endpoint.home_relay_status().get().iter().any(|status| status.is_connected()) {
            relay_logged = true;
            conn_log.stage("relay", "");
        }
    };
    let conn = {
        // `connect()` 만 쓴다 — `connect_with_opts().into_0rtt()` 는 첫 메시지를 재전송 가능하게 만든다(M0 N6)
        let connect = endpoint.connect(host_addr.clone(), REMOTE_ALPN);
        tokio::pin!(connect);
        let give_up = tokio::time::sleep(Duration::from_millis(VIEWER_CONNECT_TIMEOUT_MS));
        tokio::pin!(give_up);
        let mut redials = 0u32;
        let mut redial_after_ms = if start.handover { viewer_handover_dial_attempt_ms(0) } else { None };
        let redial = tokio::time::sleep(Duration::from_millis(redial_after_ms.unwrap_or(VIEWER_CONNECT_TIMEOUT_MS)));
        tokio::pin!(redial);
        let mut relay_poll = tokio::time::interval(Duration::from_millis(VIEWER_RELAY_STATUS_POLL_MS));
        loop {
            tokio::select! {
                connected = &mut connect => match connected {
                    Ok(conn) => {
                        log_relay_once(endpoint);
                        conn_log.stage("quic", &conn_path_detail(&conn));
                        break conn;
                    }
                    Err(_) if relay_refuses_this_viewer(endpoint) => return Reason::RelayRefused,
                    Err(e) if host_refused_before_handshake(&e) => return Reason::UnknownToHost,
                    Err(e) => {
                        eprintln!("remote-net: connecting to the host failed: {}", connect_failure_log_text(&e));
                        return Reason::ConnectionLost;
                    }
                },
                _ = &mut give_up => return if relay_refuses_this_viewer(endpoint) { Reason::RelayRefused } else { Reason::ConnectionLost },
                // 앞 다이얼은 버린다(마지막 참조가 놓이면 noq 가 CONNECTION_CLOSE 를 보낸다) — 같이 살려 두면 호스트가 반쯤 연 연결이
                // 기기당 한도(2)를 채워 다음 다이얼이 거절된다. 버린 다이얼은 Hello 를 보내지 않았으니 호스트 세션(Busy)도 만들지 않는다.
                // 같은 엔드포인트라 릴레이 연결은 그대로 쓴다(새 net 을 띄우면 릴레이부터 약 3초 다시 붙는다)
                _ = &mut redial, if redial_after_ms.is_some() => {
                    redials += 1;
                    connect.set(endpoint.connect(host_addr.clone(), REMOTE_ALPN));
                    redial_after_ms = viewer_handover_dial_attempt_ms(redials);
                    if let Some(after_ms) = redial_after_ms {
                        redial.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(after_ms));
                    }
                    conn_log.stage("redial", &format!("n={redials}"));
                }
                _ = relay_poll.tick() => {
                    if relay_refuses_this_viewer(endpoint) {
                        return Reason::RelayRefused;
                    }
                    log_relay_once(endpoint);
                }
                message = gui_messages.recv() => {
                    if matches!(message, None | Some(GuiToViewerNetMessage::Stop)) {
                        return Reason::Stopped;
                    }
                }
            }
        }
    };

    let reason = viewer_session_on_connection(&conn, start, gui_messages, sink, conn_log).await;
    conn.close(0u32.into(), b"");
    reason
}

async fn viewer_session_on_connection(
    conn: &Connection,
    start: &ViewerStart,
    gui_messages: &mut mpsc::Receiver<GuiToViewerNetMessage>,
    sink: &ViewerGuiSink,
    conn_log: RemoteConnLog,
) -> RemoteViewerDisconnectReason {
    use RemoteViewerDisconnectReason as Reason;
    // 호스트가 한마디도 없이 닫았으면 이 기기를 모르는 것이다(핸드셰이크 뒤의 정본 검사). 그 밖의 끊김과 가른다
    let lost_reason = |heard_from_host: bool| {
        let closed_by_host_app = matches!(conn.close_reason(), Some(ConnectionError::ApplicationClosed(_)));
        if !heard_from_host && closed_by_host_app { Reason::UnknownToHost } else { Reason::ConnectionLost }
    };
    let Ok((mut control_tx, control_rx)) = conn.open_bi().await else { return lost_reason(false) };
    if let Err(e) = control_tx.set_priority(1) {
        eprintln!("remote-net: control stream priority could not be set: {e}");
    }
    let hello = viewer_hello(&start);
    if write_control_message(&mut control_tx, &hello).await.is_err() {
        return lost_reason(false);
    }
    conn_log.stage("hello", "");
    if sink.state(RemoteViewerLinkState::AwaitingApproval).await.is_err() {
        return Reason::Stopped;
    }
    let mut host_messages = spawn_host_message_reader(control_rx);

    let progress = Arc::new(ViewerVideoProgress::logging(conn_log));
    let (video_end_tx, mut video_end) = mpsc::channel::<ViewerVideoEnd>(1);
    let mut video_task = None;
    let mut key_fixups: Option<ViewerKeyFixups> = None;
    let mut granted: Option<RemotePermission> = None;
    let mut heard_from_host = false;
    let mut said_bye = false;
    let mut last_path: Option<(RemoteConnectionPath, u32)> = None;
    let mut ack_tick = tokio::time::interval(Duration::from_millis(VIDEO_ACK_INTERVAL_MS));
    let mut path_poll = tokio::time::interval(Duration::from_millis(VIEWER_PATH_POLL_MS));
    let session_started = tokio::time::Instant::now();
    let mut host_timed_gui_messages = HostTimedGuiMessageWindow::new(VIEWER_HOST_NOTICES_PER_WINDOW_MAX);
    let mut host_cursor_shapes = HostTimedGuiMessageWindow::new(VIEWER_HOST_CURSOR_SHAPES_PER_WINDOW_MAX);
    let mut host_display_thumbnails = HostTimedGuiMessageWindow::new(VIEWER_HOST_DISPLAY_THUMBNAILS_PER_WINDOW_MAX);
    let mut files = ViewerFileSession::new(conn.clone(), sink.clone());
    let mut link_health = ViewerLinkHealthTracker::default();
    let mut frames_heard = 0u64;
    // GUI 가 마지막으로 그린 프레임 `(run, ts, decode_queue)` — `VideoAck` 의 재료(B-4)
    let mut drawn: Option<(u32, u32, u32)> = None;
    // 접속 단계 로그 — 경로는 종류가 바뀔 때만, 통계는 30초마다, 링크는 불안정 ↔ 회복이 바뀔 때만 적는다
    let mut logged_path: Option<RemoteConnectionPath> = None;
    let mut logged_unstable = false;
    let mut stats_logged_at_ms = 0u64;

    let reason = loop {
        // 호스트로 쓰다 실패 = 연결이 끝났다, GUI 로 쓰다 실패 = GUI 가 떠났다
        let (to_host, to_gui): (std::io::Result<()>, Result<(), ViewerGuiGone>) = tokio::select! {
            message = host_messages.recv() => {
                let Some(message) = message else { break lost_reason(heard_from_host) };
                heard_from_host = true;
                let now_ms = session_started.elapsed().as_millis() as u64;
                link_health.on_heard(now_ms);
                if let HostToViewerMessage::Granted { permission } = &message {
                    conn_log.stage("granted", &format!("permission={}", conn_log_value(permission)));
                }
                let is_cursor_shape = matches!(message, HostToViewerMessage::CursorShape { .. });
                let is_display_thumbnail = matches!(message, HostToViewerMessage::DisplayThumbnail { .. });
                let action = match message {
                    HostToViewerMessage::CursorShape { id, image, hidden } => route_host_cursor_shape(granted, id, image, hidden, &mut host_cursor_shapes, now_ms),
                    HostToViewerMessage::DisplayThumbnail { display_id, image } => route_host_display_thumbnail(granted, display_id, image, &mut host_display_thumbnails, now_ms),
                    message => route_host_message(granted, message, &mut host_timed_gui_messages, now_ms),
                };
                match action {
                    ViewerHostMessageAction::AskPin { attempts_left } => (Ok(()), sink.state(RemoteViewerLinkState::PinRequired { attempts_left }).await),
                    ViewerHostMessageAction::End(reason) => {
                        if reason == Reason::ProtocolViolation && is_cursor_shape {
                            eprintln!("remote-net: host broke the control protocol, disconnecting: more than {VIEWER_HOST_CURSOR_SHAPES_PER_WINDOW_MAX} cursor shapes within {VIEWER_HOST_TIMED_WINDOW_MS} ms");
                        } else if reason == Reason::ProtocolViolation && is_display_thumbnail {
                            eprintln!("remote-net: host broke the control protocol, disconnecting: more than {VIEWER_HOST_DISPLAY_THUMBNAILS_PER_WINDOW_MAX} display thumbnails within {VIEWER_HOST_TIMED_WINDOW_MS} ms");
                        } else if reason == Reason::ProtocolViolation {
                            eprintln!("remote-net: host broke the control protocol, disconnecting: more than {VIEWER_HOST_NOTICES_PER_WINDOW_MAX} notices within {VIEWER_HOST_TIMED_WINDOW_MS} ms");
                        }
                        break reason;
                    }
                    ViewerHostMessageAction::Connect { minor, app, permission, host_os, displays, notices, files: files_allowed, auto_approved, can_lock } => {
                        key_fixups = Some(ViewerKeyFixups::new(RemoteOs::current(), host_os));
                        granted = Some(permission);
                        files.set_allowed(files_allowed);
                        conn_log.stage("hello-ack", &format!("permission={} files={files_allowed} auto={auto_approved} lock={can_lock} minor={minor} app={}", conn_log_value(&permission), app.as_deref().unwrap_or("-")));
                        let connected = sink.state(RemoteViewerLinkState::Connected { minor, app, permission, host_os, displays, notices, files: files_allowed, auto_approved, can_lock }).await;
                        let (conn, sink, progress, video_end_tx) = (conn.clone(), sink.clone(), progress.clone(), video_end_tx.clone());
                        let (max_width, max_height, screen_codec) = (start.max_width, start.max_height, start.screen_codec);
                        video_task = Some(tokio::spawn(async move {
                            let end = forward_video_streams(conn, sink, max_width, max_height, screen_codec, progress).await;
                            // 세션 루프가 먼저 끝났으면 받을 곳이 없다
                            let _session_over = video_end_tx.send(end).await;
                        }));
                        (Ok(()), connected)
                    }
                    ViewerHostMessageAction::ShowNotice(notice) => (Ok(()), sink.message(&ViewerNetToGuiMessage::Notice(notice)).await),
                    ViewerHostMessageAction::ShowDisplays { displays, capture_display_id } => (Ok(()), sink.message(&ViewerNetToGuiMessage::Displays { displays, capture_display_id }).await),
                    ViewerHostMessageAction::ReplyPong { nonce } => (write_control_message(&mut control_tx, &ViewerToHostMessage::Pong { nonce }).await, Ok(())),
                    ViewerHostMessageAction::HeardPong { nonce } => {
                        let first = link_health.rtt_ms().is_none();
                        if let Some(rtt_ms) = link_health.on_pong(now_ms, nonce).filter(|_| first) {
                            // 이 줄이 없는 세션 = 원격 PC 가 Pong 을 보내지 않았다 — "연결 불안정" 판정이 꺼져 있다
                            conn_log.stage("first-pong", &format!("app_rtt={rtt_ms}"));
                        }
                        (Ok(()), Ok(()))
                    }
                    ViewerHostMessageAction::ApplyClipboard(text) => (Ok(()), sink.message(&ViewerNetToGuiMessage::ClipboardText { text }).await),
                    // 이 뒤로 클립보드는 어느 쪽도 지나가지 않고(`granted`) 새 파일 요청은 `filesNotAllowed` 다. 진행 중이던 전송은 호스트가
                    // 스트림을 reset 해서 실패로 끝난다 — 받던 파일의 `.gpv-part` 는 그 전송이 지운다(이어받기 받기면 표식을 찍어 남긴다)
                    ViewerHostMessageAction::LowerToView => {
                        granted = Some(RemotePermission::View);
                        files.set_allowed(false);
                        conn_log.stage("downgraded", "permission=view");
                        (Ok(()), sink.message(&ViewerNetToGuiMessage::PermissionChanged { permission: RemotePermission::View }).await)
                    }
                    ViewerHostMessageAction::ShowCursorShape { id, image, hidden } => (Ok(()), sink.message(&ViewerNetToGuiMessage::CursorShape { id, image, hidden }).await),
                    ViewerHostMessageAction::ShowDisplayThumbnail { display_id, image } => (Ok(()), sink.message(&ViewerNetToGuiMessage::DisplayThumbnail { display_id, image }).await),
                    ViewerHostMessageAction::ShowViewEnded { view } => (Ok(()), sink.message(&ViewerNetToGuiMessage::ViewEnded { view }).await),
                    ViewerHostMessageAction::Ignore => (Ok(()), Ok(())),
                }
            },
            message = gui_messages.recv() => {
                let to_host = match message {
                    None | Some(GuiToViewerNetMessage::Stop) => {
                        said_bye = write_control_message(&mut control_tx, &ViewerToHostMessage::Bye { reason: RemoteSessionEndReason::ViewerLeft }).await.is_ok();
                        break Reason::Stopped;
                    }
                    Some(GuiToViewerNetMessage::Pin { pin }) => write_control_message(&mut control_tx, &ViewerToHostMessage::Pin { pin }).await,
                    // 연결되기 전의 입력은 보낼 곳이 없다(호스트도 버린다)
                    Some(GuiToViewerNetMessage::Input { events }) => match &mut key_fixups {
                        Some(fixups) => write_control_message(&mut control_tx, &ViewerToHostMessage::Input { events: Redacted::new(fixups.apply(events.into_inner())) }).await,
                        None => Ok(()),
                    },
                    Some(GuiToViewerNetMessage::ReleaseAll) => match &mut key_fixups {
                        Some(fixups) => {
                            fixups.forget_held_keys();
                            write_control_message(&mut control_tx, &ViewerToHostMessage::ReleaseAll).await
                        }
                        None => Ok(()),
                    },
                    Some(GuiToViewerNetMessage::Pause) if key_fixups.is_some() => write_control_message(&mut control_tx, &ViewerToHostMessage::Pause).await,
                    Some(GuiToViewerNetMessage::Resume) if key_fixups.is_some() => write_control_message(&mut control_tx, &ViewerToHostMessage::Resume).await,
                    Some(GuiToViewerNetMessage::SelectDisplay { display_id }) if key_fixups.is_some() => write_control_message(&mut control_tx, &ViewerToHostMessage::SelectDisplay { display_id }).await,
                    Some(GuiToViewerNetMessage::DisplayThumbnails) if key_fixups.is_some() => write_control_message(&mut control_tx, &ViewerToHostMessage::DisplayThumbnails).await,
                    // 보조 화면(모니터를 새 창으로) — 키는 주 화면과 같은 키보드라 같은 보정을 지난다
                    Some(GuiToViewerNetMessage::ViewInput { view, events }) => match &mut key_fixups {
                        Some(fixups) => write_control_message(&mut control_tx, &ViewerToHostMessage::ViewInput { view, events: Redacted::new(fixups.apply(events.into_inner())) }).await,
                        None => Ok(()),
                    },
                    Some(GuiToViewerNetMessage::OpenView { view, display_id }) if key_fixups.is_some() => write_control_message(&mut control_tx, &ViewerToHostMessage::OpenView { view, display_id }).await,
                    Some(GuiToViewerNetMessage::CloseView { view }) if key_fixups.is_some() => write_control_message(&mut control_tx, &ViewerToHostMessage::CloseView { view }).await,
                    // 상한을 넘는 것을 쓰면 프레임 오류 = 세션 끊김이다 — 보내지 않고 길이만 남긴다
                    Some(GuiToViewerNetMessage::ClipboardText { text }) if granted == Some(RemotePermission::Control) => {
                        if clipboard_text_is_sendable(text.expose()) {
                            write_control_message(&mut control_tx, &ViewerToHostMessage::ClipboardText { text }).await
                        } else {
                            eprintln!("remote-net: dropped a {}-byte clipboard text (empty or over the limit)", text.expose().len());
                            Ok(())
                        }
                    }
                    // 잠그기(§8-K) — 제어 세션만. 보기 전용으로 낮춘 뒤에는 보내지 않는다(호스트도 버린다)
                    Some(GuiToViewerNetMessage::LockHost) if granted == Some(RemotePermission::Control) => write_control_message(&mut control_tx, &ViewerToHostMessage::LockHost).await,
                    Some(GuiToViewerNetMessage::LockOnEnd { on }) if granted == Some(RemotePermission::Control) => write_control_message(&mut control_tx, &ViewerToHostMessage::LockOnEnd { on }).await,
                    // 해상도 바꾸기(§8-N)도 제어 세션만
                    Some(GuiToViewerNetMessage::SetDisplayMode { display_id, width, height }) if granted == Some(RemotePermission::Control) => {
                        write_control_message(&mut control_tx, &ViewerToHostMessage::SetDisplayMode { display_id, width, height }).await
                    }
                    // 커서 선택 바꾸기(§10-P)도 제어 세션만 — 보기 전용 세션은 언제나 영상에 그린다(호스트도 버린다)
                    Some(GuiToViewerNetMessage::VideoCursor { on }) if granted == Some(RemotePermission::Control) => write_control_message(&mut control_tx, &ViewerToHostMessage::VideoCursor { on }).await,
                    // 자체 화면 코덱 — 화면을 받는 일이라 보기 전용 세션도 보낸다
                    Some(pull @ (GuiToViewerNetMessage::ScreenRequest { .. } | GuiToViewerNetMessage::ScreenReset { .. })) if key_fixups.is_some() => match viewer_screen_pull_to_host(&pull) {
                        Some(message) => write_control_message(&mut control_tx, &message).await,
                        None => {
                            eprintln!("remote-net: a screen pull for a view out of range was dropped: {pull:?}");
                            Ok(())
                        }
                    },
                    Some(GuiToViewerNetMessage::ScreenProfile { profile, h264_fallback }) if key_fixups.is_some() => {
                        write_control_message(&mut control_tx, &ViewerToHostMessage::VideoMode { on: h264_fallback, screen_profile: Some(profile) }).await
                    }
                    // 파일 요청 — 이 세션에서 파일이 안 되면 `filesNotAllowed` 로 답한다. 답 · 진행 · 끝은 파일 쪽이 GUI 로 직접 보낸다
                    Some(GuiToViewerNetMessage::FileRpc { id, request }) => {
                        files.rpc(id, request).await;
                        Ok(())
                    }
                    Some(GuiToViewerNetMessage::FileDownload { transfer_id, remote_path, local_path, overwrite, resume }) => {
                        files.download(transfer_id, remote_path, local_path, overwrite, resume).await;
                        Ok(())
                    }
                    Some(GuiToViewerNetMessage::FileUpload { transfer_id, local_path, remote_dir, name, overwrite, resume }) => {
                        files.upload(transfer_id, local_path, remote_dir, name, overwrite, resume).await;
                        Ok(())
                    }
                    Some(GuiToViewerNetMessage::FileZip { transfer_id, remote_dir, names, zip_name }) => {
                        files.zip(transfer_id, remote_dir, names, zip_name).await;
                        Ok(())
                    }
                    Some(GuiToViewerNetMessage::FileTransferCancel { transfer_id }) => {
                        files.cancel(transfer_id);
                        Ok(())
                    }
                    Some(GuiToViewerNetMessage::VideoDrawn { run_id, ts_ms, decode_queue }) => {
                        drawn = Some((run_id, ts_ms, decode_queue));
                        Ok(())
                    }
                    // 세션은 하나만 한다 — 두 번째 Start 는 새 프로세스의 몫이다. 보기 전용 세션 · 연결 전의 클립보드 · 잠그기는 보낼 곳이 없다
                    Some(
                        GuiToViewerNetMessage::Start { .. }
                        | GuiToViewerNetMessage::Pause
                        | GuiToViewerNetMessage::Resume
                        | GuiToViewerNetMessage::SelectDisplay { .. }
                        | GuiToViewerNetMessage::DisplayThumbnails
                        | GuiToViewerNetMessage::OpenView { .. }
                        | GuiToViewerNetMessage::CloseView { .. }
                        | GuiToViewerNetMessage::ClipboardText { .. }
                        | GuiToViewerNetMessage::LockHost
                        | GuiToViewerNetMessage::LockOnEnd { .. }
                        | GuiToViewerNetMessage::SetDisplayMode { .. }
                        | GuiToViewerNetMessage::VideoCursor { .. }
                        | GuiToViewerNetMessage::ScreenRequest { .. }
                        | GuiToViewerNetMessage::ScreenReset { .. }
                        | GuiToViewerNetMessage::ScreenProfile { .. },
                    ) => Ok(()),
                };
                (to_host, Ok(()))
            },
            Some(end) = video_end.recv() => match end {
                ViewerVideoEnd::Violation => break Reason::ProtocolViolation,
                ViewerVideoEnd::GuiGone => break Reason::Stopped,
                // 제어 스트림 쪽이 곧 같은 것을 본다
                ViewerVideoEnd::ConnectionEnded => (Ok(()), Ok(())),
            },
            _ = ack_tick.tick() => match viewer_video_ack(progress.get(), drawn) {
                Some((run_id, last_ts_ms, decode_queue)) => (write_control_message(&mut control_tx, &ViewerToHostMessage::VideoAck { run_id, last_ts_ms, decode_queue }).await, Ok(())),
                None => (Ok(()), Ok(())),
            },
            _ = path_poll.tick() => {
                let now_ms = session_started.elapsed().as_millis() as u64;
                let frames = progress.frames_forwarded();
                if frames != frames_heard {
                    frames_heard = frames;
                    link_health.on_heard(now_ms);
                }
                let path = selected_connection_path(conn).filter(|path| key_fixups.is_some() && last_path != Some(*path));
                let path_to_gui = match path {
                    // 못 넣었으면 last_path 를 그대로 둔다 — 다음 틱이 다시 보낸다
                    Some((path, rtt_ms)) => sink.offer_message(&ViewerNetToGuiMessage::Path { path, rtt_ms }).map(|sent| {
                        if sent {
                            last_path = Some((path, rtt_ms));
                        }
                    }),
                    None => Ok(()),
                };
                if let Some((path, _)) = selected_connection_path(conn).filter(|(path, _)| logged_path != Some(*path)) {
                    conn_log.stage(if logged_path.is_none() { "path" } else { "path-change" }, &format!("path={}", conn_path_name(path)));
                    logged_path = Some(path);
                }
                if now_ms.saturating_sub(stats_logged_at_ms) >= CONN_STATS_LOG_INTERVAL_MS {
                    stats_logged_at_ms = now_ms;
                    let app_rtt = link_health.rtt_ms().map_or_else(|| "none".to_string(), |rtt_ms| rtt_ms.to_string());
                    conn_log.stage("stats", &format!("{} app_rtt={app_rtt} frames={frames}", conn_stats_detail(conn)));
                }
                if let Some(health) = link_health.health(now_ms) {
                    let unstable = matches!(health, ViewerLinkHealth::Unstable { .. });
                    if unstable != logged_unstable {
                        logged_unstable = unstable;
                        match health {
                            ViewerLinkHealth::Unstable { silent_ms } => conn_log.stage("link-unstable", &format!("silent={silent_ms}")),
                            ViewerLinkHealth::Ok { rtt_ms } => conn_log.stage("link-ok", &format!("app_rtt={rtt_ms}")),
                        }
                    }
                }
                let to_gui = path_to_gui.and_then(|()| offer_viewer_link_health(sink, &mut link_health, now_ms));
                // 연결 뒤에만 잰다 — 승인 대기 동안의 침묵은 보일 곳이 없다. 옛 호스트도 어느 단계에서든 Pong 으로 답한다(host::route_viewer_message)
                let to_host = if key_fixups.is_some() { write_control_message(&mut control_tx, &ViewerToHostMessage::Ping { nonce: ViewerLinkHealthTracker::ping_nonce(now_ms) }).await } else { Ok(()) };
                (to_host, to_gui)
            }
        };
        if to_host.is_err() {
            break lost_reason(heard_from_host);
        }
        if to_gui.is_err() {
            break Reason::Stopped;
        }
    };
    // 영상 태스크가 GUI 대기열과 연결을 쥐고 있다 — 남겨 두면 프로세스가 끝나지 못한다
    if let Some(video_task) = video_task {
        video_task.abort();
    }
    // 파일 태스크도 같다. 진행 중이던 받기의 `.gpv-part` 는 여기서 지워진다(이어받기 받기면 표식을 찍어 남긴다 — §12)
    files.shutdown().await;
    if said_bye {
        // 세션 종료의 정본은 close 가 아니라 Bye 다 — 닿은 뒤에 닫는다
        close_after_last_message(conn, control_tx).await;
    }
    reason
}

/// `--viewer` 모드. 첫 `Start` 로 세션 하나를 하고, 끝난 사유를 `State { disconnected }` 로 알린 뒤 돌아온다.
pub async fn run_viewer_net<R, W>(options: ViewerNetOptions, mut gui_reader: R, mut gui_writer: W) -> i32
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    if let Err(e) = open_local_link(&mut gui_reader, &mut gui_writer, &options.app_version).await {
        eprintln!("remote-net: GUI link did not open: {e}");
        return if matches!(e, LocalLinkOpenError::Version(_)) { REMOTE_NET_EXIT_VERSION_MISMATCH } else { REMOTE_NET_EXIT_FAILURE };
    }
    let (frames_tx, mut frames) = mpsc::channel::<Vec<u8>>(VIEWER_GUI_QUEUE_FRAMES);
    let writer_done = tokio::spawn(async move {
        while let Some(frame) = frames.recv().await {
            if let Err(e) = write_frame_bytes(&mut gui_writer, &frame).await {
                eprintln!("remote-net: GUI link write failed: {e}");
                break;
            }
        }
    });
    let sink = ViewerGuiSink(frames_tx);
    let mut gui_messages = spawn_viewer_gui_reader(gui_reader);

    let exit_code = 'session: {
        let start = loop {
            match gui_messages.recv().await {
                Some(GuiToViewerNetMessage::Start { host, want, max_width, max_height, viewer_key, handover, hide_video_cursor, screen_codec, h264_fallback, screen_profile }) => {
                    break ViewerStart { host, app_version: options.app_version.clone(), want, max_width, max_height, viewer_key, handover, hide_video_cursor, screen_codec, h264_fallback, screen_profile };
                }
                None | Some(GuiToViewerNetMessage::Stop) => break 'session REMOTE_NET_EXIT_OK,
                // Start 전에는 할 일이 없다
                Some(_) => {}
            }
        };
        if sink.state(RemoteViewerLinkState::Connecting).await.is_err() {
            break 'session REMOTE_NET_EXIT_OK;
        }
        match run_viewer_session(&options, start, &mut gui_messages, &sink).await {
            Ok(()) => REMOTE_NET_EXIT_OK,
            Err(ViewerSetupFailure(failure)) => {
                eprintln!("remote-net: viewer session could not start: {failure}");
                REMOTE_NET_EXIT_FAILURE
            }
        }
    };
    drop(sink);
    if let Err(e) = writer_done.await {
        eprintln!("remote-net: GUI writer task ended abnormally: {e}");
    }
    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down, repeat: false }
    }

    #[test]
    fn handover_dials_are_cut_short_only_in_the_first_half_of_the_deadline() {
        let attempts: Vec<Option<u64>> = (0..7).map(viewer_handover_dial_attempt_ms).collect();
        assert_eq!(attempts, [Some(2_000), Some(2_000), Some(2_000), Some(2_000), Some(2_000), None, None]);
        // 짧게 끊는 다이얼들이 끝난 뒤 마지막 다이얼에 기한의 절반이 남는다 — 핸드셰이크가 느린 중계도 거기서 붙는다
        let cut_ms: u64 = attempts.iter().flatten().sum();
        assert_eq!(VIEWER_CONNECT_TIMEOUT_MS - cut_ms, 10_000);
    }

    #[test]
    fn modifier_swap_and_meta_keyup_fixups_follow_the_two_operating_systems() {
        // macOS 뷰어 → Windows 호스트: ⌘ 는 Alt 자리로 가고, ⌘ 를 누른 동안 keyup 이 오지 않은 키의 up 이 ⌘ 뒤에 붙는다
        let mut mac_to_windows = ViewerKeyFixups::new(RemoteOs::Macos, RemoteOs::Windows);
        let sent = mac_to_windows.apply(vec![key("MetaLeft", true), key("KeyR", true), RemoteInputEvent::Move { x: 1, y: 2 }, key("MetaLeft", false), key("ControlLeft", true)]);
        assert!(sent == vec![key("AltLeft", true), key("KeyR", true), RemoteInputEvent::Move { x: 1, y: 2 }, key("AltLeft", false), key("KeyR", false), key("ControlLeft", true)]);

        // ReleaseAll 뒤에는 밀린 up 을 만들지 않는다
        mac_to_windows.apply(vec![key("MetaLeft", true), key("KeyW", true)]);
        mac_to_windows.forget_held_keys();
        assert!(mac_to_windows.apply(vec![key("MetaLeft", false)]) == vec![key("AltLeft", false)]);

        // Windows 뷰어 → macOS 호스트: 자리만 바꾼다(keyup 은 제대로 오므로 합성하지 않는다)
        let mut windows_to_mac = ViewerKeyFixups::new(RemoteOs::Windows, RemoteOs::Macos);
        assert!(windows_to_mac.apply(vec![key("AltLeft", true), key("KeyC", true), key("AltLeft", false), key("MetaRight", true)]) == vec![key("MetaLeft", true), key("KeyC", true), key("MetaLeft", false), key("AltRight", true)]);

        // 양쪽이 같은 계열이면 그대로
        let mut windows_to_linux = ViewerKeyFixups::new(RemoteOs::Windows, RemoteOs::Linux);
        let unchanged = vec![key("MetaLeft", true), key("KeyR", true), key("MetaLeft", false), RemoteInputEvent::Wheel { dx: 0, dy: 120 }, RemoteInputEvent::SecureAttention];
        assert!(windows_to_linux.apply(unchanged.clone()) == unchanged);

        // macOS 뷰어의 Caps Lock 은 macOS 가 아닌 호스트에서 한/영 한 번이 된다 — 호스트의 진짜 Caps Lock 은 켜지지 않는다
        let mut mac_to_linux = ViewerKeyFixups::new(RemoteOs::Macos, RemoteOs::Linux);
        assert!(mac_to_linux.apply(vec![key("CapsLock", true), key("CapsLock", false), key("KeyA", true)]) == vec![RemoteInputEvent::HangulToggle, key("KeyA", true)]);
        let mut mac_to_mac = ViewerKeyFixups::new(RemoteOs::Macos, RemoteOs::Macos);
        assert!(mac_to_mac.apply(vec![key("CapsLock", true), key("CapsLock", false)]) == vec![key("CapsLock", true), key("CapsLock", false)]);
        assert!(windows_to_linux.apply(vec![key("CapsLock", true)]) == vec![key("CapsLock", true)]);
    }

    #[test]
    fn lock_state_drops_caps_where_caps_lock_is_hangul_and_num_from_a_mac_viewer() {
        let lock = |caps, num| RemoteInputEvent::LockState { caps, num };
        // 같은 계열끼리는 그대로
        let mut windows_to_linux = ViewerKeyFixups::new(RemoteOs::Windows, RemoteOs::Linux);
        assert!(windows_to_linux.apply(vec![lock(Some(true), Some(false)), key("KeyA", true)]) == vec![lock(Some(true), Some(false)), key("KeyA", true)]);
        // macOS 뷰어 → 다른 OS: Caps Lock 은 한/영이라 지우고, Num Lock 은 Mac 에 없어 지운다 — 남는 것이 없으면 보내지 않는다
        let mut mac_to_windows = ViewerKeyFixups::new(RemoteOs::Macos, RemoteOs::Windows);
        assert!(mac_to_windows.apply(vec![lock(Some(true), Some(false)), key("KeyA", true)]) == vec![key("KeyA", true)]);
        // macOS 끼리: Caps Lock 은 진짜 잠금이라 맞춘다
        let mut mac_to_mac = ViewerKeyFixups::new(RemoteOs::Macos, RemoteOs::Macos);
        assert!(mac_to_mac.apply(vec![lock(Some(true), Some(false))]) == vec![lock(Some(true), None)]);
        // 다른 OS → macOS 호스트: 지우지 않는다(호스트가 모르는 Num Lock 은 호스트가 건너뛴다)
        let mut windows_to_mac = ViewerKeyFixups::new(RemoteOs::Windows, RemoteOs::Macos);
        assert!(windows_to_mac.apply(vec![lock(Some(false), Some(true))]) == vec![lock(Some(false), Some(true))]);
    }

    #[test]
    fn host_notice_text_is_cleaned_before_it_reaches_the_gui() {
        use gpv_remote_core::wire::RemoteHostNoticeKind;
        let notice = sanitized_host_notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some(format!("libx264\u{202E}\r\n{}", "x".repeat(500))) });
        let detail = notice.detail.unwrap();
        assert!(detail.starts_with("libx264x") && detail.chars().count() == PEER_TEXT_MAX_CHARS);
        assert_eq!(sanitized_host_notice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None }).detail, None);
    }

    #[test]
    fn host_notices_wait_for_hello_ack_and_a_flood_of_them_ends_the_session() {
        use gpv_remote_core::wire::{RemoteDeniedReason, RemoteHostNoticeKind};
        use ViewerHostMessageAction as Action;
        const MAX: u32 = VIEWER_HOST_NOTICES_PER_WINDOW_MAX;
        let notice = || HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: Some("x\u{202E}\r\ny".into()) });
        let shown = Action::ShowNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: Some("xy".into()) });
        let violation = Action::End(RemoteViewerDisconnectReason::ProtocolViolation);

        // HelloAck 전의 알림은 버린다 — 아무리 많이 와도 GUI 로 가지 않고 건수에도 치지 않는다
        let mut to_gui = HostTimedGuiMessageWindow::new(MAX);
        for _ in 0..10 * MAX {
            assert_eq!(route_host_message(None, notice(), &mut to_gui, 0), Action::Ignore);
        }
        // 연결 뒤에는 문구를 정리해 넘기되, 창 하나에 상한까지만 — 넘기면 끊는다
        for _ in 0..MAX {
            assert_eq!(route_host_message(Some(RemotePermission::Control), notice(), &mut to_gui, VIEWER_HOST_TIMED_WINDOW_MS - 1), shown);
        }
        assert_eq!(route_host_message(Some(RemotePermission::Control), notice(), &mut to_gui, VIEWER_HOST_TIMED_WINDOW_MS - 1), violation);
        // 창이 넘어가면 다시 받는다
        assert_eq!(route_host_message(Some(RemotePermission::Control), notice(), &mut to_gui, VIEWER_HOST_TIMED_WINDOW_MS), shown);

        // PIN 요청도 호스트가 고른 때에 GUI 로 간다 — 같은 건수에 친다
        let mut to_gui = HostTimedGuiMessageWindow::new(MAX);
        for _ in 0..MAX {
            assert_eq!(route_host_message(None, HostToViewerMessage::PinRequired { attempts_left: 3 }, &mut to_gui, 0), Action::AskPin { attempts_left: 3 });
        }
        assert_eq!(route_host_message(None, HostToViewerMessage::PinRequired { attempts_left: 3 }, &mut to_gui, 0), violation);

        // 나머지는 건수와 무관하다
        let mut to_gui = HostTimedGuiMessageWindow::new(0);
        assert_eq!(route_host_message(None, HostToViewerMessage::Denied { reason: RemoteDeniedReason::Busy }, &mut to_gui, 0), Action::End(RemoteViewerDisconnectReason::Denied { reason: RemoteDeniedReason::Busy }));
        assert_eq!(route_host_message(Some(RemotePermission::Control), HostToViewerMessage::Bye { reason: RemoteSessionEndReason::HostStopped }, &mut to_gui, 0), Action::End(RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostStopped }));
        assert_eq!(route_host_message(Some(RemotePermission::Control), HostToViewerMessage::Ping { nonce: 7 }, &mut to_gui, 0), Action::ReplyPong { nonce: 7 });
        let hello_ack = || HostToViewerMessage::HelloAck {
            minor: 0,
            app: None,
            permission: RemotePermission::View,
            host_os: RemoteOs::Linux,
            displays: Vec::new(),
            notices: vec![RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("libx264\u{0}".into()) }],
            files: true,
            auto_approved: true,
            can_lock: true,
        };
        let connect = Action::Connect {
            minor: 0,
            app: None,
            permission: RemotePermission::View,
            host_os: RemoteOs::Linux,
            displays: Vec::new(),
            // minor 0 = v0.29.0 이하 호스트 — 판 알림이 앞에 붙는다
            notices: vec![RemoteHostNotice { kind: RemoteHostNoticeKind::HostOutdated, detail: None }, RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("libx264".into()) }],
            // 보기 전용 세션에 실려 온 files 는 믿지 않는다
            files: false,
            // 자동 재접속의 근거일 뿐 권한이 아니다 — 그대로 넘긴다
            auto_approved: true,
            // 보기 전용 세션에 실려 온 canLock 도 믿지 않는다 — [잠그기]를 그리지 않는다
            can_lock: false,
        };
        assert_eq!(route_host_message(None, hello_ack(), &mut to_gui, 0), connect);
        let control_ack = HostToViewerMessage::HelloAck { minor: 0, app: None, permission: RemotePermission::Control, host_os: RemoteOs::Linux, displays: Vec::new(), notices: Vec::new(), files: false, auto_approved: false, can_lock: true };
        assert!(matches!(route_host_message(None, control_ack, &mut to_gui, 0), Action::Connect { can_lock: true, .. }));
        // 세션 도중의 디스플레이 목록은 연결 뒤에만, 알림과 같은 건수 안에서 넘긴다
        let displays = || HostToViewerMessage::Displays { displays: vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true, modes: Vec::new() }], capture_display_id: Some(0) };
        let mut limited = HostTimedGuiMessageWindow::new(1);
        assert_eq!(route_host_message(None, displays(), &mut limited, 0), Action::Ignore);
        assert_eq!(
            route_host_message(Some(RemotePermission::Control), displays(), &mut limited, 0),
            Action::ShowDisplays { displays: vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true, modes: Vec::new() }], capture_display_id: Some(0) }
        );
        assert_eq!(route_host_message(Some(RemotePermission::Control), displays(), &mut limited, 0), violation);
        // 해상도 메뉴(§8-N)의 지어낸 크기는 창으로 넘기지 않는다
        let mode = |width, height| gpv_remote_core::wire::RemoteDisplayMode { width, height };
        let with_modes = HostToViewerMessage::Displays { displays: vec![RemoteDisplay { id: 0, width: 1024, height: 768, primary: true, modes: vec![mode(0, 0), mode(1600, 900), mode(99_999, 900)] }], capture_display_id: None };
        assert!(matches!(
            route_host_message(Some(RemotePermission::Control), with_modes, &mut HostTimedGuiMessageWindow::new(1), 0),
            Action::ShowDisplays { displays, .. } if displays[0].modes == [mode(1600, 900)]
        ));
        // 두 번째 HelloAck · Granted · 모르는 type
        for ignored in [hello_ack(), HostToViewerMessage::Granted { permission: RemotePermission::Control }, HostToViewerMessage::Unknown] {
            assert_eq!(route_host_message(Some(RemotePermission::Control), ignored, &mut to_gui, 0), Action::Ignore);
        }
        // Pong 은 링크 상태의 재료다 — 건수에 치지 않는다(창이 0 이어도 끊지 않는다)
        assert_eq!(route_host_message(Some(RemotePermission::Control), HostToViewerMessage::Pong { nonce: 1 }, &mut to_gui, 0), Action::HeardPong { nonce: 1 });
    }

    /// Hello 는 이 뷰어의 minor 와 앱 판을 싣는다 — 호스트 연결 로그의 상대 판이 이것이다.
    #[test]
    fn the_viewer_hello_carries_its_own_minor_and_app_version() {
        let start = ViewerStart {
            host: String::new(),
            app_version: "0.30.0".into(),
            want: RemotePermission::View,
            max_width: 1920,
            max_height: 1080,
            viewer_key: None,
            handover: false,
            hide_video_cursor: true,
            screen_codec: true,
            h264_fallback: false,
            screen_profile: RemoteScreenProfile::VideoSharp,
        };
        match viewer_hello(&start) {
            ViewerToHostMessage::Hello { minor, app, hide_video_cursor, screen_codecs, video_mode, screen_profile, .. } => {
                // 출하 빌드는 보내는 단계가 없는 gsc3 을 알리지 않는다
                let names = if cfg!(feature = "local-test-relay") { "gsc1 gsc2 gsc3" } else { "gsc1 gsc2" };
                assert_eq!((minor, app.as_deref(), hide_video_cursor, screen_codecs.join(" ").as_str()), (REMOTE_WIRE_MINOR, Some("0.30.0"), false, names));
                // 단계는 늘 싣는다(옛 호스트는 버린다) — 안전망은 `video_mode` 로 간다
                assert_eq!((video_mode, screen_profile), (false, Some(RemoteScreenProfile::VideoSharp)));
            }
            other => panic!("expected Hello, got {other:?}"),
        }
    }

    /// 화면 형식 이름과 와이어 minor 는 같이 오른다 — 이름만 올리면 옛 호스트를 다른 판으로 알아보지 못한다.
    #[test]
    fn the_screen_codec_name_and_the_wire_minor_move_together() {
        assert_eq!(
            (REMOTE_WIRE_MINOR, SCREEN_CODEC_NAME),
            (2, "gsc1"),
            "형식 이름을 올렸으면 minor 를 올리고 옛 이름의 디코더를 얼려 실어라(remote-desktop-design §8.4, remote-screen-codec-design §4.6)"
        );
    }

    /// 판이 다른 호스트에는 알림만 붙이고 끊지 않는다 — 뷰어 쪽 판 하한은 없다(remote-desktop-design §8.4).
    #[test]
    fn a_host_on_another_wire_minor_gets_a_version_notice_and_never_an_end() {
        use gpv_remote_core::wire::RemoteDeniedReason;
        use ViewerHostMessageAction as Action;
        let ack = |minor: u16, app: Option<&str>| HostToViewerMessage::HelloAck {
            minor,
            app: app.map(str::to_string),
            permission: RemotePermission::Control,
            host_os: RemoteOs::Windows,
            displays: Vec::new(),
            notices: vec![RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None }],
            files: false,
            auto_approved: false,
            can_lock: false,
        };
        let connect = |minor: u16, app: Option<&str>| {
            let mut to_gui = HostTimedGuiMessageWindow::new(0);
            match route_host_message(None, ack(minor, app), &mut to_gui, 0) {
                Action::Connect { app, notices, .. } => (app, notices),
                other => panic!("minor {minor} must connect, got {other:?}"),
            }
        };
        let locked = RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None };
        // v0.29.0 이하 호스트(minor 0 · app 없음) — 끊지 않고 "옛 판" 알림을 앞에 붙인다
        assert_eq!(connect(0, None), (None, vec![RemoteHostNotice { kind: RemoteHostNoticeKind::HostOutdated, detail: None }, locked.clone()]));
        // 같은 minor 는 알림이 없다 — 앱 판이 달라도(패치) 띄우지 않는다
        assert_eq!(connect(REMOTE_WIRE_MINOR, Some("9.9.9")), (Some("9.9.9".into()), vec![locked.clone()]));
        // 호스트가 더 새 판이다 — 호스트는 자기 minor 를 싣는다
        assert_eq!(
            connect(REMOTE_WIRE_MINOR + 1, Some("0.31.0")),
            (Some("0.31.0".into()), vec![RemoteHostNotice { kind: RemoteHostNoticeKind::ViewerOutdated, detail: Some("0.31.0".into()) }, locked.clone()])
        );
        // 판 글자가 아닌 app 은 버린다 — 알림 · 상태 어디에도 싣지 않는다
        assert_eq!(connect(REMOTE_WIRE_MINOR + 1, Some("0.31.0 <b>")), (None, vec![RemoteHostNotice { kind: RemoteHostNoticeKind::ViewerOutdated, detail: None }, locked.clone()]));
        // 호스트가 판 알림을 스스로 실어 보내도 detail 은 판 글자만 남는다
        let mut to_gui = HostTimedGuiMessageWindow::new(1);
        let forged = HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::HostOutdated, detail: Some("0.29.0\r\nfake".into()) });
        assert_eq!(route_host_message(Some(RemotePermission::Control), forged, &mut to_gui, 0), Action::ShowNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::HostOutdated, detail: None }));
        // 옛 판임을 알리는 거절은 그대로 끝이다 — 이 PC 를 올리라는 문구는 창이 고른다
        let mut to_gui = HostTimedGuiMessageWindow::new(0);
        assert_eq!(
            route_host_message(None, HostToViewerMessage::Denied { reason: RemoteDeniedReason::PeerOutdated }, &mut to_gui, 0),
            Action::End(RemoteViewerDisconnectReason::Denied { reason: RemoteDeniedReason::PeerOutdated })
        );
    }

    #[test]
    fn host_clipboard_reaches_the_gui_only_in_a_control_session_within_the_limit_and_the_flood_limit() {
        use gpv_remote_core::wire::CLIPBOARD_TEXT_MAX_BYTES;
        use ViewerHostMessageAction as Action;
        let clipboard = |text: &str| HostToViewerMessage::ClipboardText { text: Redacted::new(text.to_string()) };
        let mut to_gui = HostTimedGuiMessageWindow::new(2);
        // 연결 전 · 보기 전용 세션 · 상한 밖 · 빈 것은 버린다 — 건수에도 치지 않는다
        assert_eq!(route_host_message(None, clipboard("x"), &mut to_gui, 0), Action::Ignore);
        assert_eq!(route_host_message(Some(RemotePermission::View), clipboard("x"), &mut to_gui, 0), Action::Ignore);
        assert_eq!(route_host_message(Some(RemotePermission::Control), clipboard(&"a".repeat(CLIPBOARD_TEXT_MAX_BYTES + 1)), &mut to_gui, 0), Action::Ignore);
        assert_eq!(route_host_message(Some(RemotePermission::Control), clipboard(""), &mut to_gui, 0), Action::Ignore);
        // 제어 세션: 넘기되 알림과 같은 건수 안에서 — 넘기면 끊는다
        assert_eq!(route_host_message(Some(RemotePermission::Control), clipboard("x"), &mut to_gui, 0), Action::ApplyClipboard(Redacted::new("x".into())));
        assert_eq!(route_host_message(Some(RemotePermission::Control), clipboard("y"), &mut to_gui, 0), Action::ApplyClipboard(Redacted::new("y".into())));
        assert_eq!(route_host_message(Some(RemotePermission::Control), clipboard("z"), &mut to_gui, 0), Action::End(RemoteViewerDisconnectReason::ProtocolViolation));
    }

    #[test]
    fn host_cursor_shapes_reach_the_gui_only_in_a_control_session_checked_and_on_their_own_count() {
        use gpv_remote_core::wire::RemoteHostNoticeKind;
        use ViewerHostMessageAction as Action;
        let good = RemoteCursorImage::from_rgba(1, 1, 0, 0, &[0, 0, 0, 255]).unwrap();
        let control = Some(RemotePermission::Control);
        let mut shapes = HostTimedGuiMessageWindow::new(4);
        // 연결 전 · 보기 전용 세션은 버린다 — 건수에도 치지 않는다
        assert_eq!(route_host_cursor_shape(None, 1, Some(good.clone()), false, &mut shapes, 0), Action::Ignore);
        assert_eq!(route_host_cursor_shape(Some(RemotePermission::View), 1, Some(good.clone()), false, &mut shapes, 0), Action::Ignore);
        assert_eq!(route_host_cursor_shape(Some(RemotePermission::View), 1, None, true, &mut shapes, 0), Action::Ignore);
        assert_eq!(route_host_cursor_shape(control, 1, Some(good.clone()), false, &mut shapes, 0), Action::ShowCursorShape { id: 1, image: Some(good.clone()), hidden: false });
        assert_eq!(route_host_cursor_shape(control, 1, None, false, &mut shapes, 0), Action::ShowCursorShape { id: 1, image: None, hidden: false });
        // 숨음(§10-P)은 픽셀 없이만 넘긴다 — 붙어 와도 버린다
        assert_eq!(route_host_cursor_shape(control, 4, Some(good.clone()), true, &mut shapes, 0), Action::ShowCursorShape { id: 4, image: None, hidden: true });
        // 길이가 틀린 픽셀은 창에 넘기지 않는다 — 그래도 건수에는 친다
        let lying = RemoteCursorImage { w: 2, ..good.clone() };
        assert_eq!(route_host_cursor_shape(control, 2, Some(lying), false, &mut shapes, 0), Action::Ignore);
        assert_eq!(route_host_cursor_shape(control, 3, Some(good.clone()), false, &mut shapes, 0), Action::End(RemoteViewerDisconnectReason::ProtocolViolation));
        // 알림의 건수와는 따로다: 모양이 창을 채워도 알림은 지나간다
        let mut notices = HostTimedGuiMessageWindow::new(1);
        let notice = HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: None });
        assert!(matches!(route_host_message(control, notice, &mut notices, 0), Action::ShowNotice(_)));
        // 모양이 공용 경로로 잘못 들어와도 창으로 가지 않는다
        assert_eq!(route_host_message(control, HostToViewerMessage::CursorShape { id: 1, image: None, hidden: false }, &mut notices, 0), Action::Ignore);
    }

    #[test]
    fn host_display_thumbnails_reach_the_gui_once_connected_checked_and_on_their_own_count() {
        use ViewerHostMessageAction as Action;
        let good = RemoteDisplayThumbnail::from_rgb(2, 1, &[1, 2, 3, 4, 5, 6]).unwrap();
        let mut thumbnails = HostTimedGuiMessageWindow::new(3);
        assert_eq!(route_host_display_thumbnail(None, 1, Some(good.clone()), &mut thumbnails, 0), Action::Ignore, "not before the session");
        // 보기 전용 세션도 받는다 — 이미 보는 화면이다
        assert_eq!(route_host_display_thumbnail(Some(RemotePermission::View), 1, Some(good.clone()), &mut thumbnails, 0), Action::ShowDisplayThumbnail { display_id: 1, image: Some(good.clone()) });
        // 길이가 틀린 픽셀은 그림 없이 넘긴다(카드가 기다림을 끝낸다)
        let lying = RemoteDisplayThumbnail { w: 3, ..good.clone() };
        assert_eq!(route_host_display_thumbnail(Some(RemotePermission::Control), 2, Some(lying), &mut thumbnails, 0), Action::ShowDisplayThumbnail { display_id: 2, image: None });
        assert_eq!(route_host_display_thumbnail(Some(RemotePermission::Control), 3, None, &mut thumbnails, 0), Action::ShowDisplayThumbnail { display_id: 3, image: None });
        assert_eq!(route_host_display_thumbnail(Some(RemotePermission::Control), 4, None, &mut thumbnails, 0), Action::End(RemoteViewerDisconnectReason::ProtocolViolation));
        // 공용 경로로 잘못 들어와도 창으로 가지 않는다
        let mut notices = HostTimedGuiMessageWindow::new(VIEWER_HOST_NOTICES_PER_WINDOW_MAX);
        assert_eq!(route_host_message(Some(RemotePermission::Control), HostToViewerMessage::DisplayThumbnail { display_id: 1, image: None }, &mut notices, 0), Action::Ignore);
    }

    #[test]
    fn the_host_can_only_lower_a_control_session_to_view() {
        use ViewerHostMessageAction as Action;
        let changed = |permission| HostToViewerMessage::PermissionChanged { permission };
        let mut to_gui = HostTimedGuiMessageWindow::new(VIEWER_HOST_NOTICES_PER_WINDOW_MAX);
        assert_eq!(route_host_message(Some(RemotePermission::Control), changed(RemotePermission::View), &mut to_gui, 0), Action::LowerToView);
        // 올리는 것 · 이미 보기 전용 · 연결 전은 버린다
        assert_eq!(route_host_message(Some(RemotePermission::View), changed(RemotePermission::Control), &mut to_gui, 0), Action::Ignore);
        assert_eq!(route_host_message(Some(RemotePermission::View), changed(RemotePermission::View), &mut to_gui, 0), Action::Ignore);
        assert_eq!(route_host_message(None, changed(RemotePermission::View), &mut to_gui, 0), Action::Ignore);
    }

    /// 영상 스트림 하나의 바이트: 머리 + 프레임들(첫 프레임이 키프레임, 33ms 간격).
    fn video_stream_bytes(avcc: &[u8], frames: &[&[u8]]) -> Vec<u8> {
        use gpv_remote_core::wire::{encode_control_frame, encode_video_frame_len, encode_video_frame_meta};
        // 머리의 크기는 일부러 틀리게 적는다 — GUI 로 가는 값은 SPS 에서 읽은 것이어야 한다
        let header = RemoteVideoStreamHeader { run_id: 4, display_id: 0, width: 1, height: 1, fps: 30, rung: 0, boost: false, view: 0, avcc: RemoteVideoStreamHeader::encode_avcc(avcc), screen: None };
        let mut bytes = encode_control_frame(&header).unwrap();
        for (index, frame) in frames.iter().enumerate() {
            bytes.extend(encode_video_frame_len(frame.len()).unwrap());
            bytes.extend(encode_video_frame_meta(index == 0, index as u32 * 33));
            bytes.extend(*frame);
        }
        bytes
    }

    enum SentToGui {
        Message(ViewerNetToGuiMessage),
        Video(usize),
        ViewVideo(u8, usize),
    }

    /// 머리 읽기 + 실행 하나(세션에서는 머리를 먼저 읽고 화면별 태스크에 넘긴다).
    #[allow(clippy::too_many_arguments)]
    async fn forward_test_run(stream: &mut &[u8], sink: &ViewerGuiSink, max_width: u32, max_height: u32, screen_codec_announced: bool, progress: &ViewerVideoProgress, run_starts: &mut HostTimedGuiMessageWindow, now_ms: u64) -> ViewerVideoRunEnd {
        match read_video_run_header(stream).await {
            Ok(header) => forward_one_video_run(stream, header, sink, max_width, max_height, screen_codec_announced, progress, run_starts, now_ms).await,
            Err(end) => end,
        }
    }

    fn sent_to_gui(frames: &mut mpsc::Receiver<Vec<u8>>) -> Vec<SentToGui> {
        use gpv_remote_core::local_frame::{decode_local_json_body, parse_local_frame_prefix, LOCAL_FRAME_PREFIX_BYTES};
        let mut sent = Vec::new();
        while let Ok(frame) = frames.try_recv() {
            let (kind, body_len) = parse_local_frame_prefix(frame[..LOCAL_FRAME_PREFIX_BYTES].try_into().unwrap()).unwrap();
            let body = &frame[LOCAL_FRAME_PREFIX_BYTES..];
            assert_eq!(body.len(), body_len);
            sent.push(match kind {
                LocalFrameKind::Json => SentToGui::Message(decode_local_json_body(body).unwrap()),
                LocalFrameKind::Video => SentToGui::Video(body_len),
                LocalFrameKind::ViewVideo => SentToGui::ViewVideo(body[0], body_len - 1),
            });
        }
        sent
    }

    // 1920x1080 libx264 의 avcC(core::avc 테스트의 첫 벡터)
    const AVCC_1080P: [u8; 40] = [
        0x01, 0x42, 0xc0, 0x28, 0xff, 0xe1, 0x00, 0x19, 0x67, 0x42, 0xc0, 0x28, 0xda, 0x01, 0xe0, 0x08, 0x9f, 0x97, 0x01, 0x10, 0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0xc8, 0xf1, 0x83,
        0x2a, 0x01, 0x00, 0x04, 0x68, 0xce, 0x0f, 0xc8,
    ];

    #[tokio::test]
    async fn a_video_run_reaches_the_gui_and_a_flood_of_runs_is_a_violation() {
        let (frames_tx, mut frames) = mpsc::channel(64);
        let sink = ViewerGuiSink(frames_tx);
        let progress = ViewerVideoProgress::default();
        let run = video_stream_bytes(&AVCC_1080P, &[&[0, 0, 0, 2, 0x65, 0x88], &[0, 0, 0, 2, 0x41, 0x9a]]);

        let mut run_starts = HostTimedGuiMessageWindow::new(2);
        assert!(matches!(forward_test_run(&mut run.as_slice(), &sink, 3840, 2160, false, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
        let sent = sent_to_gui(&mut frames);
        assert!(matches!(&sent[..], [SentToGui::Message(ViewerNetToGuiMessage::VideoHeader(header)), SentToGui::Video(11), SentToGui::Video(11)] if (header.run_id, header.width, header.height) == (4, 1920, 1080)));
        assert_eq!(progress.get(), Some((4, 33)));

        // 창 하나에 받는 실행 수를 넘긴 호스트: 머리가 GUI 로 가지 않고 끊긴다
        assert!(matches!(forward_test_run(&mut run.as_slice(), &sink, 3840, 2160, false, &progress, &mut run_starts, 1).await, ViewerVideoRunEnd::StreamOver));
        assert_eq!(sent_to_gui(&mut frames).len(), 3);
        assert!(matches!(forward_test_run(&mut run.as_slice(), &sink, 3840, 2160, false, &progress, &mut run_starts, 2).await, ViewerVideoRunEnd::Violation));
        assert!(sent_to_gui(&mut frames).is_empty());
        // 머리를 내지 않고 끝난 스트림은 실행으로 치지 않는다
        let mut run_starts = HostTimedGuiMessageWindow::new(1);
        for _ in 0..5 {
            let mut no_header: &[u8] = &[];
            assert!(matches!(forward_test_run(&mut no_header, &sink, 3840, 2160, false, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
        }
        assert!(matches!(forward_test_run(&mut run.as_slice(), &sink, 3840, 2160, false, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
        assert_eq!(sent_to_gui(&mut frames).len(), 3);

        // 채움으로 부풀린 avcC(종류가 PPS 인 항목) — 머리째 GUI 로 가기 전에 끊긴다
        let mut padded = AVCC_1080P[..33].to_vec();
        padded.extend([1, 0x08, 0x00, 0x68]);
        padded.extend([0xff; 0x7ff]);
        let mut run_starts = HostTimedGuiMessageWindow::new(10);
        assert!(matches!(forward_test_run(&mut video_stream_bytes(&padded, &[]).as_slice(), &sink, 3840, 2160, false, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::Violation));
        // PPS 목록에 숨긴 SPS(8192x4320)
        let hidden_sps = [
            &AVCC_1080P[..33],
            &[2, 0x00, 0x1a, 0x67, 0x42, 0xc0, 0x3c, 0xda, 0x00, 0x20, 0x00, 0x08, 0x76, 0xc0, 0x44, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0x7a, 0x3c, 0x20, 0x10, 0xa8][..],
            &AVCC_1080P[34..],
        ]
        .concat();
        assert!(matches!(forward_test_run(&mut video_stream_bytes(&hidden_sps, &[]).as_slice(), &sink, 3840, 2160, false, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::Violation));
        // 프레임의 NAL 안에 시작 코드와 SPS
        let smuggled = video_stream_bytes(&AVCC_1080P, &[&[0, 0, 0, 2, 0x65, 0x88], &[0, 0, 0, 8, 0x06, 0x05, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0]]);
        assert!(matches!(forward_test_run(&mut smuggled.as_slice(), &sink, 3840, 2160, false, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::Violation));
        // 위 셋 가운데 GUI 에 닿은 것은 마지막 스트림의 머리와 첫 프레임뿐이다
        assert!(matches!(&sent_to_gui(&mut frames)[..], [SentToGui::Message(ViewerNetToGuiMessage::VideoHeader(_)), SentToGui::Video(11)]));

        // 보조 화면(모니터를 새 창으로)의 실행: 머리는 번호를 단 채, 프레임은 `ViewVideo` 로 간다
        let header: RemoteVideoStreamHeader = serde_json::from_slice(&run[4..4 + u32::from_le_bytes(run[..4].try_into().unwrap()) as usize]).unwrap();
        let header = RemoteVideoStreamHeader { view: 2, ..header };
        let frames_only = &run[4 + u32::from_le_bytes(run[..4].try_into().unwrap()) as usize..];
        let mut run_starts = HostTimedGuiMessageWindow::new(10);
        assert!(matches!(forward_one_video_run(&mut &frames_only[..], header, &sink, 3840, 2160, false, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
        assert!(matches!(&sent_to_gui(&mut frames)[..], [SentToGui::Message(ViewerNetToGuiMessage::VideoHeader(header)), SentToGui::ViewVideo(2, 11), SentToGui::ViewVideo(2, 11)] if header.view == 2));
    }

    /// 화면 코덱 실행 하나의 바이트 — 머리의 크기는 일부러 틀리게 적는다(GUI 로 가는 값은 스트림 머리의 것이어야 한다).
    fn screen_stream_bytes(header: RemoteVideoStreamHeader, frames: &[&[u8]]) -> Vec<u8> {
        use gpv_remote_core::wire::{encode_control_frame, encode_video_frame_len, encode_video_frame_meta};
        let mut bytes = encode_control_frame(&header).unwrap();
        for (index, frame) in frames.iter().enumerate() {
            bytes.extend(encode_video_frame_len(frame.len()).unwrap());
            bytes.extend(encode_video_frame_meta(index == 0, index as u32 * 16));
            bytes.extend(*frame);
        }
        bytes
    }

    #[tokio::test]
    async fn a_screen_codec_run_reaches_the_gui_only_when_announced_and_within_the_box() {
        use gpv_remote_core::wire::RemoteScreenStreamConfig;
        let (frames_tx, mut frames) = mpsc::channel(64);
        let sink = ViewerGuiSink(frames_tx);
        let progress = ViewerVideoProgress::default();
        let stream_header = gpv_screen_codec::ScreenEncoder::new(1920, 1080, 1).unwrap().stream_header();
        let header = RemoteVideoStreamHeader { run_id: 6, display_id: 0, width: 1, height: 1, fps: 60, rung: 0, boost: false, view: 0, avcc: String::new(), screen: Some(RemoteScreenStreamConfig::new(SCREEN_CODEC_NAME, &stream_header)) };
        // 화면 코덱의 장에는 NAL 이 없다 — H.264 였다면 시작 코드 · SPS 로 끊겼을 바이트도 그대로 간다
        let run = screen_stream_bytes(header.clone(), &[&[0, 0, 1, 0x67, 9], &[7]]);
        let mut run_starts = HostTimedGuiMessageWindow::new(10);
        assert!(matches!(forward_test_run(&mut run.as_slice(), &sink, 3840, 2160, true, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
        let sent = sent_to_gui(&mut frames);
        assert!(matches!(&sent[..], [SentToGui::Message(ViewerNetToGuiMessage::VideoHeader(sent)), SentToGui::Video(10), SentToGui::Video(6)] if (sent.width, sent.height, sent.screen.is_some()) == (1920, 1080, true)));
        assert_eq!(progress.get(), Some((6, 16)));

        let violates = |header: RemoteVideoStreamHeader, announced: bool, max: (u32, u32)| {
            let (sink, progress) = (sink.clone(), ViewerVideoProgress::default());
            async move {
                let mut run_starts = HostTimedGuiMessageWindow::new(10);
                let run = screen_stream_bytes(header, &[&[1]]);
                matches!(forward_test_run(&mut run.as_slice(), &sink, max.0, max.1, announced, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::Violation)
            }
        };
        // 알리지 않은 뷰어(옛 창 · [동영상 모드]의 재접속 전)에게 온 화면 코덱 실행
        assert!(violates(header.clone(), false, (3840, 2160)).await);
        // 선언한 상자보다 큰 화면
        assert!(violates(header.clone(), true, (1280, 720)).await);
        // 보조 화면(모니터를 새 창으로)의 화면 코덱 실행도 알리지 않은 뷰어에게는 위반이다
        assert!(violates(RemoteVideoStreamHeader { view: 1, ..header.clone() }, false, (3840, 2160)).await);
        // 모르는 코덱 이름 · avcC 를 같이 실은 머리 · 길이를 넘는 머리 · 읽을 수 없는 머리
        let with_screen = |config: RemoteScreenStreamConfig| RemoteVideoStreamHeader { screen: Some(config), ..header.clone() };
        assert!(violates(with_screen(RemoteScreenStreamConfig::new("gsc4", &stream_header)), true, (3840, 2160)).await);
        assert!(violates(RemoteVideoStreamHeader { avcc: RemoteVideoStreamHeader::encode_avcc(&AVCC_1080P), ..header.clone() }, true, (3840, 2160)).await);
        let mut long = stream_header.clone();
        long.resize(SCREEN_STREAM_HEADER_MAX_BYTES + 1, 0);
        assert!(violates(with_screen(RemoteScreenStreamConfig::new(SCREEN_CODEC_NAME, &long)), true, (3840, 2160)).await);
        assert!(violates(with_screen(RemoteScreenStreamConfig::new(SCREEN_CODEC_NAME, b"GSC1")), true, (3840, 2160)).await);
        assert!(violates(with_screen(RemoteScreenStreamConfig { codec: SCREEN_CODEC_NAME.into(), stream_header: "%%".into() }), true, (3840, 2160)).await);
        // 이름과 머리가 다른 실행 — gsc2 · gsc3 이름에 gsc1 머리, gsc1 이름에 그 프로필들의 머리
        let profiles = [(SCREEN_CODEC_VIDEO_NAME, gpv_screen_codec::ScreenCodecProfile::Video), (SCREEN_CODEC_LARGE_BLOCK_NAME, gpv_screen_codec::ScreenCodecProfile::LargeBlock)]
            .map(|(name, profile)| (name, gpv_screen_codec::ScreenEncoder::new_with_profile(1920, 1080, 1, 1, profile).unwrap().stream_header()));
        for (name, profile_header) in &profiles {
            assert!(violates(with_screen(RemoteScreenStreamConfig::new(name, &stream_header)), true, (3840, 2160)).await);
            assert!(violates(with_screen(RemoteScreenStreamConfig::new(SCREEN_CODEC_NAME, profile_header)), true, (3840, 2160)).await);
        }
        assert!(sent_to_gui(&mut frames).is_empty(), "끊긴 실행은 머리도 GUI 로 가지 않는다");

        // 알린 뷰어는 보조 화면의 화면 코덱 실행도 받는다 — 화면 코덱을 알릴 때 `Hello.screen_codec_views` 도 같이 알리고, 그 창의 디코더가 푼다
        let view_run = screen_stream_bytes(RemoteVideoStreamHeader { run_id: 7, view: 1, ..header.clone() }, &[&[1, 2]]);
        assert!(matches!(forward_test_run(&mut view_run.as_slice(), &sink, 3840, 2160, true, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
        assert!(matches!(&sent_to_gui(&mut frames)[..], [SentToGui::Message(ViewerNetToGuiMessage::VideoHeader(sent)), SentToGui::ViewVideo(1, _)] if (sent.view, sent.width, sent.screen.is_some()) == (1, 1920, true)));

        // 알린 뷰어라도 H.264 실행은 지금처럼 검사한다 — 옛 호스트는 늘 H.264 를 보낸다
        let h264 = video_stream_bytes(&AVCC_1080P, &[&[0, 0, 0, 2, 0x65, 0x88]]);
        assert!(matches!(forward_test_run(&mut h264.as_slice(), &sink, 3840, 2160, true, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
        assert!(matches!(&sent_to_gui(&mut frames)[..], [SentToGui::Message(ViewerNetToGuiMessage::VideoHeader(sent)), SentToGui::Video(11)] if sent.screen.is_none() && sent.width == 1920));

        // 동영상 프로필(gsc2) · 큰 블록 프로필(gsc3) — 알린 이름이면 받고, 알리지 않은 이름(출하 빌드의 gsc3)이면 끊는다
        for (name, profile_header) in &profiles {
            let run_header = RemoteVideoStreamHeader { run_id: 12, screen: Some(RemoteScreenStreamConfig::new(name, profile_header)), ..header.clone() };
            if !VIEWER_SCREEN_CODECS.contains(name) {
                assert!(violates(run_header, true, (3840, 2160)).await);
                continue;
            }
            let run = screen_stream_bytes(run_header, &[&[3]]);
            assert!(matches!(forward_test_run(&mut run.as_slice(), &sink, 3840, 2160, true, &progress, &mut run_starts, 0).await, ViewerVideoRunEnd::StreamOver));
            assert!(matches!(&sent_to_gui(&mut frames)[..], [SentToGui::Message(ViewerNetToGuiMessage::VideoHeader(sent)), SentToGui::Video(_)] if sent.screen.as_ref().is_some_and(|screen| screen.codec == *name)));
        }
    }

    #[test]
    fn screen_pulls_of_an_extra_view_go_out_as_the_view_messages() {
        let request = |view| GuiToViewerNetMessage::ScreenRequest { view, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 8 };
        let reset = |view| GuiToViewerNetMessage::ScreenReset { view, run_id: 2 };
        // 주 화면은 v0.29.0 호스트도 아는 옛 메시지 그대로
        assert_eq!(viewer_screen_pull_to_host(&request(0)), Some(ViewerToHostMessage::ScreenRequest { run_id: 2, drawn: 1, up_to: 3, viewer_ms: 8 }));
        assert_eq!(viewer_screen_pull_to_host(&reset(0)), Some(ViewerToHostMessage::ScreenReset { run_id: 2 }));
        assert_eq!(viewer_screen_pull_to_host(&request(1)), Some(ViewerToHostMessage::ViewScreenRequest { view: 1, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 8 }));
        assert_eq!(viewer_screen_pull_to_host(&reset(REMOTE_EXTRA_VIEWS_MAX)), Some(ViewerToHostMessage::ViewScreenReset { view: REMOTE_EXTRA_VIEWS_MAX, run_id: 2 }));
        assert_eq!(viewer_screen_pull_to_host(&request(REMOTE_EXTRA_VIEWS_MAX + 1)), None);
        assert_eq!(viewer_screen_pull_to_host(&reset(REMOTE_EXTRA_VIEWS_MAX + 1)), None);
        assert_eq!(viewer_screen_pull_to_host(&GuiToViewerNetMessage::Pause), None);
    }

    #[test]
    fn video_acks_carry_the_drawn_frame_and_never_run_ahead_of_what_was_forwarded() {
        assert_eq!(viewer_video_ack(None, Some((1, 100, 2))), None);
        // GUI 가 아직 그렸다고 알리지 않았다 — 넘긴 것
        assert_eq!(viewer_video_ack(Some((1, 900)), None), Some((1, 900, 0)));
        // 그린 것과 그때의 디코드 대기
        assert_eq!(viewer_video_ack(Some((1, 900)), Some((1, 400, 5))), Some((1, 400, 5)));
        assert_eq!(viewer_video_ack(Some((1, 900)), Some((1, 5_000, 0))), Some((1, 900, 0)));
        // 새 실행을 넘기는 중인데 그 실행에서는 아직 그린 것이 없다
        assert_eq!(viewer_video_ack(Some((2, 30)), Some((1, 400, 5))), None);
    }

    #[test]
    fn a_full_gui_queue_does_not_hold_up_the_path_report() {
        let (frames_tx, mut frames) = mpsc::channel(1);
        let sink = ViewerGuiSink(frames_tx);
        let path = ViewerNetToGuiMessage::Path { path: RemoteConnectionPath::Direct, rtt_ms: 12 };
        assert!(matches!(sink.offer_message(&path), Ok(true)));
        // GUI 가 읽지 않는다 — 기다리지 않고 버렸다고 알린다
        assert!(matches!(sink.offer_message(&path), Ok(false)));
        assert!(frames.try_recv().is_ok());
        assert!(matches!(sink.offer_message(&path), Ok(true)));
        drop(frames);
        assert!(matches!(sink.offer_message(&path), Err(ViewerGuiGone)));
    }

    #[test]
    fn text_chosen_by_the_peer_is_cleaned_before_it_is_logged() {
        // QUIC 닫기 프레임의 사유 문구가 오류의 Display 로 이어진 모양
        let error = format!("closed by peer: \u{1b}[2J\r\n[remote-viewer-net] remote-net: viewer key file was replaced{}", "!".repeat(2_000));
        let logged = connect_failure_log_text(&error);
        assert!(logged.starts_with("closed by peer: [2J[remote-viewer-net] remote-net: viewer key file was replaced!"), "{logged:?}");
        assert!(!logged.contains(['\r', '\n', '\u{1b}']));
        assert_eq!(logged.chars().count(), PEER_TEXT_MAX_CHARS);
    }
}
