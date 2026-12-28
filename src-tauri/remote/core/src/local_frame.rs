//! 같은 PC 안의 프로세스 사이 프레임(설계서 §8.5) — GUI ↔ net, 호스트 net ↔ 도우미가 같은 코드를 쓴다.
//!
//! `[u32 LE 길이][u8 종류][본문]`. 본문은 JSON, 영상만 원시 바이트다.
//! **모든 로컬 연결의 첫 프레임은 `Version`** 이다. GUI·net·도우미는 서로 다른 시점에 교체되는데, 버전을
//! 맞춰 보지 않으면 "모르는 type 은 무시" 때문에 새 쪽의 요청이 옛 쪽에서 조용히 사라지고 UI 는 응답 없는
//! 화면이 된다.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::file_wire::{FileRpcOp, FileRpcReply, FileWireError};
use crate::host_config_file::HostPeerRecord;
use crate::host_control_messages::RemoteAuditEntry;
use crate::redacted::Redacted;
use crate::wire::{
    RemoteConnectionPath, RemoteCursorImage, RemoteDeniedReason, RemoteDisplay, RemoteDisplayMode, RemoteDisplayThumbnail, RemoteHostNotice, RemoteInputEvent, RemoteOs, RemotePermission, RemoteScreenProfile,
    RemoteSessionEndReason, RemoteVideoStreamHeader, VIDEO_FRAME_MAX_BYTES, VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT,
};

pub const LOCAL_FRAME_PREFIX_BYTES: usize = 5;
/// 가장 큰 본문은 영상 프레임(고정부 5바이트 + AVCC)이다.
pub const LOCAL_FRAME_BODY_MAX_BYTES: usize = VIDEO_FRAME_MAX_BYTES + 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFrameKind {
    Json = 1,
    /// 도우미 → net: 캡쳐 자식의 stdout 조각(FLV) 그대로.
    /// 뷰어 net → GUI: `[u8 flags][u32 LE ts_ms][AVCC]`(`wire::encode_video_frame_meta` + 프레임).
    Video = 2,
    /// 보조 화면(모니터를 새 창으로 — 2026-12-17)의 영상: `[u8 view][Video 와 같은 본문]`. `view` 는 1 이상이다 — 0 은 `Video` 다.
    ViewVideo = 3,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalFrameError {
    BodyTooLarge { len: usize },
    Empty,
    UnknownKind(u8),
    /// serde_json 의 메시지는 싣지 않는다(`wire::RemoteWireError::InvalidJson` 과 같은 이유).
    InvalidJson { line: usize, column: usize },
    VersionMismatch { theirs: String, ours: String },
}

impl std::fmt::Display for LocalFrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BodyTooLarge { len } => write!(f, "local frame body of {len} bytes exceeds the {LOCAL_FRAME_BODY_MAX_BYTES} byte limit"),
            Self::Empty => f.write_str("local frame has no kind byte"),
            Self::UnknownKind(kind) => write!(f, "local frame kind {kind} is unknown"),
            Self::InvalidJson { line, column } => write!(f, "local frame body is not valid JSON for its type (line {line}, column {column})"),
            Self::VersionMismatch { theirs, ours } => write!(f, "local peer runs app version {theirs}, this process runs {ours}"),
        }
    }
}

impl std::error::Error for LocalFrameError {}

fn local_frame(kind: LocalFrameKind, body: &[u8]) -> Result<Vec<u8>, LocalFrameError> {
    if body.len() > LOCAL_FRAME_BODY_MAX_BYTES {
        return Err(LocalFrameError::BodyTooLarge { len: body.len() });
    }
    let mut frame = Vec::with_capacity(LOCAL_FRAME_PREFIX_BYTES + body.len());
    frame.extend_from_slice(&(body.len() as u32 + 1).to_le_bytes());
    frame.push(kind as u8);
    frame.extend_from_slice(body);
    Ok(frame)
}

pub fn encode_local_json_frame<T: Serialize>(message: &T) -> Result<Vec<u8>, LocalFrameError> {
    let body = serde_json::to_vec(message).map_err(|e| LocalFrameError::InvalidJson { line: e.line(), column: e.column() })?;
    local_frame(LocalFrameKind::Json, &body)
}

pub fn encode_local_video_frame(bytes: &[u8]) -> Result<Vec<u8>, LocalFrameError> {
    local_frame(LocalFrameKind::Video, bytes)
}

pub fn encode_local_view_video_frame(view: u8, bytes: &[u8]) -> Result<Vec<u8>, LocalFrameError> {
    let mut body = Vec::with_capacity(1 + bytes.len());
    body.push(view);
    body.extend_from_slice(bytes);
    local_frame(LocalFrameKind::ViewVideo, &body)
}

/// `ViewVideo` 본문 → (보조 화면 번호, 나머지). 번호가 0 이거나 본문이 비었으면 None.
pub fn split_local_view_video_body(body: &[u8]) -> Option<(u8, &[u8])> {
    let (&view, rest) = body.split_first()?;
    (view != 0).then_some((view, rest))
}

/// 머리 5바이트 → (종류, 이어서 읽을 본문 길이). 길이 필드는 종류 바이트를 포함한다.
pub fn parse_local_frame_prefix(prefix: [u8; LOCAL_FRAME_PREFIX_BYTES]) -> Result<(LocalFrameKind, usize), LocalFrameError> {
    let len = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
    if len == 0 {
        return Err(LocalFrameError::Empty);
    }
    let body_len = len - 1;
    if body_len > LOCAL_FRAME_BODY_MAX_BYTES {
        return Err(LocalFrameError::BodyTooLarge { len: body_len });
    }
    let kind = match prefix[4] {
        1 => LocalFrameKind::Json,
        2 => LocalFrameKind::Video,
        3 => LocalFrameKind::ViewVideo,
        other => return Err(LocalFrameError::UnknownKind(other)),
    };
    Ok((kind, body_len))
}

pub fn decode_local_json_body<T: DeserializeOwned>(body: &[u8]) -> Result<T, LocalFrameError> {
    serde_json::from_slice(body).map_err(|e| LocalFrameError::InvalidJson { line: e.line(), column: e.column() })
}

/// 첫 프레임. `app` = 앱 버전 — GUI 는 메인 패키지의 `CARGO_PKG_VERSION`, 두 원격 실행 파일은 빌드할 때 메인 패키지의
/// Cargo.toml 에서 읽은 같은 값(`remote/bins/build.rs` 의 `GPV_APP_VERSION`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum LocalHandshake {
    Version { app: String },
}

pub fn encode_local_version_frame(app: &str) -> Result<Vec<u8>, LocalFrameError> {
    encode_local_json_frame(&LocalHandshake::Version { app: app.to_string() })
}

/// 상대의 첫 프레임 본문이 `Version` 이고 내 버전과 같은가. 다르면 GUI 가 복사·재시작하거나 안내를 띄운다.
pub fn check_local_version(first_frame_body: &[u8], ours: &str) -> Result<(), LocalFrameError> {
    let LocalHandshake::Version { app: theirs } = decode_local_json_body(first_frame_body)?;
    if theirs != ours {
        return Err(LocalFrameError::VersionMismatch { theirs, ours: ours.to_string() });
    }
    Ok(())
}

/// 도우미 실행 파일에 이 인자 하나만 주면 "이 토큰으로 자식 모드를 띄워도 되는가"만 답하고 끝난다 — 종료 코드 0 = 된다,
/// `AGENT_EXIT_ELEVATED_TOKEN` = 승격된 토큰이라 안 된다(§7.5). 호스트 net 이 시작할 때 묻는다: net 은 OS API 를 부르지 않고
/// (unsafe 금지), 도우미는 net 의 자식이라 같은 토큰을 물려받는다 — 도우미의 답이 곧 net 자신의 답이다.
pub const AGENT_ELEVATED_TOKEN_CHECK_ARG: &str = "--elevated-token-check";
/// 도우미가 승격된 토큰으로 떠서 시작을 거부했다(자식 모드 · 위 검사 모드 공통).
pub const AGENT_EXIT_ELEVATED_TOKEN: i32 = 7;
/// 호스트 net 이 같은 이유로 시작을 거부했다 — GUI 가 종료 코드로 사유를 가른다.
pub const REMOTE_NET_EXIT_ELEVATED_TOKEN: i32 = 4;

/// Windows 의 권한 입력 중계(설계서 부록 D-6): 설치 훅이 등록하는 SYSTEM 예약 작업의 이름. 메인 크레이트가 등록하고 도우미가
/// `schtasks /Run` 으로 실행을 요청한다 — 두 쪽이 같은 이름을 읽어야 한다.
pub const REMOTE_INPUT_TASK_NAME: &str = "Gitpervisor Remote Input";
/// 그 작업의 동작 인자(이 인자 하나만): 세션 0 의 SYSTEM 런처가 기다리는 도우미를 찾아 그 세션에 중계를 띄운다.
pub const AGENT_INPUT_RELAY_LAUNCHER_ARG: &str = "--input-relay-launcher";
/// 런처가 띄우는 중계의 인자: `--input-relay <상속한 파이프 핸들의 10진수>`.
pub const AGENT_INPUT_RELAY_ARG: &str = "--input-relay";
/// 중계가 SAS(툴바 Ctrl+Alt+Del)를 낼 때 세션 0 에 SYSTEM 으로 잠깐 띄우는 자식의 인자(이 인자 하나만) — 사용자 세션의 SYSTEM 이 부른
/// `SendSAS` 는 조용히 무시된다(부록 D-7).
pub const AGENT_INPUT_RELAY_SAS_ARG: &str = "--input-relay-sas";

