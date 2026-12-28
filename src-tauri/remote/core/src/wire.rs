//! 제어·영상 스트림의 메시지 타입과 프레이밍, 상한 상수(설계서 §8).
//!
//! 제어 스트림에는 PIN 과 입력이 흐른다 — 메시지 타입은 Debug 를 파생하지만 그 값들은 `Redacted` 로 감싸
//! 통째로 찍혀도 나가지 않는다. 그래도 메시지를 로그에 통째로 넘기지 않는다(§11.6 — 구조 테스트가 본다).

use base64::Engine as _;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::keymap::key_code_is_known;
use crate::redacted::Redacted;

/// 메이저 버전 = ALPN. 호환을 깨는 변경에서만 올리고, 올릴 때는 옛 메이저도 같이 받는다(§8.4).
pub const REMOTE_ALPN: &[u8] = b"gpv-rd/1";
/// `Hello.minor`/`HelloAck.minor` — 각자 자기 판을 싣고, 기능을 켤지 정하는 쪽이 둘 중 작은 값을 고른다(§8.4). 상대가 알아야 하는 것이
/// 바뀔 때만 올린다. 뷰어는 판으로 호스트를 거절하지 않는다 — 먼저 올린 뷰어가 원격으로만 닿는 옛 호스트에 들어가 그 PC 를 올릴 길이
/// 끊기기 때문이다(옛 호스트에는 알림만 띄운다). 호스트는 보낼 수 있는 화면 형식이 하나도 없을 때만 `PeerOutdated` 로 거절한다.
/// v0.29.0 이하의 호스트는 `HelloAck.minor` 에 둘 중 작은 값(늘 0)을 실었다. 1 = 앱 판(`Hello.app` · `HelloAck.app`), 2 = [화면] 단계
/// (`Hello.screen_profile` · `VideoMode.screen_profile`), 3 = 화면 코덱의 이름이 stc1 · stc2 가 됐다(v0.29.0 · v0.30.0 은 gsc1 · gsc2). 그 아래 판과는
/// 서로의 이름을 몰라 H.264 로 이어지고 단계도 듣지 않으므로, 뷰어는 둘 중 작은 값이 3 이상일 때만 단계 고르기를 보인다.
pub const REMOTE_WIRE_MINOR: u16 = 3;
/// `Hello.app` · `HelloAck.app`(상대 앱 판) 으로 받는 글자 수의 상한 — `remote_peer_app_version`.
pub const REMOTE_PEER_APP_MAX_CHARS: usize = 32;

/// 상대가 알린 앱 판 → 문구 · 로그 · 저장에 쓸 값. 판 글자(`[0-9A-Za-z.+-]`)만, `REMOTE_PEER_APP_MAX_CHARS` 자 이하여야 하고 아니면
/// 버린다 — 상대가 준 글자라 잘라 쓰지 않고 통째로 버린다.
pub fn remote_peer_app_version(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let is_version_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-');
    (!raw.is_empty() && raw.len() <= REMOTE_PEER_APP_MAX_CHARS && raw.chars().all(is_version_char)).then(|| raw.to_string())
}

/// 제어 메시지 하나의 JSON 상한. 클립보드 텍스트 128KiB(§7.7)를 담는 크기다 — 넘으면 연결을 끊는다.
pub const CONTROL_MESSAGE_MAX_BYTES: usize = 256 * 1024;
/// 클립보드 텍스트(UTF-8 바이트)의 상한(§7.7). 넘는 것은 보내지 않는다 — 받는 쪽도 넘는 것은 버린다.
pub const CLIPBOARD_TEXT_MAX_BYTES: usize = 128 * 1024;
/// `{"type":"ClipboardText","text":…}` 의 텍스트 밖 몫(34바이트)에 여유를 둔 값.
const CLIPBOARD_MESSAGE_OVERHEAD_BYTES: usize = 64;
/// 영상 프레임 하나의 AVCC 바이트 상한 — 넘으면 뷰어 net 이 연결을 끊는다(§6.5).
pub const VIDEO_FRAME_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const VIEWER_MAX_WIDTH_DEFAULT: u32 = 3840;
pub const VIEWER_MAX_HEIGHT_DEFAULT: u32 = 2160;
/// 뷰어가 `Hello` 로 무엇을 선언하든 넘지 못하는 해상도.
pub const VIDEO_WIDTH_HARD_MAX: u32 = 7680;
pub const VIDEO_HEIGHT_HARD_MAX: u32 = 4320;

pub const INPUT_EVENTS_PER_BATCH_MAX: usize = 256;
pub const INPUT_EVENTS_PER_SECOND_MAX: u32 = 1000;
pub const MOUSE_BUTTON_COUNT: u8 = 5;
/// 한 세션이 주 화면 말고 따로 띄우는 모니터 창(보조 화면 — `OpenView`)의 최대 수. 창마다 호스트가 캡쳐 · 인코딩을 하나 더 돌린다.
pub const REMOTE_EXTRA_VIEWS_MAX: u8 = 3;

/// 보조 화면 번호로 받을 수 있는가 — 1..=`REMOTE_EXTRA_VIEWS_MAX`.
pub fn remote_extra_view_is_valid(view: u8) -> bool {
    (1..=REMOTE_EXTRA_VIEWS_MAX).contains(&view)
}

pub(crate) fn remote_view_is_main(view: &u8) -> bool {
    *view == 0
}

pub const HELLO_TIMEOUT_MS: u64 = 5_000;
pub const PIN_ENTRY_TIMEOUT_MS: u64 = 60_000;
pub const APPROVAL_TIMEOUT_MS: u64 = 60_000;
pub const VIDEO_ACK_INTERVAL_MS: u64 = 500;
/// 자체 화면 코덱 실행의 첫 화면을 나누는 가로 띠 수 — 위쪽부터 채운 줄을 늘려 가는 장들로 내면 인코드 · 전송 · 디코드가 겹쳐 위쪽이 먼저 보인다.
/// 뷰어는 실행의 첫 장들을 이 수만큼 풀렸거나 첫 장이 풀린 뒤 60ms 가 지나면 한 번에 그린다(`screen-codec-client.ts` 의
/// `REMOTE_SCREEN_FIRST_SCREEN_STRIPS` · `REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS` — 같이 고친다). 링크 모의에서 띠 2 · 3 은 2Mbps 첫 그림이 절반이 안 됐고,
/// 6 은 빠른 길에서 다 보이는 시각이 늦어졌다(설계서 §10.3).
pub const SCREEN_FIRST_SCREEN_STRIPS: u32 = 4;
/// 자체 화면 코덱 실행이 뷰어의 요청 없이 먼저 내는 장 수 — 나머지는 `ScreenRequest` 가 청한 만큼만 낸다. 첫 화면의 띠가 왕복을 기다리지 않게 띠 수만큼이다.
pub const SCREEN_FRAMES_WITHOUT_REQUEST: u32 = SCREEN_FIRST_SCREEN_STRIPS;
/// 뷰어가 얼마를 청하든 "보냈는데 아직 안 그려진 장"은 이 수를 넘지 않는다.
pub const SCREEN_FRAMES_IN_FLIGHT_MAX: u32 = 8;
/// 영상 머리 `screen.streamHeader` 가 풀린 길이의 상한 — 넘으면 뷰어 net 이 끊는다(호스트 net 은 그런 실행을 보내지 않는다).
pub const SCREEN_STREAM_HEADER_MAX_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemotePermission {
    View,
    Control,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteOs {
    Windows,
    Macos,
    Linux,
}

impl RemoteOs {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteConnectionPath {
    Direct,
    Relayed,
}

// 아래 세 enum 의 Unknown: 마이너가 높은 상대가 새 값을 보내도 메시지 전체가 깨지지 않게 한다(§8.2).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteDeniedReason {
    Busy,
    Rejected,
    Timeout,
    NoUi,
    /// 호스트가 이 뷰어에게 보낼 수 있는 화면 형식이 하나도 없다 — 뷰어 PC 를 올려야 한다(remote-desktop-design §8.4). 아직 보내는
    /// 호스트는 없다 — 그 호스트가 나올 때 뷰어가 이미 알고 있게 먼저 넣었다. 옛 뷰어는 `Unknown` 으로 읽는다.
    PeerOutdated,
    #[serde(other)]
    Unknown,
}

/// `Bye.reason` · 도우미의 `SessionEnd.reason` · 감사 로그의 종료 사유가 같은 값을 쓴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSessionEndReason {
    HostStopped,
    ViewerLeft,
    /// `Bye` 없이 끊긴 경우 — 와이어로는 가지 않고 각자 자기 쪽에서 붙인다.
    ConnectionLost,
    PeerRemoved,
    HostDisabled,
    HostShutdown,
    /// 로그온 화면 세션이 끝나고 로그온한 사용자의 앱이 이어받는다(remote-logon-screen §4.5) — 뷰어가 같은 주소로 스스로 다시 접속하는
    /// 유일한 사유다. 옛 뷰어는 `Unknown` 으로 읽고 다시 접속하지 않는다.
    HostHandover,
    /// 원격 PC 의 콘솔에 주인 아닌 사용자가 로그온했거나 콘솔 세션이 바뀌어 로그온 화면 세션을 끝냈다(remote-logon-screen §4.3).
    ConsoleUserChanged,
    /// PIN 을 통과한 무인 기기에 밀려남(§5.2).
    Preempted,
    /// 마지막 인코더 후보까지 연속 실패(§6.9).
    CaptureFailed,
    /// 호스트의 세션 배너를 올리지 못했거나, 숨겨지고 가려진 것을 되돌리지 못해 도우미가 끊었다(§5.4 배너 감시).
    /// 2026-12-01 배너를 없애 이제 만드는 곳이 없다 — 옛 호스트가 보낼 수 있어 뷰어가 읽도록 남긴다.
    BannerLost,
    /// 호스트(Wayland) 앞의 사용자가 화면 공유 동의 창에 기한 안에 답하지 않아 도우미가 끝냈다.
    HostConsentTimedOut,
    /// 제어 세션에 입력이 호스트 설정(`idleDisconnectMinutes`)만큼 없어 호스트가 끊었다. 옛 뷰어는 `Unknown`(일반 "끊김" 문구)으로 읽는다.
    Idle,
    #[serde(other)]
    Unknown,
}

/// 제어가 안 닿거나 품질이 내려간 상태(§7.5)와 `HelloAck.notices` 의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteHostNoticeKind {
    ElevatedWindow,
    SecureDesktop,
    /// 위 둘이 풀렸다 — 뷰어는 그 둘의 표시를 내린다(이 종류 자체는 화면에 남기지 않는다).
    ControlRestored,
    PermissionNeeded,
    Unlocking,
    NeedsLocalConsent,
    Locked,
    NoDisplay,
    AwaitingHostConfirm,
    /// `detail` = 내려간 뒤의 인코더 이름.
    EncoderFallback,
    /// 호스트에 캡쳐 도구(ffmpeg)가 없었다. 2026-12-02 캡쳐가 네이티브가 되어(N4) 이제 만드는 곳이 없다 — 옛 호스트가 보낼 수 있어
    /// 뷰어가 읽도록 남긴다.
    CaptureToolMissing,
    /// `detail` = 지난 접속 이후 PIN 실패 횟수(§5.5).
    PinFailuresSinceLastSession,
    /// 세션 도중 모니터 구성이 바뀌어 잡던 디스플레이가 사라졌고 도우미가 주 모니터로 옮겨 잡았다(§11.3). 옛 뷰어는 `Unknown`.
    DisplayMoved,
    /// 뷰어가 고른 해상도로 바꾸지 못했다(원격 도입 설계서 §8-N) — 그 모니터의 모드 목록에 없거나, 모니터가 사라졌거나, OS 가 거절했다.
    /// 옛 뷰어는 `Unknown`.
    DisplayModeFailed,
    /// 원격 PC 에 로그온한 사용자가 없어 로그온 화면을 보내고 있다(remote-logon-screen §4.5) — `HelloAck.notices` 로만 온다.
    LogonScreen,
    /// 로그온이 끝나 사용자 데스크톱으로 넘어가는 중이다 — 주인 확인 전이라 영상이 멈추고 입력이 버려진다(remote-logon-screen §4.2).
    HandingOver,
    /// 호스트의 `HelloAck.minor` 가 이 뷰어보다 낮다 — 그 PC 를 먼저 올리라는 알림. `detail` = 호스트 앱 판(`HelloAck.app`, 옛 호스트는 없다).
    /// 호스트가 보내는 것이 아니라 뷰어 net 이 `HelloAck` 를 보고 붙인다(`remote_peer_version_notice`).
    HostOutdated,
    /// 호스트의 `HelloAck.minor` 가 이 뷰어보다 높다 — 이 PC 를 올리라는 알림. `detail` 은 `HostOutdated` 와 같다. 뷰어 net 만 붙인다.
    ViewerOutdated,
    /// 주 화면의 캡쳐 자식이 되풀이해 끝나 도우미의 감독이 포기한다 — 곧 세션이 `captureFailed` 로 끝난다. `detail` = 마지막 끝의 원인
    /// (`"stc exit 101 (panic)"` 꼴). 옛 뷰어는 `Unknown`(모르는 알림 문구)으로 보인다.
    CaptureGaveUp,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostNotice {
    pub kind: RemoteHostNoticeKind,
    /// 상대가 준 문구다 — 보이기 전에 `peer_text::sanitize_peer_text` 를 거친다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDisplay {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    /// 이 모니터를 바꿀 수 있는 해상도(원격 도입 설계서 §8-N) — 큰 것부터, 지금 주사율 · 색 깊이에서 되는 것만, 지금 해상도 포함,
    /// `DISPLAY_MODES_MAX` 개까지. 바꿀 길이 없는 백엔드(Wayland · 아직 구현하지 않은 OS)와 이 필드 전의 호스트는 비운다(싣지 않는다) —
    /// 뷰어는 둘 이상일 때만 해상도 메뉴를 그린다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<RemoteDisplayMode>,
}

