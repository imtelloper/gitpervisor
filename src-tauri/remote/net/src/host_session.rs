//! 수락한 연결 하나의 일생(설계서 §5.2 의 2~5번 줄, §8): Hello → 승인 대기 → 도우미 시작 → 영상·입력 중계 → 종료 정리.
//!
//! 판단은 여기서 하지 않는다. 누구를 받을지는 코어(`host_runtime`)가 `HostPolicy` 에 묻고, 뷰어가 보낸 메시지를 어떻게
//! 다룰지는 `host::route_viewer_message` 가 정한다 — 이 파일은 그 결과를 스트림과 도우미 링크로 옮긴다.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpv_remote_core::avc::avc_stream_shape;
use gpv_remote_core::display_restore_file::{with_first_display_mode, DisplayRestoreEntry};
use gpv_remote_core::host_control_messages::{RemoteHostDisplayModeChange, RemoteHostSession};
use gpv_remote_core::local_frame::{AgentToNetMessage, NetToAgentMessage};
use gpv_remote_core::quality_ladder::{QualityAckSample, QualityLadder, QualityLadderDecision};
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::{
    encode_control_frame, encode_video_frame_len, encode_video_frame_meta, remote_extra_view_is_valid, HostToViewerMessage, RemoteConnectionPath, RemoteDeniedReason, RemoteDisplay, RemoteHostNotice,
    RemoteHostNoticeKind, RemoteOs, RemotePermission, RemoteScreenProfile, RemoteScreenStreamConfig, RemoteSessionEndReason, RemoteVideoStreamHeader, ViewerToHostMessage, remote_peer_app_version, HELLO_TIMEOUT_MS, REMOTE_EXTRA_VIEWS_MAX, REMOTE_WIRE_MINOR,
    SCREEN_STREAM_HEADER_MAX_BYTES, VIDEO_HEIGHT_HARD_MAX, VIDEO_WIDTH_HARD_MAX,
};
use gpv_screen_codec::{screen_stream_codec_name, screen_stream_size, SCREEN_CODEC_LARGE_BLOCK_NAME, SCREEN_CODEC_NAME, SCREEN_CODEC_VIDEO_NAME};
use iroh::endpoint::{Connection, Incoming, RecvStream, SendStream, VarInt};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, watch};

use crate::host::{
    host_clipboard_text_for_viewer, host_display_mode_request_due, host_display_thumbnails_request_due, host_lock_request_due, host_screen_request_to_forward, host_session_allows_files, host_session_draws_video_cursor, HOST_DISPLAY_MODE_MIN_INTERVAL_MS, HOST_LOCK_MIN_INTERVAL_MS, idle_deadline_passed, route_viewer_message, HostCaptureRestartGate, HostConnectionStage, HostInputRateWindow,
    host_screen_reset_log_line, HostScreenResetGate, HostScreenResetOutcome, HostViewerMessageAction, ViewerKey,
};
use crate::host_agent_link::{
    end_agent_session, send_to_agent, session_end_reason_reported_by_agent, spawn_agent_frame_reader, AgentLinkWriter, CaptureRunItem, CaptureRunSplitter, HostAgentEvent,
    HostAgentLauncher, HostAgentLink,
};
use crate::host_cursor_shape::HostCursorShapeGate;
use crate::host_display_restore::{record_display_mode_original, remove_display_restore_file, restore_displays_from_leftover_file, HostDisplayRestorer};
use crate::host_file_audit::HostFileAuditLog;
use crate::host_file_streams::{reject_host_file_streams, serve_host_file_streams, HostFileStreamsContext};
use crate::host_files::HostFileTrash;
use crate::host_instance_pid::HostInstancePid;
use crate::conn_log::{conn_log_value, conn_path_detail, conn_path_name, conn_stats_detail, RemoteConnLog, CONN_STATS_LOG_INTERVAL_MS};
use crate::net_endpoint::{selected_connection_path, HOST_ACCEPTS_STREAMS_WITH_FILES_MAX};
use crate::remote_frame_io::{open_local_link, read_control_message, write_control_message, write_frame_bytes};

/// 도우미가 뜨고(버전 교환) 디스플레이 목록을 보내기까지. 목록이 안 오면 빈 목록으로 진행한다.
pub const AGENT_READY_TIMEOUT_MS: u64 = 3_000;
/// 영상 송신 대기 프레임 상한(60fps 로 2초). 차면 그 실행을 버리고 캡쳐를 다시 띄운다 — P 프레임만 골라 버릴 수는 없다.
pub const VIDEO_SEND_QUEUE_FRAMES: usize = 120;
/// 마지막 메시지(`Bye` · `Denied`)가 상대에 닿기를 기다리는 기한.
pub const LAST_MESSAGE_FLUSH_TIMEOUT_MS: u64 = 1_000;
const SESSION_PATH_POLL_MS: u64 = 1_000;
/// 로그온 모드에서 도우미 링크가 끊긴 뒤 서비스의 끝내기(`LogonStopReceiving` → `End`)를 기다리는 상한. 끊긴 주인 세션 복귀에서는 도우미가
/// 사라지는 옛 로그온 화면 세션과 함께 끝나고 서비스가 그 세션을 `hostHandover` 로 넘기러 온다(remote-logon-screen §4.5 (5)) — 바로
/// `captureFailed` 로 끝내면 뷰어가 다시 붙지 않는다(0.95.11 실기). 느린 로그오프에서는 도우미가 끝나는 옛 콘솔 세션과 함께 걷힌 뒤
/// Windows 가 콘솔을 새 로그온 화면 세션으로 넘기기까지 5.6초가 걸려(0.96.6 실기, 2초 기한이 먼저 끝났다) 늘렸다. 10초로 잰 0.96.7 실기는
/// 세 번 다 넘어왔지만 한 번은 8.9초를 기다려 여유가 1.1초였다 — 프로필이 큰 실제 PC 는 더 걸릴 수 있어 관측 최악의 약 3.4배로 둔다.
/// 대가는 로그온 화면 세션에서 보고 없이 사라진 도우미(진짜 결함)를 이만큼 뒤에 실패로 알리는 것이다 —
/// 기다리는 동안에도 `End` 는 곧바로 닿는다. 도우미가 보고한 캡쳐 실패는 대개 이 기한을 타지 않지만, 그 보고가 대기열에 남은 채 도우미
/// 쓰기가 먼저 실패하면 이 기한 뒤에 같은 사유로 끝난다(기다리는 동안 도우미 사건은 읽지 않는다).
const LOGON_AGENT_LOSS_GRACE_MS: u64 = 30_000;
const VIEWER_MESSAGE_QUEUE: usize = 64;

pub(crate) enum HostEvent {
    /// 핸드셰이크 뒤의 정본 검사: TLS 가 인증한 키가 페어 목록에 있는가.
    Authenticated { viewer: ViewerKey, paired: oneshot::Sender<bool> },
    /// 뷰어의 `Hello`. 답(거절 · 승인 · 종료)은 `commands` 로 간다. `screen_codec` = 뷰어가 이 빌드의 화면 코덱을 알렸다.
    Hello { conn_serial: u64, viewer: ViewerKey, want: RemotePermission, want_files: bool, screen_codec: bool, commands: mpsc::UnboundedSender<HostConnCommand> },
    PathChanged { conn_serial: u64, path: RemoteConnectionPath },
    /// 세션이 모니터 해상도를 바꿨다(원격 도입 설계서 §8-N) — `change.from` 은 그 모니터의 세션 전 해상도다.
    DisplayModeChanged { conn_serial: u64, change: RemoteHostDisplayModeChange },
    /// `Hello` 를 보낸 연결은 끝날 때 반드시 이것을 보낸다. `locked` = 세션 끝 정리에서 도우미가 데스크톱을 잠갔고 잠긴 것을 확인했다
    /// ("끝나면 잠그기", session-6 — 감사 기록의 `SessionEnded.locked`).
    ConnectionFinished { conn_serial: u64, reason: RemoteSessionEndReason, path: Option<RemoteConnectionPath>, locked: bool },
    /// 선 세션의 끝을 판정했다 — 정리(도우미의 잠금 확인 · 연결 끝맺음)는 이제 시작한다. 뒤따르는 `ConnectionFinished` 는 그대로 온다.
    SessionEnding { conn_serial: u64 },
    ApprovalExpired { request_id: String },
}

/// 정리는 수 초 걸릴 수 있다(도우미 답 기한 3초 · 마지막 메시지 1초). 그 끝(`ConnectionFinished`)만 기다리면 로그온 서비스가 그동안 세션이
/// 살아 있다고 보고, 뷰어가 이미 떠난 인계를 성공으로 적었다(0.95.13 실기 2b) — 끝을 판정한 즉시 알린다.
fn announce_session_ending(ctx: &HostConnectionContext) {
    // 코어가 이미 끝났으면 받을 곳이 없다 — 프로세스가 내려가는 중이다
    let _core_gone = ctx.events.send(HostEvent::SessionEnding { conn_serial: ctx.conn_serial });
}

/// `Hello` 의 화면 코덱 능력 — (주 화면, 보조 화면). 보조 화면은 주 화면 코덱을 알렸고 `screen_codec_views` 도 실은 뷰어만이다 —
/// 그 표시가 생기기 전의 뷰어는 보조 화면의 화면 코덱 실행을 받으면 세션을 끊었다. v0.29.0 · v0.30.0 뷰어는 옛 이름(gsc1 · gsc2)만 알려
/// 화면 코덱을 모르는 뷰어와 같다.
fn host_viewer_screen_codecs(screen_codecs: &[String], screen_codec_views: bool) -> (bool, bool) {
    let main = screen_codecs.iter().any(|name| name == SCREEN_CODEC_NAME);
    (main, main && screen_codec_views)
}

/// `Hello.screen_codecs` 에 그 프로필의 이름(stc2 · stc3)도 있다 — 알리지 않은 뷰어에게는 그 실행을 청하지도 넘기지도
/// 않는다.
fn host_viewer_announced(screen_codecs: &[String], profile_name: &str) -> bool {
    screen_codecs.iter().any(|name| name == profile_name)
}

/// 이 PC 에 H.264 인코더 후보가 있다 — Windows 는 Media Foundation, macOS 는 VideoToolbox, Linux 는 없다. `Hello` 를 받을 때는 도우미가
/// 떠 있지 않아 실제 인코더를 물을 수 없으므로 OS 로 정한다. MF 가 빠진 Windows N/KN 은 참으로 남는다 — 들인 뒤 화면이 오지 않는다고
/// 알리는 편이, 쓸 수 있는 PC 를 잘못 막는 것보다 낫다.
pub(crate) const HOST_HAS_H264: bool = cfg!(any(windows, target_os = "macos"));

/// 이 호스트가 그 뷰어에게 보낼 화면 형식이 하나라도 있다. 없으면 세션을 세워 봐야 화면이 오지 않는다 — `Hello` 에서 `PeerOutdated` 로
/// 거절한다(자체 화면 코덱을 모르는 옛 뷰어 + H.264 인코더가 없는 호스트).
pub(crate) fn host_can_serve_viewer(viewer_screen_codec: bool, host_has_h264: bool) -> bool {
    viewer_screen_codec || host_has_h264
}

/// 뷰어의 `Hello` 에서 세션까지 가져가는 것.
#[derive(Clone, Copy)]
struct HostViewerHello {
    capture_box: (u32, u32),
    want_files: bool,
    /// `Hello.hide_video_cursor`(§10-P) — 제어 권한이 났을 때만 따른다(`host_session_draws_video_cursor`).
    hide_video_cursor: bool,
    /// `Hello.screen_codecs` 에 이 빌드의 화면 코덱(`SCREEN_CODEC_NAME`)이 있다.
    screen_codec: bool,
    /// 보조 화면에도 화면 코덱을 청해도 된다(`host_viewer_screen_codecs`).
    screen_codec_views: bool,
    /// `host_viewer_announced` — stc2 · stc3.
    screen_codec_video: bool,
    screen_codec_large_block: bool,
    /// `Hello.video_mode` — 세션 도중에는 `VideoMode` 가 바꾼다.
    video_mode: bool,
    /// `Hello.screen_profile`(없으면 글자 우선, 모르는 이름도 글자 우선) — 세션 도중에는 `VideoMode.screen_profile` 이 바꾼다.
    screen_profile: RemoteScreenProfile,
    conn_log: RemoteConnLog,
}

pub(crate) enum HostConnCommand {
    Deny(RemoteDeniedReason),
    /// 정본 검사에서 걸렸다 — 메시지 0개로 끊는다.
    CloseSilently,
    /// `auto_approved` = 승인 창 없이 섰다(바로 접속 기기) — `HelloAck.auto_approved` 로 뷰어에 알린다(session-2).
    Grant { session: RemoteHostSession, auto_approved: bool },
    End(RemoteSessionEndReason),
    /// 세션 도중 보기 전용으로 낮춘다(session-7). 세션 전이면 아무것도 하지 않는다 — 코어는 세션이 선 연결에만 보낸다.
    DowngradeToView,
    /// GUI 가 이 세션을 "끝나면 잠금"으로 켰다(`HostControlRequest::LockNextSessionOnEnd`) — 뷰어의 `LockOnEnd { on: true }` 와 같다.
    /// 코어는 세션이 선(Grant 를 보낸) 연결에만 보낸다.
    LockOnEnd,
}

/// 세션이 디스크에 쓰는 것. 로그온 모드(net `--logon-mode`)에는 없다 — 디스크에 아무것도 쓰지 않으므로 그 세션은 파일 전송 ·
/// 해상도 바꾸기를 받지 않는다(remote-logon-screen §4.1 3 · §4.6).
pub(crate) struct HostSessionStateFiles {
    /// 파일 감사 기록(`file-audit.log`) — 파일이 허용된 세션만 쓴다.
    pub file_audit: PathBuf,
    /// 해상도 복구 파일(`display-restore.json`, §8-N).
    pub display_restore: PathBuf,
}

pub(crate) struct HostConnectionContext {
    pub conn_serial: u64,
    pub events: mpsc::UnboundedSender<HostEvent>,
    pub agent_launcher: HostAgentLauncher,
    pub app_version: String,
    pub instance_pid: Arc<Mutex<Option<HostInstancePid>>>,
    /// None = 로그온 화면 세션(remote-logon-screen §4.6) — 파일 · 클립보드 · 해상도 바꾸기가 없고 `HelloAck.notices` 에 `logonScreen` 이 실린다.
    pub state_files: Option<HostSessionStateFiles>,
    /// 휴지통 — 파일이 허용된 세션만 쓴다.
    pub file_trash: HostFileTrash,
    /// 제어 세션 유휴 끊김(분, 0 = 끔) — 세션 도중 설정을 바꾸면 이 값도 바뀐다.
    pub idle_disconnect_minutes: watch::Receiver<u32>,
    /// 도우미가 되돌렸다고 답하지 않고 끝난 세션에 쓰는 되돌리기(§8-N) — 복구 파일(`state_files.display_restore`)이 있을 때만 쓰인다.
    pub display_restorer: HostDisplayRestorer,
}