fn capture_box_width_default() -> u32 {
    VIEWER_MAX_WIDTH_DEFAULT
}

fn capture_box_height_default() -> u32 {
    VIEWER_MAX_HEIGHT_DEFAULT
}

fn capture_cursor_default() -> bool {
    true
}

fn capture_cursor_is_default(cursor: &bool) -> bool {
    *cursor
}

/// 호스트 net → 도우미. **이 열일곱뿐이다** — 잠금을 건너뛰게 하는 명령은 없다(§11.1). 잠그는 쪽(`LockDesktop` · `LockOnEnd { on: true }`)만
/// 있고, `LockOnEnd { on: false }` 는 뷰어가 켰던 토글을 되돌릴 뿐 무인 세션의 잠금(`unattended`)은 끄지 못한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum NetToAgentMessage {
    /// `label` 은 호스트가 붙인 기기 이름 — 도우미가 `peer_text::sanitize_peer_text` 를 한 번 더 건다.
    SessionStart { label: String, permission: RemotePermission, unattended: bool },
    /// `max_width`/`max_height` = 뷰어가 `Hello` 로 선언한 상자(net 이 절대 상한으로 자른 값). 도우미는 그것과 기본 상자 중
    /// 작은 쪽 안으로 줄인다 — 넘는 스트림은 뷰어 net 이 끊는다(§6.5). 없으면(이 필드 전의 net) 기본 상자다.
    CaptureStart {
        display_id: u32,
        rung: u8,
        #[serde(default = "capture_box_width_default")]
        max_width: u32,
        #[serde(default = "capture_box_height_default")]
        max_height: u32,
        /// 단 0 에서만 뜻이 있다 — 인코더 비트레이트 상한 두 배(직결 최고 상한, §6.7). false 면 이 필드 전과 JSON 이 같다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        boost: bool,
        /// 영상에 커서를 그리는가(원격 도입 설계서 §10-P) — false = 캡쳐 자식에 `--no-cursor`. 제어 세션의 뷰어가 "원격 모양"을 고른
        /// 때만 false 다. true 면 이 필드 전과 JSON 이 같다(없으면 그린다).
        #[serde(default = "capture_cursor_default", skip_serializing_if = "capture_cursor_is_default")]
        cursor: bool,
        /// 뷰어가 자체 화면 코덱을 풀 수 있고 [동영상 모드]가 아니다(또는 그 호스트에서 H.264 후보가 다 실패했다) — 첫 후보가 그 코덱이고, 못 띄우면 H.264 후보로 내려간다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_codec: bool,
        /// [동영상 모드]인데 뷰어가 자체 화면 코덱을 풀 수 있다 — H.264 후보가 먼저고, 다 실패하면 마지막으로 그 코덱을 띄운다. H.264 를 못 쓰는
        /// 호스트에서 토글 하나로 화면을 잃지 않게. `screen_codec` 과 함께 켜지 않는다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_codec_last: bool,
        /// 뷰어가 고른 [화면] 단계 — stc 후보에만 걸린다(`capture_args::capture_spec_with_screen_profile`). net 은 stc 를 먼저 청할 때만
        /// 글자 우선 밖의 단계를 싣는다(`host_capture_request`). 글자 우선이면 싣지 않는다 — 이 필드 전과 JSON 이 같다.
        #[serde(default, skip_serializing_if = "RemoteScreenProfile::is_text_first")]
        screen_profile: RemoteScreenProfile,
        /// 뷰어가 `Hello.screen_codecs` 에 동영상 프로필의 이름(`gpv_screen_codec::SCREEN_CODEC_VIDEO_NAME`)도 알렸다 — 그 실행을 낼지는
        /// 도우미가 [화면] 단계로 정한다(`capture_args::screen_codec_profile_for_step`). 주 화면 stc 를 먼저 청하는 실행에만 싣는다(`host_capture_request`).
        /// false 면 이 필드 전과 JSON 이 같다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_codec_video: bool,
        /// 뷰어가 큰 블록 프로필의 이름(`gpv_screen_codec::SCREEN_CODEC_LARGE_BLOCK_NAME`)도 알렸다 — `screen_codec_video` 와 같은 규칙이다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_codec_large_block: bool,
    },
    CaptureStop,
    /// 뷰어의 `ScreenRequest` · `ViewScreenRequest`(`wire`) — net 이 지금 실행의 것인지와 `SCREEN_FRAMES_IN_FLIGHT_MAX` 를 본 것.
    /// `view` 화면 캡쳐 자식의 stdin 으로 간다(0 = 주 화면, 0 이면 싣지 않는다).
    ScreenRequest {
        #[serde(default, skip_serializing_if = "crate::wire::remote_view_is_main")]
        view: u8,
        drawn: u32,
        up_to: u32,
        viewer_ms: u32,
    },
    /// `view` 화면의 다음 장을 초기화 장으로 — 화면이 멈춰 있어도 낸다.
    ScreenReset {
        #[serde(default, skip_serializing_if = "crate::wire::remote_view_is_main")]
        view: u8,
    },
    /// net 이 §7.6 검증을 끝낸 것. 도우미는 `wire::retain_injectable_input_events` 로 한 번 더 본다.
    Inject { events: Redacted<Vec<RemoteInputEvent>> },
    ReleaseAll,
    Unlock,
    SessionEnd { reason: RemoteSessionEndReason },
    /// 뷰어의 클립보드 텍스트(§7.7) — net 이 제어 세션 · 상한을 본 것. 도우미는 제어 세션 동안만 호스트 클립보드에 넣는다.
    ClipboardText { text: Redacted<String> },
    /// 데스크톱을 지금 잠근다(뷰어의 [잠그기], input-7) — net 이 제어 세션 · 3초 간격을 본 것.
    LockDesktop,
    /// 이 세션이 끝나면 잠근다(뷰어의 "끝나면 잠그기", session-6) — net 이 제어 세션을 본 것. `SessionEnd` 에 싣지 않고 바뀔 때마다 넘긴다:
    /// 도우미가 스스로 끝내는 세션(캡쳐 포기 · 종료 신호 · 패닉 · net 죽음)은 `SessionEnd` 를 받지 않는데 그때도 잠가야 한다.
    LockOnEnd { on: bool },
    /// 그 디스플레이(마지막으로 알린 목록의 번호)를 이 해상도로 바꾼다(원격 도입 설계서 §8-N) — net 이 제어 세션 · 3초 간격을 본 것.
    /// 도우미는 방금 다시 센 그 모니터의 모드 목록에 있을 때만 바꾸고, 바꾼 것은 세션 끝 정리에서 되돌린다.
    SetDisplayMode { display_id: u32, width: u32, height: u32 },
    /// 지금 잡지 않는 모니터마다 축소 화면 한 장(`DisplayThumbnail`)을 보낸다 — net 이 세션 · 3초 간격을 본 것.
    DisplayThumbnails,
    /// 보조 화면(`view` ≥ 1)을 그 모니터로 띄운다 — 주 화면의 캡쳐와 따로 돈다. 영상은 `ViewVideo` 프레임으로, 끝은 `ViewCaptureExited` 로 온다.
    /// 커서는 언제나 영상에 그린다. 같은 번호로 다시 보내면 돌던 것을 거두고 새로 띄운다.
    ViewCaptureStart {
        view: u8,
        display_id: u32,
        rung: u8,
        max_width: u32,
        max_height: u32,
        /// `CaptureStart.screen_codec` 과 같다 — 뷰어가 보조 화면에도 화면 코덱을 알렸을 때(`Hello.screen_codec_views`)만 true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_codec: bool,
        /// `CaptureStart.screen_codec_last` 와 같다(보조 화면도 화면 코덱을 알린 뷰어만).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_codec_last: bool,
        /// `CaptureStart.screen_profile` 과 같다 — 보조 화면도 주 화면의 단계를 따른다.
        #[serde(default, skip_serializing_if = "RemoteScreenProfile::is_text_first")]
        screen_profile: RemoteScreenProfile,
    },
    ViewCaptureStop { view: u8 },
    /// 이 뒤의 `Inject` 포인터 좌표는 그 보조 화면의 모니터 기준이다(0 = 주 화면). net 이 바뀔 때만 보낸다.
    InputView { view: u8 },
}