/// 모니터 해상도 하나(물리 픽셀).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RemoteDisplayMode {
    pub width: u32,
    pub height: u32,
}

/// `RemoteDisplay.modes` 의 상한.
pub const DISPLAY_MODES_MAX: usize = 32;
/// 해상도 한 변의 상한 — 이보다 큰 값은 상대가 지어낸 것이다(Windows `DEVMODE` 도 16384 를 넘지 않는다).
pub const DISPLAY_MODE_SIDE_MAX: u32 = 16_384;

impl RemoteDisplayMode {
    pub fn is_sane(self) -> bool {
        (1..=DISPLAY_MODE_SIDE_MAX).contains(&self.width) && (1..=DISPLAY_MODE_SIDE_MAX).contains(&self.height)
    }
}

/// 상대가 보낸 모드 목록에서 쓸 만한 것만 남긴다 — 0 · 상한을 넘는 크기를 버리고 `DISPLAY_MODES_MAX` 개에서 자른다. 뷰어 net 이
/// 호스트의 `HelloAck` · `Displays` 를 받을 때 거른다(창에는 이 목록이 메뉴로 그려진다).
pub fn retain_sane_display_modes(displays: &mut [RemoteDisplay]) {
    for display in displays {
        display.modes.retain(|mode| mode.is_sane());
        display.modes.truncate(DISPLAY_MODES_MAX);
    }
}

/// 입력 이벤트 하나. Debug 가 종류만 찍는다 — 키 `code` 도 좌표도 로그에 남기지 않는다(§11.6).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum RemoteInputEvent {
    /// `repeat` 을 주입할지는 호스트 OS 가 정한다(`keymap::host_injects_key_repeat`).
    Key {
        code: String,
        down: bool,
        #[serde(default)]
        repeat: bool,
    },
    /// 캡쳐 중인 디스플레이 안의 정규화 좌표(0~65535).
    Move { x: u16, y: u16 },
    /// DOM `MouseEvent.button` 번호(0 왼쪽 · 1 가운데 · 2 오른쪽 · 3 뒤로 · 4 앞으로).
    Button { n: u8, down: bool },
    /// 1/120 칸 단위, 부호는 DOM `WheelEvent` 와 같다(dy > 0 = 아래로).
    Wheel { dx: i16, dy: i16 },
    /// 뷰어 툴바의 [Ctrl+Alt+Del] — 물리 Ctrl+Alt+Del 은 뷰어 PC 가 먹는다. 키 셋이 아니라 "호스트에 SAS 를 내라"다: Windows 호스트는
    /// 권한 입력 중계(SYSTEM)가 `SendSAS` 를 부르고, 다른 OS 호스트는 버린다(부록 D-7). 옛 호스트는 `Unknown` 으로 읽어 버린다.
    SecureAttention,
    /// 뷰어 툴바의 [한/영] — 키 위치가 아니라 "호스트의 한/영을 바꿔라"다(§7.2 · §13-Q41). 한/영 키의 `code`(`Lang1` · `AltRight`)와
    /// 호스트 배열이 맞는 키가 PC 마다 달라서, 물리 키 경로와 따로 둔다. Windows 호스트는 VK_HANGUL 을 넣는다.
    /// 옛 호스트는 `Unknown` 으로 읽어 버린다.
    HangulToggle,
    /// 뷰어의 Caps Lock · Num Lock 켜짐(설계서 rustdesk-adoption §8 L) — 뷰어가 Lock 키가 아닌 키의 keydown 앞에 넣는다. 호스트는 지금
    /// 켜짐과 다른 것만 그 키를 눌렀다 떼어 맞춘다(`keymap::lock_keys_to_toggle`). None = 맞추지 않는다(macOS 뷰어의 Num Lock ·
    /// Caps Lock 이 한/영인 조합의 Caps Lock). 옛 호스트는 `Unknown` 으로 읽어 버린다.
    LockState {
        #[serde(default)]
        caps: Option<bool>,
        #[serde(default)]
        num: Option<bool>,
    },
    #[serde(other)]
    Unknown,
}

impl std::fmt::Debug for RemoteInputEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Key { .. } => "Key(<redacted>)",
            Self::Move { .. } => "Move(<redacted>)",
            Self::Button { .. } => "Button(<redacted>)",
            Self::Wheel { .. } => "Wheel(<redacted>)",
            Self::SecureAttention => "SecureAttention",
            Self::HangulToggle => "HangulToggle",
            Self::LockState { .. } => "LockState",
            Self::Unknown => "Unknown",
        })
    }
}

/// 주입해도 되는 이벤트만 남긴다(§7.6 — 호스트 net 이 걸러 보내고 도우미가 한 번 더 건다).
/// 돌려주는 수는 버린 개수 — 내용 대신 건수만 센다.
pub fn retain_injectable_input_events(events: Vec<RemoteInputEvent>) -> (Vec<RemoteInputEvent>, usize) {
    let total = events.len();
    let kept: Vec<RemoteInputEvent> = events
        .into_iter()
        .take(INPUT_EVENTS_PER_BATCH_MAX)
        .filter(|event| match event {
            RemoteInputEvent::Key { code, .. } => key_code_is_known(code),
            RemoteInputEvent::Button { n, .. } => *n < MOUSE_BUTTON_COUNT,
            RemoteInputEvent::Move { .. } | RemoteInputEvent::Wheel { .. } | RemoteInputEvent::SecureAttention | RemoteInputEvent::HangulToggle | RemoteInputEvent::LockState { .. } => true,
            RemoteInputEvent::Unknown => false,
        })
        .collect();
    let dropped = total - kept.len();
    (kept, dropped)
}