fn close_connection_now(conn: &Connection) {
    conn.close(VarInt::from_u32(0), b"");
}

/// 마지막 메시지가 상대에 닿은 뒤에 닫는다. 곧바로 close 하면 아직 보내지 못한 스트림 데이터가 버려진다 —
/// 그리고 세션 종료의 정본은 QUIC close 가 아니라 이 메시지다(M0: 릴레이가 죽은 직결 세션에서 close 가 상대에 닿지 않았다).
pub(crate) async fn close_after_last_message(conn: &Connection, mut control_tx: SendStream) {
    if control_tx.finish().is_ok() {
        // 기한을 넘기면 그냥 닫는다 — 상대가 사라진 경우다
        let _flushed_or_timed_out = tokio::time::timeout(Duration::from_millis(LAST_MESSAGE_FLUSH_TIMEOUT_MS), control_tx.stopped()).await;
    }
    close_connection_now(conn);
}

/// 제어 스트림을 읽어 채널로 옮긴다. 스트림이 끝나거나 규약을 어기면(256KiB 초과 · JSON 아님) 채널이 닫힌다.
fn spawn_viewer_message_reader(mut control_rx: RecvStream) -> mpsc::Receiver<ViewerToHostMessage> {
    let (messages_tx, messages_rx) = mpsc::channel(VIEWER_MESSAGE_QUEUE);
    // 벤치의 회선 흉내 — 왕복 지연을 뷰어 → 호스트 쪽에 싣는다(dev_link_emulation.rs)
    #[cfg(feature = "local-test-relay")]
    let messages_tx = crate::dev_link_emulation::delay_viewer_messages(messages_tx, VIEWER_MESSAGE_QUEUE);
    tokio::spawn(async move {
        while let Ok(Some(message)) = read_control_message::<_, ViewerToHostMessage>(&mut control_rx).await {
            if messages_tx.send(message).await.is_err() {
                break;
            }
        }
    });
    messages_rx
}

pub(crate) async fn serve_host_connection(ctx: HostConnectionContext, incoming: Incoming) {
    // 핸드셰이크가 끝난 연결만 받는다 — 0-RTT 는 받지 않는다(M0 N6). 기한이 없으면 첫 패킷만 보내고 멈춘 상대가 QUIC 의
    // idle timeout(30초)까지 연결 자리를 쥔다. 핸드셰이크 실패는 흔하다(끊김 · 스캐너) — 적지 않는다.
    let hello_wait = Duration::from_millis(HELLO_TIMEOUT_MS);
    let conn_log = RemoteConnLog::host(ctx.conn_serial);
    let Ok(Ok(conn)) = tokio::time::timeout(hello_wait, incoming).await else { return };
    conn_log.stage("quic", &conn_path_detail(&conn));
    let viewer: ViewerKey = *conn.remote_id().as_bytes();
    let (paired_tx, paired_rx) = oneshot::channel();
    if ctx.events.send(HostEvent::Authenticated { viewer, paired: paired_tx }).is_err() || !paired_rx.await.unwrap_or(false) {
        close_connection_now(&conn);
        return;
    }

    let Ok(Ok((control_tx, mut control_rx))) = tokio::time::timeout(hello_wait, conn.accept_bi()).await else {
        close_connection_now(&conn);
        return;
    };
    let hello = tokio::time::timeout(hello_wait, read_control_message::<_, ViewerToHostMessage>(&mut control_rx)).await;
    let Ok(Ok(Some(ViewerToHostMessage::Hello { minor, app, want, max_width, max_height, want_files, hide_video_cursor, screen_codecs, video_mode, screen_codec_views, screen_profile }))) = hello else {
        close_connection_now(&conn);
        return;
    };
    let (screen_codec, screen_codec_on_views) = host_viewer_screen_codecs(&screen_codecs, screen_codec_views);
    let screen_codec_video = screen_codec && host_viewer_announced(&screen_codecs, SCREEN_CODEC_VIDEO_NAME);
    let screen_codec_large_block = screen_codec && host_viewer_announced(&screen_codecs, SCREEN_CODEC_LARGE_BLOCK_NAME);
    let screen_profile = screen_profile.unwrap_or_default().known();
    conn_log.stage(
        "hello",
        &format!("want={} files={want_files} hideVideoCursor={hide_video_cursor} screenCodec={screen_codec} screenCodecViews={screen_codec_on_views} videoMode={video_mode} screenProfile={} minor={minor} app={}", conn_log_value(&want), conn_log_value(&screen_profile), remote_peer_app_version(app.as_deref()).as_deref().unwrap_or("-")),
    );
    // 제어가 영상에 밀리지 않게 한다(§8.1)
    if let Err(e) = control_tx.set_priority(1) {
        eprintln!("remote-net: control stream priority could not be set: {e}");
    }

    let (commands_tx, commands) = mpsc::unbounded_channel();
    if ctx.events.send(HostEvent::Hello { conn_serial: ctx.conn_serial, viewer, want, want_files, screen_codec, commands: commands_tx }).is_err() {
        close_connection_now(&conn);
        return;
    }
    let viewer_messages = spawn_viewer_message_reader(control_rx);
    let viewer_hello = HostViewerHello { capture_box: (max_width.min(VIDEO_WIDTH_HARD_MAX), max_height.min(VIDEO_HEIGHT_HARD_MAX)), want_files, hide_video_cursor, screen_codec, screen_codec_views: screen_codec_on_views, screen_codec_video, screen_codec_large_block, video_mode, screen_profile, conn_log };
    let (reason, path, locked, denied) = host_connection_after_hello(&ctx, &conn, control_tx, viewer_messages, commands, viewer_hello).await;
    // 거절한 접속(이미 세션이 있음 등)은 거절 사유를 적는다 — 끝 사유(hostStopped)를 적으면 뷰어가 받은 `denied busy` 와 어긋나 보였다(0.95.7 VM 실기)
    let ended = denied.map_or_else(|| format!("reason={}", conn_log_value(&reason)), |denied| format!("denied={}", conn_log_value(&denied)));
    conn_log.stage("end", &format!("{ended} path={} locked={locked}", path.map_or("none", conn_path_name)));
    // 코어가 이미 끝났으면 받을 곳이 없다 — 프로세스가 내려가는 중이다
    let _core_gone = ctx.events.send(HostEvent::ConnectionFinished { conn_serial: ctx.conn_serial, reason, path, locked });
}

async fn host_connection_after_hello(
    ctx: &HostConnectionContext,
    conn: &Connection,
    mut control_tx: SendStream,
    mut viewer_messages: mpsc::Receiver<ViewerToHostMessage>,
    mut commands: mpsc::UnboundedReceiver<HostConnCommand>,
    viewer: HostViewerHello,
) -> (RemoteSessionEndReason, Option<RemoteConnectionPath>, bool, Option<RemoteDeniedReason>) {
    // 승인 대기. 이 동안 온 입력은 route_viewer_message 가 버린다
    let mut input_rate = HostInputRateWindow::default();
    let (session, auto_approved) = loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(HostConnCommand::Grant { session, auto_approved }) => break (session, auto_approved),
                Some(HostConnCommand::Deny(reason)) => {
                    if write_control_message(&mut control_tx, &HostToViewerMessage::Denied { reason }).await.is_ok() {
                        close_after_last_message(conn, control_tx).await;
                    } else {
                        close_connection_now(conn);
                    }
                    return (RemoteSessionEndReason::HostStopped, None, false, Some(reason));
                }
                Some(HostConnCommand::CloseSilently | HostConnCommand::End(_)) | None => {
                    close_connection_now(conn);
                    return (RemoteSessionEndReason::HostStopped, None, false, None);
                }
                // 낮출 세션이 아직 없다 — 승인 전에는 입력 · 파일이 이미 막혀 있다. 잠금은 코어가 Grant 뒤에만 보낸다
                Some(HostConnCommand::DowngradeToView | HostConnCommand::LockOnEnd) => {}
            },
            message = viewer_messages.recv() => {
                let action = message.map(|message| route_viewer_message(HostConnectionStage::AwaitingApproval, message, &mut input_rate, 0));
                match action {
                    None | Some(HostViewerMessageAction::ViewerLeft) => {
                        close_connection_now(conn);
                        return (RemoteSessionEndReason::ViewerLeft, None, false, None);
                    }
                    Some(HostViewerMessageAction::ReplyPong { nonce }) => {
                        if write_control_message(&mut control_tx, &HostToViewerMessage::Pong { nonce }).await.is_err() {
                            close_connection_now(conn);
                            return (RemoteSessionEndReason::ConnectionLost, None, false, None);
                        }
                    }
                    Some(_) => {}
                }
            }
        }
    };
    let (reason, path, locked) = run_host_session(ctx, conn, control_tx, viewer_messages, commands, session, auto_approved, viewer).await;
    (reason, path, locked, None)
}

/// 영상 쓰기 태스크로 가는 것. 이미 와이어 모양으로 인코딩돼 있다.
enum HostVideoOut {
    RunStart { run_id: u32, header_frame: Vec<u8> },
    Frame { run_id: u32, frame: Vec<u8> },
}

/// 죽은 실행이면(`dead_before` 가 이 실행을 넘어섰으면) 쓰던 것을 버리고 false. 쓰기가 실패해도 false.
async fn write_video_bytes(stream: &mut SendStream, bytes: &[u8], dead_before: &mut watch::Receiver<u32>, run_id: u32) -> bool {
    let written = {
        let write = write_frame_bytes(stream, bytes);
        tokio::pin!(write);
        loop {
            tokio::select! {
                result = &mut write => break result.is_ok(),
                changed = dead_before.changed() => {
                    if changed.is_err() || run_id < *dead_before.borrow() {
                        break false;
                    }
                }
            }
        }
    };
    if !written {
        // 버퍼째 버린다(재전송 없음 — §8.1). 이미 닫힌 스트림이면 할 일이 없다
        let _already_closed = stream.reset(VarInt::from_u32(0));
    }
    written
}

/// 실행의 스트림을 연다. 뷰어가 단방향 스트림 한도를 주지 않으면 `open_uni` 는 끝나지 않는다 — 그 실행이 죽으면
/// (`dead_before` 가 넘어서면) 기다리기를 그만둔다. 아니면 쓰기 태스크가 여기 묶여 송신 대기가 비워지지 않고, 그 뒤의 실행이
/// 전부 "대기가 찼다 → 캡쳐를 다시 띄운다"로 끝난다. Ok(None) = 실행이 죽었다, Err = 연결이 끝났다.
async fn open_video_run_stream(conn: &Connection, dead_before: &mut watch::Receiver<u32>, run_id: u32) -> Result<Option<SendStream>, ()> {
    let opening = conn.open_uni();
    tokio::pin!(opening);
    loop {
        tokio::select! {
            opened = &mut opening => return opened.map(Some).map_err(|_| ()),
            changed = dead_before.changed() => {
                // 보내는 쪽(세션 루프)이 사라졌다 = 세션이 끝났다
                if changed.is_err() {
                    return Err(());
                }
                if run_id < *dead_before.borrow() {
                    return Ok(None);
                }
            }
        }
    }
}

/// 인코더 실행 1회 = 단방향 스트림 1개(§8.1). 큐가 밀려도 세션 루프(입력·종료)는 막히지 않게 따로 돈다.
async fn write_host_video_runs(conn: Connection, mut queue: mpsc::Receiver<HostVideoOut>, mut dead_before: watch::Receiver<u32>, priority: i32) {
    let mut open: Option<(u32, SendStream)> = None;
    while let Some(item) = queue.recv().await {
        match item {
            HostVideoOut::RunStart { run_id, header_frame } => {
                if let Some((_, mut previous)) = open.take() {
                    let _already_closed = previous.reset(VarInt::from_u32(0));
                }
                if run_id < *dead_before.borrow() {
                    continue;
                }
                let mut stream = match open_video_run_stream(&conn, &mut dead_before, run_id).await {
                    Ok(Some(stream)) => stream,
                    Ok(None) => continue,
                    // 연결이 끝났으면 열리지 않는다 — 세션 루프가 제어 스트림에서 그것을 본다
                    Err(()) => break,
                };
                if let Err(e) = stream.set_priority(priority) {
                    eprintln!("remote-net: video stream priority could not be set: {e}");
                }
                if write_video_bytes(&mut stream, &header_frame, &mut dead_before, run_id).await {
                    open = Some((run_id, stream));
                }
            }
            HostVideoOut::Frame { run_id, frame } => {
                // 머리를 쓰지 못한 실행 · 이미 버린 실행의 프레임은 갈 곳이 없다
                let Some((_, stream)) = open.as_mut().filter(|(open_run, _)| *open_run == run_id) else { continue };
                #[cfg(feature = "local-test-relay")]
                crate::dev_link_emulation::pace_video_bytes(frame.len()).await;
                let alive = run_id >= *dead_before.borrow();
                if !alive {
                    let _already_closed = stream.reset(VarInt::from_u32(0));
                }
                if !alive || !write_video_bytes(stream, &frame, &mut dead_before, run_id).await {
                    open = None;
                }
            }
        }
    }
    if let Some((_, mut stream)) = open {
        let _already_closed = stream.reset(VarInt::from_u32(0));
    }
}

/// 세션이 처음 잡는 디스플레이 — 주 모니터, 없으면 첫 것.
fn primary_display_id(displays: &[RemoteDisplay]) -> u32 {
    displays.iter().find(|display| display.primary).or(displays.first()).map_or(0, |display| display.id)
}

async fn write_display_mode_failed(control_tx: &mut SendStream) -> std::io::Result<()> {
    write_control_message(control_tx, &HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::DisplayModeFailed, detail: None })).await
}

/// 보낼 때가 된 커서 모양을 제어 스트림에 쓴다(없으면 아무것도 하지 않는다).
async fn write_due_cursor_shape(gate: &mut HostCursorShapeGate, control_tx: &mut SendStream, now_ms: u64) -> std::io::Result<()> {
    match gate.take_due(now_ms) {
        Some(message) => write_control_message(control_tx, &message).await,
        None => Ok(()),
    }
}