/// 도우미 → 호스트 net. 영상은 여기에 없다 — `LocalFrameKind::Video` 프레임으로 간다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum AgentToNetMessage {
    /// 세션 시작에 한 번, 그 뒤로는 모니터 구성이 바뀔 때마다(§11.3). `capture_display_id` = 잡던 디스플레이가 새 목록에서 갖는
    /// 번호(사라졌으면 도우미가 옮겨 간 주 모니터) — net 이 다음 `CaptureStart` 와 스트림 머리에 싣는다. 디스플레이 번호가 목록의
    /// 자리라 꽂고 뽑으면 바뀌기 때문이다. None = 아직 잡은 적이 없다(세션 시작).
    Displays {
        displays: Vec<RemoteDisplay>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capture_display_id: Option<u32>,
    },
    Notice(RemoteHostNotice),
    CaptureExited { code: Option<i32> },
    /// 세션 종료 정리가 끝났다. `reason` 은 도우미가 실제로 정리한 사유다 — net 의 `SessionEnd` 에 답한 것이면 그 사유 그대로,
    /// 청하지 않았는데 온 것이면 도우미가 스스로 끝낸 이유(캡쳐 포기 = `captureFailed` · 종료 신호 = `hostShutdown` ·
    /// 패닉 = `unknown`)라 net 이 추정하지 않는다.
    SessionEnded { locked: bool, reason: RemoteSessionEndReason },
    /// 제어 세션 동안 호스트의 클립보드 텍스트가 바뀌었다(§7.7). 도우미가 넣은 것이 되돌아온 것은 보내지 않는다.
    ClipboardText { text: Redacted<String> },
    /// 이 백엔드가 데스크톱을 잠글 수 있는가 — 세션 시작에 `Displays` 보다 먼저 한 번. net 이 `HelloAck.can_lock` 에 싣는다.
    LockSupport { can_lock: bool },
    /// `SetDisplayMode` 로 해상도를 바꿨다. `device` = 다음에 같은 모니터를 찾는 이름(Windows `\\.\DISPLAY1`) — net 이 복구 파일
    /// (`display_restore_file`)에 모니터마다 처음 `from` 만 적는다. 바꾸지 못했으면 이것 대신 `Notice { displayModeFailed }` 가 간다.
    DisplayModeChanged { display_id: u32, device: String, from: RemoteDisplayMode, to: RemoteDisplayMode },
    /// `DisplayThumbnails` 의 답 — 모니터 하나(마지막으로 알린 목록의 번호). `image` 가 없으면 잡지 못했다.
    DisplayThumbnail { display_id: u32, image: Option<RemoteDisplayThumbnail> },
    /// 보조 화면 캡쳐 자식 실행 하나가 끝났다(주 화면의 `CaptureExited` 와 같은 약속 — 그 실행의 `ViewVideo` 가 다 나간 뒤에 한 번).
    ViewCaptureExited { view: u8, code: Option<i32> },
    /// 보조 화면을 더 띄우지 않는다(후보가 다 실패 · 모니터 구성이 바뀜 · 그 모니터를 잡을 수 없음) — net 이 뷰어에 `ViewEnded` 로 넘긴다.
    ViewEnded { view: u8 },
}

/// GUI → 뷰어 net.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum GuiToViewerNetMessage {
    /// `host` 는 호스트 주소 문자열(`gpv-rh1:…`) — 뷰어 net 이 `decode_host_address` 로 풀며 URL 모양을 다시 검증한다.
    /// `viewer_key` 는 macOS 만: 키체인에서 읽은 키는 argv·환경변수가 아니라 여기로만 넘긴다(§4.2).
    Start {
        host: String,
        want: RemotePermission,
        max_width: u32,
        max_height: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewer_key: Option<Redacted<String>>,
        /// 로그온 화면 세션의 인계(`Bye { hostHandover }`) 뒤 다시 거는 접속 — 뷰어 net 이 다이얼을 짧게 끊어 다시 건다
        /// (`viewer_handover_dial_attempt_ms`). 일반 접속은 false.
        #[serde(default)]
        handover: bool,
        /// 창의 커서 선택이 "원격 모양"이다(§10-P) — 뷰어 net 이 제어를 청하는 접속에만 `Hello.hide_video_cursor` 로 싣는다.
        #[serde(default)]
        hide_video_cursor: bool,
        /// 창의 디코더(WASM)가 떴다 — 뷰어 net 이 `Hello.screen_codecs` 에 이 빌드의 코덱 이름을 싣는다.
        #[serde(default)]
        screen_codec: bool,
        /// 화면 코덱이 거듭 실패해 H.264 로 받는다(`Hello.video_mode` — 실패 안전망).
        #[serde(default)]
        h264_fallback: bool,
        /// 이 탭의 [화면] 단계(`Hello.screen_profile`).
        #[serde(default)]
        screen_profile: RemoteScreenProfile,
    },
    Pin { pin: Redacted<String> },
    Input { events: Redacted<Vec<RemoteInputEvent>> },
    /// 보조 화면 창의 입력 — 좌표는 그 창의 모니터 기준(`ViewerToHostMessage::ViewInput`).
    ViewInput { view: u8, events: Redacted<Vec<RemoteInputEvent>> },
    /// 모니터 하나를 새 창으로 본다(`ViewerToHostMessage::OpenView`).
    OpenView { view: u8, display_id: u32 },
    CloseView { view: u8 },
    ReleaseAll,
    Pause,
    Resume,
    SelectDisplay { display_id: u32 },
    /// 창이 마지막으로 **그린** 프레임과 그때의 디코드 대기 수(B-4 video-2) — 뷰어 net 의 `VideoAck` 재료. GUI 가 그린 것이 나아갈 때만,
    /// 250ms 에 한 번 보낸다.
    VideoDrawn { run_id: u32, ts_ms: u32, decode_queue: u32 },
    /// 같은 이름의 와이어 메시지(`wire::ViewerToHostMessage`) — `view` ≥ 1 이면 뷰어 net 이 `ViewScreenRequest` · `ViewScreenReset` 으로
    /// 보낸다. `view` 는 앱이 창 라벨로 정한다(창이 고르지 못한다). 0 이면 싣지 않는다.
    ScreenRequest {
        #[serde(default, skip_serializing_if = "crate::wire::remote_view_is_main")]
        view: u8,
        run_id: u32,
        drawn: u32,
        up_to: u32,
        viewer_ms: u32,
    },
    ScreenReset {
        #[serde(default, skip_serializing_if = "crate::wire::remote_view_is_main")]
        view: u8,
        run_id: u32,
    },
    /// [화면] 단계를 골랐거나 실패 안전망을 켜고 끈다 — 뷰어 net 이 `ViewerToHostMessage::VideoMode { on: h264_fallback, screen_profile }` 로 보낸다.
    ScreenProfile { profile: RemoteScreenProfile, h264_fallback: bool },
    Stop,
    /// 뷰어 창이 포커스를 가진 동안의 로컬 클립보드 텍스트(§7.7) — 보내는 탭 · 때는 GUI 가 정한다.
    ClipboardText { text: Redacted<String> },
    /// 호스트 파일 RPC 하나(DOCS/remote-file-transfer-design.md §7). 답은 `ViewerNetToGuiMessage::FileRpcReply` 로 같은 `id` 에 온다.
    FileRpc { id: u32, request: FileRpcOp },
    /// 원격 `remote_path` → 이 PC `local_path`. `local_path` 는 GUI 가 완성한 경로다 — 뷰어 net 은 호스트가 준 글자로 로컬 경로를
    /// 만들지 않는다(FT3). `local_path + ".gpv-part"` 에 받아 크기가 맞을 때만 rename 한다. `resume` 이 있으면 걷기가 본 원본의 크기 ·
    /// 수정 시각과 표식이 맞는 조각을 이어 받는다(DOCS/remote-file-transfer-design.md §12).
    FileDownload {
        transfer_id: u32,
        remote_path: String,
        local_path: String,
        overwrite: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume: Option<FileDownloadResume>,
    },
    /// 이 PC `local_path` → 원격 `remote_dir` 안의 `name`. `resume` = 호스트가 가진 조각 뒤부터 보낸다(§12).
    FileUpload { transfer_id: u32, local_path: String, remote_dir: String, name: String, overwrite: bool, resume: bool },
    /// 원격 `remote_dir` 안의 `names` 를 같은 폴더의 `zip_name` 으로 묶는다(호스트가 자기 디스크에서 만든다 — `FileStreamOpen::Zip`).
    /// 전송 하나로 센다: 진행 · 끝 · 취소가 받기 · 보내기와 같은 메시지로 오가고, 그 앞에 `FileZipStarted` 가 한 번 온다.
    FileZip { transfer_id: u32, remote_dir: String, names: Vec<String>, zip_name: String },
    FileTransferCancel { transfer_id: u32 },
    /// 원격 PC 를 지금 잠근다(`ViewerToHostMessage::LockHost`). 제어 세션이 아니면 뷰어 net 이 보내지 않는다.
    LockHost,
    /// "끝나면 잠그기" 토글(`ViewerToHostMessage::LockOnEnd`).
    LockOnEnd { on: bool },
    /// 그 모니터의 해상도를 바꾼다(`ViewerToHostMessage::SetDisplayMode`). 제어 세션이 아니면 뷰어 net 이 보내지 않는다.
    SetDisplayMode { display_id: u32, width: u32, height: u32 },
    /// 세션 도중 커서 선택을 바꿨다(`ViewerToHostMessage::VideoCursor`) — `on` = 영상에 커서를 그린다. 제어 세션이 아니면 뷰어 net 이 보내지 않는다.
    VideoCursor { on: bool },
    /// 모니터 고르기 카드의 축소 화면을 청한다(`ViewerToHostMessage::DisplayThumbnails`). 보기 전용 세션도 보낸다 — 이미 보는 화면이다.
    DisplayThumbnails,
}