/// 보내도 되는 클립보드 텍스트인가(§7.7) — 비어 있지 않고 상한 안이며, JSON 으로 이스케이프한 뒤에도 제어 메시지 상한 안이어야
/// 한다. 제어 문자 하나가 `\u0001` 여섯 바이트가 되어 128KiB 텍스트가 256KiB 프레임을 넘을 수 있고, 넘는 프레임은 보내는 쪽에서
/// 쓰기 오류 = 세션 끊김이 된다. 보내는 쪽과 받는 쪽(net · 도우미 · GUI)이 같은 함수로 본다.
pub fn clipboard_text_is_sendable(text: &str) -> bool {
    if text.is_empty() || text.len() > CLIPBOARD_TEXT_MAX_BYTES {
        return false;
    }
    serde_json::to_string(text).is_ok_and(|escaped| escaped.len() + CLIPBOARD_MESSAGE_OVERHEAD_BYTES <= CONTROL_MESSAGE_MAX_BYTES)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum ViewerToHostMessage {
    /// 첫 메시지. 기기 이름은 싣지 않는다 — 호스트가 붙인 라벨만 쓴다(§5.1).
    Hello {
        minor: u16,
        /// 뷰어의 앱 판(로그 · 문구용 — 받는 쪽은 `remote_peer_app_version` 으로 거른다). 이 필드 전의 뷰어(v0.29.0 이하)는 싣지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        want: RemotePermission,
        max_width: u32,
        max_height: u32,
        /// 뷰어가 파일 기능을 쓸 줄 안다(DOCS/remote-file-transfer-design.md §5). 이 필드 전의 뷰어는 싣지 않는다 — false.
        #[serde(default)]
        want_files: bool,
        /// 뷰어 포인터가 곧 원격 커서다(커서 선택 "원격 모양", 원격 도입 설계서 §10-P) — 제어 세션이면 호스트가 영상에 커서를 그리지 않는다.
        /// 첫 캡쳐부터 맞게 띄우려고 여기에 싣는다(따로 보내면 첫 `CaptureStart` 뒤에 닿아 재시작 관문만큼 첫 화면이 늦다). 이 필드 전의
        /// 뷰어는 싣지 않는다 — false(그린다). false 면 싣지 않는다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hide_video_cursor: bool,
        /// 뷰어가 풀 수 있는 자체 화면 코덱의 이름들(DOCS/remote-screen-codec-design.md). 호스트는 아는 것이 있으면 H.264 대신 그것으로
        /// 보낸다. 이 필드 전의 뷰어는 싣지 않는다 — 비면 H.264 다.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        screen_codecs: Vec<String>,
        /// H.264 로 보낸다 — 자체 화면 코덱을 풀 수 있어도. 옛 뷰어(minor < 2)의 [동영상 모드], 새 뷰어는 화면 코덱이 거듭 실패했을 때의
        /// 안전망에만 쓴다. 세션 도중에는 `VideoMode` 로 바꾼다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        video_mode: bool,
        /// 보조 화면(`OpenView`)의 실행도 자체 화면 코덱으로 받는다 — `ViewScreenRequest` · `ViewScreenReset` 으로 당긴다. 이 필드 전의
        /// 뷰어(v0.29.0)는 보조 화면의 화면 코덱 실행을 규약 위반으로 끊으므로, 호스트는 이것이 있을 때만 보조 화면에 화면 코덱을 청한다.
        /// false 면 싣지 않는다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen_codec_views: bool,
        /// 뷰어가 고른 [화면] 단계(minor 2). 새 뷰어는 글자 우선이어도 싣는다. 없으면(옛 뷰어) 글자 우선이다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        screen_profile: Option<RemoteScreenProfile>,
    },
    Pin {
        pin: Redacted<String>,
    },
    Input {
        events: Redacted<Vec<RemoteInputEvent>>,
    },
    /// 보조 화면 창(`view` ≥ 1)의 입력 — 포인터 좌표는 그 창의 모니터 기준이다. 키 · 단추는 `Input` 과 같이 다룬다(같은 초당 상한).
    ViewInput {
        view: u8,
        events: Redacted<Vec<RemoteInputEvent>>,
    },
    /// 모니터 하나를 따로 보는 창을 연다(2026-12-17 — 모니터를 새 창으로). `view` = 1..=`REMOTE_EXTRA_VIEWS_MAX`. 같은 번호로 다시 보내면
    /// 그 창의 모니터를 바꾼다. 영상은 머리의 `view` 가 같은 단방향 스트림으로 온다. 세션(보기 전용 포함)에서만 받는다. 이 메시지 전의
    /// 호스트는 `Unknown` 으로 조용히 버리고 ViewEnded 도 보내지 않는다 — 뷰어 창은 영상 머리를 15초 못 받으면 "원격 PC 를 업데이트하라"
    /// 는 안내로 문구만 바꾼다(창은 열어 둔다. 늦게라도 영상이 오면 그대로 그린다).
    OpenView {
        view: u8,
        display_id: u32,
    },
    CloseView {
        view: u8,
    },
    ReleaseAll,
    VideoAck {
        run_id: u32,
        last_ts_ms: u32,
        decode_queue: u32,
    },
    Pause,
    Resume,
    SelectDisplay {
        display_id: u32,
    },
    Ping {
        nonce: u32,
    },
    Pong {
        nonce: u32,
    },
    Bye {
        reason: RemoteSessionEndReason,
    },
    /// 뷰어의 클립보드 텍스트(§7.7) — 제어 세션에서만 받는다. 이 메시지 전의 호스트는 `Unknown` 으로 읽어 버린다(동기화만 안 될 뿐
    /// 세션은 그대로라 minor 를 올리지 않았다).
    ClipboardText {
        text: Redacted<String>,
    },
    /// 원격 PC 를 지금 잠근다(input-7) — 제어 세션에서만 받고, 호스트는 3초에 한 번만 따른다. 잠그기는 내리는 변경이라 호스트 설정 없이
    /// 받는다(§0-4). 이 메시지 전의 호스트는 `Unknown` 으로 버린다 — 그 호스트는 `HelloAck.can_lock` 을 싣지 않아 뷰어가 버튼을 그리지 않는다.
    LockHost,
    /// 이 세션이 끝나면(어떤 사유로든) 원격 PC 를 잠근다(session-6) — 세션 한 번짜리 토글. 제어 세션에서만 받는다.
    LockOnEnd {
        on: bool,
    },
    /// 그 모니터의 해상도를 바꾼다(원격 도입 설계서 §8-N) — 제어 세션에서만 받고, 호스트는 3초에 한 번만 따른다. 값은 그 모니터의
    /// `RemoteDisplay.modes` 중 하나여야 한다(도우미가 다시 센 목록과 대조한다). 세션이 끝나면 원래 해상도로 돌아간다. 이 메시지 전의
    /// 호스트는 `Unknown` 으로 버린다 — 그 호스트는 `modes` 를 싣지 않아 뷰어가 메뉴를 그리지 않는다.
    SetDisplayMode {
        display_id: u32,
        width: u32,
        height: u32,
    },
    /// 세션 도중 커서 선택을 바꿨다(§10-P) — `on` = 영상에 커서를 그린다. 제어 세션에서만 받는다(보기 전용은 언제나 그린다). 이 메시지
    /// 전의 호스트는 `Unknown` 으로 버린다 — 지금처럼 그린다.
    VideoCursor {
        on: bool,
    },
    /// 모니터 고르기 카드에 쓸 축소 화면을 청한다 — 세션(보기 전용 포함)에서만 받고, 호스트는 3초에 한 번만 따른다. 지금 영상으로 보내는
    /// 모니터는 뺀다(뷰어가 영상에서 줄인다). 답은 모니터마다 `DisplayThumbnail` 하나씩. 이 메시지 전의 호스트는 `Unknown` 으로 버린다 —
    /// 뷰어는 카드에 모니터 모양만 그린다.
    DisplayThumbnails,
    /// 자체 화면 코덱 실행의 다음 장을 청한다 — `drawn` = 이 실행에서 지금까지 끝낸(그렸거나 버린) 장 수, `up_to` = 모두 합쳐 이만큼까지
    /// 보내도 된다. 둘 다 실행 처음부터 센 누계라 한 건이 겹치거나 늦어도 어긋나지 않는다. H.264 실행 · 지난 실행에는 뜻이 없다.
    /// `viewer_ms` = 마지막으로 끝낸 장이 뷰어 창에 닿은 뒤 그려지기까지 — 호스트가 밀림에서 빼 망의 몫만 보고 눈금을 정한다.
    ScreenRequest {
        run_id: u32,
        drawn: u32,
        up_to: u32,
        viewer_ms: u32,
    },
    /// 자체 화면 코덱 실행의 화면을 처음부터 다시 청한다(디코더가 어긋났다 · 사용자의 [새로 고침]).
    ScreenReset {
        run_id: u32,
    },
    /// `ScreenRequest` 의 보조 화면판 — `view` = 1..=`REMOTE_EXTRA_VIEWS_MAX`. 필드로 더하지 않은 까닭: 이 메시지 전의 호스트는 `view` 를
    /// 버리고 주 화면 요청으로 읽는다. 새 메시지는 `Unknown` 으로 버린다.
    ViewScreenRequest {
        view: u8,
        run_id: u32,
        drawn: u32,
        up_to: u32,
        viewer_ms: u32,
    },
    /// `ScreenReset` 의 보조 화면판.
    ViewScreenReset {
        view: u8,
        run_id: u32,
    },
    /// `on` 이면 이 세션의 영상을 H.264 로, 아니면 자체 화면 코덱으로 다시 띄운다(`Hello.video_mode` 와 같은 뜻 — v0.29.0 뷰어의 실패 안전망이
    /// 이 뜻에 기댄다). `screen_profile` = 새 [화면] 단계(없으면 그대로 둔다). 둘이 한 메시지라 "단계를 고르면 안전망이 풀린다"가 한 번에 간다.
    VideoMode {
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        screen_profile: Option<RemoteScreenProfile>,
    },
    #[serde(other)]
    Unknown,
}

/// 뷰어가 고른 [화면] 단계(DOCS/remote-screen-codec-design.md §7). 넷 모두 자체 화면 코덱 실행이고, 호스트 도우미가 단계마다 캡쳐 인자
/// (화소 예산 · 장 수 상한 · 기둥 수 하한)를 정한다(`capture_args::screen_profile_capture`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteScreenProfile {
    #[default]
    TextFirst,
    VideoSharp,
    VideoSmooth,
    SlowLink,
    /// 이 판이 모르는 단계(더 새 뷰어) — 글자 우선으로 다룬다(`known`). 모르는 이름에 Hello 를 못 읽으면 접속이 끊겨, 뷰어를 먼저 올린 채
    /// 원격으로만 닿는 PC 에 못 들어간다.
    #[serde(other)]
    Unknown,
}

impl RemoteScreenProfile {
    pub fn known(self) -> Self {
        if self == Self::Unknown {
            Self::TextFirst
        } else {
            self
        }
    }

    pub fn is_text_first(&self) -> bool {
        self.known() == Self::TextFirst
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum HostToViewerMessage {
    PinRequired {
        attempts_left: u8,
    },
    Granted {
        permission: RemotePermission,
    },
    Denied {
        reason: RemoteDeniedReason,
    },
    /// 릴레이 URL·호스트 이름은 싣지 않는다(§4.5, §5.1).
    HelloAck {
        /// 호스트 자신의 `REMOTE_WIRE_MINOR`(v0.29.0 이하는 뷰어 값과의 작은 쪽 — 늘 0).
        minor: u16,
        /// 호스트의 앱 판(`Hello.app` 과 같다). 승인 뒤에만 가므로 등록된 기기에만 알린다. 이 필드 전의 호스트는 싣지 않는다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        permission: RemotePermission,
        host_os: RemoteOs,
        displays: Vec<RemoteDisplay>,
        notices: Vec<RemoteHostNotice>,
        /// 이 세션에서 파일 스트림을 받는다 = 권한이 `Control` 이고 뷰어가 `want_files` 를 보냈다(파일 전송 설계서 FT1).
        /// 이 필드 전의 호스트는 싣지 않는다 — false.
        #[serde(default)]
        files: bool,
        /// 승인 창 없이 선 세션이다(호스트가 이 기기를 바로 접속으로 둠) — 뷰어가 망 단절 뒤 스스로 다시 붙어도 되는 근거
        /// (session-2). 이 필드 전의 호스트는 싣지 않는다 — false = 자동 재접속 없음. false 면 싣지 않는다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auto_approved: bool,
        /// 이 호스트가 데스크톱을 잠글 수 있고 세션이 제어 권한이다 — 뷰어가 [잠그기] · "끝나면 잠그기"를 그리는 근거(input-7 · session-6).
        /// 이 필드 전의 호스트 · 잠글 길이 없는 백엔드는 false(싣지 않는다).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        can_lock: bool,
    },
    HostNotice(RemoteHostNotice),
    /// 세션 도중 호스트의 모니터 구성이 바뀌었다(§11.3) — `HelloAck.displays` 를 갈아 끼운다. 이 메시지 전의 뷰어는 `Unknown` 으로
    /// 읽고 버린다(목록이 옛것으로 남을 뿐이다) — 그래서 minor 를 올리지 않았다. `capture_display_id` = 잡던 디스플레이의 새 번호
    /// (`AgentToNetMessage::Displays` 그대로) — 뷰어가 다음 영상 머리를 기다리지 않고(일시정지 중에도) 모니터 선택을 맞춘다.
    /// 이 필드 전의 호스트는 싣지 않는다 — 그때는 다음 머리가 맞춘다.
    Displays {
        displays: Vec<RemoteDisplay>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capture_display_id: Option<u32>,
    },
    Ping {
        nonce: u32,
    },
    Pong {
        nonce: u32,
    },
    Bye {
        reason: RemoteSessionEndReason,
    },
    /// 호스트의 클립보드가 바뀌었다(§7.7) — 제어 세션에서만 보낸다. 이 메시지 전의 뷰어는 `Unknown` 으로 읽어 버린다.
    ClipboardText {
        text: Redacted<String>,
    },
    /// 호스트가 세션 도중 권한을 낮췄다(session-7 — 지금은 `View` 로만, 올리는 변경은 없다). 호스트는 이 메시지 전부터 입력 · 클립보드 ·
    /// 파일을 이미 버린다 — 이 메시지 전의 뷰어는 `Unknown` 으로 읽어 버리고 툴바만 옛 권한을 보인다(안전은 호스트 쪽이 진다).
    PermissionChanged {
        permission: RemotePermission,
    },
    /// 호스트 커서의 모양이 바뀌었다(input-1 1단계) — 제어 세션에서만 보낸다. `id` = 내용 해시, `image` 는 그 세션에서 그 id 를
    /// 처음 보낼 때만 싣는다(뷰어가 id 로 캐시한다). 이 메시지 전의 뷰어는 `Unknown` 으로 읽어 버린다.
    CursorShape {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<RemoteCursorImage>,
        /// 원격 커서가 숨었다(§10-P) — 이때 `image` 는 없고, 뷰어는 "원격 모양" 포인터를 작은 점으로 바꾼다(포인터가 사라지면 조작할 수
        /// 없다). 이 필드 전의 호스트는 싣지 않는다 — false. false 면 싣지 않는다.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hidden: bool,
    },
    /// `DisplayThumbnails` 의 답 — 모니터 하나. `image` 가 없으면 그 모니터는 잡지 못했다(보안 화면 · Wayland 의 고르지 않은 모니터 등).
    /// 이 메시지 전의 뷰어는 청하지 않으므로 받을 일이 없다.
    DisplayThumbnail {
        display_id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<RemoteDisplayThumbnail>,
    },
    /// 보조 화면이 끝났다 — 캡쳐 실패 · 모니터 구성이 바뀜 · 주 화면이 그 모니터를 골랐다. 뷰어가 닫은 것(`CloseView`)에는 보내지 않는다.
    ViewEnded {
        view: u8,
    },
    #[serde(other)]
    Unknown,
}

/// 브라우저가 이보다 큰 CSS 커서를 무시한다(Chromium 128px).
pub const CURSOR_SHAPE_SIDE_MAX: u32 = 128;

/// 커서 모양 하나가 보낼 만한가 — 크기 · 핫스팟 · RGBA 길이가 정확히 맞아야 한다. 뷰어 창에 닿는 픽셀은 호스트가 보낸 것이라
/// 호스트 net(보내기 전) · 뷰어 net(받은 뒤)이 둘 다 이것으로 거른다.
pub fn cursor_shape_fits(width: u32, height: u32, hot_x: u32, hot_y: u32, rgba_len: usize) -> bool {
    (1..=CURSOR_SHAPE_SIDE_MAX).contains(&width)
        && (1..=CURSOR_SHAPE_SIDE_MAX).contains(&height)
        && hot_x < width
        && hot_y < height
        && rgba_len == (width * height * 4) as usize
}

/// 커서 모양의 픽셀 — RGBA(곱하지 않은 알파) 를 base64 로. 화면에서 나온 것이라 로그에 찍지 않는다(`Redacted`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCursorImage {
    pub w: u32,
    pub h: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    pub rgba: Redacted<String>,
}

impl RemoteCursorImage {
    /// `cursor_shape_fits` 를 지키지 않는 모양이면 None.
    pub fn from_rgba(w: u32, h: u32, hot_x: u32, hot_y: u32, rgba: &[u8]) -> Option<Self> {
        cursor_shape_fits(w, h, hot_x, hot_y, rgba.len())
            .then(|| Self { w, h, hot_x, hot_y, rgba: Redacted::new(base64::engine::general_purpose::STANDARD.encode(rgba)) })
    }