/// 캡쳐 실행과 영상 스트림의 대응, 품질 사다리.
struct HostVideoRelay {
    splitter: CaptureRunSplitter,
    ladder: QualityLadder,
    queue: mpsc::Sender<HostVideoOut>,
    dead_before: watch::Sender<u32>,
    display_id: u32,
    /// 도우미가 마지막으로 알린 디스플레이 번호들 — 뷰어가 고른 번호를 이 안에서만 받는다.
    known_display_ids: Vec<u32>,
    /// 뷰어가 선언한 최대 크기 — 실행마다 `CaptureStart` 에 실린다.
    capture_box: (u32, u32),
    run_id: u32,
    run_open: bool,
    /// 이 실행에서 도우미가 마지막으로 넘긴 프레임의 시각 — 사다리의 "호스트 최신 캡쳐 시각".
    latest_ts_ms: u32,
    capturing: bool,
    restart_gate: HostCaptureRestartGate,
    started: Instant,
    /// 접속 단계 로그 — 첫 영상 머리 · 첫 키프레임(B-2).
    conn_log: RemoteConnLog,
    first_keyframe_logged: bool,
    /// 마지막으로 보낸 `CaptureStart` 의 (단, boost) — 지금 도는 실행의 품질.
    sent_quality: Option<(u8, bool)>,
    /// 마지막 영상 프레임을 넘긴 세션 시각 — 이만큼 지났으면 화면이 멈춰 있다.
    last_frame_ms: u64,
    /// 사다리가 지금 실행보다 높은 품질을 원하기 시작한 세션 시각(올라가는 재시작을 멈춘 화면까지 미루는 동안).
    step_up_wanted_since_ms: Option<u64>,
    /// 캡쳐 자식이 끼운 커서 모양 — 제어 세션만 여기에 넣는다(`relay_capture_chunk`).
    cursor_shapes: HostCursorShapeGate,
    /// 영상에 커서를 그리는가(§10-P) — 실행마다 `CaptureStart.cursor` 에 실린다. 바뀌면 `restart_capture` 로 다시 띄운다.
    video_cursor: bool,
    /// 0 = 주 화면, 1 이상 = 보조 화면(모니터를 새 창으로 — `HostExtraViews`).
    view: u8,
    /// 보조 화면은 자기 사다리가 없다(뷰어 net 이 Ack 를 주 화면에만 보낸다) — 띄울 때 주 화면의 지금 단을 쓴다.
    view_rung: Option<u8>,
    /// 뷰어가 `Hello.screen_codecs` 로 자체 화면 코덱을 알렸다.
    viewer_screen_codec: bool,
    /// 뷰어가 동영상 프로필(stc2) · 큰 블록 프로필(stc3)의 이름도 알렸다(`host_viewer_announced`) — 주 화면만 켠다. 꺼져 있으면 그 이름의 실행은 버린다.
    viewer_screen_codec_video: bool,
    viewer_screen_codec_large_block: bool,
    /// 지금 화면 코덱 실행의 이름 — 그 실행의 스트림 머리에서 읽었다(`screen_stream_codec_name`).
    screen_codec_name: &'static str,
    /// 뷰어의 [동영상 모드] — 켜져 있으면 알렸어도 H.264 를 먼저 청하고, 화면 코덱은 H.264 후보가 다 실패했을 때의 마지막 후보다.
    video_mode: bool,
    /// 뷰어가 고른 [화면] 단계 — 화면 코덱을 먼저 청하는 실행에만 실린다(`host_capture_request`).
    screen_profile: RemoteScreenProfile,
    /// 마지막 `CaptureStart` 에 실은 단계 — 통계 줄용.
    sent_screen_profile: RemoteScreenProfile,
    /// 마지막 `CaptureStart` 가 화면 코덱을 청했다. 그동안은 품질 사다리를 돌리지 않는다 — 사다리는 재시작으로 단을 바꾸는데 재시작은
    /// 코덱의 상태(뷰어가 가진 화면)를 버린다.
    /// 도우미가 화면 코덱을 못 띄워 H.264 로 내려가면(그 실행의 머리가 avcC 다) 거짓이 된다 — 그 실행부터 사다리가 돈다.
    sent_screen_codec: bool,
    /// 마지막 `CaptureStart` 가 화면 코덱을 마지막 후보로 청했다([동영상 모드]). 그 실행이 화면 코덱으로 오면 `sent_screen_codec` 이 된다.
    sent_screen_codec_last: bool,
    /// [동영상 모드]인데 도우미가 마지막 후보인 화면 코덱 실행을 냈다 — 이 호스트에서 H.264 후보가 다 실패했다. 이 세션의 다음
    /// `CaptureStart` 부터는 [동영상 모드]여도 화면 코덱을 먼저 청하고, 토글은 다시 띄우지 않는다(어느 쪽이든 화면 코덱이다).
    /// ponytail: `screen_codec_unavailable` 와 같이 세션이 끝날 때까지다. H.264 가 일시적으로 실패한 것이면 다시 접속해야 H.264 로 돌아간다.
    h264_unavailable: bool,
    /// 화면 코덱을 청했는데 도우미가 H.264 실행을 냈다(그 PC 에서 stc 캡쳐가 안 뜬다 · 옛 도우미). 이 세션의 다음 `CaptureStart` 부터는
    /// 청하지 않는다 — 다시 띄울 때마다 실패할 stc 를 먼저 시도하지 않게.
    /// ponytail: 세션이 끝날 때까지 H.264 다. 도우미가 일시적으로 실패한 것이면 다시 접속해야 stc 로 돌아간다.
    screen_codec_unavailable: bool,
    /// 지금 실행이 화면 코덱 실행이다.
    run_is_screen: bool,
    /// 이 실행에서 뷰어로 넘긴 장 수 — 뷰어의 요청을 자르는 기준이다(`host_screen_request_to_forward`).
    screen_frames_forwarded: u32,
    /// 이 실행에서 도우미에 마지막으로 넘긴 `(drawn, up_to)`.
    screen_request_forwarded: (u32, u32),
    screen_reset: HostScreenResetGate,
    /// 이 실행에서 쓴 초기화 로그 줄 수(`host_screen_reset_log_line`).
    screen_reset_logged: u32,
}

/// 한 화면의 `CaptureStart` · `ViewCaptureStart` 가 청하는 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HostCaptureRequest {
    screen_codec: bool,
    screen_codec_last: bool,
    screen_profile: RemoteScreenProfile,
}

/// 화면 코덱은 뷰어가 알렸고 이 세션에서 안 뜬 적이 없을 때 청한다 — [동영상 모드](`video_mode`)면 H.264 뒤의 마지막 후보로, 다만 H.264 가 다
/// 실패한 호스트(`h264_unavailable`)에서는 늘 먼저. [화면] 단계는 화면 코덱을 먼저 청할 때만 싣는다: H.264 실행에는 뜻이 없고, 그때 글자
/// 우선으로 두어야 단계만 바뀐 `VideoMode` 가 H.264 실행을 쓸데없이 다시 띄우지 않는다.
fn host_capture_request(viewer_screen_codec: bool, screen_codec_unavailable: bool, h264_unavailable: bool, video_mode: bool, screen_profile: RemoteScreenProfile) -> HostCaptureRequest {
    let usable = viewer_screen_codec && !screen_codec_unavailable;
    let screen_codec = usable && (!video_mode || h264_unavailable);
    let screen_profile = if screen_codec { screen_profile.known() } else { RemoteScreenProfile::TextFirst };
    HostCaptureRequest { screen_codec, screen_codec_last: usable && !screen_codec, screen_profile }
}

/// 화면 코덱 실행의 머리에 적는 fps — 캡쳐 자식의 상한(`--fps`)이다. 장은 바뀔 때만 오므로 실제 수는 이보다 적다.
const HOST_SCREEN_RUN_FPS_MAX: u32 = 60;

/// 올라가는 재시작은 화면이 이만큼 멈췄을 때 한다 — 다시 띄우는 0.4~0.6초 끊김과 새 키프레임이 보이지 않게.
const CAPTURE_STEP_UP_STILL_MS: u64 = 1_000;
/// 영상을 계속 틀어 놓은 화면은 멈추지 않는다 — 이만큼 기다려도 안 멈추면 그냥 올린다.
const CAPTURE_STEP_UP_WAIT_MAX_MS: u64 = 10_000;

/// 지금 도는 실행(sent)과 사다리가 원하는 품질(wanted)이 다를 때 언제 다시 띄우나. 내려가는 것(혼잡 · 중계로 떨어짐)은 곧바로다 —
/// 실행 중 비트레이트 변경은 NVIDIA MFT 가 무시해서(remote-native-capture-design.md §8 2026-12-08 표 2) 다시 띄우는 수밖에 없다.
fn capture_quality_restart_due(sent: (u8, bool), wanted: (u8, bool), still_ms: u64, wanted_higher_for_ms: u64) -> bool {
    if sent == wanted {
        return false;
    }
    // 단 번호가 작을수록 높고, 같은 단에서는 boost 가 켜진 쪽이 높다
    let wanted_lower = wanted.0 > sent.0 || (wanted.0 == sent.0 && sent.1 && !wanted.1);
    wanted_lower || still_ms >= CAPTURE_STEP_UP_STILL_MS || wanted_higher_for_ms >= CAPTURE_STEP_UP_WAIT_MAX_MS
}

impl HostVideoRelay {
    /// 중계 하나와 그 쓰기 태스크(실행마다 단방향 스트림 하나). 보조 화면의 스트림은 주 화면 영상에 밀린다(우선순위가 낮다).
    fn start(conn: &Connection, view: u8, display_id: u32, known_display_ids: Vec<u32>, capture_box: (u32, u32), conn_log: RemoteConnLog, video_cursor: bool) -> (Self, tokio::task::JoinHandle<()>) {
        let (queue, queue_rx) = mpsc::channel(VIDEO_SEND_QUEUE_FRAMES);
        let (dead_before, dead_before_rx) = watch::channel(0);
        let priority = if view == 0 { -1 } else { -2 };
        let writer = tokio::spawn(write_host_video_runs(conn.clone(), queue_rx, dead_before_rx, priority));
        let relay = Self {
            splitter: CaptureRunSplitter::new(),
            ladder: QualityLadder::new(),
            queue,
            dead_before,
            display_id,
            known_display_ids,
            capture_box,
            run_id: 0,
            run_open: false,
            latest_ts_ms: 0,
            capturing: false,
            restart_gate: HostCaptureRestartGate::default(),
            started: Instant::now(),
            conn_log,
            first_keyframe_logged: false,
            sent_quality: None,
            last_frame_ms: 0,
            step_up_wanted_since_ms: None,
            cursor_shapes: HostCursorShapeGate::default(),
            video_cursor,
            view,
            view_rung: None,
            // 주 화면은 세션이, 보조 화면은 `HostExtraViews::open` 이 Hello 를 보고 켠다
            viewer_screen_codec: false,
            viewer_screen_codec_video: false,
            viewer_screen_codec_large_block: false,
            screen_codec_name: SCREEN_CODEC_NAME,
            video_mode: false,
            screen_profile: RemoteScreenProfile::TextFirst,
            sent_screen_profile: RemoteScreenProfile::TextFirst,
            sent_screen_codec: false,
            sent_screen_codec_last: false,
            h264_unavailable: false,
            screen_codec_unavailable: false,
            run_is_screen: false,
            screen_frames_forwarded: 0,
            screen_request_forwarded: (0, 0),
            screen_reset: HostScreenResetGate::default(),
            screen_reset_logged: 0,
        };
        (relay, writer)
    }

    /// 지금 실행을 버린다: 쓰던 스트림은 reset 되고, 파이프에 남은 그 실행의 조각은 프레임이 되지 않는다.
    fn abandon_run(&mut self) {
        self.splitter.discard_until_next_run();
        self.run_open = false;
        self.screen_reset.cancel();
        // 받는 쪽(쓰기 태스크)이 끝났으면 연결이 끝난 것이다
        let _writer_gone = self.dead_before.send(self.run_id + 1);
    }

    fn session_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    async fn stop_capture(&mut self, agent: &mut AgentLinkWriter) -> std::io::Result<()> {
        if self.capturing {
            let stop = if self.view == 0 { NetToAgentMessage::CaptureStop } else { NetToAgentMessage::ViewCaptureStop { view: self.view } };
            send_to_agent(agent, &stop).await?;
            self.capturing = false;
        }
        self.abandon_run();
        Ok(())
    }

    /// 뷰어의 `Pause`: 멈추고, 미뤄 둔 시작도 거둔다.
    async fn pause_capture(&mut self, agent: &mut AgentLinkWriter) -> std::io::Result<()> {
        self.restart_gate.cancel_start();
        self.stop_capture(agent).await
    }

    /// 품질 단이 바뀌었거나 · 뷰어가 `Resume` 을 보냈거나 · 송신이 밀렸다 → 새 실행(새 스트림 · 새 키프레임).
    /// 셋 다 뷰어가 일으킬 수 있어서 재시작은 전부 여기를 지난다: 멈춤은 지금, 시작은 `restart_gate` 가 허락할 때.
    async fn restart_capture(&mut self, agent: &mut AgentLinkWriter) -> std::io::Result<()> {
        self.stop_capture(agent).await?;
        self.restart_gate.want_start();
        self.start_capture_if_due(agent).await
    }

    /// 사다리의 결정 · 경로 변경 · 1초 틱 뒤에 부른다: 도는 실행의 품질이 사다리와 다르면 `capture_quality_restart_due` 가 허락할 때
    /// 다시 띄운다. 캡쳐 중일 때만 — 멈춰 있거나 시작이 미뤄져 있으면 다음 `CaptureStart` 가 새 품질을 싣는다.
    async fn follow_ladder(&mut self, agent: &mut AgentLinkWriter) -> std::io::Result<()> {
        if self.sent_screen_codec {
            return Ok(());
        }
        let Some(sent) = self.sent_quality.filter(|_| self.capturing) else { return Ok(()) };
        let wanted = (self.ladder.rung(), self.ladder.peak_boost());
        if sent == wanted {
            self.step_up_wanted_since_ms = None;
            return Ok(());
        }
        let now = self.session_ms();
        let wanted_since = *self.step_up_wanted_since_ms.get_or_insert(now);
        if capture_quality_restart_due(sent, wanted, now.saturating_sub(self.last_frame_ms), now - wanted_since) {
            self.restart_capture(agent).await?;
        }
        Ok(())
    }

    /// 미뤄 둔 시작을 내보낸다. 세션 루프가 1초마다(경로 폴링) 부른다.
    async fn start_capture_if_due(&mut self, agent: &mut AgentLinkWriter) -> std::io::Result<()> {
        if self.restart_gate.take_due_start(self.session_ms()) {
            let (max_width, max_height) = self.capture_box;
            let HostCaptureRequest { screen_codec, screen_codec_last, screen_profile } = self.capture_request();
            // 화면 코덱 실행은 사다리 밖이다 — 원본 크기 · boost 없이(계약 §3). 보조 화면은 자기 사다리가 없어 주 화면의 단을 쓴다
            let quality = match self.view_rung {
                Some(rung) => (rung, false),
                None if screen_codec => (0, false),
                None => (self.ladder.rung(), self.ladder.peak_boost()),
            };
            let start = if self.view == 0 {
                NetToAgentMessage::CaptureStart { display_id: self.display_id, rung: quality.0, max_width, max_height, boost: quality.1, cursor: self.video_cursor, screen_codec, screen_codec_last, screen_profile, screen_codec_video: screen_codec && self.viewer_screen_codec_video, screen_codec_large_block: screen_codec && self.viewer_screen_codec_large_block }
            } else {
                NetToAgentMessage::ViewCaptureStart { view: self.view, display_id: self.display_id, rung: quality.0, max_width, max_height, screen_codec, screen_codec_last, screen_profile }
            };
            send_to_agent(agent, &start).await?;
            self.sent_screen_profile = screen_profile;
            self.sent_screen_codec = screen_codec;
            self.sent_screen_codec_last = screen_codec_last;
            self.sent_quality = Some(quality);
            self.step_up_wanted_since_ms = None;
            self.capturing = true;
        }
        Ok(())
    }