/// 받기 이어받기의 기대값 — 걷기가 본 원본의 크기 · 수정 시각. 조각의 표식이 이것과 맞아야 잇고, 호스트의 응답 머리가 이것과 다르면
/// (걷은 뒤 원본이 바뀌었다) 조각을 버리고 실패한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDownloadResume {
    pub size: u64,
    pub mtime_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RemoteViewerLinkState {
    Connecting,
    PinRequired { attempts_left: u8 },
    AwaitingApproval,
    /// `HelloAck` 의 내용 그대로. `files` = 이 세션에서 파일 창을 쓸 수 있다(`HelloAck.files`) — 이 필드 전의 뷰어 net 은 싣지 않는다.
    Connected {
        /// 호스트의 `HelloAck.minor`(v0.29.0 이하 호스트는 0).
        minor: u16,
        /// 호스트의 앱 판(`HelloAck.app` 을 `remote_peer_app_version` 으로 거른 것) — 옛 호스트는 없다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        permission: RemotePermission,
        host_os: RemoteOs,
        displays: Vec<RemoteDisplay>,
        notices: Vec<RemoteHostNotice>,
        #[serde(default)]
        files: bool,
        /// `HelloAck.auto_approved` — 창이 망 단절 뒤 스스로 다시 접속할지의 근거(session-2).
        #[serde(default)]
        auto_approved: bool,
        /// `HelloAck.can_lock` — 툴바가 [잠그기] · "끝나면 잠그기"를 그린다.
        #[serde(default)]
        can_lock: bool,
    },
    Disconnected { reason: RemoteViewerDisconnectReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteViewerDisconnectReason {
    /// GUI 가 `Stop` 을 보냈다.
    Stopped,
    Denied { reason: RemoteDeniedReason },
    Bye { reason: RemoteSessionEndReason },
    /// 호스트가 메시지 없이 끊었다 — 이 기기가 호스트의 페어 목록에 없다(§5.1).
    UnknownToHost,
    /// 호스트의 릴레이가 이 기기를 받아 주지 않는다(allowlist — §11.1).
    RelayRefused,
    /// 해상도·프레임 상한 초과 등 호스트가 규약을 어겼다(§8.2).
    ProtocolViolation,
    ConnectionLost,
}

/// 뷰어 net → GUI. 영상 프레임은 여기에 없다 — `LocalFrameKind::Video` 프레임으로 간다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum ViewerNetToGuiMessage {
    State { state: RemoteViewerLinkState },
    Path { path: RemoteConnectionPath, rtt_ms: u32 },
    /// 뷰어가 Ping 으로 잰 링크 상태(`link_health`). 바뀔 때 + RTT 갱신은 2초마다. `rtt_ms` = 앱 수준 왕복(불안정이면 None).
    /// 호스트가 Pong 을 한 번도 안 보냈으면(옛 호스트) 오지 않는다. 표시일 뿐 세션을 끊지 않는다.
    LinkHealth { rtt_ms: Option<u32>, unstable: bool },
    VideoHeader(RemoteVideoStreamHeader),
    Notice(RemoteHostNotice),
    /// 세션 도중 바뀐 호스트의 디스플레이 목록과 잡던 디스플레이의 새 번호(`HostToViewerMessage::Displays` 그대로 — §11.3).
    Displays {
        displays: Vec<RemoteDisplay>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capture_display_id: Option<u32>,
    },
    /// 호스트의 클립보드 텍스트(`HostToViewerMessage::ClipboardText` 그대로, §7.7). GUI 의 Rust 가 받아 로컬 클립보드에 넣는다 —
    /// 뷰어 창으로는 넘기지 않는다.
    ClipboardText { text: Redacted<String> },
    /// 호스트가 세션 도중 보기 전용으로 낮췄다(`HostToViewerMessage::PermissionChanged` — 뷰어 net 은 낮추는 것만 넘긴다). 뷰어 net 은
    /// 이것을 보내기 전에 입력 · 클립보드 · 파일 요청을 이미 막았다.
    PermissionChanged { permission: RemotePermission },
    /// 호스트 커서 모양(`HostToViewerMessage::CursorShape` 그대로). `image` 는 뷰어 net 이 크기 · 핫스팟 · 길이 · base64 를 검사한 뒤다 —
    /// 틀린 것은 여기까지 오지 않는다. 제어 세션에서만 온다.
    CursorShape {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<RemoteCursorImage>,
        /// 원격 커서가 숨었다(`HostToViewerMessage::CursorShape.hidden`) — 이때 `image` 는 없다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hidden: bool,
    },
    /// `GuiToViewerNetMessage::FileRpc` 의 답. 호스트가 준 문구(`err.message`)와 이름은 뷰어 net 이 상한으로 거른 뒤다.
    FileRpcReply { id: u32, reply: FileRpcReply },
    /// 전송 하나당 초당 10건 이하.
    FileTransferProgress { transfer_id: u32, bytes_done: u64 },
    /// `FileZip` 의 호스트가 원본을 다 걸었다 — 묶을 바이트의 합. 이 뒤의 `FileTransferProgress.bytes_done` 은 이 값을 넘지 않는다.
    FileZipStarted { transfer_id: u32, total_bytes: u64 },
    /// 전송 하나의 끝 — 시작한 전송에는 이것이 꼭 한 번 온다(세션이 먼저 끊기면 `State { disconnected }` 가 대신한다).
    FileTransferEnded { transfer_id: u32, result: FileTransferResult },
    /// 모니터 하나의 축소 화면(`HostToViewerMessage::DisplayThumbnail` 그대로). `image` 는 뷰어 net 이 크기 · 길이 · base64 를 검사한 뒤다.
    DisplayThumbnail {
        display_id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<RemoteDisplayThumbnail>,
    },
    /// 보조 화면이 끝났다(`HostToViewerMessage::ViewEnded` 그대로) — 그 창은 영상을 더 받지 않는다.
    ViewEnded { view: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FileTransferResult {
    Ok,
    Err(FileWireError),
    Cancelled,
}

/// 로그온 화면 서비스 → 그 서비스가 띄운 net(`--logon-mode`, remote-logon-screen §4.1 ①). 같은 stdio 에 GUI ↔ net 계약
/// (`GuiToHostNetMessage` — 서비스가 GUI 로 선다)이 섞여 흐르므로 type 이름이 그쪽과 겹치지 않게 `Logon` 을 붙였다. 판 확인은 다른 로컬
/// 연결처럼 첫 프레임 `Version` 이 한다 — 서비스와 net 은 같은 exe 묶음이라 판이 다르면 띄운 net 을 쓰지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum LogonServiceToNetMessage {
    /// `Version` 바로 뒤에 한 번. net 은 이것을 메모리에만 두고 디스크에 아무것도 쓰지 않는다. `peers` = 사본의 대상 기기를 서비스가
    /// `auto_approve` · `allow_control` 을 켜서 담은 것 — 지금의 승인 경로가 그대로 `AutoGranted` 를 낸다(remote-logon-screen §4.1 4).
    /// `host_secret_key` = 사용자 `host.key` 와 같은 표기(비밀키 32바이트의 base64url) — 같은 호스트 주소로 받는다.
    LogonBootstrap { host_secret_key: Redacted<String>, relay_urls: Vec<String>, peers: Vec<HostPeerRecord> },
    /// `LogonNetToServiceMessage::LogonLaunchAgent` 의 답. `pipe` = net 이 열 두 파이프의 바탕 이름([`logon_agent_pipe_names`]). None = 파이프를 만들지 못했거나 도우미 기동
    /// 제한(remote-logon-screen §4.2)에 걸렸다. 콘솔이 끝나는 중 · 전환 중이면 답이 [`LOGON_AGENT_HOLD_MAX_MS`] 까지 늦는다.
    LogonAgentPipe {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pipe: Option<String>,
    },
    /// 진행 중 세션에 이 사유의 `Bye` 를 보내고 받기를 멈춘 뒤 끝난다 — 인계(`hostHandover`) · 콘솔 사용자 바뀜 · 시스템 종료(`hostShutdown`).
    LogonStopReceiving { reason: RemoteSessionEndReason },
    /// 서비스가 주인 확인 이벤트를 켰다(remote-logon-screen §4.2) — 지금 세션이 사용자 데스크톱에 닿았다. 이 신호가 없는 채 15분이면
    /// net 이 세션을 끝낸다(§4.6 로그온 화면 상한). 이벤트는 서비스 → 도우미로 net 을 거치지 않으므로 net 은 이것으로만 안다.
    LogonUserDesktopReached,
}

/// 로그온 화면 net → 서비스. GUI ↔ net 계약(`HostNetToGuiMessage`)과 같은 stdout 에 섞여 흐른다 — 그쪽 독자는 이 type 을
/// `Unknown` 으로 읽고 건너뛴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum LogonNetToServiceMessage {
    /// 세션마다 도우미를 청한다 — net 은 OS API 를 부르지 못해(unsafe 금지) DACL 을 붙인 파이프를 만들 수 없으므로 서비스가 서버다
    /// (remote-logon-screen §4.1 ②). `number` = 이 net 실행 안에서 늘어나는 번호. 답은 `LogonAgentPipe` 로 같은 번호에 온다.
    LogonLaunchAgent { number: u32 },
    /// 로그온 모드의 net 은 `audit.log` 를 쓰지 않는다 — 서비스가 받아 자기 저장소의 `audit.log` 에 쓴다(remote-logon-screen §3.4).
    LogonAuditLine { entry: RemoteAuditEntry },
}

/// 로그온 화면 서비스의 SCM 이름(remote-logon-screen §5.1) — 승격 단계가 이 이름으로 등록하고, GUI 가 임대 파이프 서버 PID 를 이 서비스의
/// PID 와 대조한다(§4.4).
pub const LOGON_SERVICE_NAME: &str = "GitpervisorRemoteLogon";
/// 도우미 exe 를 서비스 본체로 띄우는 인자(이 인자 하나만). 등록하는 쪽(메인 exe 의 승격 단계)과 도우미가 같은 값을 읽는다.
pub const AGENT_LOGON_SERVICE_ARG: &str = "--logon-service";
/// 서비스가 콘솔 세션에 SYSTEM 으로 띄우는 도우미의 인자: `--logon-child --owner-confirmed-event <핸들> --handed-over-event <핸들>
/// --sas-request-event <핸들>`. stdin · stdout = 서비스가 만든 두 도우미 파이프([`logon_agent_pipe_names`])의 서버 쪽 핸들(net 이 클라이언트).
/// 세 이벤트는 서비스가 만든 수동 리셋 이벤트의 상속 핸들(10진수) — 주인 확인(§4.2) · 인계됨(§4.5 잠금 규칙)은 서비스 → 도우미, SAS 청함은
/// 도우미 → 서비스(툴바 [Ctrl+Alt+Del] — 도우미는 잡 안이라 세션 0 자식을 띄우지 못해 서비스가 `SendSAS` 를 부른다). 셋 다 net 을 거치지 않는다.
pub const AGENT_LOGON_CHILD_ARG: &str = "--logon-child";
pub const AGENT_LOGON_CHILD_OWNER_CONFIRMED_EVENT_ARG: &str = "--owner-confirmed-event";
pub const AGENT_LOGON_CHILD_HANDED_OVER_EVENT_ARG: &str = "--handed-over-event";
pub const AGENT_LOGON_CHILD_SAS_REQUEST_EVENT_ARG: &str = "--sas-request-event";

/// 도우미 파이프는 방향마다 하나다(remote-logon-screen §4.1 ②) — 동기 핸들 하나를 도우미 stdin · stdout 으로 같이 쓰면 파일 객체 잠금이
/// 읽기 대기 중의 쓰기를 멈춘다. `LogonAgentPipe.pipe` 는 바탕 이름이고, 서비스(서버)와 net(클라이언트)이 이것으로 같은 두 이름을 만든다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonAgentPipeNames {
    /// net → 도우미 stdin.
    pub to_agent: String,
    /// 도우미 stdout → net.
    pub from_agent: String,
}