    /// 크기 · 핫스팟 · base64 · 길이가 다 맞을 때만 픽셀을 낸다.
    pub fn rgba_bytes(&self) -> Option<Vec<u8>> {
        // 풀기 전에 길이로 거른다 — 128×128×4 를 base64 로 쓴 길이를 넘으면 맞을 수가 없다
        if self.rgba.expose().len() > ((CURSOR_SHAPE_SIDE_MAX * CURSOR_SHAPE_SIDE_MAX * 4) as usize).div_ceil(3) * 4 {
            return None;
        }
        let rgba = base64::engine::general_purpose::STANDARD.decode(self.rgba.expose()).ok()?;
        cursor_shape_fits(self.w, self.h, self.hot_x, self.hot_y, rgba.len()).then_some(rgba)
    }
}

/// 모니터 고르기 카드의 축소 화면 상자. RGB 를 base64 로 실어도 제어 메시지 상한(256KB) 안에 든다(256×160×3 = 123KB → 164KB).
pub const DISPLAY_THUMBNAIL_MAX_WIDTH: u32 = 256;
pub const DISPLAY_THUMBNAIL_MAX_HEIGHT: u32 = 160;

/// 원본 크기를 비율 그대로 축소 화면 상자 안에 넣은 크기 — 캡쳐 자식의 `--size` 라 짝수다. 원본이 0 이면 None.
pub fn display_thumbnail_size(source_width: u32, source_height: u32) -> Option<(u32, u32)> {
    if source_width == 0 || source_height == 0 {
        return None;
    }
    let scale = f64::min(DISPLAY_THUMBNAIL_MAX_WIDTH as f64 / source_width as f64, DISPLAY_THUMBNAIL_MAX_HEIGHT as f64 / source_height as f64).min(1.0);
    let even = |value: f64| ((value as u32) & !1).max(2);
    Some((even(source_width as f64 * scale), even(source_height as f64 * scale)))
}

fn display_thumbnail_fits(w: u32, h: u32, rgb_len: usize) -> bool {
    (1..=DISPLAY_THUMBNAIL_MAX_WIDTH).contains(&w) && (1..=DISPLAY_THUMBNAIL_MAX_HEIGHT).contains(&h) && rgb_len == (w * h * 3) as usize
}

/// 모니터 하나의 축소 화면 — RGB(알파 없음)를 base64 로. 화면에서 나온 것이라 로그에 찍지 않는다(`Redacted`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDisplayThumbnail {
    pub w: u32,
    pub h: u32,
    pub rgb: Redacted<String>,
}

impl RemoteDisplayThumbnail {
    pub fn from_rgb(w: u32, h: u32, rgb: &[u8]) -> Option<Self> {
        display_thumbnail_fits(w, h, rgb.len()).then(|| Self { w, h, rgb: Redacted::new(base64::engine::general_purpose::STANDARD.encode(rgb)) })
    }

    /// 크기 · base64 · 길이가 다 맞을 때만 픽셀을 낸다.
    pub fn rgb_bytes(&self) -> Option<Vec<u8>> {
        if self.rgb.expose().len() > ((DISPLAY_THUMBNAIL_MAX_WIDTH * DISPLAY_THUMBNAIL_MAX_HEIGHT * 3) as usize).div_ceil(3) * 4 {
            return None;
        }
        let rgb = base64::engine::general_purpose::STANDARD.decode(self.rgb.expose()).ok()?;
        display_thumbnail_fits(self.w, self.h, rgb.len()).then_some(rgb)
    }
}

/// 영상 스트림의 머리 — 인코더 실행 1회 = 스트림 1개 = 머리 1개(§8.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteVideoStreamHeader {
    pub run_id: u32,
    pub display_id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub rung: u8,
    /// 이 실행이 단 0 의 직결 최고 상한(`CaptureStart.boost`)으로 떴다 — 뷰어 통계 줄에 보인다(session-15). 이 필드 전의 호스트는
    /// 싣지 않고(false) 옛 뷰어는 모르는 필드로 버린다. false 면 이 필드 전과 JSON 이 같다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub boost: bool,
    /// 이 실행이 어느 화면의 것인가 — 0 = 주 화면, 1 이상 = 보조 화면(`OpenView`). 0 이면 이 필드 전과 JSON 이 같다.
    #[serde(default, skip_serializing_if = "remote_view_is_main")]
    pub view: u8,
    /// FLV 첫 영상 태그에서 꺼낸 avcC 그대로(base64). 자체 화면 코덱 실행이면 비어 있다(`screen` 이 대신한다).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub avcc: String,
    /// 자체 화면 코덱 실행이면 있다 — `Hello.screen_codecs` 로 알린 뷰어에게만 간다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<RemoteScreenStreamConfig>,
}

/// 자체 화면 코덱 실행의 디코더를 만드는 것(DOCS/remote-screen-codec-design.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScreenStreamConfig {
    /// `gpv_screen_codec::SCREEN_CODEC_NAME`.
    pub codec: String,
    /// 코덱의 스트림 머리 그대로(base64).
    pub stream_header: String,
}

impl RemoteScreenStreamConfig {
    pub fn new(codec: &str, stream_header: &[u8]) -> Self {
        Self { codec: codec.to_string(), stream_header: base64::engine::general_purpose::STANDARD.encode(stream_header) }
    }

    pub fn stream_header_bytes(&self) -> Result<Vec<u8>, RemoteWireError> {
        base64::engine::general_purpose::STANDARD.decode(&self.stream_header).map_err(|_| RemoteWireError::InvalidScreenHeaderBase64)
    }
}

impl RemoteVideoStreamHeader {
    pub fn encode_avcc(avcc: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(avcc)
    }

    pub fn avcc_bytes(&self) -> Result<Vec<u8>, RemoteWireError> {
        base64::engine::general_purpose::STANDARD
            .decode(&self.avcc)
            .map_err(|_| RemoteWireError::InvalidAvccBase64)
    }

    /// 뷰어가 `Hello` 로 선언한 값과 절대 상한 안인가 — 아니면 뷰어 net 이 연결을 끊는다(§8.2).
    pub fn fits_viewer_limit(&self, max_width: u32, max_height: u32) -> bool {
        self.width >= 1
            && self.height >= 1
            && self.width <= max_width.min(VIDEO_WIDTH_HARD_MAX)
            && self.height <= max_height.min(VIDEO_HEIGHT_HARD_MAX)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteWireError {
    FrameTooLarge { len: usize, max: usize },
    FrameTooShort { len: usize },
    /// serde_json 의 메시지는 싣지 않는다 — 틀린 값(예: 숫자로 온 PIN)이 그 문구에 그대로 들어간다.
    InvalidJson { line: usize, column: usize },
    InvalidAvccBase64,
    InvalidScreenHeaderBase64,
}

impl std::fmt::Display for RemoteWireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FrameTooLarge { len, max } => write!(f, "remote wire frame of {len} bytes exceeds the {max} byte limit"),
            Self::FrameTooShort { len } => write!(f, "remote wire frame of {len} bytes is too short"),
            Self::InvalidJson { line, column } => write!(f, "remote wire message is not valid JSON for its type (line {line}, column {column})"),
            Self::InvalidAvccBase64 => f.write_str("remote video stream header carries an avcC that is not valid base64"),
            Self::InvalidScreenHeaderBase64 => f.write_str("remote video stream header carries a screen codec header that is not valid base64"),
        }
    }
}

impl std::error::Error for RemoteWireError {}

pub const WIRE_LEN_PREFIX_BYTES: usize = 4;

/// `[u32 LE 길이][JSON]` — 제어 메시지와 영상 스트림 머리가 같은 모양이다(§8.2).
pub fn encode_control_frame<T: Serialize>(message: &T) -> Result<Vec<u8>, RemoteWireError> {
    encode_wire_frame_within(message, CONTROL_MESSAGE_MAX_BYTES)
}