    /// 뷰어 툴바가 다른 모니터를 골랐다(§6.8) — 새 실행으로 그 출력을 잡는다. 입력 좌표 기준도 도우미가 `CaptureStart` 의
    /// 번호로 옮긴다. 멈춰 있으면(탭 숨김 · 일시정지) 번호만 바꾸고 다음 `Resume` 이 그 출력으로 띄운다.
    async fn select_display(&mut self, agent: &mut AgentLinkWriter, display_id: u32) -> std::io::Result<()> {
        if display_id == self.display_id {
            return Ok(());
        }
        if !self.known_display_ids.contains(&display_id) {
            eprintln!("remote-net: viewer selected display {display_id} which the host does not have, ignoring");
            return Ok(());
        }
        self.display_id = display_id;
        // 뷰어가 연달아 보내도 재시작은 관문(1초에 한 번)을 지난다. 미뤄진 시작이 있으면 그것이 새 번호를 싣는다
        if self.capturing {
            self.restart_capture(agent).await?;
        }
        Ok(())
    }

    /// 영상에 커서를 그릴지 바꾼다(§10-P). 캡쳐 중이면 새 실행으로 — 캡쳐 자식은 인자로만 받는다. 멈춰 있으면 다음 `CaptureStart` 가 싣는다.
    async fn set_video_cursor(&mut self, agent: &mut AgentLinkWriter, on: bool) -> std::io::Result<()> {
        if on == self.video_cursor {
            return Ok(());
        }
        self.video_cursor = on;
        eprintln!("remote-net: the video cursor is now {}", if on { "drawn" } else { "hidden" });
        if self.capturing {
            self.restart_capture(agent).await?;
        }
        Ok(())
    }

    fn capture_request(&self) -> HostCaptureRequest {
        host_capture_request(self.viewer_screen_codec, self.screen_codec_unavailable, self.h264_unavailable, self.video_mode, self.screen_profile)
    }

    /// 뷰어의 `VideoMode` — H.264 안전망(`on`)과 [화면] 단계(`screen_profile`, None = 그대로). 청할 것이 바뀔 때만 새 실행으로 다시 띄운다
    /// (단계를 바꾸면 새 크기 · 기둥의 새 실행이 초기화 장으로 시작한다). 화면 코덱을 청하는지가 뒤집힐 때만 사다리를 처음부터 — 화면 코덱
    /// 실행 동안 멈춰 있던 사다리의 옛 단으로 H.264 를 띄우지 않는다. `peak_boost_allowed` = 지금 직결이다.
    async fn set_video_mode(&mut self, agent: &mut AgentLinkWriter, on: bool, screen_profile: Option<RemoteScreenProfile>, peak_boost_allowed: bool) -> std::io::Result<()> {
        let before = self.capture_request();
        self.video_mode = on;
        if let Some(profile) = screen_profile {
            self.screen_profile = profile.known();
        }
        let after = self.capture_request();
        if after == before {
            return Ok(());
        }
        eprintln!("remote-net: view {} follows the viewer: video mode {}, screen profile {}", self.view, if on { "on" } else { "off" }, conn_log_value(&self.screen_profile));
        if after.screen_codec != before.screen_codec {
            self.ladder = QualityLadder::new();
            self.ladder.set_peak_boost_allowed(peak_boost_allowed);
        }
        if self.capturing {
            self.restart_capture(agent).await?;
        }
        Ok(())
    }

    fn is_current_screen_run(&self, run_id: u32) -> bool {
        self.run_open && self.run_is_screen && run_id == self.run_id
    }

    /// 뷰어의 `ScreenRequest` — 지금 화면 코덱 실행의 것만, 넘긴 장에 맞춰 잘라 도우미로 넘긴다(계약 §1-3). 지난 실행 · H.264 실행의 것은 버린다.
    async fn forward_screen_request(&mut self, agent: &mut AgentLinkWriter, run_id: u32, drawn: u32, up_to: u32, viewer_ms: u32) -> std::io::Result<()> {
        if !self.is_current_screen_run(run_id) {
            return Ok(());
        }
        let Some((drawn, up_to)) = host_screen_request_to_forward(self.screen_request_forwarded, self.screen_frames_forwarded, drawn, up_to) else { return Ok(()) };
        self.screen_request_forwarded = (drawn, up_to);
        send_to_agent(agent, &NetToAgentMessage::ScreenRequest { view: self.view, drawn, up_to, viewer_ms }).await
    }

    /// 뷰어의 `ScreenReset` — 넘긴 초기화 장이 아직 안 그려졌으면 거르고, 간격 안이면 미루고, 간격이 찼으면 지금 넘긴다. 뷰어의 [새로 고침]도
    /// 같은 메시지라 같이 걸러진다 — 걸리는 때는 화면 전체를 새로 그릴 초기화 장이 이미 가는 중이다.
    async fn want_screen_reset(&mut self, agent: &mut AgentLinkWriter, run_id: u32) -> std::io::Result<()> {
        let current = self.is_current_screen_run(run_id);
        if current && !self.screen_reset.want(self.screen_request_forwarded.0) {
            self.log_screen_reset(HostScreenResetOutcome::Skipped, run_id);
            return Ok(());
        }
        if !self.send_due_screen_reset(agent).await? {
            self.log_screen_reset(if current { HostScreenResetOutcome::Deferred } else { HostScreenResetOutcome::Ignored }, run_id);
        }
        Ok(())
    }

    /// true = 지금 도우미에 넘겼다.
    async fn send_due_screen_reset(&mut self, agent: &mut AgentLinkWriter) -> std::io::Result<bool> {
        if !self.screen_reset.take_due(self.session_ms(), self.screen_request_forwarded.0) {
            return Ok(false);
        }
        send_to_agent(agent, &NetToAgentMessage::ScreenReset { view: self.view }).await?;
        self.log_screen_reset(HostScreenResetOutcome::Followed, self.run_id);
        Ok(true)
    }

    fn log_screen_reset(&mut self, outcome: HostScreenResetOutcome, run_id: u32) {
        if let Some(line) = host_screen_reset_log_line(outcome, self.view, run_id, self.screen_frames_forwarded, self.screen_reset_logged) {
            eprintln!("{line}");
        }
        self.screen_reset_logged = self.screen_reset_logged.saturating_add(1);
    }

    /// 접속 통계 줄에 붙는 지금 실행의 코덱 — 화면 코덱이면 넘긴 장과 뷰어가 아직 그렸다고 알리지 않은 장.
    fn stats_codec_detail(&self) -> String {
        if !self.run_is_screen {
            return host_stats_codec_without_screen_run(self.run_id).into();
        }
        let behind = self.screen_frames_forwarded.saturating_sub(self.screen_request_forwarded.0);
        format!("codec={} frames={} behind={behind} profile={}", self.screen_codec_name, self.screen_frames_forwarded, conn_log_value(&self.sent_screen_profile))
    }

    /// 새 실행의 머리 — 실행 번호를 올리고 그 실행의 장부를 비운다. 머리가 제어 프레임에 들지 않으면 실행을 버리고 None.
    fn begin_run(&mut self, header: RemoteVideoStreamHeader) -> Option<HostVideoOut> {
        self.run_id = header.run_id;
        self.latest_ts_ms = 0;
        self.run_is_screen = header.screen.is_some();
        self.screen_frames_forwarded = 0;
        self.screen_request_forwarded = (0, 0);
        self.screen_reset.cancel();
        self.screen_reset_logged = 0;
        let Ok(header_frame) = encode_control_frame(&header) else {
            eprintln!("remote-net: video stream header of run {} does not fit a control frame", self.run_id);
            self.abandon_run();
            return None;
        };
        self.run_open = true;
        if self.run_id == 1 {
            let codec = header.screen.as_ref().map_or("h264", |screen| screen.codec.as_str());
            self.conn_log.stage("first-video-header", &format!("size={}x{} fps={} rung={} boost={} codec={codec}", header.width, header.height, header.fps, header.rung, header.boost));
        }
        Some(HostVideoOut::RunStart { run_id: self.run_id, header_frame })
    }

    /// 돌려주는 값이 true 면 송신 대기가 찼다 — 부르는 쪽이 캡쳐를 다시 띄운다. `forward_cursor_shapes` = 제어 세션이다 — 보기 전용
    /// 세션에는 커서 모양을 보내지 않는다(뷰어 포인터를 쓰지 않는다).
    fn relay_capture_chunk(&mut self, chunk: &[u8], forward_cursor_shapes: bool) -> bool {
        for item in self.splitter.feed(chunk) {
            let out = match item {
                CaptureRunItem::CursorShape(shape) => {
                    if forward_cursor_shapes {
                        self.cursor_shapes.offer(shape);
                    }
                    continue;
                }
                CaptureRunItem::RunStarted { avcc } => {
                    let shape = match avc_stream_shape(&avcc) {
                        Ok(shape) => shape,
                        Err(e) => {
                            eprintln!("remote-net: capture run started with an avcC that cannot be read: {e}");
                            self.abandon_run();
                            return false;
                        }
                    };
                    if self.sent_screen_codec {
                        eprintln!("remote-net: asked for the screen codec but the agent started an H.264 run; this session stays on H.264");
                        self.sent_screen_codec = false;
                        self.screen_codec_unavailable = true;
                    }
                    // 이 실행을 띄운 `CaptureStart` 의 품질 — 사다리는 그 뒤에 이미 움직였을 수 있다(올리기는 멈춘 화면까지 미룬다)
                    let (rung, boost) = self.sent_quality.unwrap_or((self.ladder.rung(), false));
                    let header = RemoteVideoStreamHeader {
                        run_id: self.run_id + 1,
                        display_id: self.display_id,
                        width: shape.picture.width,
                        height: shape.picture.height,
                        fps: shape.picture.fps,
                        rung,
                        boost,
                        view: self.view,
                        avcc: RemoteVideoStreamHeader::encode_avcc(&avcc),
                        screen: None,
                    };
                    let Some(out) = self.begin_run(header) else { return false };
                    out
                }
                // 뷰어가 알리지 않았으면 청하지 않았다 — 옛 뷰어는 avcc 없는 머리에서 끊는다
                CaptureRunItem::ScreenRunStarted { .. } if !self.sent_screen_codec && !self.sent_screen_codec_last => {
                    eprintln!("remote-net: the agent started a screen codec run nobody asked for, dropping it");
                    self.abandon_run();
                    return false;
                }
                CaptureRunItem::ScreenRunStarted { stream_header } => {
                    let size = match screen_stream_size(&stream_header).and_then(|size| Ok((size, screen_stream_codec_name(&stream_header)?))) {
                        Ok((_, name)) if (name == SCREEN_CODEC_VIDEO_NAME && !self.viewer_screen_codec_video) || (name == SCREEN_CODEC_LARGE_BLOCK_NAME && !self.viewer_screen_codec_large_block) => {
                            eprintln!("remote-net: the agent started a {name} run for a viewer that did not announce it, dropping it");
                            self.abandon_run();
                            return false;
                        }
                        Ok((size, name)) if stream_header.len() <= SCREEN_STREAM_HEADER_MAX_BYTES => {
                            self.screen_codec_name = name;
                            size
                        }
                        Ok(_) => {
                            eprintln!("remote-net: capture run started with a {}-byte screen codec header, over {SCREEN_STREAM_HEADER_MAX_BYTES}", stream_header.len());
                            self.abandon_run();
                            return false;
                        }
                        Err(e) => {
                            eprintln!("remote-net: capture run started with a screen codec header that cannot be read: {e}");
                            self.abandon_run();
                            return false;
                        }
                    };
                    let header = RemoteVideoStreamHeader {
                        run_id: self.run_id + 1,
                        display_id: self.display_id,
                        width: size.width,
                        height: size.height,
                        fps: HOST_SCREEN_RUN_FPS_MAX,
                        rung: 0,
                        boost: false,
                        view: self.view,
                        avcc: String::new(),
                        screen: Some(RemoteScreenStreamConfig::new(self.screen_codec_name, &stream_header)),
                    };
                    let Some(out) = self.begin_run(header) else { return false };
                    if self.sent_screen_codec_last {
                        eprintln!("remote-net: video mode is on but this host has no working H.264 encoder; view {} stays on the screen codec for this session", self.view);
                        // 화면 코덱 실행은 사다리 밖이다(재시작이 코덱의 화면을 버린다)
                        self.sent_screen_codec = true;
                        self.sent_screen_codec_last = false;
                        self.h264_unavailable = true;
                    }
                    eprintln!("remote-net: run {} of view {} started with codec {} at {}x{}", self.run_id, self.view, self.screen_codec_name, size.width, size.height);
                    out
                }
                CaptureRunItem::Frame { keyframe, ts_ms, data } if self.run_open => {
                    // 빈 프레임은 FLV 파서가 내보내지 않고 4MiB 초과는 파서의 태그 상한이 막는다 — 여기 오면 규약 안이다
                    let Ok(len) = encode_video_frame_len(data.len()) else { continue };
                    self.latest_ts_ms = ts_ms;
                    self.last_frame_ms = self.session_ms();
                    if self.run_is_screen {
                        self.screen_frames_forwarded = self.screen_frames_forwarded.saturating_add(1);
                        if keyframe {
                            self.screen_reset.reset_frame_forwarded(self.screen_frames_forwarded);
                        }
                    }
                    let mut frame = Vec::with_capacity(len.len() + 5 + data.len());
                    frame.extend_from_slice(&len);
                    frame.extend_from_slice(&encode_video_frame_meta(keyframe, ts_ms));
                    frame.extend_from_slice(&data);
                    if keyframe && !self.first_keyframe_logged {
                        self.first_keyframe_logged = true;
                        self.conn_log.stage("first-keyframe", &format!("run={} bytes={}", self.run_id, frame.len()));
                    }
                    HostVideoOut::Frame { run_id: self.run_id, frame }
                }
                CaptureRunItem::Frame { .. } => continue,
                CaptureRunItem::RunBroken(e) => {
                    eprintln!("remote-net: capture output of run {} is not valid FLV, dropping the run: {e}", self.run_id);
                    self.abandon_run();
                    return false;
                }
            };
            match self.queue.try_send(out) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => return true,
                // 쓰기 태스크가 끝났다 = 연결이 끝났다. 세션 루프가 곧 본다
                Err(TrySendError::Closed(_)) => return false,
            }
        }
        false
    }

    fn send_queue_frames(&self) -> u32 {
        (self.queue.max_capacity() - self.queue.capacity()) as u32
    }

    /// 뷰어의 `VideoAck` 하나 = 사다리 표본 하나(§6.7). 지난 실행에 대한 Ack 는 버린다.
    fn on_video_ack(&mut self, run_id: u32, last_ts_ms: u32, decode_queue: u32) -> QualityLadderDecision {
        if self.sent_screen_codec || !self.run_open || run_id != self.run_id {
            return QualityLadderDecision::Hold;
        }
        self.ladder.on_ack_sample(QualityAckSample {
            at_ms: self.session_ms(),
            delay_ms: self.latest_ts_ms.saturating_sub(last_ts_ms),
            send_queue_frames: self.send_queue_frames(),
            decode_queue,
            acked_ts_ms: last_ts_ms,
        })
    }
}