pub fn logon_agent_pipe_names(base: &str) -> LogonAgentPipeNames {
    LogonAgentPipeNames { to_agent: format!("{base}-to-agent"), from_agent: format!("{base}-from-agent") }
}
/// 임대 파이프(§4.4) — 서비스가 서버, 주인 사용자의 GUI 가 클라이언트. 연결이 곧 임대다. 첫 프레임은 다른 로컬 연결처럼 양쪽의 `Version`.
pub const LOGON_LEASE_PIPE_NAME: &str = r"\\.\pipe\gitpervisor-remote-logon";

/// GUI → 서비스(임대 파이프). 올리는 변경은 형식에 없다 — 사본의 기기는 승격 단계에서만 늘어난다(§3.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum LogonLeaseRequest {
    /// 받기를 넘겨 달라. 실린 스냅숏으로 서비스는 사본을 줄이기만 한다(§3.3 2). `relay_urls_hash` = [`logon_relay_urls_hash`].
    /// `endpoint_id` 가 없으면(빈 값도) GUI 가 아직 자기 키를 모른다 — 서비스는 키 대조를 건너뛴다. GUI 재시작 직후 빈 값을 "키가 바뀜"으로
    /// 읽어 사본을 지웠다(0.95.7 VM 실기).
    Acquire {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint_id: Option<String>,
        logon_peers: Vec<String>,
        relay_urls_hash: String,
    },
    Status,
    RevokePeer { viewer_id: String },
    Disable,
    /// 이 GUI 의 Windows 세션이 끝나는 중이다(로그오프 · 시스템 종료) — 임대를 놓기 직전에 보낸다. 서비스는 그 세션이 콘솔인 동안 새 뷰어
    /// 세션의 도우미를 띄우지 않고 새 콘솔이 설 때까지 접속을 쥔다(remote-logon-screen §4.3 끝나는 콘솔). 어느 세션인지는 싣지 않는다 —
    /// 서비스가 파이프 클라이언트의 세션 번호를 직접 읽는다. 받기를 줄이는 쪽으로만 쓰인다.
    SessionEnding,
}

/// 끝나는 콘솔에서 서비스가 도우미 기동을 미루는 상한(`LogonLeaseRequest::SessionEnding` 을 받은 때부터). 지나면 그 콘솔에 그대로 띄운다 —
/// 로그오프가 취소됐으면 세션이 살아 있고, 정말 끝나는 중이면 지금까지의 길(도우미가 걷힌 뒤 `hostHandover`)로 떨어진다. 잰 것은
/// 로그오프 → 새 로그온 화면 세션 7.4 ~ 12.7초(VM, 종료가 느린 앱 다섯 — remote-logon-screen 부록 D-9 0.96.5 · 0.96.6)다. net 의 답 대기
/// (`LOGON_AGENT_PIPE_REPLY_TIMEOUT_MS`)가 이 값을 넘게 잡는다.
pub const LOGON_AGENT_HOLD_MAX_MS: u64 = 60_000;

/// 서비스 → GUI(임대 파이프).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum LogonLeaseReply {
    /// 서비스가 받기를 멈췄다 — 이제 사용자 net 을 띄워도 된다. 두 잠금 값은 인계일 때만 참 · 값이 있다(§4.5 (1) 7 · 8).
    Granted {
        lock_on_session_end: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lock_if_no_session_within_ms: Option<u64>,
    },
    /// 사본의 지금 모양(§3.3 어긋남 표시). 사본이 없거나 검사에 걸렸으면 `endpoint_id` · `relay_urls_hash` 가 없다.
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relay_urls_hash: Option<String>,
        logon_peers: Vec<String>,
        app_version: String,
        receiving: bool,
    },
    /// `RevokePeer` · `Disable` 을 사본에 적용했다 · `SessionEnding` 을 적었다.
    Applied,
}