/// `encode_control_frame` 과 같은 모양에 상한만 다르다 — 파일 스트림의 머리(64KiB)가 쓴다.
pub fn encode_wire_frame_within<T: Serialize>(message: &T, max_bytes: usize) -> Result<Vec<u8>, RemoteWireError> {
    let body = serde_json::to_vec(message).map_err(|e| RemoteWireError::InvalidJson { line: e.line(), column: e.column() })?;
    if body.len() > max_bytes {
        return Err(RemoteWireError::FrameTooLarge { len: body.len(), max: max_bytes });
    }
    let mut frame = Vec::with_capacity(WIRE_LEN_PREFIX_BYTES + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// 본문을 읽기 **전에** 길이를 검사한다 — 상대가 적은 길이만큼 버퍼를 잡아 주지 않는다.
pub fn control_frame_body_len(len_prefix: [u8; WIRE_LEN_PREFIX_BYTES]) -> Result<usize, RemoteWireError> {
    wire_frame_body_len_within(len_prefix, CONTROL_MESSAGE_MAX_BYTES)
}

pub fn wire_frame_body_len_within(len_prefix: [u8; WIRE_LEN_PREFIX_BYTES], max_bytes: usize) -> Result<usize, RemoteWireError> {
    let len = u32::from_le_bytes(len_prefix) as usize;
    if len > max_bytes {
        return Err(RemoteWireError::FrameTooLarge { len, max: max_bytes });
    }
    Ok(len)
}

pub fn decode_control_frame_body<T: DeserializeOwned>(body: &[u8]) -> Result<T, RemoteWireError> {
    serde_json::from_slice(body).map_err(|e| RemoteWireError::InvalidJson { line: e.line(), column: e.column() })
}

/// 영상 프레임의 길이 뒤 고정부 `[u8 flags(bit0=키프레임)][u32 LE ts_ms]`.
pub const VIDEO_FRAME_META_BYTES: usize = 5;

/// `[u32 LE 길이][u8 flags][u32 LE ts_ms][AVCC]` 의 길이 필드 — 길이는 고정부 5바이트를 포함한다.
pub fn encode_video_frame_len(payload_len: usize) -> Result<[u8; WIRE_LEN_PREFIX_BYTES], RemoteWireError> {
    if payload_len == 0 {
        return Err(RemoteWireError::FrameTooShort { len: VIDEO_FRAME_META_BYTES });
    }
    if payload_len > VIDEO_FRAME_MAX_BYTES {
        return Err(RemoteWireError::FrameTooLarge { len: payload_len, max: VIDEO_FRAME_MAX_BYTES });
    }
    Ok(((VIDEO_FRAME_META_BYTES + payload_len) as u32).to_le_bytes())
}

/// 길이 필드 → AVCC 바이트 수. 고정부 5바이트는 이 뒤에 따로 읽는다.
pub fn video_frame_payload_len(len_prefix: [u8; WIRE_LEN_PREFIX_BYTES]) -> Result<usize, RemoteWireError> {
    let len = u32::from_le_bytes(len_prefix) as usize;
    if len <= VIDEO_FRAME_META_BYTES {
        return Err(RemoteWireError::FrameTooShort { len });
    }
    let payload_len = len - VIDEO_FRAME_META_BYTES;
    if payload_len > VIDEO_FRAME_MAX_BYTES {
        return Err(RemoteWireError::FrameTooLarge { len: payload_len, max: VIDEO_FRAME_MAX_BYTES });
    }
    Ok(payload_len)
}

pub fn encode_video_frame_meta(keyframe: bool, ts_ms: u32) -> [u8; VIDEO_FRAME_META_BYTES] {
    let ts = ts_ms.to_le_bytes();
    [u8::from(keyframe), ts[0], ts[1], ts[2], ts[3]]
}

/// (키프레임인가, ts_ms). 모르는 flags 비트는 무시한다(마이너 호환).
pub fn decode_video_frame_meta(meta: [u8; VIDEO_FRAME_META_BYTES]) -> (bool, u32) {
    (meta[0] & 1 == 1, u32::from_le_bytes([meta[1], meta[2], meta[3], meta[4]]))
}

#[cfg(test)]
mod display_thumbnail_tests {
    use super::*;

    #[test]
    fn thumbnail_size_keeps_the_aspect_inside_the_box_and_is_even() {
        assert_eq!(display_thumbnail_size(5120, 2880), Some((256, 144)));
        assert_eq!(display_thumbnail_size(3024, 1964), Some((246, 160)));
        assert_eq!(display_thumbnail_size(1080, 1920), Some((90, 160)));
        assert_eq!(display_thumbnail_size(100, 60), Some((100, 60)), "a small screen is not blown up");
        assert_eq!(display_thumbnail_size(0, 1080), None);
    }

    #[test]
    fn thumbnail_pixels_round_trip_and_lying_sizes_are_refused() {
        let good = RemoteDisplayThumbnail::from_rgb(2, 1, &[1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(good.rgb_bytes(), Some(vec![1, 2, 3, 4, 5, 6]));
        assert!(RemoteDisplayThumbnail::from_rgb(2, 2, &[0; 6]).is_none());
        assert!(RemoteDisplayThumbnail::from_rgb(DISPLAY_THUMBNAIL_MAX_WIDTH + 1, 1, &vec![0; (DISPLAY_THUMBNAIL_MAX_WIDTH as usize + 1) * 3]).is_none());
        assert_eq!(RemoteDisplayThumbnail { w: 3, ..good.clone() }.rgb_bytes(), None);
        assert_eq!(RemoteDisplayThumbnail { rgb: Redacted::new("not base64!".into()), ..good }.rgb_bytes(), None);
        let largest = RemoteDisplayThumbnail::from_rgb(DISPLAY_THUMBNAIL_MAX_WIDTH, DISPLAY_THUMBNAIL_MAX_HEIGHT, &vec![7; (DISPLAY_THUMBNAIL_MAX_WIDTH * DISPLAY_THUMBNAIL_MAX_HEIGHT * 3) as usize]).unwrap();
        let message = HostToViewerMessage::DisplayThumbnail { display_id: 1, image: Some(largest) };
        assert!(encode_control_frame(&message).is_ok(), "the largest thumbnail fits in one control message");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_frame_round_trips_and_never_prints_pin_or_input() {
        let pin = ViewerToHostMessage::Pin { pin: Redacted::new("4821-zebra".into()) };
        let frame = encode_control_frame(&pin).unwrap();
        let len = control_frame_body_len([frame[0], frame[1], frame[2], frame[3]]).unwrap();
        assert_eq!(len, frame.len() - WIRE_LEN_PREFIX_BYTES);
        assert_eq!(&frame[4..], br#"{"type":"Pin","pin":"4821-zebra"}"#);
        let back: ViewerToHostMessage = decode_control_frame_body(&frame[4..]).unwrap();
        assert_eq!(back, pin);
        assert!(!format!("{back:?}").contains("4821"));

        let input: ViewerToHostMessage = decode_control_frame_body(
            br#"{"type":"Input","events":[{"t":"key","code":"KeyQ","down":true},{"t":"move","x":65535,"y":0},{"t":"button","n":0,"down":true},{"t":"wheel","dx":0,"dy":-120},{"t":"pen","p":1},{"t":"hangulToggle"},{"t":"secureAttention"}]}"#,
        )
        .unwrap();
        let ViewerToHostMessage::Input { events } = &input else { panic!("Input 이 아니다") };
        assert_eq!(events.expose().len(), 7);
        assert!(events.expose()[0] == RemoteInputEvent::Key { code: "KeyQ".into(), down: true, repeat: false });
        assert!(events.expose()[4] == RemoteInputEvent::Unknown);
        assert!(events.expose()[5] == RemoteInputEvent::HangulToggle);
        assert!(events.expose()[6] == RemoteInputEvent::SecureAttention);
        assert_eq!(retain_injectable_input_events(events.expose().clone()).0[4..], [RemoteInputEvent::HangulToggle, RemoteInputEvent::SecureAttention]);
        assert_eq!(serde_json::to_string(&RemoteInputEvent::SecureAttention).unwrap(), r#"{"t":"secureAttention"}"#);
        assert!(!format!("{input:?}").contains("KeyQ"));
        assert!(!format!("{:?}", events.expose()).contains("KeyQ"));

        // 숫자로 온 PIN — serde_json 의 문구에는 그 값이 들어가므로 오류에 싣지 않는다
        let err = decode_control_frame_body::<ViewerToHostMessage>(br#"{"type":"Pin","pin":7654321}"#).unwrap_err();
        assert!(!format!("{err:?} {err}").contains("7654321"));
    }

    #[test]
    fn unknown_message_types_and_values_are_tolerated() {
        let unknown: HostToViewerMessage = decode_control_frame_body(br#"{"type":"FutureThing","x":1}"#).unwrap();
        assert_eq!(unknown, HostToViewerMessage::Unknown);
        let denied: HostToViewerMessage = decode_control_frame_body(br#"{"type":"Denied","reason":"quota","extra":true}"#).unwrap();
        assert_eq!(denied, HostToViewerMessage::Denied { reason: RemoteDeniedReason::Unknown });
        let ack = HostToViewerMessage::HelloAck {
            minor: 0,
            app: None,
            permission: RemotePermission::Control,
            host_os: RemoteOs::Macos,
            displays: vec![RemoteDisplay { id: 1, width: 2560, height: 1440, primary: true, modes: Vec::new() }],
            notices: vec![RemoteHostNotice { kind: RemoteHostNoticeKind::PinFailuresSinceLastSession, detail: Some("3".into()) }],
            files: true,
            auto_approved: false,
            can_lock: false,
        };
        let json = String::from_utf8(encode_control_frame(&ack).unwrap()[4..].to_vec()).unwrap();
        assert_eq!(
            json,
            r#"{"type":"HelloAck","minor":0,"permission":"control","hostOs":"macos","displays":[{"id":1,"width":2560,"height":1440,"primary":true}],"notices":[{"kind":"pinFailuresSinceLastSession","detail":"3"}],"files":true}"#
        );
        let notice: HostToViewerMessage = decode_control_frame_body(br#"{"type":"HostNotice","kind":"noDisplay"}"#).unwrap();
        assert_eq!(notice, HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::NoDisplay, detail: None }));
        // 뷰어 창(TS)이 이 글자로 가른다 — 승격 창 · 보안 화면의 표시를 내리는 신호다
        let restored = HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::ControlRestored, detail: None });
        assert_eq!(&encode_control_frame(&restored).unwrap()[4..], br#"{"type":"HostNotice","kind":"controlRestored"}"#);
        let displays = HostToViewerMessage::Displays { displays: vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true, modes: Vec::new() }], capture_display_id: Some(0) };
        let frame = encode_control_frame(&displays).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"Displays","displays":[{"id":0,"width":1920,"height":1080,"primary":true}],"captureDisplayId":0}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), displays);
        // 번호 필드 전의 호스트
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(br#"{"type":"Displays","displays":[]}"#).unwrap(), HostToViewerMessage::Displays { displays: vec![], capture_display_id: None });
        // 뷰어 창(TS)이 이 글자로 가른다 — 옛 뷰어는 모르는 종류로 읽는다
        let moved = HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::DisplayMoved, detail: None });
        assert_eq!(&encode_control_frame(&moved).unwrap()[4..], br#"{"type":"HostNotice","kind":"displayMoved"}"#);
        // 유휴 끊김 — 뷰어 창(TS)이 "idle" 로 가른다. 이 사유 전의 뷰어는 모르는 사유(Unknown)로 읽고 세션은 그대로 끝난다
        let idle_bye = HostToViewerMessage::Bye { reason: RemoteSessionEndReason::Idle };
        assert_eq!(&encode_control_frame(&idle_bye).unwrap()[4..], br#"{"type":"Bye","reason":"idle"}"#);
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum ReasonBeforeIdle {
            HostStopped,
            #[serde(other)]
            Unknown,
        }
        assert_eq!(serde_json::from_str::<ReasonBeforeIdle>(r#""idle""#).unwrap(), ReasonBeforeIdle::Unknown);
    }

    #[test]
    fn clipboard_text_round_trips_redacted_and_old_peers_ignore_it() {
        let to_host = ViewerToHostMessage::ClipboardText { text: Redacted::new("secret 한글".into()) };
        let frame = encode_control_frame(&to_host).unwrap();
        assert_eq!(&frame[4..], r#"{"type":"ClipboardText","text":"secret 한글"}"#.as_bytes());
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), to_host);
        assert!(!format!("{to_host:?}").contains("secret"));
        let to_viewer = HostToViewerMessage::ClipboardText { text: Redacted::new("copied on host".into()) };
        let frame = encode_control_frame(&to_viewer).unwrap();
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), to_viewer);
        assert!(!format!("{to_viewer:?}").contains("copied"));

        // 이 메시지 전의 상대: 같은 모양(tag = "type" + Unknown)의 enum 이 ClipboardText 를 모르는 값으로 읽고, 다음 메시지는 그대로 읽는다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum PeerBeforeClipboard {
            Ping {
                nonce: u32,
            },
            #[serde(other)]
            Unknown,
        }
        assert_eq!(decode_control_frame_body::<PeerBeforeClipboard>(&frame[4..]).unwrap(), PeerBeforeClipboard::Unknown);
        assert_eq!(decode_control_frame_body::<PeerBeforeClipboard>(br#"{"type":"Ping","nonce":3}"#).unwrap(), PeerBeforeClipboard::Ping { nonce: 3 });
    }

    #[test]
    fn a_permission_change_round_trips_and_old_viewers_drop_it() {
        let changed = HostToViewerMessage::PermissionChanged { permission: RemotePermission::View };
        let frame = encode_control_frame(&changed).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"PermissionChanged","permission":"view"}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), changed);
        // 이 메시지 전의 뷰어(tag = "type" + Unknown 인 같은 모양)는 모르는 값으로 버린다 — 세션은 그대로다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum ViewerBeforePermissionChange {
            Ping {
                nonce: u32,
            },
            #[serde(other)]
            Unknown,
        }
        assert_eq!(decode_control_frame_body::<ViewerBeforePermissionChange>(&frame[4..]).unwrap(), ViewerBeforePermissionChange::Unknown);
    }

    #[test]
    fn a_cursor_shape_round_trips_and_old_viewers_drop_it() {
        let image = RemoteCursorImage::from_rgba(1, 2, 0, 1, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        let with_image = HostToViewerMessage::CursorShape { id: 7, image: Some(image.clone()), hidden: false };
        let frame = encode_control_frame(&with_image).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"CursorShape","id":7,"image":{"w":1,"h":2,"hotX":0,"hotY":1,"rgba":"AQIDBAUGBwg="}}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), with_image);
        assert_eq!(image.rgba_bytes(), Some(vec![1, 2, 3, 4, 5, 6, 7, 8]));
        // 이미 보낸 모양은 id 만 간다
        let id_only = encode_control_frame(&HostToViewerMessage::CursorShape { id: 7, image: None, hidden: false }).unwrap();
        assert_eq!(&id_only[4..], br#"{"type":"CursorShape","id":7}"#);
        // 숨은 커서(§10-P)는 hidden 만 싣는다 — 이 필드 전의 뷰어는 id 만 온 것으로 읽어 지금 모양을 그대로 둔다
        let hidden = HostToViewerMessage::CursorShape { id: 9, image: None, hidden: true };
        let frame_hidden = encode_control_frame(&hidden).unwrap();
        assert_eq!(&frame_hidden[4..], br#"{"type":"CursorShape","id":9,"hidden":true}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame_hidden[4..]).unwrap(), hidden);
        // 픽셀은 로그에 찍히지 않는다
        assert!(!format!("{with_image:?}").contains("AQID"));
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum ViewerBeforeCursorShape {
            Ping {
                nonce: u32,
            },
            #[serde(other)]
            Unknown,
        }
        assert_eq!(decode_control_frame_body::<ViewerBeforeCursorShape>(&frame[4..]).unwrap(), ViewerBeforeCursorShape::Unknown);
    }

    #[test]
    fn cursor_images_outside_the_size_hotspot_length_or_base64_rules_are_refused() {
        assert!(cursor_shape_fits(128, 128, 127, 127, 128 * 128 * 4));
        assert!(cursor_shape_fits(1, 1, 0, 0, 4));
        for (w, h, hot_x, hot_y, len) in [(0, 1, 0, 0, 0), (129, 1, 0, 0, 129 * 4), (1, 129, 0, 0, 129 * 4), (2, 2, 2, 0, 16), (2, 2, 0, 2, 16), (2, 2, 0, 0, 15), (2, 2, 0, 0, 17)] {
            assert!(!cursor_shape_fits(w, h, hot_x, hot_y, len), "{w}x{h} hot {hot_x},{hot_y} len {len}");
        }
        assert!(RemoteCursorImage::from_rgba(2, 2, 0, 0, &[0; 15]).is_none());
        let good = RemoteCursorImage::from_rgba(2, 1, 1, 0, &[9; 8]).unwrap();
        // 와이어로 온 값이 서로 어긋나면 픽셀을 내지 않는다
        let tampered = [
            RemoteCursorImage { w: 3, ..good.clone() },
            RemoteCursorImage { hot_x: 2, ..good.clone() },
            RemoteCursorImage { w: 200, h: 1, ..good.clone() },
            RemoteCursorImage { rgba: Redacted::new("not base64!".into()), ..good.clone() },
            RemoteCursorImage { rgba: Redacted::new("CQkJCQkJCQkJ".into()), ..good.clone() },
        ];
        for image in tampered {
            assert_eq!(image.rgba_bytes(), None, "{} x {} hot {}", image.w, image.h, image.hot_x);
        }
        assert_eq!(good.rgba_bytes(), Some(vec![9; 8]));
    }

    #[test]
    fn lock_requests_round_trip_and_old_peers_ignore_them() {
        let shapes = [
            (ViewerToHostMessage::LockHost, r#"{"type":"LockHost"}"#),
            (ViewerToHostMessage::LockOnEnd { on: true }, r#"{"type":"LockOnEnd","on":true}"#),
            (ViewerToHostMessage::LockOnEnd { on: false }, r#"{"type":"LockOnEnd","on":false}"#),
        ];
        // 이 메시지 전의 호스트(tag = "type" + Unknown 인 같은 모양)는 모르는 값으로 버린다 — 세션은 그대로다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum HostBeforeLock {
            Pause,
            #[serde(other)]
            Unknown,
        }
        for (message, expected) in shapes {
            let frame = encode_control_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[4..]).unwrap(), expected);
            assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), message);
            assert_eq!(decode_control_frame_body::<HostBeforeLock>(&frame[4..]).unwrap(), HostBeforeLock::Unknown);
        }
        // canLock 은 잠글 수 있을 때만 싣는다 — 이 필드 전의 호스트가 보낸 HelloAck 는 false(버튼 없음)로 읽힌다
        let ack = HostToViewerMessage::HelloAck { minor: 0, app: None, permission: RemotePermission::Control, host_os: RemoteOs::Windows, displays: vec![], notices: vec![], files: false, auto_approved: false, can_lock: true };
        let frame = encode_control_frame(&ack).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"HelloAck","minor":0,"permission":"control","hostOs":"windows","displays":[],"notices":[],"files":false,"canLock":true}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), ack);
        let old_ack: HostToViewerMessage = decode_control_frame_body(br#"{"type":"HelloAck","minor":0,"permission":"control","hostOs":"windows","displays":[],"notices":[]}"#).unwrap();
        assert!(matches!(old_ack, HostToViewerMessage::HelloAck { can_lock: false, .. }));
    }

    #[test]
    fn display_modes_ride_the_display_list_and_old_peers_ignore_the_mode_request() {
        // 모드가 있으면 싣고, 없으면(바꿀 길이 없는 백엔드 · 이 필드 전의 호스트) 싣지 않는다 — 옛 JSON 은 빈 목록으로 읽힌다
        let modes = vec![RemoteDisplayMode { width: 1600, height: 900 }, RemoteDisplayMode { width: 1024, height: 768 }];
        let displays = HostToViewerMessage::Displays { displays: vec![RemoteDisplay { id: 0, width: 1024, height: 768, primary: true, modes }], capture_display_id: None };
        let frame = encode_control_frame(&displays).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"Displays","displays":[{"id":0,"width":1024,"height":768,"primary":true,"modes":[{"width":1600,"height":900},{"width":1024,"height":768}]}]}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), displays);
        let old: HostToViewerMessage = decode_control_frame_body(br#"{"type":"Displays","displays":[{"id":0,"width":1024,"height":768,"primary":true}]}"#).unwrap();
        assert!(matches!(old, HostToViewerMessage::Displays { displays, .. } if displays[0].modes.is_empty()));

        let request = ViewerToHostMessage::SetDisplayMode { display_id: 1, width: 1600, height: 900 };
        let frame = encode_control_frame(&request).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"SetDisplayMode","displayId":1,"width":1600,"height":900}"#);
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), request);
        // 이 메시지 전의 호스트(tag = "type" + Unknown 인 같은 모양)는 모르는 값으로 버린다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum HostBeforeDisplayModes {
            Pause,
            #[serde(other)]
            Unknown,
        }
        assert_eq!(decode_control_frame_body::<HostBeforeDisplayModes>(&frame[4..]).unwrap(), HostBeforeDisplayModes::Unknown);
        // 실패 알림 — 뷰어 창(TS)이 이 글자로 가른다
        let failed = HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::DisplayModeFailed, detail: None });
        assert_eq!(&encode_control_frame(&failed).unwrap()[4..], br#"{"type":"HostNotice","kind":"displayModeFailed"}"#);
    }

    #[test]
    fn the_video_cursor_choice_rides_the_hello_and_old_hosts_ignore_the_change() {
        // 숨김을 청한 Hello 만 싣는다 — 필드 없는 Hello(이 필드 전의 뷰어)는 그린다
        let hello = ViewerToHostMessage::Hello { minor: 0, app: None, want: RemotePermission::Control, max_width: 1, max_height: 1, want_files: true, hide_video_cursor: true, screen_codecs: Vec::new(), video_mode: false, screen_codec_views: false, screen_profile: None };
        let frame = encode_control_frame(&hello).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"Hello","minor":0,"want":"control","maxWidth":1,"maxHeight":1,"wantFiles":true,"hideVideoCursor":true}"#);
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), hello);
        let old: ViewerToHostMessage = decode_control_frame_body(br#"{"type":"Hello","minor":0,"want":"control","maxWidth":1,"maxHeight":1,"wantFiles":true}"#).unwrap();
        assert!(matches!(old, ViewerToHostMessage::Hello { hide_video_cursor: false, .. }));

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum HostBeforeVideoCursor {
            Pause,
            #[serde(other)]
            Unknown,
        }
        for (message, expected) in [(ViewerToHostMessage::VideoCursor { on: false }, r#"{"type":"VideoCursor","on":false}"#), (ViewerToHostMessage::VideoCursor { on: true }, r#"{"type":"VideoCursor","on":true}"#)] {
            let frame = encode_control_frame(&message).unwrap();
            assert_eq!(std::str::from_utf8(&frame[4..]).unwrap(), expected);
            assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), message);
            assert_eq!(decode_control_frame_body::<HostBeforeVideoCursor>(&frame[4..]).unwrap(), HostBeforeVideoCursor::Unknown);
        }
    }

    #[test]
    fn the_viewer_keeps_only_sane_display_modes_from_the_host() {
        let mode = |width, height| RemoteDisplayMode { width, height };
        let mut displays = vec![RemoteDisplay {
            id: 0,
            width: 1920,
            height: 1080,
            primary: true,
            modes: [mode(0, 768), mode(1920, 1080), mode(DISPLAY_MODE_SIDE_MAX + 1, 900), mode(1280, 0), mode(1280, 720)].into_iter().chain((0..40).map(|n| mode(800 + n, 600))).collect(),
        }];
        retain_sane_display_modes(&mut displays);
        assert_eq!(displays[0].modes.len(), DISPLAY_MODES_MAX);
        assert_eq!(displays[0].modes[..3], [mode(1920, 1080), mode(1280, 720), mode(800, 600)]);
    }

    #[test]
    fn clipboard_text_must_be_non_empty_within_the_limit_and_fit_a_control_frame_once_escaped() {
        assert!(clipboard_text_is_sendable("a"));
        assert!(!clipboard_text_is_sendable(""));
        let at_limit = "가".repeat(CLIPBOARD_TEXT_MAX_BYTES / 3);
        assert!(clipboard_text_is_sendable(&at_limit));
        assert!(encode_control_frame(&ViewerToHostMessage::ClipboardText { text: Redacted::new(at_limit) }).is_ok());
        assert!(clipboard_text_is_sendable(&"a".repeat(CLIPBOARD_TEXT_MAX_BYTES)));
        assert!(!clipboard_text_is_sendable(&"a".repeat(CLIPBOARD_TEXT_MAX_BYTES + 1)));
        // 상한 안의 바이트 수여도 이스케이프하면 제어 프레임을 넘는다(\u0001 = 6바이트) — 보내면 쓰기 오류로 세션이 끊긴다
        let control_chars = "\u{1}".repeat(CLIPBOARD_TEXT_MAX_BYTES / 2);
        assert!(!clipboard_text_is_sendable(&control_chars));
        assert!(encode_control_frame(&ViewerToHostMessage::ClipboardText { text: Redacted::new(control_chars) }).is_err());
    }

    #[test]
    fn file_negotiation_fields_default_to_off_for_peers_that_predate_them() {
        // 파일 필드 전의 뷰어 · 호스트가 보낸 모양 그대로 — 둘 다 "파일 없음"으로 읽힌다
        let old_hello: ViewerToHostMessage = decode_control_frame_body(br#"{"type":"Hello","minor":0,"want":"control","maxWidth":3840,"maxHeight":2160}"#).unwrap();
        assert_eq!(old_hello, ViewerToHostMessage::Hello { minor: 0, app: None, want: RemotePermission::Control, max_width: 3840, max_height: 2160, want_files: false, hide_video_cursor: false, screen_codecs: Vec::new(), video_mode: false, screen_codec_views: false, screen_profile: None });
        let old_ack: HostToViewerMessage = decode_control_frame_body(br#"{"type":"HelloAck","minor":0,"permission":"control","hostOs":"windows","displays":[],"notices":[]}"#).unwrap();
        assert!(matches!(old_ack, HostToViewerMessage::HelloAck { files: false, auto_approved: false, .. }));
        // 바로 접속 세션만 싣는다 — 실은 값은 그대로 돌아온다
        let auto = HostToViewerMessage::HelloAck { minor: 0, app: None, permission: RemotePermission::Control, host_os: RemoteOs::Windows, displays: vec![], notices: vec![], files: true, auto_approved: true, can_lock: false };
        let frame = encode_control_frame(&auto).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"HelloAck","minor":0,"permission":"control","hostOs":"windows","displays":[],"notices":[],"files":true,"autoApproved":true}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), auto);
        let hello = ViewerToHostMessage::Hello { minor: 0, app: None, want: RemotePermission::View, max_width: 1, max_height: 1, want_files: true, hide_video_cursor: false, screen_codecs: Vec::new(), video_mode: false, screen_codec_views: false, screen_profile: None };
        let frame = encode_control_frame(&hello).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"Hello","minor":0,"want":"view","maxWidth":1,"maxHeight":1,"wantFiles":true}"#);
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), hello);
        // 상한만 다른 같은 모양의 프레임
        assert!(encode_wire_frame_within(&"x".repeat(100), 64).is_err());
        assert_eq!(wire_frame_body_len_within(65u32.to_le_bytes(), 64), Err(RemoteWireError::FrameTooLarge { len: 65, max: 64 }));
        assert_eq!(wire_frame_body_len_within(64u32.to_le_bytes(), 64), Ok(64));
    }

    #[test]
    fn frame_limits_are_enforced_before_the_body_is_read() {
        let over = (CONTROL_MESSAGE_MAX_BYTES as u32 + 1).to_le_bytes();
        assert!(matches!(control_frame_body_len(over), Err(RemoteWireError::FrameTooLarge { .. })));
        assert_eq!(control_frame_body_len((CONTROL_MESSAGE_MAX_BYTES as u32).to_le_bytes()), Ok(CONTROL_MESSAGE_MAX_BYTES));

        let len = encode_video_frame_len(1000).unwrap();
        assert_eq!(video_frame_payload_len(len), Ok(1000));
        assert_eq!(decode_video_frame_meta(encode_video_frame_meta(true, 123_456)), (true, 123_456));
        assert_eq!(decode_video_frame_meta(encode_video_frame_meta(false, u32::MAX)), (false, u32::MAX));
        let too_big = ((VIDEO_FRAME_MAX_BYTES + VIDEO_FRAME_META_BYTES + 1) as u32).to_le_bytes();
        assert!(matches!(video_frame_payload_len(too_big), Err(RemoteWireError::FrameTooLarge { .. })));
        assert!(matches!(video_frame_payload_len(5u32.to_le_bytes()), Err(RemoteWireError::FrameTooShort { .. })));
        assert!(encode_video_frame_len(VIDEO_FRAME_MAX_BYTES + 1).is_err());

        let header = RemoteVideoStreamHeader {
            run_id: 1,
            display_id: 0,
            width: 8192,
            height: 2160,
            fps: 60,
            rung: 0,
            boost: false,
            view: 0,
            avcc: RemoteVideoStreamHeader::encode_avcc(&[1, 0x64, 0, 0x0b]),
            screen: None,
        };
        assert_eq!(header.avcc_bytes().unwrap(), vec![1, 0x64, 0, 0x0b]);
        // boost 는 켜졌을 때만 싣는다 — 꺼진 머리는 이 필드 전과 같은 JSON 이고, 이 필드 전의 호스트가 보낸 머리는 false 로 읽힌다
        let plain = String::from_utf8(encode_control_frame(&header).unwrap()[4..].to_vec()).unwrap();
        assert!(!plain.contains("boost"), "{plain}");
        assert_eq!(decode_control_frame_body::<RemoteVideoStreamHeader>(plain.as_bytes()).unwrap(), header);
        let boosted = RemoteVideoStreamHeader { boost: true, ..header.clone() };
        let json = String::from_utf8(encode_control_frame(&boosted).unwrap()[4..].to_vec()).unwrap();
        assert!(json.contains(r#""rung":0,"boost":true,"avcc""#), "{json}");
        assert_eq!(decode_control_frame_body::<RemoteVideoStreamHeader>(json.as_bytes()).unwrap(), boosted);
        // 뷰어가 8192 를 선언해도 절대 상한(7680)이 이긴다
        assert!(!header.fits_viewer_limit(8192, 8192));
        assert!(RemoteVideoStreamHeader { width: 3840, ..header.clone() }.fits_viewer_limit(VIEWER_MAX_WIDTH_DEFAULT, VIEWER_MAX_HEIGHT_DEFAULT));
        assert!(!RemoteVideoStreamHeader { width: 3841, ..header }.fits_viewer_limit(VIEWER_MAX_WIDTH_DEFAULT, VIEWER_MAX_HEIGHT_DEFAULT));
    }

    #[test]
    fn only_injectable_input_events_survive() {
        let mut events = vec![
            RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false },
            RemoteInputEvent::Key { code: "NotAKey".into(), down: true, repeat: false },
            RemoteInputEvent::Button { n: 4, down: true },
            RemoteInputEvent::Button { n: 5, down: true },
            RemoteInputEvent::Unknown,
            RemoteInputEvent::Wheel { dx: 0, dy: 120 },
        ];
        let (kept, dropped) = retain_injectable_input_events(events.clone());
        assert_eq!((kept.len(), dropped), (3, 3));
        events.resize(INPUT_EVENTS_PER_BATCH_MAX + 10, RemoteInputEvent::Move { x: 1, y: 1 });
        let (kept, dropped) = retain_injectable_input_events(events);
        assert_eq!((kept.len(), dropped), (INPUT_EVENTS_PER_BATCH_MAX - 3, 13));
    }

    #[test]
    fn lock_state_rides_the_input_batch_and_an_older_host_drops_only_it() {
        let lock: RemoteInputEvent = serde_json::from_str(r#"{"t":"lockState","caps":true,"num":false}"#).unwrap();
        assert_eq!(lock, RemoteInputEvent::LockState { caps: Some(true), num: Some(false) });
        // 빠진 칸 · null = 맞추지 않는다
        assert_eq!(serde_json::from_str::<RemoteInputEvent>(r#"{"t":"lockState","caps":null}"#).unwrap(), RemoteInputEvent::LockState { caps: None, num: None });
        assert_eq!(serde_json::from_str::<RemoteInputEvent>(&serde_json::to_string(&lock).unwrap()).unwrap(), lock);
        assert_eq!(format!("{lock:?}"), "LockState");
        // 호스트 net · 도우미의 거르기를 지난다 — 속도 상한에서는 이벤트 한 건이다
        let key = RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false };
        assert_eq!(retain_injectable_input_events(vec![lock.clone(), key.clone()]), (vec![lock, key], 0));

        // 이 변형 전의 호스트(tag = "t" + Unknown 인 같은 모양)는 그것만 모르는 값으로 버리고 뒤의 키는 그대로 읽는다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "t", rename_all = "camelCase")]
        enum HostBeforeLockState {
            Key { code: String },
            #[serde(other)]
            Unknown,
        }
        let older: Vec<HostBeforeLockState> = serde_json::from_str(r#"[{"t":"lockState","caps":true,"num":false},{"t":"key","code":"KeyA","down":true}]"#).unwrap();
        assert_eq!(older, [HostBeforeLockState::Unknown, HostBeforeLockState::Key { code: "KeyA".into() }]);
    }

    #[test]
    fn logon_screen_reasons_and_notices_round_trip_and_old_viewers_read_unknown() {
        // 뷰어 창(TS)이 이 글자로 가른다
        let byes = [(RemoteSessionEndReason::HostHandover, r#"{"type":"Bye","reason":"hostHandover"}"#), (RemoteSessionEndReason::ConsoleUserChanged, r#"{"type":"Bye","reason":"consoleUserChanged"}"#)];
        for (reason, expected) in byes {
            let bye = HostToViewerMessage::Bye { reason };
            let frame = encode_control_frame(&bye).unwrap();
            assert_eq!(std::str::from_utf8(&frame[4..]).unwrap(), expected);
            assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), bye);
        }
        let notices = [(RemoteHostNoticeKind::LogonScreen, r#"{"type":"HostNotice","kind":"logonScreen"}"#), (RemoteHostNoticeKind::HandingOver, r#"{"type":"HostNotice","kind":"handingOver"}"#)];
        for (kind, expected) in notices {
            let notice = HostToViewerMessage::HostNotice(RemoteHostNotice { kind, detail: None });
            let frame = encode_control_frame(&notice).unwrap();
            assert_eq!(std::str::from_utf8(&frame[4..]).unwrap(), expected);
            assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), notice);
        }
        // 이 값들 전의 뷰어(rename_all + Unknown 인 같은 모양)는 모르는 값으로 읽는다 — 세션은 "알 수 없는 사유"로 끝나고 다시 접속하지 않는다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum ViewerBeforeLogonScreen {
            HostShutdown,
            #[serde(other)]
            Unknown,
        }
        for value in [r#""hostHandover""#, r#""consoleUserChanged""#, r#""logonScreen""#, r#""handingOver""#] {
            assert_eq!(serde_json::from_str::<ViewerBeforeLogonScreen>(value).unwrap(), ViewerBeforeLogonScreen::Unknown, "{value}");
        }
        assert_eq!(serde_json::from_str::<ViewerBeforeLogonScreen>(r#""hostShutdown""#).unwrap(), ViewerBeforeLogonScreen::HostShutdown);
    }

    #[test]
    fn the_capture_gave_up_notice_carries_its_cause_and_old_viewers_read_unknown() {
        // 뷰어 창(TS)의 `RemoteHostNoticeKind` 가 이 글자로 가른다
        let notice = HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::CaptureGaveUp, detail: Some("stc exit 101 (panic)".into()) });
        let frame = encode_control_frame(&notice).unwrap();
        assert_eq!(std::str::from_utf8(&frame[4..]).unwrap(), r#"{"type":"HostNotice","kind":"captureGaveUp","detail":"stc exit 101 (panic)"}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&frame[4..]).unwrap(), notice);
        // 이 값 전의 뷰어 — 알림 하나로 읽고(모르는 알림 문구), 세션은 그대로다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum ViewerBeforeCaptureGaveUp {
            NoDisplay,
            #[serde(other)]
            Unknown,
        }
        assert_eq!(serde_json::from_str::<ViewerBeforeCaptureGaveUp>(r#""captureGaveUp""#).unwrap(), ViewerBeforeCaptureGaveUp::Unknown);
    }

    #[test]
    fn screen_codec_fields_ride_only_when_set_and_old_hosts_drop_the_new_messages() {
        // 알린 Hello 만 싣는다 — 빈 값은 이 필드 전의 Hello 와 바이트가 같다(위의 커서 시험이 그 바이트를 본다)
        let hello = ViewerToHostMessage::Hello { minor: 0, app: None, want: RemotePermission::View, max_width: 1, max_height: 1, want_files: false, hide_video_cursor: false, screen_codecs: vec!["stc1".into()], video_mode: true, screen_codec_views: false, screen_profile: None };
        let frame = encode_control_frame(&hello).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"Hello","minor":0,"want":"view","maxWidth":1,"maxHeight":1,"wantFiles":false,"screenCodecs":["stc1"],"videoMode":true}"#);
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), hello);
        let plain = ViewerToHostMessage::Hello { minor: 0, app: None, want: RemotePermission::View, max_width: 1, max_height: 1, want_files: false, hide_video_cursor: false, screen_codecs: Vec::new(), video_mode: false, screen_codec_views: false, screen_profile: None };
        assert_eq!(&encode_control_frame(&plain).unwrap()[4..], br#"{"type":"Hello","minor":0,"want":"view","maxWidth":1,"maxHeight":1,"wantFiles":false}"#);

        // 이 메시지들 전의 호스트(tag = "type" + Unknown 인 같은 모양)는 모르는 값으로 버린다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum HostBeforeScreenCodec {
            Pause,
            #[serde(other)]
            Unknown,
        }
        let messages = [
            (ViewerToHostMessage::ScreenRequest { run_id: 3, drawn: 5, up_to: 9, viewer_ms: 14 }, &br#"{"type":"ScreenRequest","runId":3,"drawn":5,"upTo":9,"viewerMs":14}"#[..]),
            (ViewerToHostMessage::ScreenReset { run_id: 3 }, br#"{"type":"ScreenReset","runId":3}"#),
            (ViewerToHostMessage::VideoMode { on: true, screen_profile: None }, br#"{"type":"VideoMode","on":true}"#),
        ];
        for (message, expected) in messages {
            let frame = encode_control_frame(&message).unwrap();
            assert_eq!(&frame[4..], expected);
            assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), message);
            assert_eq!(decode_control_frame_body::<HostBeforeScreenCodec>(&frame[4..]).unwrap(), HostBeforeScreenCodec::Unknown);
        }

        // 화면 코덱 머리는 avcc 를 싣지 않는다 — H.264 머리(screen 없음)는 이 필드 전과 바이트가 같다
        let h264 = RemoteVideoStreamHeader { run_id: 1, display_id: 0, width: 2, height: 2, fps: 60, rung: 0, boost: false, view: 0, avcc: "AQ==".into(), screen: None };
        assert_eq!(&encode_control_frame(&h264).unwrap()[4..], br#"{"runId":1,"displayId":0,"width":2,"height":2,"fps":60,"rung":0,"avcc":"AQ=="}"#);
        let screen = RemoteVideoStreamHeader { avcc: String::new(), screen: Some(RemoteScreenStreamConfig::new("stc1", b"STC1")), ..h264 };
        let frame = encode_control_frame(&screen).unwrap();
        assert_eq!(&frame[4..], br#"{"runId":1,"displayId":0,"width":2,"height":2,"fps":60,"rung":0,"screen":{"codec":"stc1","streamHeader":"U1RDMQ=="}}"#);
        let decoded = decode_control_frame_body::<RemoteVideoStreamHeader>(&frame[4..]).unwrap();
        assert_eq!(decoded.screen.as_ref().unwrap().stream_header_bytes().unwrap(), b"STC1");
        assert_eq!(decoded, screen);
        let broken = RemoteScreenStreamConfig { codec: "stc1".into(), stream_header: "not base64!".into() };
        assert_eq!(broken.stream_header_bytes(), Err(RemoteWireError::InvalidScreenHeaderBase64));
    }

    #[test]
    fn extra_view_screen_codec_messages_ride_only_when_set_and_old_hosts_drop_them() {
        let hello = ViewerToHostMessage::Hello { minor: 0, app: None, want: RemotePermission::View, max_width: 1, max_height: 1, want_files: false, hide_video_cursor: false, screen_codecs: vec!["stc1".into()], video_mode: false, screen_codec_views: true, screen_profile: None };
        let frame = encode_control_frame(&hello).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"Hello","minor":0,"want":"view","maxWidth":1,"maxHeight":1,"wantFiles":false,"screenCodecs":["stc1"],"screenCodecViews":true}"#);
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), hello);

        // v0.29.0 호스트의 Hello 모양(이 필드 전): 모르는 필드를 버리고 Hello 를 그대로 받는다 — deny_unknown_fields 를 걸면 옛 호스트가 새 뷰어를 끊는다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type", rename_all_fields = "camelCase")]
        enum HostBeforeScreenCodecViews {
            Hello {
                minor: u16,
                want: RemotePermission,
                max_width: u32,
                max_height: u32,
                #[serde(default)]
                want_files: bool,
                #[serde(default)]
                hide_video_cursor: bool,
                #[serde(default)]
                screen_codecs: Vec<String>,
                #[serde(default)]
                video_mode: bool,
            },
            ScreenRequest {
                run_id: u32,
                drawn: u32,
                up_to: u32,
                viewer_ms: u32,
            },
            #[serde(other)]
            Unknown,
        }
        let old_hello = decode_control_frame_body::<HostBeforeScreenCodecViews>(&frame[4..]).unwrap();
        assert_eq!(old_hello, HostBeforeScreenCodecViews::Hello { minor: 0, want: RemotePermission::View, max_width: 1, max_height: 1, want_files: false, hide_video_cursor: false, screen_codecs: vec!["stc1".into()], video_mode: false });

        // 보조 화면 당김은 새 메시지라 옛 호스트가 주 화면 요청으로 잘못 읽지 않고 버린다
        let messages = [
            (ViewerToHostMessage::ViewScreenRequest { view: 1, run_id: 3, drawn: 5, up_to: 9, viewer_ms: 14 }, &br#"{"type":"ViewScreenRequest","view":1,"runId":3,"drawn":5,"upTo":9,"viewerMs":14}"#[..]),
            (ViewerToHostMessage::ViewScreenReset { view: 1, run_id: 3 }, br#"{"type":"ViewScreenReset","view":1,"runId":3}"#),
        ];
        for (message, expected) in messages {
            let frame = encode_control_frame(&message).unwrap();
            assert_eq!(&frame[4..], expected);
            assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), message);
            assert_eq!(decode_control_frame_body::<HostBeforeScreenCodecViews>(&frame[4..]).unwrap(), HostBeforeScreenCodecViews::Unknown);
        }
    }

    /// 옛 판(v0.28.0 · v0.29.0)과 서로 읽는가 — 아래 옛 모양은 `git show v0.29.0:src-tauri/remote/core/src/wire.rs` ·
    /// `git show v0.28.0:src-tauri/remote/core/src/wire.rs` 의 필드 목록을 그대로 옮겼다.
    #[test]
    fn old_viewers_and_hosts_still_read_each_other() {
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type", rename_all_fields = "camelCase")]
        enum HelloV029 {
            Hello {
                minor: u16,
                want: RemotePermission,
                max_width: u32,
                max_height: u32,
                #[serde(default)]
                want_files: bool,
                #[serde(default)]
                hide_video_cursor: bool,
                #[serde(default)]
                screen_codecs: Vec<String>,
                #[serde(default)]
                video_mode: bool,
            },
            #[serde(other)]
            Unknown,
        }
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type", rename_all_fields = "camelCase")]
        enum HelloV028 {
            Hello {
                minor: u16,
                want: RemotePermission,
                max_width: u32,
                max_height: u32,
                #[serde(default)]
                want_files: bool,
                #[serde(default)]
                hide_video_cursor: bool,
            },
            #[serde(other)]
            Unknown,
        }
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "camelCase")]
        enum DeniedReasonV029 {
            Busy,
            Rejected,
            Timeout,
            NoUi,
            #[serde(other)]
            Unknown,
        }
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type", rename_all_fields = "camelCase")]
        enum HostToViewerV029 {
            Denied {
                reason: DeniedReasonV029,
            },
            HelloAck {
                minor: u16,
                permission: RemotePermission,
                host_os: RemoteOs,
                displays: Vec<RemoteDisplay>,
                notices: Vec<RemoteHostNotice>,
                #[serde(default)]
                files: bool,
                #[serde(default)]
                auto_approved: bool,
                #[serde(default)]
                can_lock: bool,
            },
            #[serde(other)]
            Unknown,
        }

        // 새 뷰어의 Hello(app · minor 3 · 단계) → 옛 호스트는 모르는 필드를 버리고 Hello 로 받는다
        let hello = ViewerToHostMessage::Hello { minor: REMOTE_WIRE_MINOR, app: Some("0.30.0".into()), want: RemotePermission::Control, max_width: 3840, max_height: 2160, want_files: true, hide_video_cursor: false, screen_codecs: vec!["stc1".into()], video_mode: false, screen_codec_views: true, screen_profile: Some(RemoteScreenProfile::TextFirst) };
        let frame = encode_control_frame(&hello).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"Hello","minor":3,"app":"0.30.0","want":"control","maxWidth":3840,"maxHeight":2160,"wantFiles":true,"screenCodecs":["stc1"],"screenCodecViews":true,"screenProfile":"textFirst"}"#);
        assert_eq!(
            decode_control_frame_body::<HelloV029>(&frame[4..]).unwrap(),
            HelloV029::Hello { minor: 3, want: RemotePermission::Control, max_width: 3840, max_height: 2160, want_files: true, hide_video_cursor: false, screen_codecs: vec!["stc1".into()], video_mode: false }
        );
        assert_eq!(decode_control_frame_body::<HelloV028>(&frame[4..]).unwrap(), HelloV028::Hello { minor: 3, want: RemotePermission::Control, max_width: 3840, max_height: 2160, want_files: true, hide_video_cursor: false });

        // v0.29.0 뷰어가 실제로 보내는 Hello(그때의 코덱 이름 gsc1 그대로다) → 새 호스트는 app 없음으로 받는다. 같은 값을 새 타입으로 쓰면 같은 바이트다(relay_session 의 옛 뷰어 시험이 기댄다)
        let v029 = br#"{"type":"Hello","minor":0,"want":"view","maxWidth":3840,"maxHeight":2160,"wantFiles":true,"screenCodecs":["gsc1"]}"#;
        let read = ViewerToHostMessage::Hello { minor: 0, app: None, want: RemotePermission::View, max_width: 3840, max_height: 2160, want_files: true, hide_video_cursor: false, screen_codecs: vec!["gsc1".into()], video_mode: false, screen_codec_views: false, screen_profile: None };
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(v029).unwrap(), read);
        assert_eq!(&encode_control_frame(&read).unwrap()[4..], &v029[..]);

        // 새 호스트의 HelloAck(자기 minor · app) → 옛 뷰어는 app 을 버린다. 옛 호스트의 HelloAck → 새 뷰어는 app 없음
        let ack = HostToViewerMessage::HelloAck { minor: REMOTE_WIRE_MINOR, app: Some("0.30.0".into()), permission: RemotePermission::View, host_os: RemoteOs::Linux, displays: Vec::new(), notices: Vec::new(), files: false, auto_approved: false, can_lock: false };
        let frame = encode_control_frame(&ack).unwrap();
        assert_eq!(&frame[4..], br#"{"type":"HelloAck","minor":3,"app":"0.30.0","permission":"view","hostOs":"linux","displays":[],"notices":[],"files":false}"#);
        assert_eq!(
            decode_control_frame_body::<HostToViewerV029>(&frame[4..]).unwrap(),
            HostToViewerV029::HelloAck { minor: 3, permission: RemotePermission::View, host_os: RemoteOs::Linux, displays: Vec::new(), notices: Vec::new(), files: false, auto_approved: false, can_lock: false }
        );
        let old_ack: HostToViewerMessage = decode_control_frame_body(br#"{"type":"HelloAck","minor":0,"permission":"view","hostOs":"linux","displays":[],"notices":[]}"#).unwrap();
        assert!(matches!(old_ack, HostToViewerMessage::HelloAck { minor: 0, app: None, .. }));

        // 새 거절 사유 → 옛 뷰어는 Unknown("이 버전이 모르는 사유")으로 읽는다
        let denied = encode_control_frame(&HostToViewerMessage::Denied { reason: RemoteDeniedReason::PeerOutdated }).unwrap();
        assert_eq!(&denied[4..], br#"{"type":"Denied","reason":"peerOutdated"}"#);
        assert_eq!(decode_control_frame_body::<HostToViewerV029>(&denied[4..]).unwrap(), HostToViewerV029::Denied { reason: DeniedReasonV029::Unknown });
        assert_eq!(decode_control_frame_body::<HostToViewerMessage>(&denied[4..]).unwrap(), HostToViewerMessage::Denied { reason: RemoteDeniedReason::PeerOutdated });
    }

    /// [화면] 단계는 선택 필드로만 간다 — 이름 넷의 JSON, 단계 없는 옛 `VideoMode` · Hello 는 None, 모르는 이름은 `Unknown` → 글자 우선으로
    /// 읽어 접속이 끊기지 않는다. 옛 호스트(v0.29.0 의 `VideoMode { on }`)는 단계를 버리고 `on` 만 읽는다.
    #[test]
    fn screen_profiles_travel_as_optional_fields_and_unknown_names_read_as_text_first() {
        let names = [
            (RemoteScreenProfile::TextFirst, "textFirst"),
            (RemoteScreenProfile::VideoSharp, "videoSharp"),
            (RemoteScreenProfile::VideoSmooth, "videoSmooth"),
            (RemoteScreenProfile::SlowLink, "slowLink"),
        ];
        for (profile, name) in names {
            let message = ViewerToHostMessage::VideoMode { on: false, screen_profile: Some(profile) };
            let frame = encode_control_frame(&message).unwrap();
            assert_eq!(String::from_utf8(frame[4..].to_vec()).unwrap(), format!(r#"{{"type":"VideoMode","on":false,"screenProfile":"{name}"}}"#));
            assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(&frame[4..]).unwrap(), message);
            assert_eq!(profile.known(), profile);
            assert_eq!(profile.is_text_first(), profile == RemoteScreenProfile::TextFirst);
        }
        // 단계 없는 옛 VideoMode · 모르는 단계
        assert_eq!(decode_control_frame_body::<ViewerToHostMessage>(br#"{"type":"VideoMode","on":true}"#).unwrap(), ViewerToHostMessage::VideoMode { on: true, screen_profile: None });
        let newer = decode_control_frame_body::<ViewerToHostMessage>(br#"{"type":"VideoMode","on":false,"screenProfile":"videoUltra"}"#).unwrap();
        assert_eq!(newer, ViewerToHostMessage::VideoMode { on: false, screen_profile: Some(RemoteScreenProfile::Unknown) });
        assert!(RemoteScreenProfile::Unknown.is_text_first());
        assert_eq!(RemoteScreenProfile::Unknown.known(), RemoteScreenProfile::TextFirst);
        let hello = decode_control_frame_body::<ViewerToHostMessage>(br#"{"type":"Hello","minor":3,"want":"view","maxWidth":1,"maxHeight":1,"screenProfile":"videoUltra"}"#).unwrap();
        assert!(matches!(hello, ViewerToHostMessage::Hello { screen_profile: Some(RemoteScreenProfile::Unknown), .. }), "{hello:?}");

        // v0.29.0 호스트의 VideoMode 모양 — 단계를 버리고 on 만 본다
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "type")]
        enum VideoModeV029 {
            VideoMode {
                on: bool,
            },
            #[serde(other)]
            Unknown,
        }
        let frame = encode_control_frame(&ViewerToHostMessage::VideoMode { on: true, screen_profile: Some(RemoteScreenProfile::VideoSmooth) }).unwrap();
        assert_eq!(decode_control_frame_body::<VideoModeV029>(&frame[4..]).unwrap(), VideoModeV029::VideoMode { on: true });
    }

    /// 상대가 알린 앱 판은 판 글자만 · 32자까지 받는다 — 문구 · 로그 · remote-hosts.json 에 들어간다.
    #[test]
    fn peer_app_versions_keep_only_version_characters() {
        assert_eq!(remote_peer_app_version(Some("0.30.0")), Some("0.30.0".into()));
        assert_eq!(remote_peer_app_version(Some("0.30.0-beta.1+x")), Some("0.30.0-beta.1+x".into()));
        assert_eq!(remote_peer_app_version(Some(&"1".repeat(REMOTE_PEER_APP_MAX_CHARS))), Some("1".repeat(REMOTE_PEER_APP_MAX_CHARS)));
        for bad in ["", "0.30.0 beta", "0.30.0\n", "0.30\u{202E}", "<0.30.0>", "0.30.0/../x"] {
            assert_eq!(remote_peer_app_version(Some(bad)), None, "{bad:?}");
        }
        assert_eq!(remote_peer_app_version(Some(&"1".repeat(REMOTE_PEER_APP_MAX_CHARS + 1))), None);
        assert_eq!(remote_peer_app_version(None), None);
    }
}