/// 보조 화면들(모니터를 새 창으로 — 2026-12-17). 주 화면과 같은 연결 · 같은 도우미를 쓰고, 화면마다 캡쳐 · 단방향 스트림을 따로 돈다 —
/// 승인 · 배너 · 끝나면 잠그기는 세션 하나의 것 그대로다(창마다 접속을 따로 열면 그것이 전부 둘이 된다).
#[derive(Default)]
struct HostExtraViews {
    relays: Vec<HostVideoRelay>,
    /// 도우미에 마지막으로 알린 입력 화면(`InputView`) — 보조 화면이 끝나면 도우미도 0 으로 돌아간다.
    input_view: u8,
    /// 뷰어가 보조 화면에도 화면 코덱을 받는다(`HostViewerHello.screen_codec_views`).
    screen_codec: bool,
    /// 화면마다 닫힌 중계의 마지막 실행 번호. 뷰어 net 은 화면마다 지난 번호 이하의 실행을 버리고 그 기억은 연결 내내 남는다 —
    /// 같은 번호를 다시 열 때 새 중계가 1 부터 세면 그 창은 영상을 영영 받지 못했다.
    closed_run_ids: [u32; REMOTE_EXTRA_VIEWS_MAX as usize],
}

impl HostExtraViews {
    fn relay(&mut self, view: u8) -> Option<&mut HostVideoRelay> {
        self.relays.iter_mut().find(|relay| relay.view == view)
    }

    /// 부르는 쪽이 `remote_extra_view_is_valid` 로 거른 번호만 넘긴다.
    fn remember_closed_run(&mut self, view: u8, run_id: u32) {
        self.closed_run_ids[usize::from(view - 1)] = run_id;
    }

    fn closed_run_id(&self, view: u8) -> u32 {
        self.closed_run_ids[usize::from(view - 1)]
    }

    fn view_showing(&self, display_id: u32) -> Option<u8> {
        self.relays.iter().find(|relay| relay.display_id == display_id).map(|relay| relay.view)
    }

    /// 뷰어의 `OpenView`. Ok(false) = 받을 수 없다(번호 범위 · 알린 적 없는 모니터 · 주 화면이나 다른 창이 보는 모니터) — 부르는 쪽이
    /// 뷰어에 `ViewEnded` 를 쓴다.
    async fn open(&mut self, conn: &Connection, agent: &mut AgentLinkWriter, main: &HostVideoRelay, view: u8, display_id: u32, conn_serial: u64) -> std::io::Result<bool> {
        let taken = display_id == main.display_id || self.view_showing(display_id).is_some_and(|showing| showing != view);
        if !remote_extra_view_is_valid(view) || !main.known_display_ids.contains(&display_id) || taken {
            eprintln!("remote-net: viewer asked view {view} for display {display_id}, which is out of range, unknown or already shown");
            return Ok(false);
        }
        let rung = main.ladder.rung();
        if let Some(relay) = self.relay(view) {
            relay.view_rung = Some(rung);
            // 같은 모니터로 다시 왔다 = 창이 다시 붙었다(새 디코더) — 새 머리 · 키프레임 없이는 그 창이 그리지 못한다
            if relay.display_id == display_id {
                relay.restart_capture(agent).await?;
            } else {
                relay.select_display(agent, display_id).await?;
            }
            return Ok(true);
        }
        // ponytail: 보조 화면 쓰기 태스크는 닫을 때 기다리지 않는다 — 큐가 닫히면 스스로 끝난다. 끝을 재야 하면 핸들을 모아 세션 끝에 await
        let (mut relay, _writer) = HostVideoRelay::start(conn, view, display_id, main.known_display_ids.clone(), main.capture_box, RemoteConnLog::host(conn_serial), true);
        relay.view_rung = Some(rung);
        relay.run_id = self.closed_run_id(view);
        relay.viewer_screen_codec = self.screen_codec;
        relay.video_mode = main.video_mode;
        relay.screen_profile = main.screen_profile;
        // 이 PC 에서 주 화면의 화면 코덱 캡쳐가 안 떴으면 보조 화면도 처음부터 H.264 로 — 실패할 것을 먼저 띄우지 않게
        relay.screen_codec_unavailable = main.screen_codec_unavailable;
        // 주 화면이 [동영상 모드]에서 화면 코덱으로 내려갔으면 보조 화면도 처음부터 화면 코덱으로 — 같은 PC 의 같은 인코더다
        relay.h264_unavailable = main.h264_unavailable;
        eprintln!("remote-net: view {view} opens display {display_id} at rung {rung}");
        relay.restart_capture(agent).await?;
        self.relays.push(relay);
        Ok(true)
    }

    /// 화면을 거둔다. `agent_still_runs` = 도우미가 아직 돌린다(뷰어가 닫았다 · 주 화면이 그 모니터를 골랐다). 없던 번호면 false.
    async fn close(&mut self, agent: &mut AgentLinkWriter, view: u8, agent_still_runs: bool) -> std::io::Result<bool> {
        let Some(at) = self.relays.iter().position(|relay| relay.view == view) else { return Ok(false) };
        let mut relay = self.relays.remove(at);
        self.remember_closed_run(view, relay.run_id);
        if agent_still_runs {
            relay.stop_capture(agent).await?;
        } else {
            relay.abandon_run();
        }
        if self.input_view == view {
            self.input_view = 0;
        }
        Ok(true)
    }

    /// 입력 앞에 — 좌표 기준이 바뀌었으면 도우미에 먼저 알린다. false = 없는 화면의 입력이다(버린다).
    async fn aim_input(&mut self, agent: &mut AgentLinkWriter, view: u8) -> std::io::Result<bool> {
        if view != 0 && self.relay(view).is_none() {
            return Ok(false);
        }
        if view != self.input_view {
            send_to_agent(agent, &NetToAgentMessage::InputView { view }).await?;
            self.input_view = view;
        }
        Ok(true)
    }
}

/// 파일 스트림 루프를 멈추고 끝날 때까지 기다린다 — 열린 스트림은 reset 되고 쓰던 `.gpv-part` 는 지워진다(FT9).
/// 세션 끝과 보기 전용으로 낮출 때(session-7)가 같이 쓴다.
async fn stop_host_file_streams(file_streams: &mut Option<(oneshot::Sender<()>, tokio::task::JoinHandle<()>)>, session_id: &str) {
    let Some((stop, streams)) = file_streams.take() else { return };
    // 루프가 먼저 끝났으면(연결이 끊김) 받을 쪽이 없다 — 그 루프는 이미 정리하고 끝나는 중이다
    let _already_stopping = stop.send(());
    if let Err(e) = streams.await {
        eprintln!("remote-net: file streams of session {session_id} ended abnormally: {e}");
    }
}

fn note_agent_pid(ctx: &HostConnectionContext, agent: Option<(u32, &std::path::Path)>) {
    let mut instance_pid = ctx.instance_pid.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(instance_pid) = instance_pid.as_mut() {
        if let Err(e) = instance_pid.set_agent(agent) {
            eprintln!("remote-net: host.pid could not be updated: {e}");
        }
    }
}

/// 도우미 링크를 잃었을 때(목록 전 · 첫 캡쳐 시작 쓰기 실패 · 세션 중)의 종료 사유. 로그온 모드에서는 서비스가 곧 끝내러 올 수 있어
/// `LOGON_AGENT_LOSS_GRACE_MS` 까지 그 사유를 기다린다.
async fn agent_loss_end_reason(
    commands: &mut mpsc::UnboundedReceiver<HostConnCommand>,
    viewer_messages: &mut mpsc::Receiver<ViewerToHostMessage>,
    logon_screen: bool,
) -> RemoteSessionEndReason {
    if !logon_screen {
        return RemoteSessionEndReason::CaptureFailed;
    }
    // 실기에서 도우미 끝 → 서비스의 끝내기 시간을 이 줄과 끝 줄의 차로 잰다
    eprintln!("remote-net: the agent link is gone, waiting up to {LOGON_AGENT_LOSS_GRACE_MS}ms for the logon service to end the session");
    let grace = tokio::time::sleep(Duration::from_millis(LOGON_AGENT_LOSS_GRACE_MS));
    tokio::pin!(grace);
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(HostConnCommand::End(reason)) => return reason,
                None => return RemoteSessionEndReason::HostShutdown,
                // 도우미가 없으니 권한 낮추기 · 끝나면 잠금은 따를 곳이 없다 — 세션은 어차피 곧 끝난다
                Some(_) => {}
            },
            // 기다리는 동안 뷰어가 떠나면 곧바로 끝낸다 — 기한 내내 세션(Busy)을 쥐면 그 뷰어의 다음 접속이 거절된다. 그 밖의 메시지는
            // 따를 도우미가 없다
            message = viewer_messages.recv() => match message {
                None => return RemoteSessionEndReason::ConnectionLost,
                Some(ViewerToHostMessage::Bye { .. }) => return RemoteSessionEndReason::ViewerLeft,
                Some(_) => {}
            },
            _ = &mut grace => return RemoteSessionEndReason::CaptureFailed,
        }
    }
}

/// 세션 시작에서 도우미 링크를 기다린다. 로그온 모드에서는 서비스가 끝나는 콘솔 · 전환 중인 콘솔에 도우미를 띄우지 않고 답을 미루므로
/// (remote-logon-screen §4.3 끝나는 콘솔 — 수십 초까지) 그동안 서비스의 끝내기와 뷰어의 떠남을 같이 본다: 안 보면 멈추는 서비스가 이 세션을
/// 끝내지 못하고, 떠난 뷰어의 다음 접속이 Busy 로 거절된다. `Err` = 도우미가 서기 전에 세션이 그 사유로 끝났다. `End` 가 아닌 명령은
/// `deferred` 에 모아 세션 루프가 먼저 꺼내 쓴다([`next_host_conn_command`]). 사용자 앱의 net 은 도우미를 스스로 띄워 곧 끝나므로 그대로 기다린다.
async fn agent_link_or_session_end(
    launch: impl std::future::Future<Output = std::io::Result<HostAgentLink>>,
    commands: &mut mpsc::UnboundedReceiver<HostConnCommand>,
    viewer_messages: &mut mpsc::Receiver<ViewerToHostMessage>,
    deferred: &mut VecDeque<HostConnCommand>,
    logon_screen: bool,
) -> Result<std::io::Result<HostAgentLink>, RemoteSessionEndReason> {
    if !logon_screen {
        return Ok(launch.await);
    }
    tokio::pin!(launch);
    loop {
        tokio::select! {
            launched = &mut launch => return Ok(launched),
            command = commands.recv() => match command {
                Some(HostConnCommand::End(reason)) => return Err(reason),
                None => return Err(RemoteSessionEndReason::HostShutdown),
                Some(command) => deferred.push_back(command),
            },
            message = viewer_messages.recv() => match message {
                None => return Err(RemoteSessionEndReason::ConnectionLost),
                Some(ViewerToHostMessage::Bye { .. }) => return Err(RemoteSessionEndReason::ViewerLeft),
                // `HelloAck` 전의 뷰어는 세션 메시지를 보내지 않는다 — 와도 따를 도우미가 없다
                Some(_) => {}
            },
        }
    }
}