/// 릴레이 URL 목록의 대조값(§3.3 2) — GUI 와 서비스가 같은 함수로 만든다. 순서 · 앞뒤 공백 차이는 같은 목록으로 본다. 암호 해시가
/// 아니다: 어긋나면 서비스가 받지 않을 뿐이라(늘리는 길이 아니다) 충돌을 노릴 이유가 없다 — core 에 해시 크레이트를 들이지 않는다.
pub fn logon_relay_urls_hash(relay_urls: &[String]) -> String {
    let mut urls: Vec<&str> = relay_urls.iter().map(|url| url.trim()).collect();
    urls.sort_unstable();
    urls.dedup();
    // FNV-1a 64
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in urls.join("\n").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_frames_round_trip_and_start_with_a_matching_version() {
        let frame = encode_local_version_frame("0.17.0").unwrap();
        let (kind, body_len) = parse_local_frame_prefix([frame[0], frame[1], frame[2], frame[3], frame[4]]).unwrap();
        assert_eq!((kind, body_len), (LocalFrameKind::Json, frame.len() - LOCAL_FRAME_PREFIX_BYTES));
        assert_eq!(&frame[5..], br#"{"type":"Version","app":"0.17.0"}"#);
        assert_eq!(check_local_version(&frame[5..], "0.17.0"), Ok(()));
        assert_eq!(check_local_version(&frame[5..], "0.18.0"), Err(LocalFrameError::VersionMismatch { theirs: "0.17.0".into(), ours: "0.18.0".into() }));
        // 첫 프레임이 Version 이 아니면 받지 않는다
        assert!(matches!(check_local_version(br#"{"type":"CaptureStop"}"#, "0.17.0"), Err(LocalFrameError::InvalidJson { .. })));

        let video = encode_local_video_frame(&[9, 8, 7]).unwrap();
        assert_eq!(video, [4, 0, 0, 0, 2, 9, 8, 7]);
        assert_eq!(parse_local_frame_prefix([4, 0, 0, 0, 2]), Ok((LocalFrameKind::Video, 3)));
        assert_eq!(parse_local_frame_prefix([4, 0, 0, 0, 9]), Err(LocalFrameError::UnknownKind(9)));
        assert_eq!(parse_local_frame_prefix([0, 0, 0, 0, 1]), Err(LocalFrameError::Empty));
        let over = (LOCAL_FRAME_BODY_MAX_BYTES as u32 + 2).to_le_bytes();
        assert_eq!(parse_local_frame_prefix([over[0], over[1], over[2], over[3], 2]), Err(LocalFrameError::BodyTooLarge { len: LOCAL_FRAME_BODY_MAX_BYTES + 1 }));
    }

    #[test]
    fn link_messages_keep_their_json_shape() {
        let start = NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false };
        let frame = encode_local_json_frame(&start).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"SessionStart","label":"desk","permission":"control","unattended":false}"#);
        assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(start));

        let capture = NetToAgentMessage::CaptureStart { display_id: 1, rung: 2, max_width: 2560, max_height: 1440, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false };
        let frame = encode_local_json_frame(&capture).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"CaptureStart","displayId":1,"rung":2,"maxWidth":2560,"maxHeight":1440}"#);
        assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(capture));
        // 상자를 싣기 전의 net 이 보낸 모양은 기본 상자로 읽는다(boost 도 없으면 false, cursor 가 없으면 그린다)
        assert_eq!(
            decode_local_json_body::<NetToAgentMessage>(br#"{"type":"CaptureStart","displayId":0,"rung":1}"#),
            Ok(NetToAgentMessage::CaptureStart { display_id: 0, rung: 1, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false })
        );
        let boosted = NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1920, max_height: 1080, boost: true, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false };
        let frame = encode_local_json_frame(&boosted).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"CaptureStart","displayId":0,"rung":0,"maxWidth":1920,"maxHeight":1080,"boost":true}"#);
        assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(boosted));
        // 영상에 커서를 그리지 않는 실행(§10-P)만 싣는다
        let no_cursor = NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1920, max_height: 1080, boost: false, cursor: false, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false };
        let frame = encode_local_json_frame(&no_cursor).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"CaptureStart","displayId":0,"rung":0,"maxWidth":1920,"maxHeight":1080,"cursor":false}"#);
        assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(no_cursor));
        // 화면 코덱은 켜진 실행만 싣는다 — 도우미 쪽 요청 · 초기화는 실행 번호 없이 간다(net 이 지금 실행의 것만 넘긴다)
        let screen_messages = [
            (
                NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1920, max_height: 1080, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false },
                &br#"{"type":"CaptureStart","displayId":0,"rung":0,"maxWidth":1920,"maxHeight":1080,"screenCodec":true}"#[..],
            ),
            (
                NetToAgentMessage::CaptureStart { display_id: 0, rung: 1, max_width: 1920, max_height: 1080, boost: false, cursor: true, screen_codec: false, screen_codec_last: true, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false },
                &br#"{"type":"CaptureStart","displayId":0,"rung":1,"maxWidth":1920,"maxHeight":1080,"screenCodecLast":true}"#[..],
            ),
            // [화면] 단계는 글자 우선이 아닐 때만 싣는다 — 글자 우선은 이 필드 전과 JSON 이 같다(위)
            (
                NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1920, max_height: 1080, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::SlowLink, screen_codec_video: false, screen_codec_large_block: false },
                &br#"{"type":"CaptureStart","displayId":0,"rung":0,"maxWidth":1920,"maxHeight":1080,"screenCodec":true,"screenProfile":"slowLink"}"#[..],
            ),
            // stc2 를 아는 뷰어 — 켜진 때만 싣는다
            (
                NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1920, max_height: 1080, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::VideoSharp, screen_codec_video: true, screen_codec_large_block: false },
                &br#"{"type":"CaptureStart","displayId":0,"rung":0,"maxWidth":1920,"maxHeight":1080,"screenCodec":true,"screenProfile":"videoSharp","screenCodecVideo":true}"#[..],
            ),
            // stc3 도 아는 뷰어
            (
                NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1920, max_height: 1080, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::SlowLink, screen_codec_video: true, screen_codec_large_block: true },
                &br#"{"type":"CaptureStart","displayId":0,"rung":0,"maxWidth":1920,"maxHeight":1080,"screenCodec":true,"screenProfile":"slowLink","screenCodecVideo":true,"screenCodecLargeBlock":true}"#[..],
            ),
            (NetToAgentMessage::ScreenRequest { view: 0, drawn: 4, up_to: 7, viewer_ms: 12 }, br#"{"type":"ScreenRequest","drawn":4,"upTo":7,"viewerMs":12}"#),
            (NetToAgentMessage::ScreenReset { view: 0 }, br#"{"type":"ScreenReset"}"#),
        ];
        for (message, expected) in screen_messages {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(&frame[5..], expected);
            assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(message));
        }

        let inject: NetToAgentMessage = decode_local_json_body(br#"{"type":"Inject","events":[{"t":"key","code":"KeyP","down":true}]}"#).unwrap();
        assert!(!format!("{inject:?}").contains("KeyP"));
        let gui_start =
            GuiToViewerNetMessage::Start { host: "gpv-rh1:AA".into(), want: RemotePermission::View, max_width: 3840, max_height: 2160, viewer_key: Some(Redacted::new("secret-key".into())), handover: false, hide_video_cursor: false, screen_codec: false, h264_fallback: false, screen_profile: RemoteScreenProfile::TextFirst };
        assert!(!format!("{gui_start:?}").contains("secret-key"));
        // 이 필드 전의 앱이 보낸 Start 는 일반 접속이고 영상의 커서를 그대로 둔다
        let old_start: GuiToViewerNetMessage = decode_local_json_body(br#"{"type":"Start","host":"gpv-rh1:AA","want":"view","maxWidth":1,"maxHeight":1}"#).unwrap();
        assert!(matches!(old_start, GuiToViewerNetMessage::Start { handover: false, hide_video_cursor: false, .. }));
        // `src-tauri/src/remote_viewer_link.rs` 가 이 모양으로 보낸다
        let hiding: GuiToViewerNetMessage = decode_local_json_body(br#"{"type":"Start","host":"gpv-rh1:AA","want":"control","maxWidth":1,"maxHeight":1,"hideVideoCursor":true}"#).unwrap();
        assert!(matches!(hiding, GuiToViewerNetMessage::Start { hide_video_cursor: true, .. }));
        let toggled = GuiToViewerNetMessage::VideoCursor { on: true };
        let frame = encode_local_json_frame(&toggled).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"VideoCursor","on":true}"#);
        assert_eq!(decode_local_json_body::<GuiToViewerNetMessage>(&frame[5..]), Ok(toggled));
        // `src-tauri/src/remote_viewer_link.rs` 가 화면 코덱 · 안전망 · [화면] 단계를 이 모양으로 보낸다
        let screen_start: GuiToViewerNetMessage =
            decode_local_json_body(br#"{"type":"Start","host":"gpv-rh1:AA","want":"view","maxWidth":1,"maxHeight":1,"screenCodec":true,"h264Fallback":true,"screenProfile":"videoSmooth"}"#).unwrap();
        assert!(matches!(screen_start, GuiToViewerNetMessage::Start { screen_codec: true, h264_fallback: true, screen_profile: RemoteScreenProfile::VideoSmooth, .. }));
        assert!(matches!(old_start, GuiToViewerNetMessage::Start { screen_codec: false, h264_fallback: false, screen_profile: RemoteScreenProfile::TextFirst, .. }));
        for (message, expected) in [
            (GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 8 }, &br#"{"type":"ScreenRequest","runId":2,"drawn":1,"upTo":3,"viewerMs":8}"#[..]),
            (GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 2 }, br#"{"type":"ScreenReset","runId":2}"#),
            (GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::VideoSharp, h264_fallback: false }, br#"{"type":"ScreenProfile","profile":"videoSharp","h264Fallback":false}"#),
            (GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: true }, br#"{"type":"ScreenProfile","profile":"textFirst","h264Fallback":true}"#),
        ] {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(&frame[5..], expected);
            assert_eq!(decode_local_json_body::<GuiToViewerNetMessage>(&frame[5..]), Ok(message));
        }

        let state = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Denied { reason: RemoteDeniedReason::NoUi } } };
        let json = String::from_utf8(encode_local_json_frame(&state).unwrap()[5..].to_vec()).unwrap();
        assert_eq!(json, r#"{"type":"State","state":{"phase":"disconnected","reason":{"kind":"denied","reason":"noUi"}}}"#);
        let pin_required = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::PinRequired { attempts_left: 4 } };
        let json = String::from_utf8(encode_local_json_frame(&pin_required).unwrap()[5..].to_vec()).unwrap();
        assert_eq!(json, r#"{"type":"State","state":{"phase":"pinRequired","attemptsLeft":4}}"#);
        assert_eq!(decode_local_json_body::<ViewerNetToGuiMessage>(json.as_bytes()), Ok(pin_required));
        let moved = AgentToNetMessage::Displays { displays: vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true, modes: Vec::new() }], capture_display_id: Some(0) };
        let frame = encode_local_json_frame(&moved).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"Displays","displays":[{"id":0,"width":1920,"height":1080,"primary":true}],"captureDisplayId":0}"#);
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&frame[5..]), Ok(moved));
        // 세션 시작의 목록(과 이 필드 전의 도우미)은 번호 없이 온다
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(br#"{"type":"Displays","displays":[]}"#), Ok(AgentToNetMessage::Displays { displays: vec![], capture_display_id: None }));
        let to_agent = NetToAgentMessage::ClipboardText { text: Redacted::new("pasted".into()) };
        let frame = encode_local_json_frame(&to_agent).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"ClipboardText","text":"pasted"}"#);
        assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(to_agent.clone()));
        assert!(!format!("{to_agent:?}").contains("pasted"));
        let from_agent = AgentToNetMessage::ClipboardText { text: Redacted::new("copied".into()) };
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&encode_local_json_frame(&from_agent).unwrap()[5..]), Ok(from_agent));
        let from_gui = GuiToViewerNetMessage::ClipboardText { text: Redacted::new("local".into()) };
        assert_eq!(decode_local_json_body::<GuiToViewerNetMessage>(&encode_local_json_frame(&from_gui).unwrap()[5..]), Ok(from_gui));
        let to_gui = ViewerNetToGuiMessage::ClipboardText { text: Redacted::new("remote".into()) };
        assert!(!format!("{to_gui:?}").contains("remote"));
        assert_eq!(decode_local_json_body::<ViewerNetToGuiMessage>(&encode_local_json_frame(&to_gui).unwrap()[5..]), Ok(to_gui));
        let exited = AgentToNetMessage::CaptureExited { code: None };
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&encode_local_json_frame(&exited).unwrap()[5..]), Ok(exited));
        let connected = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { minor: 0, app: None, permission: RemotePermission::Control, host_os: RemoteOs::Linux, displays: vec![], notices: vec![], files: true, auto_approved: true, can_lock: true } };
        let json = String::from_utf8(encode_local_json_frame(&connected).unwrap()[5..].to_vec()).unwrap();
        assert_eq!(json, r#"{"type":"State","state":{"phase":"connected","minor":0,"permission":"control","hostOs":"linux","displays":[],"notices":[],"files":true,"autoApproved":true,"canLock":true}}"#);
        // 파일 · 바로 접속 필드 전의 뷰어 net
        assert!(matches!(
            decode_local_json_body::<ViewerNetToGuiMessage>(br#"{"type":"State","state":{"phase":"connected","minor":0,"permission":"control","hostOs":"linux","displays":[],"notices":[]}}"#),
            Ok(ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { files: false, auto_approved: false, can_lock: false, .. } })
        ));
        let ended = AgentToNetMessage::SessionEnded { locked: true, reason: RemoteSessionEndReason::CaptureFailed };
        let frame = encode_local_json_frame(&ended).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"SessionEnded","locked":true,"reason":"captureFailed"}"#);
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&frame[5..]), Ok(ended));
    }

    #[test]
    fn lock_link_messages_keep_their_json_shape() {
        let to_agent: [(NetToAgentMessage, &str); 3] = [
            (NetToAgentMessage::LockDesktop, r#"{"type":"LockDesktop"}"#),
            (NetToAgentMessage::LockOnEnd { on: true }, r#"{"type":"LockOnEnd","on":true}"#),
            (NetToAgentMessage::LockOnEnd { on: false }, r#"{"type":"LockOnEnd","on":false}"#),
        ];
        for (message, expected) in to_agent {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(message));
        }
        let support = AgentToNetMessage::LockSupport { can_lock: true };
        let frame = encode_local_json_frame(&support).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"LockSupport","canLock":true}"#);
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&frame[5..]), Ok(support));
        // `src/lib/ipc.ts` 가 이 모양으로 보낸다
        let from_gui: [(GuiToViewerNetMessage, &str); 2] = [(GuiToViewerNetMessage::LockHost, r#"{"type":"LockHost"}"#), (GuiToViewerNetMessage::LockOnEnd { on: true }, r#"{"type":"LockOnEnd","on":true}"#)];
        for (message, expected) in from_gui {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<GuiToViewerNetMessage>(&frame[5..]), Ok(message));
        }
    }

    #[test]
    fn display_mode_link_messages_keep_their_json_shape() {
        let to_agent = NetToAgentMessage::SetDisplayMode { display_id: 1, width: 1600, height: 900 };
        let frame = encode_local_json_frame(&to_agent).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"SetDisplayMode","displayId":1,"width":1600,"height":900}"#);
        assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(to_agent));
        let changed = AgentToNetMessage::DisplayModeChanged {
            display_id: 1,
            device: r"\\.\DISPLAY1".into(),
            from: RemoteDisplayMode { width: 1024, height: 768 },
            to: RemoteDisplayMode { width: 1600, height: 900 },
        };
        let frame = encode_local_json_frame(&changed).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"DisplayModeChanged","displayId":1,"device":"\\\\.\\DISPLAY1","from":{"width":1024,"height":768},"to":{"width":1600,"height":900}}"#);
        assert_eq!(decode_local_json_body::<AgentToNetMessage>(&frame[5..]), Ok(changed));
        // `src/lib/ipc.ts` 가 이 모양으로 보낸다
        let from_gui = GuiToViewerNetMessage::SetDisplayMode { display_id: 0, width: 1280, height: 720 };
        let frame = encode_local_json_frame(&from_gui).unwrap();
        assert_eq!(&frame[5..], br#"{"type":"SetDisplayMode","displayId":0,"width":1280,"height":720}"#);
        assert_eq!(decode_local_json_body::<GuiToViewerNetMessage>(&frame[5..]), Ok(from_gui));
    }

    #[test]
    fn link_health_keeps_its_json_shape() {
        // `src/lib/ipc.ts` 의 ViewerNetToGuiMessage 가 이 모양을 읽는다
        let shapes = [
            (ViewerNetToGuiMessage::LinkHealth { rtt_ms: Some(42), unstable: false }, r#"{"type":"LinkHealth","rttMs":42,"unstable":false}"#),
            (ViewerNetToGuiMessage::LinkHealth { rtt_ms: None, unstable: true }, r#"{"type":"LinkHealth","rttMs":null,"unstable":true}"#),
        ];
        for (message, expected) in shapes {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<ViewerNetToGuiMessage>(&frame[5..]), Ok(message));
        }
    }

    #[test]
    fn cursor_shape_keeps_its_json_shape() {
        // `src/lib/ipc.ts` 의 ViewerNetToGuiMessage 가 이 모양을 읽는다
        let image = RemoteCursorImage::from_rgba(1, 1, 0, 0, &[0, 0, 0, 255]).unwrap();
        let shapes = [
            (ViewerNetToGuiMessage::CursorShape { id: 3, image: Some(image), hidden: false }, r#"{"type":"CursorShape","id":3,"image":{"w":1,"h":1,"hotX":0,"hotY":0,"rgba":"AAAA/w=="}}"#),
            (ViewerNetToGuiMessage::CursorShape { id: u32::MAX, image: None, hidden: false }, r#"{"type":"CursorShape","id":4294967295}"#),
            (ViewerNetToGuiMessage::CursorShape { id: 5, image: None, hidden: true }, r#"{"type":"CursorShape","id":5,"hidden":true}"#),
        ];
        for (message, expected) in shapes {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<ViewerNetToGuiMessage>(&frame[5..]), Ok(message));
        }
    }

    #[test]
    fn file_link_messages_keep_their_json_shape() {
        use crate::file_wire::{FileRpcOk, FileWireErrorCode};
        let shapes: [(GuiToViewerNetMessage, &str); 6] = [
            (GuiToViewerNetMessage::FileRpc { id: 3, request: FileRpcOp::Stat { path: "/a".into() } }, r#"{"type":"FileRpc","id":3,"request":{"op":"stat","path":"/a"}}"#),
            (
                GuiToViewerNetMessage::FileDownload { transfer_id: 1, remote_path: "/r".into(), local_path: r"C:\l".into(), overwrite: false, resume: None },
                r#"{"type":"FileDownload","transferId":1,"remotePath":"/r","localPath":"C:\\l","overwrite":false}"#,
            ),
            (
                GuiToViewerNetMessage::FileDownload {
                    transfer_id: 1,
                    remote_path: "/r".into(),
                    local_path: "/l".into(),
                    overwrite: true,
                    resume: Some(FileDownloadResume { size: 9, mtime_ms: 1_700_000_000_000 }),
                },
                r#"{"type":"FileDownload","transferId":1,"remotePath":"/r","localPath":"/l","overwrite":true,"resume":{"size":9,"mtimeMs":1700000000000}}"#,
            ),
            (
                GuiToViewerNetMessage::FileUpload { transfer_id: 2, local_path: "/l".into(), remote_dir: r"C:\d".into(), name: "n".into(), overwrite: true, resume: true },
                r#"{"type":"FileUpload","transferId":2,"localPath":"/l","remoteDir":"C:\\d","name":"n","overwrite":true,"resume":true}"#,
            ),
            (
                GuiToViewerNetMessage::FileZip { transfer_id: 4, remote_dir: "/d".into(), names: vec!["a".into(), "b".into()], zip_name: "a.zip".into() },
                r#"{"type":"FileZip","transferId":4,"remoteDir":"/d","names":["a","b"],"zipName":"a.zip"}"#,
            ),
            (GuiToViewerNetMessage::FileTransferCancel { transfer_id: 2 }, r#"{"type":"FileTransferCancel","transferId":2}"#),
        ];
        for (message, expected) in shapes {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<GuiToViewerNetMessage>(&frame[5..]), Ok(message));
        }
        let shapes: [(ViewerNetToGuiMessage, &str); 6] = [
            (ViewerNetToGuiMessage::FileRpcReply { id: 3, reply: FileRpcReply::Ok(FileRpcOk::Done {}) }, r#"{"type":"FileRpcReply","id":3,"reply":{"ok":{}}}"#),
            (ViewerNetToGuiMessage::FileZipStarted { transfer_id: 4, total_bytes: 9 }, r#"{"type":"FileZipStarted","transferId":4,"totalBytes":9}"#),
            (ViewerNetToGuiMessage::FileTransferProgress { transfer_id: 1, bytes_done: 4096 }, r#"{"type":"FileTransferProgress","transferId":1,"bytesDone":4096}"#),
            (ViewerNetToGuiMessage::FileTransferEnded { transfer_id: 1, result: FileTransferResult::Ok }, r#"{"type":"FileTransferEnded","transferId":1,"result":{"kind":"ok"}}"#),
            (ViewerNetToGuiMessage::FileTransferEnded { transfer_id: 1, result: FileTransferResult::Cancelled }, r#"{"type":"FileTransferEnded","transferId":1,"result":{"kind":"cancelled"}}"#),
            (
                ViewerNetToGuiMessage::FileTransferEnded { transfer_id: 1, result: FileTransferResult::Err(FileWireError::new(FileWireErrorCode::Exists, "m")) },
                r#"{"type":"FileTransferEnded","transferId":1,"result":{"kind":"err","code":"exists","message":"m"}}"#,
            ),
        ];
        for (message, expected) in shapes {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<ViewerNetToGuiMessage>(&frame[5..]), Ok(message));
        }
    }

    #[test]
    fn logon_service_link_messages_keep_their_json_shape_and_hide_the_host_key() {
        use crate::host_control_messages::{GuiToHostNetMessage, HostNetToGuiMessage, RemoteAuditEvent, RemoteHostPeer};
        let peer = HostPeerRecord {
            peer: RemoteHostPeer { viewer_id: "gpv-rv1:AA".into(), name: "desk".into(), allow_control: true, added_at_ms: 1, last_connected_at_ms: None, auto_approve: true, logon_access: true },
            control_granted_before: true,
        };
        let bootstrap = LogonServiceToNetMessage::LogonBootstrap { host_secret_key: Redacted::new("host-secret".into()), relay_urls: vec!["https://relay.example".into()], peers: vec![peer] };
        assert!(!format!("{bootstrap:?}").contains("host-secret"));
        let to_net: [(LogonServiceToNetMessage, &str); 5] = [
            (
                bootstrap,
                concat!(
                    r#"{"type":"LogonBootstrap","hostSecretKey":"host-secret","relayUrls":["https://relay.example"],"#,
                    r#""peers":[{"viewerId":"gpv-rv1:AA","name":"desk","allowControl":true,"addedAtMs":1,"lastConnectedAtMs":null,"autoApprove":true,"logonAccess":true,"controlGrantedBefore":true}]}"#
                ),
            ),
            (LogonServiceToNetMessage::LogonAgentPipe { number: 2, pipe: Some(r"\\.\pipe\gitpervisor-remote-logon-agent-40-2".into()) }, r#"{"type":"LogonAgentPipe","number":2,"pipe":"\\\\.\\pipe\\gitpervisor-remote-logon-agent-40-2"}"#),
            (LogonServiceToNetMessage::LogonAgentPipe { number: 3, pipe: None }, r#"{"type":"LogonAgentPipe","number":3}"#),
            (LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostHandover }, r#"{"type":"LogonStopReceiving","reason":"hostHandover"}"#),
            (LogonServiceToNetMessage::LogonUserDesktopReached, r#"{"type":"LogonUserDesktopReached"}"#),
        ];
        for (message, expected) in to_net {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<LogonServiceToNetMessage>(&frame[5..]), Ok(message));
            // 같은 stdin 의 GUI 계약 독자(`{id, request}`)는 이것을 요청으로 잘못 읽지 않는다
            assert!(decode_local_json_body::<GuiToHostNetMessage>(&frame[5..]).is_err());
        }

        let started = RemoteAuditEntry { at_ms: 5, event: RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: "gpv-rv1:AA".into(), permission: RemotePermission::Control, auto_approved: true, files: false } };
        let to_service: [(LogonNetToServiceMessage, &str); 2] = [
            (LogonNetToServiceMessage::LogonLaunchAgent { number: 1 }, r#"{"type":"LogonLaunchAgent","number":1}"#),
            (
                LogonNetToServiceMessage::LogonAuditLine { entry: started },
                r#"{"type":"LogonAuditLine","entry":{"atMs":5,"kind":"sessionStarted","name":"desk","viewerId":"gpv-rv1:AA","permission":"control","autoApproved":true,"files":false}}"#,
            ),
        ];
        for (message, expected) in to_service {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[5..]).unwrap(), expected);
            assert_eq!(decode_local_json_body::<LogonNetToServiceMessage>(&frame[5..]), Ok(message));
            // 같은 stdout 의 GUI 계약 독자는 모르는 이벤트로 건너뛴다
            assert_eq!(decode_local_json_body::<HostNetToGuiMessage>(&frame[5..]), Ok(HostNetToGuiMessage::Unknown));
        }
    }

    #[test]
    fn logon_lease_messages_keep_their_json_shape_and_relay_hash_ignores_order() {
        let requests: [(LogonLeaseRequest, &str); 6] = [
            (
                LogonLeaseRequest::Acquire { endpoint_id: Some("EP".into()), logon_peers: vec!["gpv-rv1:AA".into()], relay_urls_hash: "h".into() },
                r#"{"type":"Acquire","endpointId":"EP","logonPeers":["gpv-rv1:AA"],"relayUrlsHash":"h"}"#,
            ),
            (LogonLeaseRequest::Acquire { endpoint_id: None, logon_peers: vec![], relay_urls_hash: "h".into() }, r#"{"type":"Acquire","logonPeers":[],"relayUrlsHash":"h"}"#),
            (LogonLeaseRequest::Status, r#"{"type":"Status"}"#),
            (LogonLeaseRequest::RevokePeer { viewer_id: "gpv-rv1:AA".into() }, r#"{"type":"RevokePeer","viewerId":"gpv-rv1:AA"}"#),
            (LogonLeaseRequest::Disable, r#"{"type":"Disable"}"#),
            (LogonLeaseRequest::SessionEnding, r#"{"type":"SessionEnding"}"#),
        ];
        for (message, expected) in requests {
            assert_eq!(serde_json::to_string(&message).unwrap(), expected);
            assert_eq!(decode_local_json_body::<LogonLeaseRequest>(expected.as_bytes()), Ok(message));
        }
        let replies: [(LogonLeaseReply, &str); 4] = [
            (LogonLeaseReply::Granted { lock_on_session_end: true, lock_if_no_session_within_ms: Some(20_000) }, r#"{"type":"Granted","lockOnSessionEnd":true,"lockIfNoSessionWithinMs":20000}"#),
            (LogonLeaseReply::Granted { lock_on_session_end: false, lock_if_no_session_within_ms: None }, r#"{"type":"Granted","lockOnSessionEnd":false}"#),
            (
                LogonLeaseReply::Status { endpoint_id: Some("EP".into()), relay_urls_hash: None, logon_peers: vec![], app_version: "0.24.0".into(), receiving: false },
                r#"{"type":"Status","endpointId":"EP","logonPeers":[],"appVersion":"0.24.0","receiving":false}"#,
            ),
            (LogonLeaseReply::Applied, r#"{"type":"Applied"}"#),
        ];
        for (message, expected) in replies {
            assert_eq!(serde_json::to_string(&message).unwrap(), expected);
            assert_eq!(decode_local_json_body::<LogonLeaseReply>(expected.as_bytes()), Ok(message));
        }
        let a = logon_relay_urls_hash(&["https://b.example".into(), " https://a.example".into()]);
        assert_eq!(a, logon_relay_urls_hash(&["https://a.example".into(), "https://b.example".into(), "https://a.example".into()]));
        assert_ne!(a, logon_relay_urls_hash(&["https://a.example".into()]));
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn agent_pipe_names_split_one_base_into_two_directions() {
        let names = logon_agent_pipe_names(r"\\.\pipe\gitpervisor-remote-logon-agent-40-2");
        assert_eq!(names.to_agent, r"\\.\pipe\gitpervisor-remote-logon-agent-40-2-to-agent");
        assert_eq!(names.from_agent, r"\\.\pipe\gitpervisor-remote-logon-agent-40-2-from-agent");
    }

    #[test]
    fn local_screen_pulls_carry_their_view_only_when_it_is_not_the_main_one() {
        let agent_messages = [
            (NetToAgentMessage::ScreenRequest { view: 1, drawn: 4, up_to: 7, viewer_ms: 12 }, &br#"{"type":"ScreenRequest","view":1,"drawn":4,"upTo":7,"viewerMs":12}"#[..]),
            (NetToAgentMessage::ScreenReset { view: 2 }, br#"{"type":"ScreenReset","view":2}"#),
            (
                NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 1, rung: 0, max_width: 1920, max_height: 1080, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::VideoSmooth },
                br#"{"type":"ViewCaptureStart","view":1,"displayId":1,"rung":0,"maxWidth":1920,"maxHeight":1080,"screenCodec":true,"screenProfile":"videoSmooth"}"#,
            ),
            (
                NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 1, rung: 0, max_width: 1920, max_height: 1080, screen_codec: false, screen_codec_last: true, screen_profile: RemoteScreenProfile::TextFirst },
                br#"{"type":"ViewCaptureStart","view":1,"displayId":1,"rung":0,"maxWidth":1920,"maxHeight":1080,"screenCodecLast":true}"#,
            ),
            (
                NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 1, rung: 0, max_width: 1920, max_height: 1080, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst },
                br#"{"type":"ViewCaptureStart","view":1,"displayId":1,"rung":0,"maxWidth":1920,"maxHeight":1080}"#,
            ),
        ];
        for (message, expected) in agent_messages {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(&frame[5..], expected);
            assert_eq!(decode_local_json_body::<NetToAgentMessage>(&frame[5..]), Ok(message));
        }
        let gui_messages = [
            (GuiToViewerNetMessage::ScreenRequest { view: 3, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 8 }, &br#"{"type":"ScreenRequest","view":3,"runId":2,"drawn":1,"upTo":3,"viewerMs":8}"#[..]),
            (GuiToViewerNetMessage::ScreenReset { view: 1, run_id: 2 }, br#"{"type":"ScreenReset","view":1,"runId":2}"#),
        ];
        for (message, expected) in gui_messages {
            let frame = encode_local_json_frame(&message).unwrap();
            assert_eq!(&frame[5..], expected);
            assert_eq!(decode_local_json_body::<GuiToViewerNetMessage>(&frame[5..]), Ok(message));
        }
    }
}