/// 세션 루프의 다음 명령 — 도우미를 기다리는 동안 미뤄 둔 것이 먼저다. 미룬 것을 꺼내는 일은 첫 poll 에서 끝나므로 select 가 이 갈래를
/// 버려도 잃는 명령이 없다.
async fn next_host_conn_command(deferred: &mut VecDeque<HostConnCommand>, commands: &mut mpsc::UnboundedReceiver<HostConnCommand>) -> Option<HostConnCommand> {
    match deferred.pop_front() {
        Some(command) => Some(command),
        None => commands.recv().await,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_host_session(
    ctx: &HostConnectionContext,
    conn: &Connection,
    mut control_tx: SendStream,
    mut viewer_messages: mpsc::Receiver<ViewerToHostMessage>,
    mut commands: mpsc::UnboundedReceiver<HostConnCommand>,
    session: RemoteHostSession,
    auto_approved: bool,
    viewer: HostViewerHello,
) -> (RemoteSessionEndReason, Option<RemoteConnectionPath>, bool) {
    // 이 세션의 권한 — 입력 · 클립보드(양방향) · 파일 · 유휴 끊김은 전부 이 값 하나를 본다. 세션 도중에는 낮아지기만 한다
    // (`DowngradeToView`, session-7). 아래에서 `session.permission` 을 다시 읽지 않는다(구조 테스트가 잡는다)
    let mut permission = session.permission;
    let logon_screen = ctx.state_files.is_none();
    if write_control_message(&mut control_tx, &HostToViewerMessage::Granted { permission }).await.is_err() {
        close_connection_now(conn);
        return (RemoteSessionEndReason::ConnectionLost, None, false);
    }
    viewer.conn_log.stage("granted", &format!("permission={}", conn_log_value(&permission)));

    // 도우미는 세션이 시작될 때 띄운다. 캡쳐는 HelloAck 뒤에만 시작한다(§5.2 5번 줄)
    let ready_wait = Duration::from_millis(AGENT_READY_TIMEOUT_MS);
    let mut deferred_commands = VecDeque::new();
    let launched = match agent_link_or_session_end((ctx.agent_launcher)(), &mut commands, &mut viewer_messages, &mut deferred_commands, logon_screen).await {
        Ok(launched) => launched,
        Err(reason) => {
            // 뜬 도우미가 없으니 정리할 것도 없다 — 끝 알림과 작별 인사만 한다
            eprintln!("remote-net: session {} ended while it waited for its agent: {}", session.session_id, conn_log_value(&reason));
            announce_session_ending(ctx);
            let viewer_already_gone = matches!(reason, RemoteSessionEndReason::ViewerLeft | RemoteSessionEndReason::ConnectionLost);
            if !viewer_already_gone && write_control_message(&mut control_tx, &HostToViewerMessage::Bye { reason }).await.is_ok() {
                close_after_last_message(conn, control_tx).await;
            } else {
                close_connection_now(conn);
            }
            return (reason, None, false);
        }
    };
    let started_agent = async {
        let HostAgentLink { mut reader, mut writer, child } = launched.map_err(|e| format!("agent could not be started: {e}"))?;
        note_agent_pid(ctx, child.as_ref().and_then(|child| Some((child.process.id()?, child.exe.as_path()))));
        let opened = tokio::time::timeout(ready_wait, open_local_link(&mut reader, &mut writer, &ctx.app_version)).await;
        let start = NetToAgentMessage::SessionStart { label: session.name.clone(), permission, unattended: false };
        let failure = match opened {
            Ok(Ok(())) => send_to_agent(&mut writer, &start).await.err().map(|e| format!("agent link write failed: {e}")),
            Ok(Err(e)) => Some(e.to_string()),
            Err(_) => Some(format!("agent did not send its version within {AGENT_READY_TIMEOUT_MS}ms")),
        };
        match failure {
            None => Ok((reader, writer, child)),
            Some(failure) => {
                if let Some(mut child) = child {
                    // 링크가 서지 않은 도우미는 정리할 세션도 없다
                    if let Err(e) = child.process.kill().await {
                        eprintln!("remote-net: killing agent {} failed: {e}", child.exe.display());
                    }
                }
                note_agent_pid(ctx, None);
                Err(failure)
            }
        }
    };
    let (agent_reader, mut agent, agent_child) = match started_agent.await {
        Ok(agent) => agent,
        Err(failure) => {
            eprintln!("remote-net: session {} ended before it started: {failure}", session.session_id);
            announce_session_ending(ctx);
            if write_control_message(&mut control_tx, &HostToViewerMessage::Bye { reason: RemoteSessionEndReason::CaptureFailed }).await.is_ok() {
                close_after_last_message(conn, control_tx).await;
            } else {
                close_connection_now(conn);
            }
            return (RemoteSessionEndReason::CaptureFailed, None, false);
        }
    };
    let mut agent_events = spawn_agent_frame_reader(agent_reader);

    // 디스플레이 목록(HelloAck 에 싣는다)을 기다린다. 그 사이의 통지도 HelloAck 에 같이 싣는다
    let mut displays = Vec::new();
    // 뷰어는 이것을 보고 "로그인한 사용자가 없다"를 띄우고 파일 · 클립보드 UI 를 숨긴다(remote-logon-screen §4.5 (1) 4)
    let mut notices = if logon_screen { vec![RemoteHostNotice { kind: RemoteHostNoticeKind::LogonScreen, detail: None }] } else { Vec::new() };
    let mut agent_alive = true;
    // 도우미가 스스로 세션을 끝내며 보고한 사유 — 있으면 그것이 이 세션의 종료 사유이고, 끝낼 때 다시 묻지 않는다
    let mut agent_own_end_reason = None;
    // 그때 함께 보고한 잠금 여부 — 끝낼 때 다시 묻지 않으므로 여기서 받아 둔다(감사 기록)
    let mut agent_own_end_locked = None;
    // 도우미의 백엔드가 데스크톱을 잠글 수 있는가(세션 시작의 `LockSupport` — 목록보다 먼저 온다)
    let mut agent_can_lock = false;
    let ready_deadline = tokio::time::Instant::now() + ready_wait;
    loop {
        match tokio::time::timeout_at(ready_deadline, agent_events.recv()).await {
            Ok(Some(HostAgentEvent::Message(AgentToNetMessage::Displays { displays: reported, .. }))) => {
                displays = reported;
                break;
            }
            Ok(Some(HostAgentEvent::Message(AgentToNetMessage::Notice(notice)))) => notices.push(notice),
            Ok(Some(HostAgentEvent::Message(AgentToNetMessage::LockSupport { can_lock }))) => agent_can_lock = can_lock,
            Ok(Some(HostAgentEvent::Message(AgentToNetMessage::SessionEnded { reason, locked }))) => {
                agent_own_end_reason = Some(session_end_reason_reported_by_agent(reason));
                agent_own_end_locked = Some(locked);
                break;
            }
            Ok(None) => {
                agent_alive = false;
                break;
            }
            // 클립보드는 HelloAck 전에 넘기지 않는다 — 뷰어가 아직 세션을 받지 않았다. 해상도는 아직 청한 적이 없어 바뀌었다는 보고가 올 수 없다
            Ok(Some(
                HostAgentEvent::Message(
                    AgentToNetMessage::CaptureExited { .. }
                    | AgentToNetMessage::ClipboardText { .. }
                    | AgentToNetMessage::DisplayModeChanged { .. }
                    | AgentToNetMessage::DisplayThumbnail { .. }
                    | AgentToNetMessage::ViewCaptureExited { .. }
                    | AgentToNetMessage::ViewEnded { .. },
                )
                | HostAgentEvent::Video(_)
                | HostAgentEvent::ViewVideo { .. },
            )) => {}
            Err(_) => {
                eprintln!("remote-net: agent sent no display list within {AGENT_READY_TIMEOUT_MS}ms, continuing without one");
                break;
            }
        }
    }

    // 첫 `CaptureStart` 부터 맞게 띄운다 — 나중에 바꾸면 재시작 관문만큼 첫 화면이 늦다
    let video_cursor = host_session_draws_video_cursor(permission, viewer.hide_video_cursor);
    let known_display_ids = displays.iter().map(|display| display.id).collect();
    let (mut video, video_writer) = HostVideoRelay::start(conn, 0, primary_display_id(&displays), known_display_ids, viewer.capture_box, viewer.conn_log, video_cursor);
    video.viewer_screen_codec = viewer.screen_codec;
    video.viewer_screen_codec_video = viewer.screen_codec_video;
    video.viewer_screen_codec_large_block = viewer.screen_codec_large_block;
    video.video_mode = viewer.video_mode;
    video.screen_profile = viewer.screen_profile;
    let mut extra_views = HostExtraViews { screen_codec: viewer.screen_codec_views, ..HostExtraViews::default() };

    let mut last_path = None;
    // 파일 스트림 루프와 그 멈춤 신호 — 파일이 허용된 세션만
    let mut file_streams: Option<(oneshot::Sender<()>, tokio::task::JoinHandle<()>)> = None;
    // 보기 전용으로 낮춘 뒤 뷰어가 더 여는 파일 스트림을 거두는 태스크
    let mut file_stream_rejecter: Option<tokio::task::JoinHandle<()>> = None;
    // 뷰어의 "끝나면 잠그기"(session-6). 잠그는 것은 도우미가 이 값의 사본(`LockOnEnd`)으로 정리 때 한다 — 여기는 확인 못 한 끝을 알리는 데만 쓴다.
    // 보기 전용으로 낮춘 뒤에는 바뀌지 않는다(route_viewer_message 가 버린다) — 낮추기 전에 켠 값은 남는다
    let mut lock_on_end = false;
    // 이 세션이 해상도를 바꾼 모니터와 그 처음 해상도(§8-N) — 패널의 "A → B" 의 A, 그리고 끝에 도우미 답이 없을 때 되돌릴 것이 있는지
    let mut display_originals: Vec<DisplayRestoreEntry> = Vec::new();
    let reason = 'session: {
        if let Some(reason) = agent_own_end_reason {
            break 'session reason;
        }
        if !agent_alive {
            // 목록 전에 사라진 도우미도 같은 경합이다 — 뷰어가 끝나는 옛 세션에 늦게 닿은 회차
            break 'session agent_loss_end_reason(&mut commands, &mut viewer_messages, logon_screen).await;
        }
        let files = host_session_allows_files(permission, viewer.want_files, logon_screen);
        if let (true, Some(state_files)) = (files, &ctx.state_files) {
            // 이 연결에 한해 양방향 한도를 올린다 — 엔드포인트 한도(1)는 그대로라 다른 연결 · 허용 전에는 둘째 스트림이 열리지 않는다
            conn.set_max_concurrent_bi_streams(VarInt::from_u32(HOST_ACCEPTS_STREAMS_WITH_FILES_MAX));
            let file_ctx = HostFileStreamsContext { audit: Arc::new(HostFileAuditLog::new(state_files.file_audit.clone(), session.viewer_id.clone())), trash: ctx.file_trash.clone() };
            let (stop_tx, stop_rx) = oneshot::channel();
            file_streams = Some((stop_tx, tokio::spawn(serve_host_file_streams(conn.clone(), file_ctx, stop_rx))));
        }
        // 잠그기는 제어 세션만(§8-K) — 보기 전용 뷰어에는 버튼을 그리게 하지 않는다. 보내 와도 route_viewer_message 가 버린다
        let can_lock = agent_can_lock && permission == RemotePermission::Control;
        let hello_ack_detail = format!("displays={} notices={} files={files} auto={auto_approved} lock={can_lock}", displays.len(), notices.len());
        let hello_ack = HostToViewerMessage::HelloAck { minor: REMOTE_WIRE_MINOR, app: Some(ctx.app_version.clone()), permission, host_os: RemoteOs::current(), displays, notices, files, auto_approved, can_lock };
        if write_control_message(&mut control_tx, &hello_ack).await.is_err() {
            break 'session RemoteSessionEndReason::ConnectionLost;
        }
        viewer.conn_log.stage("hello-ack", &hello_ack_detail);
        // 허용만 넣는다 — 올리기는 사다리가 잔잔함을 잰 뒤에 한다(세션 첫 화면이 느린 링크에서 밀리지 않게)
        video.ladder.set_peak_boost_allowed(selected_connection_path(conn).is_some_and(|(path, _)| path == RemoteConnectionPath::Direct));
        if video.restart_capture(&mut agent).await.is_err() {
            break 'session agent_loss_end_reason(&mut commands, &mut viewer_messages, logon_screen).await;
        }

        let mut input_rate = HostInputRateWindow::default();
        let mut path_poll = tokio::time::interval(Duration::from_millis(SESSION_PATH_POLL_MS));
        // 유휴 끊김의 기준 — 세션 시각(ms). 입력이 한 번도 없었으면 세션이 선 때부터 센다
        let mut last_input_ms = 0u64;
        let mut stats_logged_at_ms = 0u64;
        // 뷰어의 [잠그기]를 마지막으로 따른 세션 시각(3초 간격)
        let mut last_lock_ms: Option<u64> = None;
        // 뷰어의 해상도 바꾸기를 마지막으로 따른 세션 시각(3초 간격)
        let mut last_display_mode_ms: Option<u64> = None;
        // 뷰어의 축소 화면 요청을 마지막으로 따른 세션 시각(3초 간격)
        let mut last_display_thumbnails_ms: Option<u64> = None;
        loop {
            // 초당 상한에 걸려 밀린 커서 모양이 있으면 간격이 차는 때에 깬다
            let cursor_shape_wait = video.cursor_shapes.wait_ms(video.session_ms());
            // 간격에 걸려 밀린 화면 초기화가 있으면 간격이 차는 때에 깬다 — 중계마다 자기 세션 시각으로 잰다
            let screen_reset_wait = std::iter::once(&video).chain(&extra_views.relays).filter_map(|relay| relay.screen_reset.wait_ms(relay.session_ms())).min();
            // 도우미 링크에 쓰다 실패 = 도우미가 죽었다, 제어 스트림에 쓰다 실패 = 뷰어가 사라졌다
            let (agent_write, viewer_write): (std::io::Result<()>, std::io::Result<()>) = tokio::select! {
                command = next_host_conn_command(&mut deferred_commands, &mut commands) => match command {
                    Some(HostConnCommand::End(reason)) => break 'session reason,
                    // 코어가 사라졌다 = 프로세스가 내려가는 중
                    None => break 'session RemoteSessionEndReason::HostShutdown,
                    // 권한이 먼저 내려간다 — 이 select 를 다시 돌 때부터 뷰어의 입력 · 클립보드는 버려지고(대기열에 이미 있던 것까지)
                    // 도우미의 클립보드도 뷰어로 가지 않는다(도우미는 고치지 않고 net 이 양방향을 끊는다)
                    Some(HostConnCommand::DowngradeToView) if permission == RemotePermission::Control => {
                        permission = RemotePermission::View;
                        video.cursor_shapes.forget_pending();
                        viewer.conn_log.stage("downgraded", "permission=view");
                        // 눌려 있던 키 · 버튼을 먼저 뗀다 — 이 뒤로는 뷰어의 ReleaseAll 도 도우미에 가지 않는다
                        let mut released = send_to_agent(&mut agent, &NetToAgentMessage::ReleaseAll).await;
                        // 낮춘 뷰어는 포인터를 쓰지 않는다 — 영상의 커서가 다시 유일한 커서다(§10-P)
                        if released.is_ok() {
                            released = video.set_video_cursor(&mut agent, host_session_draws_video_cursor(permission, true)).await;
                        }
                        if file_streams.is_some() {
                            // 열린 파일 스트림은 세션 끝과 같은 정리(reset + `.gpv-part` 삭제). 한도를 엔드포인트 값(1 = 제어 스트림)으로
                            // 되돌려도 이미 내준 몫으로는 더 열 수 있다 — 그것은 머리도 읽지 않고 거둔다
                            stop_host_file_streams(&mut file_streams, &session.session_id).await;
                            conn.set_max_concurrent_bi_streams(VarInt::from_u32(1));
                            file_stream_rejecter = Some(tokio::spawn(reject_host_file_streams(conn.clone())));
                        }
                        (released, write_control_message(&mut control_tx, &HostToViewerMessage::PermissionChanged { permission }).await)
                    }
                    Some(HostConnCommand::LockOnEnd) => {
                        lock_on_end = true;
                        eprintln!("remote-net: session {} lock at end: true (asked by the host GUI)", session.session_id);
                        (send_to_agent(&mut agent, &NetToAgentMessage::LockOnEnd { on: true }).await, Ok(()))
                    }
                    Some(HostConnCommand::DowngradeToView | HostConnCommand::Grant { .. } | HostConnCommand::Deny(_) | HostConnCommand::CloseSilently) => (Ok(()), Ok(())),
                },
                message = viewer_messages.recv() => {
                    // Bye 없이 스트림이 끝났다
                    let Some(message) = message else { break 'session RemoteSessionEndReason::ConnectionLost };
                    let action = route_viewer_message(HostConnectionStage::InSession { permission }, message, &mut input_rate, video.session_ms());
                    // 속도 상한에 걸려 버린 입력도 상대가 자리에 있다는 뜻이다
                    if matches!(action, HostViewerMessageAction::Inject { .. } | HostViewerMessageAction::InputDiscarded { .. }) {
                        last_input_ms = video.session_ms();
                    }
                    match action {
                        HostViewerMessageAction::Inject { events, view, .. } => match extra_views.aim_input(&mut agent, view).await {
                            Ok(true) => (send_to_agent(&mut agent, &NetToAgentMessage::Inject { events: Redacted::new(events) }).await, Ok(())),
                            // 닫힌 보조 화면 창에서 늦게 온 입력 — 좌표 기준이 없다
                            Ok(false) => (Ok(()), Ok(())),
                            Err(e) => (Err(e), Ok(())),
                        },
                        HostViewerMessageAction::ReleaseAll => (send_to_agent(&mut agent, &NetToAgentMessage::ReleaseAll).await, Ok(())),
                        HostViewerMessageAction::VideoAck { run_id, last_ts_ms, decode_queue } => match video.on_video_ack(run_id, last_ts_ms, decode_queue) {
                            QualityLadderDecision::Hold => (Ok(()), Ok(())),
                            // 내려가면 곧바로, 올라가면 화면이 멈출 때(아니면 1초 틱이 다시 본다)
                            QualityLadderDecision::StepDown | QualityLadderDecision::StepUp => (video.follow_ladder(&mut agent).await, Ok(())),
                        },
                        HostViewerMessageAction::Pause => (video.pause_capture(&mut agent).await, Ok(())),
                        // 디코더 오류에서 되살아나는 길이기도 하다: 뷰어가 Pause → Resume 을 보내면 새 실행의 머리와 키프레임이 간다(M0 V4)
                        HostViewerMessageAction::Resume => (video.restart_capture(&mut agent).await, Ok(())),
                        // 보조 화면 창이 보던 모니터를 주 화면이 고르면 그 창을 닫는다 — 같은 출력을 두 번 잡지 않는다
                        HostViewerMessageAction::SelectDisplay { display_id } => match extra_views.view_showing(display_id) {
                            Some(view) => match extra_views.close(&mut agent, view, true).await {
                                Ok(_) => {
                                    let ended = write_control_message(&mut control_tx, &HostToViewerMessage::ViewEnded { view }).await;
                                    (video.select_display(&mut agent, display_id).await, ended)
                                }
                                Err(e) => (Err(e), Ok(())),
                            },
                            None => (video.select_display(&mut agent, display_id).await, Ok(())),
                        },
                        HostViewerMessageAction::OpenView { view, display_id } => {
                            let opened = if logon_screen { Ok(false) } else { extra_views.open(conn, &mut agent, &video, view, display_id, ctx.conn_serial).await };
                            match opened {
                                Ok(true) => (Ok(()), Ok(())),
                                Ok(false) => (Ok(()), write_control_message(&mut control_tx, &HostToViewerMessage::ViewEnded { view }).await),
                                Err(e) => (Err(e), Ok(())),
                            }
                        }
                        HostViewerMessageAction::CloseView { view } => (extra_views.close(&mut agent, view, true).await.map(drop), Ok(())),
                        HostViewerMessageAction::ReplyPong { nonce } => (Ok(()), write_control_message(&mut control_tx, &HostToViewerMessage::Pong { nonce }).await),
                        HostViewerMessageAction::ViewerLeft => break 'session RemoteSessionEndReason::ViewerLeft,
                        // 로그온 화면에는 클립보드를 넘기지 않는다(remote-logon-screen §4.6) — 도우미도 그 모드에서 클립보드를 만지지 않는다
                        HostViewerMessageAction::ApplyClipboard { text } if logon_screen => {
                            eprintln!("remote-net: dropped a {}-byte clipboard text from the viewer (logon screen)", text.expose().len());
                            (Ok(()), Ok(()))
                        }
                        HostViewerMessageAction::ApplyClipboard { text } => (send_to_agent(&mut agent, &NetToAgentMessage::ClipboardText { text }).await, Ok(())),
                        HostViewerMessageAction::ClipboardDiscarded { bytes } => {
                            eprintln!("remote-net: dropped a {bytes}-byte clipboard text from the viewer (view-only session, empty or over the limit)");
                            (Ok(()), Ok(()))
                        }
                        HostViewerMessageAction::LockHost => {
                            let now = video.session_ms();
                            if host_lock_request_due(last_lock_ms, now) {
                                last_lock_ms = Some(now);
                                eprintln!("remote-net: session {} asked to lock the host desktop", session.session_id);
                                (send_to_agent(&mut agent, &NetToAgentMessage::LockDesktop).await, Ok(()))
                            } else {
                                eprintln!("remote-net: dropped a lock request of session {} within {HOST_LOCK_MIN_INTERVAL_MS}ms of the last one", session.session_id);
                                (Ok(()), Ok(()))
                            }
                        }
                        // 끝날 때 잠글지는 도우미가 정한다 — 도우미가 스스로 끝내는 세션(net 이 죽은 경우 포함)도 잠가야 해서 바뀔 때마다 넘긴다
                        HostViewerMessageAction::LockOnEnd { on } => {
                            lock_on_end = on;
                            eprintln!("remote-net: session {} lock at end: {on}", session.session_id);
                            (send_to_agent(&mut agent, &NetToAgentMessage::LockOnEnd { on }).await, Ok(()))
                        }
                        // 알린 적 없는 번호 · 3초 안의 거듭된 요청은 도우미에 보내지 않고 실패로 알린다(뷰어의 메뉴가 지금 값으로 돌아간다)
                        HostViewerMessageAction::SetDisplayMode { display_id, width, height } => {
                            let now = video.session_ms();
                            if logon_screen {
                                // 바꾼 해상도를 되돌릴 복구 파일을 쓸 수 없고, 도우미가 답 없이 죽으면 되돌릴 도우미를 net 이 띄우지도 못한다
                                eprintln!("remote-net: session {} asked to change display {display_id} on the logon screen, refusing", session.session_id);
                                (Ok(()), write_display_mode_failed(&mut control_tx).await)
                            } else if !video.known_display_ids.contains(&display_id) {
                                eprintln!("remote-net: session {} asked to change display {display_id}, which was never offered", session.session_id);
                                (Ok(()), write_display_mode_failed(&mut control_tx).await)
                            } else if !host_display_mode_request_due(last_display_mode_ms, now) {
                                eprintln!("remote-net: dropped a display mode request of session {} within {HOST_DISPLAY_MODE_MIN_INTERVAL_MS}ms of the last one", session.session_id);
                                (Ok(()), write_display_mode_failed(&mut control_tx).await)
                            } else {
                                last_display_mode_ms = Some(now);
                                eprintln!("remote-net: session {} asked to change display {display_id} to {width}x{height}", session.session_id);
                                (send_to_agent(&mut agent, &NetToAgentMessage::SetDisplayMode { display_id, width, height }).await, Ok(()))
                            }
                        }
                        HostViewerMessageAction::VideoCursor { on } => (video.set_video_cursor(&mut agent, on).await, Ok(())),
                        // 로그온 화면: 주인 확인 전의 사용자 데스크톱을 미리 보여 주지 않는다(도우미도 버린다). 답이 없으면 뷰어는 카드에 모양만 그린다
                        HostViewerMessageAction::DisplayThumbnails => {
                            let now = video.session_ms();
                            if logon_screen || !host_display_thumbnails_request_due(last_display_thumbnails_ms, now) {
                                (Ok(()), Ok(()))
                            } else {
                                last_display_thumbnails_ms = Some(now);
                                (send_to_agent(&mut agent, &NetToAgentMessage::DisplayThumbnails).await, Ok(()))
                            }
                        }
                        // run_id 는 중계마다 따로 센다 — 화면 번호로 중계를 먼저 골라야 다른 화면의 누계를 올리지 않는다. 닫힌 화면의 것은 버린다
                        HostViewerMessageAction::ScreenRequest { view, run_id, drawn, up_to, viewer_ms } => {
                            let relay = if view == 0 { Some(&mut video) } else { extra_views.relay(view) };
                            match relay {
                                Some(relay) => (relay.forward_screen_request(&mut agent, run_id, drawn, up_to, viewer_ms).await, Ok(())),
                                None => (Ok(()), Ok(())),
                            }
                        }
                        HostViewerMessageAction::ScreenReset { view, run_id } => {
                            let relay = if view == 0 { Some(&mut video) } else { extra_views.relay(view) };
                            match relay {
                                Some(relay) => (relay.want_screen_reset(&mut agent, run_id).await, Ok(())),
                                None => (Ok(()), Ok(())),
                            }
                        }
                        // 세션의 모든 화면에 — 토글의 뜻이 "이 세션 영상을 H.264 로"다
                        HostViewerMessageAction::VideoMode { on, screen_profile } => {
                            let direct = selected_connection_path(conn).is_some_and(|(path, _)| path == RemoteConnectionPath::Direct);
                            let mut switched = video.set_video_mode(&mut agent, on, screen_profile, direct).await;
                            for relay in &mut extra_views.relays {
                                if switched.is_ok() {
                                    switched = relay.set_video_mode(&mut agent, on, screen_profile, direct).await;
                                }
                            }
                            (switched, Ok(()))
                        }
                        HostViewerMessageAction::InputDiscarded { .. } | HostViewerMessageAction::Ignore => (Ok(()), Ok(())),
                    }
                },
                event = agent_events.recv() => match event {
                    None => break 'session agent_loss_end_reason(&mut commands, &mut viewer_messages, logon_screen).await,
                    Some(HostAgentEvent::Video(chunk)) => {
                        let agent_write = if video.relay_capture_chunk(&chunk, permission == RemotePermission::Control) {
                            eprintln!("remote-net: video send queue is full ({VIDEO_SEND_QUEUE_FRAMES} frames), restarting the capture run");
                            video.restart_capture(&mut agent).await
                        } else {
                            Ok(())
                        };
                        let now = video.session_ms();
                        (agent_write, write_due_cursor_shape(&mut video.cursor_shapes, &mut control_tx, now).await)
                    }
                    Some(HostAgentEvent::ViewVideo { view, chunk }) => match extra_views.relay(view) {
                        // 커서 모양은 주 화면 창의 것이다 — 보조 화면은 영상에 그린다
                        Some(relay) => {
                            if relay.relay_capture_chunk(&chunk, false) {
                                eprintln!("remote-net: video send queue of view {view} is full, restarting its capture run");
                                (relay.restart_capture(&mut agent).await, Ok(()))
                            } else {
                                (Ok(()), Ok(()))
                            }
                        }
                        None => (Ok(()), Ok(())),
                    },
                    Some(HostAgentEvent::Message(AgentToNetMessage::ViewCaptureExited { view, .. })) => {
                        if let Some(relay) = extra_views.relay(view) {
                            relay.abandon_run();
                        }
                        (Ok(()), Ok(()))
                    }
                    // 도우미가 보조 화면을 거뒀다(후보가 다 실패 · 모니터 구성이 바뀜) — 뷰어 창이 끝을 보이게 한다
                    Some(HostAgentEvent::Message(AgentToNetMessage::ViewEnded { view })) => match extra_views.close(&mut agent, view, false).await {
                        Ok(true) => (Ok(()), write_control_message(&mut control_tx, &HostToViewerMessage::ViewEnded { view }).await),
                        Ok(false) => (Ok(()), Ok(())),
                        Err(e) => (Err(e), Ok(())),
                    },
                    Some(HostAgentEvent::Message(AgentToNetMessage::Notice(notice))) => (Ok(()), write_control_message(&mut control_tx, &HostToViewerMessage::HostNotice(notice)).await),
                    Some(HostAgentEvent::Message(AgentToNetMessage::ClipboardText { text })) if logon_screen => {
                        eprintln!("remote-net: dropped a {}-byte host clipboard text (logon screen)", text.expose().len());
                        (Ok(()), Ok(()))
                    }
                    Some(HostAgentEvent::Message(AgentToNetMessage::ClipboardText { text })) => match host_clipboard_text_for_viewer(permission, text) {
                        Ok(text) => (Ok(()), write_control_message(&mut control_tx, &HostToViewerMessage::ClipboardText { text }).await),
                        Err(bytes) => {
                            eprintln!("remote-net: dropped a {bytes}-byte host clipboard text (view-only session, empty or over the limit)");
                            (Ok(()), Ok(()))
                        }
                    },
                    // 캡쳐 자식이 죽었다 — 다시 띄우는 것은 도우미의 감독 루프다(§6.9). 새 실행의 머리가 올 때까지 버린다
                    Some(HostAgentEvent::Message(AgentToNetMessage::CaptureExited { .. })) => {
                        video.abandon_run();
                        (Ok(()), Ok(()))
                    }
                    // 청하지 않은 SessionEnded = 도우미가 스스로 세션을 끝냈다(마지막 인코더 후보까지 실패 · 종료 신호 · 패닉).
                    // 사유는 도우미가 실어 보낸다 — 여기서 추정하지 않는다
                    Some(HostAgentEvent::Message(AgentToNetMessage::SessionEnded { reason, locked })) => {
                        let reason = session_end_reason_reported_by_agent(reason);
                        agent_own_end_reason = Some(reason);
                        agent_own_end_locked = Some(locked);
                        break 'session reason;
                    }
                    // 세션 시작에 한 번 오는 것이다(HelloAck 전에 받았다)
                    Some(HostAgentEvent::Message(AgentToNetMessage::LockSupport { .. })) => (Ok(()), Ok(())),
                    // 도우미가 해상도를 바꿨다(§8-N) — 도우미 답 없이 끝나도 되돌릴 수 있게 처음 값을 디스크에 먼저 적는다. 뷰어에 가는 새 목록은
                    // 이 뒤의 `Displays`(1초 감시와 같은 길)다
                    Some(HostAgentEvent::Message(AgentToNetMessage::DisplayModeChanged { display_id, device, from, to })) => {
                        match &ctx.state_files {
                            Some(state_files) => {
                                if let Err(e) = record_display_mode_original(&state_files.display_restore, &device, from) {
                                    eprintln!("remote-net: {} was not updated, display {device} is restored only by the agent: {e}", state_files.display_restore.display());
                                }
                            }
                            // 청하지 않았는데 바뀌었다 — 디스크가 없으니 되돌리는 것은 도우미의 끝 정리뿐이다
                            None => eprintln!("remote-net: display {device} changed on the logon screen, it is restored only by the agent"),
                        }
                        // 쓸 수 없는 이름이면 파일에도 여기에도 남지 않는다 — 그 모니터는 도우미의 끝 정리만 되돌린다
                        with_first_display_mode(&mut display_originals, &device, from);
                        let first = display_originals.iter().find(|entry| entry.device == device).map_or(from, DisplayRestoreEntry::mode);
                        eprintln!("remote-net: session {} changed display {display_id} ({device}) to {}x{}", session.session_id, to.width, to.height);
                        let _core_gone = ctx.events.send(HostEvent::DisplayModeChanged { conn_serial: ctx.conn_serial, change: RemoteHostDisplayModeChange { from: first, to } });
                        (Ok(()), Ok(()))
                    }
                    // 화면 내용이라 권한이 내려간 뒤에도 보낸다 — 보기 전용 세션도 그 화면을 본다. 크기 · 길이는 뷰어로 나가기 전에 다시 본다
                    Some(HostAgentEvent::Message(AgentToNetMessage::DisplayThumbnail { display_id, image })) => {
                        let image = image.filter(|image| image.rgb_bytes().is_some());
                        if logon_screen || !video.known_display_ids.contains(&display_id) {
                            (Ok(()), Ok(()))
                        } else {
                            (Ok(()), write_control_message(&mut control_tx, &HostToViewerMessage::DisplayThumbnail { display_id, image }).await)
                        }
                    }
                    // 모니터 구성이 바뀌었다(§11.3). 캡쳐를 다시 띄우는 것은 도우미다 — 여기는 번호를 따라가고 뷰어에 목록을 넘긴다
                    Some(HostAgentEvent::Message(AgentToNetMessage::Displays { displays, capture_display_id })) => {
                        video.display_id = capture_display_id.unwrap_or_else(|| primary_display_id(&displays));
                        video.known_display_ids = displays.iter().map(|display| display.id).collect();
                        (Ok(()), write_control_message(&mut control_tx, &HostToViewerMessage::Displays { displays, capture_display_id }).await)
                    }
                },
                _ = tokio::time::sleep(Duration::from_millis(screen_reset_wait.unwrap_or(0))), if screen_reset_wait.is_some() => {
                    let mut sent = video.send_due_screen_reset(&mut agent).await.map(drop);
                    for relay in &mut extra_views.relays {
                        if sent.is_ok() {
                            sent = relay.send_due_screen_reset(&mut agent).await.map(drop);
                        }
                    }
                    (sent, Ok(()))
                }
                _ = tokio::time::sleep(Duration::from_millis(cursor_shape_wait.unwrap_or(0))), if cursor_shape_wait.is_some() => {
                    let now = video.session_ms();
                    (Ok(()), write_due_cursor_shape(&mut video.cursor_shapes, &mut control_tx, now).await)
                }
                _ = path_poll.tick() => {
                    // 보기 전용 세션은 입력이 없는 것이 정상이다 — 제어 세션만 끊는다
                    let idle_minutes = *ctx.idle_disconnect_minutes.borrow();
                    if permission == RemotePermission::Control && idle_deadline_passed(last_input_ms, video.session_ms(), idle_minutes) {
                        eprintln!("remote-net: session {} had no input for {idle_minutes} min, ending it", session.session_id);
                        break 'session RemoteSessionEndReason::Idle;
                    }
                    if let Some((path, _)) = selected_connection_path(conn) {
                        if last_path != Some(path) {
                            viewer.conn_log.stage(if last_path.is_none() { "path" } else { "path-change" }, &format!("path={}", conn_path_name(path)));
                            last_path = Some(path);
                            let _core_gone = ctx.events.send(HostEvent::PathChanged { conn_serial: ctx.conn_serial, path });
                            // 올려 둔 채 중계로 떨어졌으면 아래 follow_ladder 가 곧바로 다시 띄운다
                            video.ladder.set_peak_boost_allowed(path == RemoteConnectionPath::Direct);
                        }
                    }
                    if video.session_ms().saturating_sub(stats_logged_at_ms) >= CONN_STATS_LOG_INTERVAL_MS {
                        stats_logged_at_ms = video.session_ms();
                        let views: String = extra_views.relays.iter().map(|relay| format!(" view{} {}", relay.view, relay.stats_codec_detail())).collect();
                        viewer.conn_log.stage("stats", &format!("{} rung={} boost={} {}{views}", conn_stats_detail(conn), video.ladder.rung(), video.ladder.peak_boost(), video.stats_codec_detail()));
                    }
                    // ponytail: 미룬 시작은 이 1초 틱에 나간다(최소 간격 + 최대 1초 늦음). 더 촘촘해야 하면 전용 타이머를 select 에 둔다
                    let mut started = video.start_capture_if_due(&mut agent).await;
                    for relay in &mut extra_views.relays {
                        if started.is_ok() {
                            started = relay.start_capture_if_due(&mut agent).await;
                        }
                    }
                    (if started.is_ok() { video.follow_ladder(&mut agent).await } else { started }, Ok(()))
                }
            };
            if agent_write.is_err() {
                break 'session agent_loss_end_reason(&mut commands, &mut viewer_messages, logon_screen).await;
            }
            if viewer_write.is_err() {
                break 'session RemoteSessionEndReason::ConnectionLost;
            }
        }
    };
    announce_session_ending(ctx);

    // 열린 파일 스트림을 reset 하고 쓰던 `.gpv-part` 를 지운다(FT9) — Bye 보다 먼저: 끊긴 뒤에 남은 반쪽 파일이 없게
    stop_host_file_streams(&mut file_streams, &session.session_id).await;
    if let Some(rejecter) = file_stream_rejecter.take() {
        rejecter.abort();
    }
    // 뷰어에는 Bye, 도우미에는 SessionEnd — 서로 기다리지 않게 같이 한다
    video.abandon_run();
    for relay in &mut extra_views.relays {
        relay.abandon_run();
    }
    drop(extra_views);
    let farewell = async {
        let viewer_already_gone = matches!(reason, RemoteSessionEndReason::ViewerLeft | RemoteSessionEndReason::ConnectionLost);
        // 읽지 않는 뷰어 때문에 종료가 늘어지지 않게, 작별 인사는 짧은 기한 안에서만 한다
        let bye = HostToViewerMessage::Bye { reason };
        let said_bye = !viewer_already_gone && matches!(tokio::time::timeout(Duration::from_millis(LAST_MESSAGE_FLUSH_TIMEOUT_MS), write_control_message(&mut control_tx, &bye)).await, Ok(Ok(())));
        if said_bye {
            close_after_last_message(conn, control_tx).await;
        } else {
            close_connection_now(conn);
        }
    };
    let (_, end_locked) = tokio::join!(farewell, end_agent_session(agent, &mut agent_events, agent_child, agent_own_end_reason.is_none().then_some(reason)));
    // 보고가 없으면(도우미가 답 없이 죽음) 잠겼다고 적지 않는다 — 확인한 것만 감사 기록에 남긴다
    let locked = end_locked.or(agent_own_end_locked).unwrap_or(false);
    if lock_on_end && !locked {
        eprintln!("remote-net: session {} asked to lock the host at its end, but the agent did not confirm a locked desktop", session.session_id);
    }
    // 해상도(§8-N): 도우미가 `SessionEnded` 로 답했으면 끝 정리(`RestoreDisplayModes`)가 돌았다 — 파일만 지운다. 답 없이 죽었으면 파일로 되돌린다
    if let (false, Some(state_files)) = (display_originals.is_empty(), &ctx.state_files) {
        if end_locked.is_some() || agent_own_end_locked.is_some() {
            remove_display_restore_file(&state_files.display_restore);
        } else {
            eprintln!("remote-net: session {} changed display modes and its agent ended without restoring them, restoring from {}", session.session_id, state_files.display_restore.display());
            restore_displays_from_leftover_file(state_files.display_restore.clone(), ctx.display_restorer.clone()).await;
        }
    }
    note_agent_pid(ctx, None);
    drop(video);
    if let Err(e) = video_writer.await {
        eprintln!("remote-net: video writer task of session {} ended abnormally: {e}", session.session_id);
    }
    (reason, last_path, locked)
}

/// 화면 코덱 실행이 아닐 때 접속 통계 줄에 적는 코덱. 첫 실행의 머리가 오기 전(실행 번호 0 — 동의 창을 기다리는 동안 등)에는 코덱이 아직 없다.
/// 그때도 h264 로 적으면 로그를 읽는 사람이 H.264 로 내려간 줄로 본다(2026-12-25 VM 실기 — H.264 인코더가 없는 Linux 호스트의 로그에 찍혔다).
fn host_stats_codec_without_screen_run(run_id: u32) -> &'static str {
    if run_id == 0 {
        "codec=none"
    } else {
        "codec=h264"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_stats_line_names_no_codec_before_the_first_run() {
        assert_eq!(super::host_stats_codec_without_screen_run(0), "codec=none");
        assert_eq!(super::host_stats_codec_without_screen_run(1), "codec=h264");
    }

    /// 구조 규칙: 핸드셰이크는 기한 안에서만 기다린다. 멈춘 핸드셰이크를 만들려면 QUIC Initial 을 손으로 짜야 해서 동작으로는
    /// 재지 못한다 — 소스를 읽어 단언한다.
    #[test]
    fn the_handshake_is_awaited_only_under_a_deadline() {
        let source = include_str!("host_session.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        let code: Vec<&str> = production.lines().filter(|line| !line.trim_start().starts_with("//")).collect();
        assert!(code.iter().any(|line| line.contains("tokio::time::timeout(hello_wait, incoming)")), "the handshake wait lost its deadline");
        assert!(code.iter().all(|line| !line.contains("incoming.await")), "the handshake is awaited without a deadline");
    }

    /// 구조 규칙(session-7): 세션의 권한 판정은 `permission` 하나만 본다. 승인 때의 값(`session.permission`)을 다시 읽는 줄이 생기면
    /// 보기 전용으로 낮춘 뒤에도 그 경로만 제어 권한으로 남는다.
    #[test]
    fn the_session_loop_reads_only_its_one_permission_value() {
        let source = include_str!("host_session.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        let (_, session_body) = production.split_once("let mut permission = session.permission;").expect("run_host_session lost its permission variable");
        let code: Vec<&str> = session_body.lines().filter(|line| !line.trim_start().starts_with("//")).collect();
        assert!(code.iter().all(|line| !line.contains("session.permission")), "run_host_session reads session.permission again");
        assert!(code.iter().any(|line| line.contains("HostConnectionStage::InSession { permission }")), "input routing no longer uses the session's permission");
    }

    #[test]
    fn a_quality_change_restarts_down_at_once_and_up_on_a_still_screen() {
        use super::capture_quality_restart_due as due;
        // 같으면 다시 띄우지 않는다
        assert!(!due((0, true), (0, true), 60_000, 60_000));
        // 내려가는 것(단이 내려감 · 같은 단에서 boost 꺼짐)은 화면이 움직여도 곧바로
        assert!(due((0, false), (1, false), 0, 0));
        assert!(due((0, true), (0, false), 0, 0));
        assert!(due((0, true), (1, false), 0, 0));
        // 올라가는 것은 화면이 1초 멈췄을 때 — 움직이는 동안은 10초까지 기다린다
        for (sent, wanted) in [((1, false), (0, false)), ((0, false), (0, true)), ((2, false), (1, false))] {
            assert!(!due(sent, wanted, 999, 9_999), "{sent:?} → {wanted:?}");
            assert!(due(sent, wanted, 1_000, 0), "{sent:?} → {wanted:?}");
            assert!(due(sent, wanted, 0, 10_000), "{sent:?} → {wanted:?}");
        }
    }

    #[test]
    fn only_a_viewer_that_announced_views_gets_the_screen_codec_on_extra_views() {
        use super::{host_viewer_screen_codecs, SCREEN_CODEC_NAME};
        let stc = [SCREEN_CODEC_NAME.to_string()];
        // 보조 화면 표시를 싣지 않은 뷰어: 주 화면만
        assert_eq!(host_viewer_screen_codecs(&stc, false), (true, false));
        assert_eq!(host_viewer_screen_codecs(&[], true), (false, false));
        // v0.30.0 뷰어가 알리는 옛 이름은 모르는 이름이다
        assert_eq!(host_viewer_screen_codecs(&["gsc1".to_string(), "gsc2".to_string()], true), (false, false));
        assert_eq!(host_viewer_screen_codecs(&stc, true), (true, true));
        // stc2 · stc3 은 따로 본다 — 알리지 않은 뷰어에게는 그 실행을 보내지 않고, 모르는 이름은 지나친다(위의 any)
        use super::{host_viewer_announced, SCREEN_CODEC_LARGE_BLOCK_NAME, SCREEN_CODEC_VIDEO_NAME};
        let both = [SCREEN_CODEC_NAME.to_string(), SCREEN_CODEC_VIDEO_NAME.to_string()];
        assert_eq!(host_viewer_screen_codecs(&both, true), (true, true));
        assert!(host_viewer_announced(&both, SCREEN_CODEC_VIDEO_NAME));
        assert!(!host_viewer_announced(&stc, SCREEN_CODEC_VIDEO_NAME));
        assert!(!host_viewer_announced(&both, SCREEN_CODEC_LARGE_BLOCK_NAME));
    }

    #[test]
    fn a_viewer_is_served_when_it_knows_the_screen_codec_or_this_host_has_h264() {
        use super::{host_can_serve_viewer, host_viewer_screen_codecs, SCREEN_CODEC_NAME};
        let served = |screen_codecs: &[String], host_has_h264: bool| host_can_serve_viewer(host_viewer_screen_codecs(screen_codecs, false).0, host_has_h264);
        // 이 빌드의 이름을 모르는 뷰어(v0.28 은 알리는 것이 없고, v0.29 · v0.30 은 옛 이름뿐이다): H.264 가 있는 호스트만 섬긴다
        for unknown in [vec![], vec!["gsc1".to_string()], vec!["gsc1".to_string(), "gsc2".to_string()]] {
            assert!(served(&unknown, true), "{unknown:?}");
            assert!(!served(&unknown, false), "{unknown:?}");
        }
        assert!(served(&[SCREEN_CODEC_NAME.to_string()], false));
    }

    /// 청할 것의 표 — 단계는 화면 코덱을 먼저 청할 때만 실린다. 옛 뷰어의 [동영상 모드](`on`)는 지금처럼 H.264 먼저 · 화면 코덱은 꼬리다.
    #[test]
    fn host_capture_request_table() {
        use super::{host_capture_request as request, HostCaptureRequest as Want, RemoteScreenProfile as P};
        let want = |screen_codec, screen_codec_last, screen_profile| Want { screen_codec, screen_codec_last, screen_profile };
        // (뷰어가 알림, 이 세션에서 stc 가 안 뜸, H.264 가 다 실패함, 동영상 모드, 단계)
        let table = [
            ((true, false, false, false, P::VideoSmooth), want(true, false, P::VideoSmooth)),
            ((true, false, false, false, P::Unknown), want(true, false, P::TextFirst)),
            // 동영상 모드(옛 뷰어 · 실패 안전망) — H.264 먼저, 단계는 싣지 않는다
            ((true, false, false, true, P::VideoSharp), want(false, true, P::TextFirst)),
            // H.264 가 다 실패한 호스트 — 동영상 모드여도 화면 코덱이 먼저고 단계가 산다
            ((true, false, true, true, P::SlowLink), want(true, false, P::SlowLink)),
            // 화면 코덱을 모르는 뷰어 · 이 세션에서 stc 가 안 뜸 — 단계는 뜻이 없다
            ((false, false, false, false, P::VideoSmooth), want(false, false, P::TextFirst)),
            ((true, true, false, false, P::VideoSmooth), want(false, false, P::TextFirst)),
            ((true, true, true, true, P::VideoSmooth), want(false, false, P::TextFirst)),
        ];
        for ((viewer, unavailable, h264_unavailable, video_mode, profile), expected) in table {
            assert_eq!(request(viewer, unavailable, h264_unavailable, video_mode, profile), expected, "{viewer} {unavailable} {h264_unavailable} {video_mode} {profile:?}");
        }
    }

    #[test]
    fn an_extra_view_reopened_under_its_number_continues_its_run_ids() {
        use super::{HostExtraViews, REMOTE_EXTRA_VIEWS_MAX};
        let mut views = HostExtraViews::default();
        assert_eq!(views.closed_run_id(1), 0);
        views.remember_closed_run(1, 4);
        views.remember_closed_run(REMOTE_EXTRA_VIEWS_MAX, 9);
        // 화면마다 따로 — 다른 번호는 처음부터 센다
        assert_eq!((views.closed_run_id(1), views.closed_run_id(2), views.closed_run_id(REMOTE_EXTRA_VIEWS_MAX)), (4, 0, 9));
        views.remember_closed_run(1, 6);
        assert_eq!(views.closed_run_id(1), 6);
    }
}
