//! 뷰어 net(`gitpervisor-remote-net --viewer`) 링크와 뷰어 창의 커맨드 가드
//! (DOCS/remote-desktop-design.md §6.5 · §9.2 · §9.3 · §11.4).
//!
//! GUI 는 뷰어 net 을 자식으로 띄워 그 stdout 프레임을 뷰어 창의 Channel 로 옮기고, 창이 보낸 것을 stdin 으로 넘길 뿐이다 —
//! 인터넷 바이트를 푸는 것은 저쪽 프로세스다(메인 exe 는 네트워크 크레이트를 링크하지 않는다).
//!
//! 접속은 앱당 하나다(창이 싱글턴). 뷰어 키가 설치본당 하나라, 같은 키의 프로세스 둘이 한 릴레이에 붙으면 먼저 붙은 쪽이
//! 수신을 잃는다(§9.3) — 그래서 새 접속은 앞 프로세스가 끝난 뒤에만 띄운다.
//!
//! 뷰어 창은 상대가 보낸 비트스트림을 푸는 창이다(T11). 디코더 결함으로 그 창의 스크립트 실행을 얻어도 닿는 곳을 좁히려고
//! 둘을 한다: 그 창이 부를 수 있는 앱 커맨드는 `REMOTE_VIEWER_WINDOW_COMMANDS` 뿐이고, 접속 대상은 메인 창이 창을 열 때
//! 묶어 둔 것으로만 정해진다(커맨드 인자로 받지 않는다).

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, GuiToViewerNetMessage, LocalFrameError, LocalFrameKind,
    RemoteViewerDisconnectReason, RemoteViewerLinkState, ViewerNetToGuiMessage,
};
use gpv_remote_core::peer_text::{sanitize_peer_text, PEER_TEXT_MAX_CHARS};
use gpv_remote_core::wire::{RemoteHostNotice, RemotePermission, VIDEO_FRAME_META_BYTES, VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT};
use tauri::ipc::{Channel, Response};
use tauri::Manager;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_remote;
use crate::remote_host_link::{read_local_frame, remote_binary_paths, remote_dev_tools, remote_net_stderr_line_for_log, wait_or_kill_remote_child};

/// **`float-` · `doc-` 로 시작하면 안 된다** — Destroyed 훅의 float 분기는 라벨 뒷부분을 PTY id 로 보고 세션을 죽이고,
/// capabilities/default.json 의 `float-*` · `doc-*` 는 이 창에 플러그인 권한을 통째로 준다(구조 테스트가 본다).
pub(crate) const REMOTE_VIEWER_WINDOW_LABEL: &str = "remote-viewer";

/// 뷰어 창이 부를 수 있는 앱 커맨드 — **이름 목록**이다. 접두사(`remote_viewer_`)로 걸면 저장된 PC 의 릴레이 URL 을 바꾸는
/// `remote_viewer_edit_host` 와 그 형제들이 같이 열린다. 여기 더하는 커맨드는 "뷰어 창의 지금 접속"에만 작용해야 한다.
pub(crate) const REMOTE_VIEWER_WINDOW_COMMANDS: [&str; 10] = [
    "remote_viewer_bootstrap",
    "remote_viewer_connect",
    "remote_viewer_input",
    "remote_viewer_frames_done",
    "remote_viewer_release_all",
    "remote_viewer_pause",
    "remote_viewer_resume",
    "remote_viewer_select_display",
    "remote_viewer_disconnect",
    "remote_viewer_close_window",
];

/// 두 원격 실행 파일(remote/bins)은 빌드할 때 이 패키지의 버전을 읽어 같은 값을 쓴다(remote/bins/build.rs) —
/// 로컬 연결의 첫 프레임(`Version`)으로 맞춰 본다(§8.5).
const REMOTE_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 창이 "다 봤다"고 돌려주지 않은 메시지(영상 프레임 · JSON)가 이만큼을 넘으면 뷰어 net 의 출력을 읽지 않는다(§6.5 — M0 실측으로
/// 유효한 값). 검사 뒤에 한 건이 더 나가므로 실제 최대는 이 값 + 메시지 한 건이다.
const VIEWER_VIDEO_UNFINISHED_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// 상한에 걸린 채 이만큼 `frames_done` 이 없으면 세션을 끊는다. 렌더러가 죽어도 `Channel::send` 는 오류를 내지 않아
/// (M0 V5) 이것 없이는 영원히 기다린다. 값은 가정이다 — 창은 다 본 바이트가 있으면 250ms 마다 보고한다.
const VIEWER_FRAMES_DONE_STALL_TIMEOUT: Duration = Duration::from_secs(10);
/// 새로 복사한 exe 의 첫 실행은 백신 검사로 몇 초 걸릴 수 있다(호스트 net 과 같은 값).
const VIEWER_NET_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// `Stop` 을 보내고 stdin 을 닫은 뒤 뷰어 net 이 호스트에 Bye 를 보내고 스스로 끝나기를 기다리는 시간. 넘기면 kill —
/// 다음 접속과 업데이터가 이 프로세스가 사라지기를 기다린다.
const VIEWER_NET_EXIT_GRACE: Duration = Duration::from_secs(2);
/// 뷰어 net 으로 가는 메시지 대기열. 차면 커맨드는 기다리지 않고 실패한다.
const VIEWER_NET_COMMAND_QUEUE: usize = 64;
/// 뷰어 net 이 1초에 올릴 수 있는 JSON 메시지 수 — 넘으면 세션을 끊는다. 정상 세션은 초당 한두 건이다(경로·RTT 가 1초에 한 번,
/// 상태 · 영상 머리 · 알림은 드물다). 바이트 상한만으로는 못 막는다: 1KiB 미만 메시지는 건마다 메인 이벤트 루프의 eval 이 되고
/// (tauri `ipc/channel.rs`) 그 루프는 모든 창이 같이 쓰는데, 수십 바이트짜리는 8MiB 안에 십수만 건이 선다.
/// 뷰어 net 도 호스트의 알림 · 영상 run 빈도를 스스로 거른다 — 이 값은 그 위의 두 번째 겹이라, 그쪽이 통과시키는 몰림(10초 몫이
/// 한꺼번에 와도 백수십 건)에는 닿지 않게 넉넉히 잡았다.
const VIEWER_LINK_MESSAGES_PER_SECOND_MAX: u32 = 256;
/// 창으로 가는 메시지(영상 · JSON 전부)의 1초 건수. 넘으면 **끊지 않고** 다음 1초까지 읽기를 미룬다 — 쉬는 동안 뷰어 net · QUIC 수신 창 ·
/// 호스트 송신이 차례로 막힌다. 위의 JSON 상한이 못 보는 것을 막는다: 1KiB 미만 영상 프레임도 건마다 메인 이벤트 루프의 eval 이고,
/// 십수 바이트짜리 유효 프레임은 8MiB 안에 수십만 건이 선다.
/// 값은 60fps 의 5배다(가정 — 실측 없음). 정상 세션은 초당 60장 + JSON 한두 건이고, 뷰어 net 이 한꺼번에 넘길 수 있는 JSON(10초 몫
/// 80건)이 겹쳐도 140건이라 닿지 않는다. 닿는 것은 역압이 풀린 직후의 몰림뿐이고, 그때도 밀린 프레임을 실시간의 4배(초당 240장)로
/// 따라잡는다 — 10초 치(600장)가 2.5초. JSON 상한보다는 커야 한다: 작으면 JSON 폭주가 여기서 늦춰져 그 상한에 영영 닿지 않는다.
const VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX: u32 = 300;
const _: () = assert!(VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX > VIEWER_LINK_MESSAGES_PER_SECOND_MAX);
/// 창이 큐에서 가져갔는지 다시 보는 간격 — 가져가는 것(Tauri 안의 fetch)은 읽기 스레드를 깨워 주지 않는다.
const VIEWER_WINDOW_QUEUE_POLL: Duration = Duration::from_millis(50);

// ── 뷰어 창의 커맨드 가드 ────────────────────────────────────────────────────

fn remote_viewer_window_may_call(webview_label: &str, window_label: &str, command: &str) -> bool {
    // 창 라벨도 본다 — 그 창에 얹힌 다른 webview 가 있어도 같은 제한 아래에 둔다
    let from_viewer_window = webview_label == REMOTE_VIEWER_WINDOW_LABEL || window_label == REMOTE_VIEWER_WINDOW_LABEL;
    !from_viewer_window || REMOTE_VIEWER_WINDOW_COMMANDS.contains(&command)
}

/// `generate_handler!` 를 한 겹 감싼다: 뷰어 창이 부른 것은 허용 목록의 이름만 통과시킨다.
///
/// 이 앱은 `AppManifest` 를 쓰지 않아 앱 커맨드가 모든 창에 열려 있다 — 가드는 여기 한 곳이다. 플러그인 커맨드
/// (`plugin:…`)는 이 핸들러를 지나지 않고 capability 가 막는다(tauri-2.11.2 `webview/mod.rs` `on_message`: 플러그인은
/// `extend_api`, 앱 커맨드만 `run_invoke_handler`). 큰 Channel 메시지를 가져가는 `plugin:__TAURI_CHANNEL__|fetch` 도 그 경로라
/// 여기서 막히지 않는다 — 막으면 영상 프레임이 전부 멎는다.
pub(crate) fn guard_remote_viewer_window_commands<R: tauri::Runtime>(
    app_commands: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        // 앱의 모든 invoke 가 여기를 지난다(터미널 입력 포함) — 라벨은 빌려서만 본다
        let allowed = {
            let webview = invoke.message.webview_ref();
            let window = webview.window_ref();
            remote_viewer_window_may_call(webview.label(), window.label(), invoke.message.command())
        };
        if allowed {
            return app_commands(invoke);
        }
        // 이름은 그 창의 스크립트가 고른 문자열이다 — 로그와 오류 문구에 넣기 전에 줄바꿈·제어 문자를 지우고 자른다
        let command = sanitize_peer_text(invoke.message.command(), 80);
        log::warn!("[remote-viewer] window command blocked: {command}");
        invoke.resolver.reject(IpcError::new(ErrorCode::PermissionDenied, text_remote::remote_viewer_command_not_allowed(&command)));
        true
    }
}

// ── 영상 역압 ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ViewerVideoProgress {
    sent_bytes: u64,
    finished_bytes: u64,
    /// 창이 마지막으로 그린 프레임 `(run_id, ts_ms)` 과 그때의 디코드 대기 수 — 세션이 끝날 때 로그에 남긴다.
    last_drawn: Option<(u32, u32)>,
    decode_queue: u32,
    /// 세션을 끝내는 중이다 — 창에 더 보내지 않고 뷰어 net 의 출력만 비운다.
    ending: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum ViewerVideoRoom {
    Open,
    Ending,
    /// 상한에 걸린 채 `frames_done` 이 기한 동안 오지 않았다.
    Stalled,
}

/// 창이 "다 봤다"고 돌려주지 않은 Channel 메시지의 바이트(§6.5) — 영상 프레임만이 아니라 JSON 도 센다(영상 머리는 256KiB 까지
/// 온다). Tauri 의 Channel 은 1KiB 이상 메시지를 상한 없는 큐에 넣고 WebView 가 가져가기를 기다린다 — 막지 않으면 느린(또는 죽은)
/// 렌더러 몫이 터미널을 전부 쥔 이 프로세스에 쌓인다.
/// 호스트의 선의(품질 하향)에 기대지 않고, 읽기를 멈춰 뷰어 net → QUIC 수신 창 → 호스트 송신을 차례로 막는다.
#[derive(Default)]
struct ViewerVideoBackpressure {
    progress: Mutex<ViewerVideoProgress>,
    progress_changed: Condvar,
}

impl ViewerVideoBackpressure {
    fn progress(&self) -> MutexGuard<'_, ViewerVideoProgress> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn note_sent(&self, bytes: u64) {
        let mut progress = self.progress();
        progress.sent_bytes = progress.sent_bytes.saturating_add(bytes);
    }

    fn note_finished(&self, bytes: u64, last_drawn: Option<(u32, u32)>, decode_queue: u32) {
        let mut progress = self.progress();
        // 보낸 것보다 많이 끝냈다고는 쳐 주지 않는다 — 창이 숫자를 부풀려 상한을 미리 벌어 두지 못하게
        progress.finished_bytes = progress.finished_bytes.saturating_add(bytes).min(progress.sent_bytes);
        // 호출은 순서가 뒤바뀌어 도착할 수 있다 — 가장 새 프레임만 남긴다
        if last_drawn.is_some_and(|drawn| progress.last_drawn.is_none_or(|known| drawn >= known)) {
            progress.last_drawn = last_drawn;
            progress.decode_queue = decode_queue;
        }
        drop(progress);
        self.progress_changed.notify_all();
    }

    fn start_ending(&self) {
        self.progress().ending = true;
        self.progress_changed.notify_all();
    }

    fn is_ending(&self) -> bool {
        self.progress().ending
    }

    /// 다음 프레임을 읽어도 되는가. 둘 다 상한 아래여야 한다: 창이 끝냈다고 보고하지 않은 바이트(정직한 창의 느린 디코드를 본다)와
    /// `window_queue_bytes` — Tauri 큐에 남아 창이 아직 가져가지 않은 바이트. 뒤의 것은 Rust 가 세므로 창이 거짓으로 "끝냈다"고
    /// 해도 줄지 않는다(보고만 보면 탈취된 창이 상한을 풀어 이 프로세스의 메모리를 끝없이 키운다).
    /// 걸려 있으면 기다린다 — 기한은 보고가 오거나 큐가 줄 때마다 다시 잰다(느리지만 나아가는 창을 끊지 않는다).
    fn wait_for_room(&self, stall_timeout: Duration, window_queue_bytes: &impl Fn() -> u64) -> ViewerVideoRoom {
        let mut progress = self.progress();
        let mut last_advance = (Instant::now(), progress.finished_bytes, u64::MAX);
        loop {
            if progress.ending {
                return ViewerVideoRoom::Ending;
            }
            let queued = window_queue_bytes();
            if progress.sent_bytes - progress.finished_bytes <= VIEWER_VIDEO_UNFINISHED_MAX_BYTES && queued <= VIEWER_VIDEO_UNFINISHED_MAX_BYTES {
                return ViewerVideoRoom::Open;
            }
            if progress.finished_bytes != last_advance.1 || queued < last_advance.2 {
                last_advance = (Instant::now(), progress.finished_bytes, queued);
            }
            let Some(left) = stall_timeout.checked_sub(last_advance.0.elapsed()).filter(|left| !left.is_zero()) else {
                return ViewerVideoRoom::Stalled;
            };
            progress = self.progress_changed.wait_timeout(progress, left.min(VIEWER_WINDOW_QUEUE_POLL)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// 건수 상한에 걸린 만큼 쉰다. 끝내기가 깨운다 — 쉬는 동안에는 뷰어 net 의 출력을 비우지 못해 그 net 이 Stop 을 늦게 본다.
    /// 돌려주는 값: 끝내는 중인가(그러면 창에 더 보내지 않는다).
    fn pause_unless_ending(&self, pause: Duration) -> bool {
        let wake_at = Instant::now() + pause;
        let mut progress = self.progress();
        while !progress.ending {
            let Some(left) = wake_at.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()) else {
                break;
            };
            progress = self.progress_changed.wait_timeout(progress, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        progress.ending
    }
}

/// 창으로 가는 메시지의 1초 건수(`VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX`) — 넘는 건을 얼마나 미뤄야 하는지만 답한다.
// ponytail: 고정 창이라 경계에 걸치면 상한의 2배까지 이어서 나간다 — 막으려는 것은 초당 수만 건이라 충분하다. 더 고르게 하려면 토큰 버킷으로.
#[derive(Default)]
struct ViewerWindowMessagePace {
    window_started: Option<Instant>,
    in_window: u32,
}

impl ViewerWindowMessagePace {
    /// 지금 한 건을 보내려면 얼마나 쉬어야 하는가. 쉬어야 하는 건은 다음 1초의 첫 건으로 센다(부른 쪽이 그만큼 쉬고 보낸다).
    fn delay_before_next(&mut self, now: Instant) -> Duration {
        let second = Duration::from_secs(1);
        match self.window_started {
            Some(started) if now.duration_since(started) < second => {
                if self.in_window < VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX {
                    self.in_window += 1;
                    return Duration::ZERO;
                }
                let next_window = started + second;
                (self.window_started, self.in_window) = (Some(next_window), 1);
                next_window.duration_since(now)
            }
            _ => {
                (self.window_started, self.in_window) = (Some(now), 1);
                Duration::ZERO
            }
        }
    }
}

/// 1초 창 안에 뷰어 net 이 올린 JSON 메시지 수(`VIEWER_LINK_MESSAGES_PER_SECOND_MAX`).
// ponytail: 고정 창이라 경계에 걸치면 상한의 2배까지 이어서 지나간다 — 막으려는 것은 초당 수만 건이라 충분하다. 더 좁혀야 하면 토큰 버킷으로.
#[derive(Default)]
struct ViewerLinkMessageRate {
    window_started: Option<Instant>,
    in_window: u32,
}

impl ViewerLinkMessageRate {
    fn allows_one_more(&mut self, now: Instant) -> bool {
        if self.window_started.is_none_or(|started| now.duration_since(started) >= Duration::from_secs(1)) {
            self.window_started = Some(now);
            self.in_window = 0;
        }
        self.in_window = self.in_window.saturating_add(1);
        self.in_window <= VIEWER_LINK_MESSAGES_PER_SECOND_MAX
    }
}

// ── 창에 묶인 대상과 세션 ────────────────────────────────────────────────────

/// 뷰어 창이 붙을 대상 — 메인 창이 `open_remote_viewer_window` 로 정한다. `host_id` 는 저장된 PC 의 키다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteViewerTarget {
    pub host_id: String,
    pub want: RemotePermission,
}

struct ViewerNetSession {
    connect_seq: u64,
    process: Child,
    to_net: mpsc::SyncSender<Vec<u8>>,
    video: Arc<ViewerVideoBackpressure>,
    /// 이 접속을 건 창이 Tauri 큐에서 가져가지 않은 것을 버리고 그 수를 돌려준다. 창이 사라진 뒤에도 된다(라벨로 지운다).
    discard_window_queue: Box<dyn Fn() -> usize + Send>,
}

struct ViewerLink {
    target: Option<RemoteViewerTarget>,
    session: Option<ViewerNetSession>,
    connects_begun: u64,
    /// 이 번호까지의 접속 시도는 취소됐다(창이 닫혔다 · 대상이 바뀌었다 · 앱이 끝난다). 뷰어 net 을 띄우는 중이던 시도가
    /// 뒤늦게 세션을 들여놓으면 볼 창이 없는 접속이 남는다.
    connects_cancelled_through: u64,
}

impl ViewerLink {
    fn connect_is_cancelled(&self, connect_seq: u64) -> bool {
        connect_seq <= self.connects_cancelled_through
    }

    /// 진행 중인 접속 시도를 취소하고 지금 세션을 떼어 준다 — 끝내기(뷰어 net 의 종료를 기다린다)는 락 밖에서 한다.
    fn cancel_connects_in_flight(&mut self) -> Option<ViewerNetSession> {
        // 내려가지는 않는다 — 앱 종료 정리가 올려 둔 값을, 그 뒤에 닫히는 창의 Destroyed 훅이 되돌리면 안 된다
        self.connects_cancelled_through = self.connects_cancelled_through.max(self.connects_begun);
        self.session.take()
    }
}

/// **이 락을 쥔 채 기다리지 않는다** — 창의 Destroyed 훅(메인 이벤트 루프)과 초당 수십 번 오는 입력·`frames_done` 이 같이 쓴다.
static VIEWER_LINK: Mutex<ViewerLink> = Mutex::new(ViewerLink { target: None, session: None, connects_begun: 0, connects_cancelled_through: 0 });
/// 접속은 한 번에 하나만 띄운다 — 앞 뷰어 net 이 끝나기 전에 같은 키의 다음 것이 릴레이에 붙지 않게.
static VIEWER_CONNECT_GATE: Mutex<()> = Mutex::new(());

fn viewer_link() -> MutexGuard<'static, ViewerLink> {
    VIEWER_LINK.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn bound_remote_viewer_target() -> Option<RemoteViewerTarget> {
    viewer_link().target.clone()
}

/// 뷰어 창이 붙을 대상을 정한다. 앞 대상으로 가던 접속은 끝낸다(끝날 때까지 기다린다 — 메인 스레드에서 부르지 않는다).
/// 창이 닫혀도 대상은 지우지 않는다: 지우는 쪽(Destroyed 훅)과 곧바로 다시 여는 쪽의 순서가 엇갈리면 새 창이 대상을 잃는다.
pub(crate) fn bind_remote_viewer_target(target: RemoteViewerTarget) {
    let previous = {
        let mut link = viewer_link();
        link.target = Some(target);
        link.cancel_connects_in_flight()
    };
    if let Some(previous) = previous {
        end_viewer_net_session(previous);
    }
}

fn take_viewer_net_session_if_current(connect_seq: u64) -> Option<ViewerNetSession> {
    viewer_link().session.take_if(|session| session.connect_seq == connect_seq)
}

// ── 뷰어 net 프로세스 ────────────────────────────────────────────────────────

fn viewer_net_args(key_file: &Path, local_test_relay: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--viewer".into(), "--key-file".into(), key_file.into()];
    if local_test_relay {
        // 로컬 테스트 릴레이는 자체 서명 인증서다 — 이 플래그는 dev 피처로 빌드한 net 에만 있다
        args.push("--dev-insecure-relay".into());
    }
    args
}

fn stop_viewer_net_process(process: &mut Child) {
    if let Err(e) = process.kill().and_then(|()| process.wait().map(|_| ())) {
        log::warn!("[remote-viewer] could not stop viewer net (pid {}): {e}", process.id());
    }
}

/// 뷰어 net 을 띄우고 `Version` 을 맞춰 본 뒤 `Start` 까지 보낸 세션. 이후 진행은 전부 `to_window` 로 간다.
fn start_viewer_net_session(window: &tauri::Webview, connect_seq: u64, target: &RemoteViewerTarget, to_window: Channel<Response>) -> Result<ViewerNetSession, IpcError> {
    let app = window.app_handle();
    let host = crate::commands::saved_remote_viewer_host(app, &target.host_id)?;
    let start = GuiToViewerNetMessage::Start {
        host: crate::commands::saved_remote_viewer_host_address(&host)?,
        want: target.want,
        max_width: VIEWER_MAX_WIDTH_DEFAULT,
        max_height: VIEWER_MAX_HEIGHT_DEFAULT,
        // macOS 키체인(M1c)이 붙기 전에는 세 OS 모두 뷰어 net 이 키 파일을 읽는다
        viewer_key: None,
    };
    let net_exe = remote_binary_paths(app)?.net;
    let key_file = crate::commands::remote_viewer_key_file(app)?;
    let mut command = Command::new(&net_exe);
    command
        .args(viewer_net_args(&key_file, remote_dev_tools()?.uses_local_test_relay()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let spawn_failed = |e: &dyn std::fmt::Display| IpcError::new(ErrorCode::Io, text_remote::remote_viewer_net_spawn_failed(&net_exe.display(), e));
    let mut process = command.spawn().map_err(|e| spawn_failed(&e))?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (process.stdin.take(), process.stdout.take(), process.stderr.take()) else {
        stop_viewer_net_process(&mut process);
        return Err(spawn_failed(&"stdio pipes were not created"));
    };
    // 첫 프레임은 Version, 이어서 Start — 버전이 다르면 뷰어 net 은 Start 를 읽지 않고 끝난다
    let opened = encode_local_version_frame(REMOTE_APP_VERSION)
        .and_then(|mut frames| {
            frames.extend(encode_local_json_frame(&start)?);
            Ok(frames)
        })
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        .and_then(|frames| stdin.write_all(&frames))
        .and_then(|()| stdin.flush());
    if let Err(e) = opened {
        stop_viewer_net_process(&mut process);
        return Err(IpcError::new(ErrorCode::Network, text_remote::remote_viewer_net_bad_handshake(&e)));
    }

    let video = Arc::new(ViewerVideoBackpressure::default());
    let (version_tx, version_rx) = mpsc::channel();
    let (to_net, from_window) = mpsc::sync_channel::<Vec<u8>>(VIEWER_NET_COMMAND_QUEUE);
    let (reader_app, reader_video, reader_window, host_id) = (app.clone(), video.clone(), window.clone(), target.host_id.clone());
    std::thread::spawn(move || {
        forward_viewer_net_output(
            stdout,
            |bytes| send_to_viewer_window(&to_window, bytes),
            || reader_window.pending_channel_data_bytes() as u64,
            &reader_video,
            connect_seq,
            || crate::commands::mark_remote_viewer_host_connected(&reader_app, &host_id),
            version_tx,
        )
    });
    std::thread::spawn(move || log_viewer_net_stderr(stderr));
    std::thread::spawn(move || write_viewer_net_input(stdin, from_window));

    let refused = match version_rx.recv_timeout(VIEWER_NET_HANDSHAKE_TIMEOUT) {
        Ok(Ok(())) => {
            log::info!("[remote-viewer] viewer net started (pid {}, connect #{connect_seq})", process.id());
            let window = window.clone();
            return Ok(ViewerNetSession { connect_seq, process, to_net, video, discard_window_queue: Box::new(move || window.discard_pending_channel_data()) });
        }
        Ok(Err(LocalFrameError::VersionMismatch { theirs, ours })) => {
            IpcError::new(ErrorCode::Unsupported, text_remote::remote_viewer_net_version_mismatch(&theirs, &ours))
        }
        Ok(Err(e)) => IpcError::new(ErrorCode::Network, text_remote::remote_viewer_net_bad_handshake(&e)),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            IpcError::new(ErrorCode::Timeout, text_remote::remote_viewer_net_no_handshake(VIEWER_NET_HANDSHAKE_TIMEOUT.as_secs()))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => IpcError::new(ErrorCode::Network, text_remote::remote_viewer_net_exited()),
    };
    stop_viewer_net_process(&mut process);
    Err(refused)
}

/// 세션 하나를 끝낸다: 창으로 가는 것을 멈추고 → `Stop` → stdin 닫기 → 기한까지 기다린 뒤 남으면 kill.
/// 뷰어 net 의 종료를 기다리므로 **`VIEWER_LINK` 를 쥔 채, 또는 메인 스레드에서 부르지 않는다.**
fn end_viewer_net_session(session: ViewerNetSession) {
    let ViewerNetSession { connect_seq, mut process, to_net, video, discard_window_queue } = session;
    // 읽기 스레드는 이 뒤로 출력을 버리기만 한다 — 계속 읽어 줘야 뷰어 net 이 Stop 을 처리하고 호스트에 Bye 를 보낸다
    video.start_ending();
    match encode_local_json_frame(&GuiToViewerNetMessage::Stop) {
        // 못 넣어도 된다(대기열이 찼다 · 뷰어 net 이 이미 끝났다) — 바로 아래에서 닫는 stdin 의 EOF 를 뷰어 net 은 Stop 과 같게 본다
        Ok(stop) => drop(to_net.try_send(stop)),
        Err(e) => log::warn!("[remote-viewer] could not encode Stop: {e}"),
    }
    // 보내는 쪽이 사라지면 쓰기 스레드가 남은 것을 쓰고 stdin 을 닫는다
    drop(to_net);
    let exited = wait_or_kill_remote_child(&mut process, VIEWER_NET_EXIT_GRACE);
    let ViewerVideoProgress { sent_bytes, finished_bytes, last_drawn, decode_queue, .. } = *video.progress();
    let video_summary = format!("sent to the window {sent_bytes} B, window finished {finished_bytes} B, last drawn (run, ts ms) {last_drawn:?}, decode queue {decode_queue}");
    match exited {
        Ok(Some(status)) => log::info!("[remote-viewer] viewer net ended (connect #{connect_seq}, {status}) — {video_summary}"),
        Ok(None) => log::warn!(
            "[remote-viewer] viewer net was still running {}ms after Stop — killed (connect #{connect_seq}) — {video_summary}",
            VIEWER_NET_EXIT_GRACE.as_millis()
        ),
        Err(e) => log::warn!("[remote-viewer] could not reap viewer net (pid {}, connect #{connect_seq}): {e}", process.id()),
    }
    // 창이 가져가지 않은 프레임은 Tauri 큐에 남는다 — 여기 말고는 지울 곳이 없다(창을 닫아도 남는다).
    // **살아 있는 접속의 몫을 버리면 안 된다**: 큐는 라벨로만 갈리는데 다시 연 창도 같은 라벨이고, 가져갈 항목이 사라진 Channel 은 그
    // 순번에서 영영 멎는다(뒤따르는 메시지가 창 안에 쌓이기만 한다). 그래서 접속을 띄우는 쪽이 없고(게이트) 들여놓은 세션도 없을 때만
    // 버린다 — 띄우는 중이면 그 접속이 새 Channel 을 쓰기 전에 스스로 버린다(`viewer_net_connect`).
    let _no_connect_in_flight = match VIEWER_CONNECT_GATE.try_lock() {
        Ok(gate) => gate,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if viewer_link().session.is_none() {
        log_discarded_viewer_window_queue(discard_window_queue(), connect_seq);
    }
}

fn log_discarded_viewer_window_queue(discarded: usize, connect_seq: u64) {
    if discarded > 0 {
        log::info!("[remote-viewer] dropped {discarded} queued messages the viewer window never took (connect #{connect_seq})");
    }
}

/// 읽기 스레드가 세션을 끝내야 할 때. 끝내기는 뷰어 net 의 종료를 기다리는데, 그 net 은 이 스레드가 출력을 계속 읽어 줘야
/// Stop 을 처리하고 끝난다 — 그래서 따로 돈다.
fn end_viewer_net_session_from_reader(connect_seq: u64, video: &ViewerVideoBackpressure) {
    video.start_ending();
    std::thread::spawn(move || {
        let session = take_viewer_net_session_if_current(connect_seq);
        if let Some(session) = session {
            end_viewer_net_session(session);
        }
    });
}

// ── 뷰어 net → 창 ────────────────────────────────────────────────────────────

/// 호스트가 준 문구(`Notice.detail`)는 뷰어 net 이 이미 정리했지만 한 번 더 정리해 넘긴다 — 창은 그것을 화면에 그린다.
fn viewer_net_message_for_window(message: ViewerNetToGuiMessage) -> ViewerNetToGuiMessage {
    let cleaned = |notice: RemoteHostNotice| RemoteHostNotice { kind: notice.kind, detail: notice.detail.map(|detail| sanitize_peer_text(&detail, PEER_TEXT_MAX_CHARS)) };
    match message {
        ViewerNetToGuiMessage::Notice(notice) => ViewerNetToGuiMessage::Notice(cleaned(notice)),
        ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { minor, permission, host_os, displays, notices } } => ViewerNetToGuiMessage::State {
            state: RemoteViewerLinkState::Connected { minor, permission, host_os, displays, notices: notices.into_iter().map(cleaned).collect() },
        },
        other => other,
    }
}

/// Channel 메시지 `[0x01][JSON]` — 종류 바이트는 로컬 프레임과 같다.
fn viewer_window_json_message(message: &ViewerNetToGuiMessage) -> serde_json::Result<Vec<u8>> {
    let mut bytes = vec![LocalFrameKind::Json as u8];
    serde_json::to_writer(&mut bytes, message)?;
    Ok(bytes)
}

/// Channel 메시지 `[0x02][flags][ts_ms LE][AVCC]`. 그림 바이트가 없는 프레임은 None — 창은 그런 메시지를 버리면서
/// `frames_done` 으로 돌려주지 않으므로, 보내면 그만큼이 상한에 영구히 남는다.
fn viewer_window_video_message(frame_body: &[u8]) -> Option<Vec<u8>> {
    if frame_body.len() <= VIDEO_FRAME_META_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(1 + frame_body.len());
    bytes.push(LocalFrameKind::Video as u8);
    bytes.extend_from_slice(frame_body);
    Some(bytes)
}

/// 창이 받았는가. 실패는 창(webview)이 사라졌다는 뜻이다 — 렌더러만 죽은 경우에는 오류가 나지 않는다(역압의 기한이 잡는다).
fn send_to_viewer_window(to_window: &Channel<Response>, bytes: Vec<u8>) -> bool {
    match to_window.send(Response::new(bytes)) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("[remote-viewer] the viewer window no longer takes messages: {e}");
            false
        }
    }
}

fn send_viewer_link_message(to_window: &mut impl FnMut(Vec<u8>) -> bool, message: &ViewerNetToGuiMessage) -> bool {
    match viewer_window_json_message(message) {
        Ok(bytes) => to_window(bytes),
        Err(e) => {
            // 이 빌드가 만든 타입이 JSON 이 되지 않는다 — 창 탓이 아니라 버그다. 그 한 건만 버린다
            log::warn!("[remote-viewer] a link message could not be encoded: {e}");
            true
        }
    }
}

/// 읽기 스레드의 몸통: 뷰어 net 의 출력을 끝까지 읽어 창으로 옮긴다. `send_to_window` 가 false 면 창이 사라진 것이다.
/// 출력과 창을 인자로 받는 것은 테스트가 프로세스 없이 이 순서(머리 → 프레임 → 끝)를 재려는 것이다.
fn forward_viewer_net_output(
    mut stdout: impl Read,
    mut send_to_window: impl FnMut(Vec<u8>) -> bool,
    window_queue_bytes: impl Fn() -> u64,
    video: &ViewerVideoBackpressure,
    connect_seq: u64,
    on_connected: impl Fn(),
    version_tx: mpsc::Sender<Result<(), LocalFrameError>>,
) {
    let version_matches = match read_local_frame(&mut stdout) {
        Ok((_, body)) => {
            let checked = check_local_version(&body, REMOTE_APP_VERSION);
            let matches = checked.is_ok();
            // 받는 쪽이 기한을 넘겨 떠났으면 보낼 곳이 없다 — 그쪽이 이미 이 자식을 끝내는 중이다
            let _ = version_tx.send(checked);
            matches
        }
        Err(e) => {
            // version_tx 를 버리는 것이 "첫 프레임 전에 끝났다"는 신호다
            log::warn!("[remote-viewer] viewer net closed its output before the version frame: {e}");
            false
        }
    };
    let connection_lost = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::ConnectionLost } };
    // 창으로 가는 것은 종류를 가리지 않고 상한에 센다. 보내기 전에 센다 — 창의 보고가 먼저 닿으면 "보낸 것 이하"로 잘려
    // 그 몫이 상한에 영구히 남는다
    let mut window_message_pace = ViewerWindowMessagePace::default();
    let mut to_window = |bytes: Vec<u8>| {
        // 건수 상한에 걸리면 다음 1초까지 쉰다 — 끊지 않는다(역압이 풀린 직후의 몰림은 정상이다). 쉬는 사이 끝내기가 시작됐으면
        // 보내지 않는다(받았다고 치고 넘어가면 아래 루프가 남은 출력을 비운다)
        if video.pause_unless_ending(window_message_pace.delay_before_next(Instant::now())) {
            return true;
        }
        video.note_sent(bytes.len() as u64);
        send_to_window(bytes)
    };
    let mut link_message_rate = ViewerLinkMessageRate::default();
    // 시작도 못 한 접속의 실패는 connect 커맨드의 오류로 간다 — 창에 따로 알리지 않는다
    let mut window_heard_the_end = !version_matches;
    while version_matches {
        // 여기서 멈추는 것이 역압이다: 읽지 않으면 뷰어 net 의 대기열과 QUIC 수신 창이 차서 호스트 송신이 막힌다
        if video.wait_for_room(VIEWER_FRAMES_DONE_STALL_TIMEOUT, &window_queue_bytes) == ViewerVideoRoom::Stalled {
            log::warn!(
                "[remote-viewer] the viewer window neither finished nor took any message for {}s with over {VIEWER_VIDEO_UNFINISHED_MAX_BYTES} B outstanding ({} B still queued for it) — ending the session (connect #{connect_seq})",
                VIEWER_FRAMES_DONE_STALL_TIMEOUT.as_secs(),
                window_queue_bytes()
            );
            // 창이 살아 있다면(느린 디코드) 끊김 화면이라도 보게 한다
            send_viewer_link_message(&mut to_window, &connection_lost);
            window_heard_the_end = true;
            end_viewer_net_session_from_reader(connect_seq, video);
        }
        let (kind, body) = match read_local_frame(&mut stdout) {
            Ok(frame) => frame,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::UnexpectedEof {
                    log::warn!("[remote-viewer] viewer net link broke: {e}");
                }
                break;
            }
        };
        if video.is_ending() {
            continue;
        }
        if matches!(kind, LocalFrameKind::Json) && !link_message_rate.allows_one_more(Instant::now()) {
            log::warn!(
                "[remote-viewer] viewer net sent more than {VIEWER_LINK_MESSAGES_PER_SECOND_MAX} messages within a second — ending the session (connect #{connect_seq})"
            );
            let flooded = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::ProtocolViolation } };
            send_viewer_link_message(&mut to_window, &flooded);
            window_heard_the_end = true;
            end_viewer_net_session_from_reader(connect_seq, video);
            continue;
        }
        let delivered = match kind {
            LocalFrameKind::Json => match decode_local_json_body::<ViewerNetToGuiMessage>(&body) {
                Ok(message) => {
                    let message = viewer_net_message_for_window(message);
                    match &message {
                        ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { permission, .. } } => {
                            log::info!("[remote-viewer] connected (connect #{connect_seq}, permission {permission:?})");
                            on_connected();
                        }
                        ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason } } => {
                            log::info!("[remote-viewer] disconnected (connect #{connect_seq}): {reason:?}");
                            window_heard_the_end = true;
                        }
                        _ => {}
                    }
                    send_viewer_link_message(&mut to_window, &message)
                }
                Err(e) => {
                    log::warn!("[remote-viewer] viewer net sent a message this app cannot read: {e}");
                    true
                }
            },
            LocalFrameKind::Video => match viewer_window_video_message(&body) {
                Some(message) => to_window(message),
                None => {
                    log::warn!("[remote-viewer] viewer net sent a video frame without picture data — dropped");
                    true
                }
            },
        };
        if !delivered {
            end_viewer_net_session_from_reader(connect_seq, video);
        }
    }
    if !window_heard_the_end && !video.is_ending() {
        // 뷰어 net 이 사유를 알리지 못하고 사라졌다(주소·키·소켓 실패 · 죽음) — 창이 "연결 중"에 남지 않게 한다.
        // 진짜 사유는 `[remote-viewer-net]` 로그 줄에 있다
        send_viewer_link_message(&mut to_window, &connection_lost);
    }
    let ended = {
        let mut link = viewer_link();
        // 접속 커맨드가 이 세션을 아직 들여놓지 않았을 수 있다(뷰어 net 이 뜨자마자 끝났다). 같은 락 아래에서 표시해 두면
        // 그쪽이 들여놓지 않고 치운다 — 안 그러면 끝난 프로세스의 세션이 다음 접속 때까지 남는다
        video.start_ending();
        link.session.take_if(|session| session.connect_seq == connect_seq)
    };
    if let Some(session) = ended {
        end_viewer_net_session(session);
    }
}

/// 뷰어 net 의 stderr(로그 — 비밀·입력 내용은 net 이 싣지 않는다)를 앱 로그로 옮긴다. 읽지 않으면 파이프가 차서 net 이 멈춘다.
fn log_viewer_net_stderr(stderr: ChildStderr) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        // 줄바꿈 없는 출력이 메모리를 끝없이 먹지 않게 한 줄을 8KB 로 끊는다
        match reader.by_ref().take(8192).read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => log::info!("[remote-viewer-net] {}", remote_net_stderr_line_for_log(&line)),
            Err(e) => {
                log::warn!("[remote-viewer] could not read viewer net stderr: {e}");
                break;
            }
        }
    }
}

/// 창의 커맨드가 뷰어 net 의 stdin 에 묶이지 않게 쓰기를 따로 돈다 — 영상 역압 중의 net 은 stdin 을 늦게 읽는다.
/// 보내는 쪽(세션)이 사라지면 남은 것을 쓰고 stdin 을 닫는다 = 뷰어 net 의 정상 종료 요청.
fn write_viewer_net_input(mut stdin: ChildStdin, from_window: mpsc::Receiver<Vec<u8>>) {
    for frame in from_window {
        if let Err(e) = stdin.write_all(&frame).and_then(|()| stdin.flush()) {
            // 뷰어 net 이 먼저 끝났다(호스트가 끊었다 등) — 그 사유는 읽기 스레드가 창에 알린다
            log::info!("[remote-viewer] viewer net stopped reading its input: {e}");
            break;
        }
    }
}

// ── 커맨드가 부르는 것(commands/remote.rs) ───────────────────────────────────

/// 창에 묶인 대상으로 접속을 시작하고 곧바로 돌아온다 — 이후 진행은 `to_window` 로 간다. 앞 접속이 살아 있으면(창이
/// 리로드됐다) 끝낸 뒤에 시작한다.
///
/// 뷰어 창만 부를 수 있다: 접속이 끝나면 **부른 창 몫의 Tauri 큐를 통째로 버리는데**, 그 창에 다른 Channel(메인 창이라면 터미널 출력)이
/// 있으면 그것들이 멎는다. 뷰어 창의 Channel 은 이 접속 하나뿐이다(`REMOTE_VIEWER_WINDOW_COMMANDS` 에 Channel 을 받는 것이 이것뿐).
pub(crate) fn viewer_net_connect(window: tauri::Webview, to_window: Channel<Response>) -> Result<(), IpcError> {
    if window.label() != REMOTE_VIEWER_WINDOW_LABEL {
        return Err(IpcError::new(ErrorCode::PermissionDenied, text_remote::remote_viewer_connect_wrong_window()));
    }
    // 번호와 대상을 같은 락 아래에서 잡는다 — 그 뒤에 대상이 바뀌면 이 시도는 취소 번호에 걸린다
    let (connect_seq, target) = {
        let mut link = viewer_link();
        let target = link.target.clone().ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_remote::remote_viewer_no_target()))?;
        link.connects_begun += 1;
        (link.connects_begun, target)
    };
    let cancelled = || IpcError::new(ErrorCode::Cancelled, text_remote::remote_viewer_connect_cancelled());
    let _one_connect_at_a_time = VIEWER_CONNECT_GATE.lock().unwrap_or_else(|e| e.into_inner());
    let previous = viewer_link().session.take();
    if let Some(previous) = previous {
        end_viewer_net_session(previous);
    }
    // 게이트를 쥔 지금은 살아 있는 접속이 없다 — 앞 접속들이 이 창의 큐에 남긴 것을 새 Channel 이 쓰기 전에 버린다
    // (게이트를 쥔 스레드가 부른 `end_viewer_net_session` 은 큐를 건드리지 않는다)
    log_discarded_viewer_window_queue(window.discard_pending_channel_data(), connect_seq);
    if viewer_link().connect_is_cancelled(connect_seq) {
        return Err(cancelled());
    }
    let session = start_viewer_net_session(&window, connect_seq, &target, to_window)?;
    let mut link = viewer_link();
    // 띄우는 사이에 창이 닫혔거나 대상이 바뀌었다 — 볼 창이 없는 접속을 남기지 않는다
    let cancelled_meanwhile = link.connect_is_cancelled(connect_seq);
    // 읽기 스레드가 이미 끝을 봤다(뷰어 net 이 곧바로 끝났다 · 창이 첫 메시지조차 받지 않았다) — 사유는 Channel 로 갔다
    if cancelled_meanwhile || session.video.is_ending() {
        drop(link);
        end_viewer_net_session(session);
        log_discarded_viewer_window_queue(window.discard_pending_channel_data(), connect_seq);
        return if cancelled_meanwhile { Err(cancelled()) } else { Ok(()) };
    }
    link.session = Some(session);
    Ok(())
}

/// 지금 접속의 뷰어 net 에 메시지 하나를 넘긴다. 기다리지 않는다 — 대기열이 차 있으면 실패한다.
pub(crate) fn viewer_net_send(message: &GuiToViewerNetMessage) -> Result<(), IpcError> {
    let frame = encode_local_json_frame(message).map_err(|e| IpcError::new(ErrorCode::Io, e.to_string()))?;
    let not_connected = || IpcError::new(ErrorCode::NotFound, text_remote::remote_viewer_not_connected());
    let link = viewer_link();
    let session = link.session.as_ref().ok_or_else(not_connected)?;
    session.to_net.try_send(frame).map_err(|e| match e {
        mpsc::TrySendError::Full(_) => IpcError::new(ErrorCode::Busy, text_remote::remote_viewer_net_not_reading()),
        // 뷰어 net 이 끝나 쓰기 스레드가 떠났다 — 세션은 읽기 스레드가 곧 치운다
        mpsc::TrySendError::Disconnected(_) => not_connected(),
    })
}

/// 창이 다 처리한 메시지의 바이트 — 영상은 디코드·표시를 끝냈거나 버린 것, JSON 은 받은 것. 접속이 없을 때 온 것은 끝난 접속의
/// 늦은 보고다 — 쓸 곳이 없다.
pub(crate) fn viewer_video_frames_done(bytes: u64, last_drawn: Option<(u32, u32)>, decode_queue: u32) {
    if let Some(session) = viewer_link().session.as_ref() {
        session.video.note_finished(bytes, last_drawn, decode_queue);
    }
}

/// 창이 스스로 끊는다. 접속이 없어도 된다. 돌아온 시점에는 뷰어 net 이 사라져 있어 바로 다음 접속을 띄울 수 있다.
pub(crate) fn viewer_net_disconnect() {
    let session = viewer_link().session.take();
    if let Some(session) = session {
        end_viewer_net_session(session);
    }
}

/// 뷰어 창의 Destroyed 훅. **메인 이벤트 루프 위에서 돈다** — 세션은 여기서 떼어 내기만 하고, 뷰어 net 의 종료를 기다리는
/// 일은 따로 돌린다(기다리면 그동안 모든 창이 멎는다).
pub(crate) fn viewer_window_destroyed() {
    let session = viewer_link().cancel_connects_in_flight();
    if let Some(session) = session {
        std::thread::spawn(move || end_viewer_net_session(session));
    }
}

/// 앱 종료 정리(§11.4). 끝날 때까지 기다린다 — 업데이터가 이어서 덮어쓸 exe 를 잠근 채 두지 않는다. 이 뒤의 접속 시도는 전부 취소된다.
pub(crate) fn viewer_net_shutdown() {
    let session = {
        let mut link = viewer_link();
        link.connects_cancelled_through = u64::MAX;
        link.session.take()
    };
    if let Some(session) = session {
        end_viewer_net_session(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::local_frame::encode_local_video_frame;
    use gpv_remote_core::wire::{RemoteDisplay, RemoteHostNoticeKind, RemoteOs, RemoteVideoStreamHeader};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::time::Instant;

    const MAX: u64 = VIEWER_VIDEO_UNFINISHED_MAX_BYTES;
    /// 창이 Tauri 큐에 남긴 것이 없다 — 보고만으로 판정하는 경우.
    const NO_QUEUE: fn() -> u64 = || 0;

    #[test]
    fn viewer_window_reaches_only_the_ten_viewer_session_commands() {
        // 허용 목록을 여기 한 번 더 적는다 — 목록에 이름을 더하려면 이 줄도 고쳐야 한다(= 눈으로 한 번 더 본다)
        let mut expected = [
            "remote_viewer_bootstrap",
            "remote_viewer_close_window",
            "remote_viewer_connect",
            "remote_viewer_disconnect",
            "remote_viewer_frames_done",
            "remote_viewer_input",
            "remote_viewer_pause",
            "remote_viewer_release_all",
            "remote_viewer_resume",
            "remote_viewer_select_display",
        ];
        let mut allowed = REMOTE_VIEWER_WINDOW_COMMANDS;
        expected.sort_unstable();
        allowed.sort_unstable();
        assert_eq!(allowed, expected);

        let viewer = REMOTE_VIEWER_WINDOW_LABEL;
        for command in REMOTE_VIEWER_WINDOW_COMMANDS {
            assert!(remote_viewer_window_may_call(viewer, viewer, command), "{command}");
        }
        // 접두사가 같아도 저장된 PC 를 읽고 고치는 것 · 창을 여는 것 · 호스트 쪽 · 앱의 나머지는 닿지 않는다
        for command in [
            "remote_viewer_identity",
            "remote_viewer_hosts",
            "remote_viewer_add_host",
            "remote_viewer_edit_host",
            "remote_viewer_forget_host",
            "open_remote_viewer_window",
            "remote_host_config_set",
            "remote_host_peer_add",
            "remote_host_session_decide",
            "get_settings",
            "set_settings",
            "term_open",
            "term_write",
            "write_file",
            "",
        ] {
            assert!(!remote_viewer_window_may_call(viewer, viewer, command), "{command}");
        }
        // 그 창에 얹힌 다른 webview 도 같은 제한 아래다
        assert!(!remote_viewer_window_may_call("gpv-browser-1", viewer, "term_open"));
        assert!(!remote_viewer_window_may_call(viewer, "main", "term_open"));
        // 다른 창은 가드가 건드리지 않는다 — 뷰어 창의 접속에만 작용하는 커맨드도 그대로 부를 수 있다
        for label in ["main", "aggregate", "float-abc", "doc-1"] {
            assert!(remote_viewer_window_may_call(label, label, "term_open"));
            assert!(remote_viewer_window_may_call(label, label, "remote_viewer_disconnect"));
        }
    }

    fn production_source(relative: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
        let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        source.split("\n#[cfg(test)]\nmod tests").next().unwrap_or_default().to_string()
    }

    #[test]
    fn the_guard_wraps_the_only_invoke_handler_and_every_allowed_command_is_registered() {
        let lib = production_source("src/lib.rs");
        // 두 번째 `.invoke_handler(` 는 앞의 것을 통째로 갈아치운다(tauri Builder) — 가드 없는 핸들러가 조용히 이긴다
        let handler_call = format!(".invoke_{}(", "handler");
        assert_eq!(lib.matches(&handler_call).count(), 1, "lib.rs 에 invoke_handler 호출이 정확히 하나여야 한다");
        let guarded = format!("{handler_call}remote_viewer_link::guard_remote_viewer_window_commands(tauri::generate_handler![");
        assert!(lib.contains(&guarded), "generate_handler! 가 뷰어 창 가드 안에 있지 않다");

        let commands = production_source("src/commands/remote.rs");
        for command in REMOTE_VIEWER_WINDOW_COMMANDS.into_iter().chain(["open_remote_viewer_window"]) {
            assert!(lib.contains(&format!("commands::{command},")), "{command} 가 generate_handler! 목록에 없다");
            assert!(commands.contains(&format!("pub fn {command}(")), "{command} 가 commands/remote.rs 에 없다");
        }
    }

    /// 이 창은 플러그인 권한을 하나도 받지 않는다(이벤트 emit · 창 닫기 · 로그 · 클립보드 — 전부 다른 창을 건드리는 길이다).
    #[test]
    fn no_capability_reaches_the_viewer_window() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let mut patterns_seen = 0;
        for entry in std::fs::read_dir(&dir).expect("capabilities/").flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let capability: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            for key in ["windows", "webviews"] {
                for pattern in capability[key].as_array().into_iter().flatten() {
                    let pattern = pattern.as_str().unwrap_or_else(|| panic!("{}: {key} 항목이 문자열이 아니다", path.display()));
                    patterns_seen += 1;
                    // 이 저장소의 패턴은 그대로의 이름이거나 `접두사*` 뿐이다 — 다른 모양이 생기면 아래 판정이 틀리므로 여기서 멈춘다
                    let matches = match pattern.strip_suffix('*') {
                        Some(prefix) => {
                            assert!(!prefix.contains(['*', '?', '[']), "{}: 패턴 {pattern:?} 은 이 테스트가 판정하지 못한다", path.display());
                            REMOTE_VIEWER_WINDOW_LABEL.starts_with(prefix)
                        }
                        None => {
                            assert!(!pattern.contains(['*', '?', '[']), "{}: 패턴 {pattern:?} 은 이 테스트가 판정하지 못한다", path.display());
                            pattern == REMOTE_VIEWER_WINDOW_LABEL
                        }
                    };
                    assert!(!matches, "{}: {key} 의 {pattern:?} 이 뷰어 창에 권한을 준다", path.display());
                }
            }
        }
        assert!(patterns_seen >= 6, "capabilities 의 창 패턴을 못 읽었다 — 위 단언이 빈 목록을 통과시킨다({patterns_seen}개)");
    }

    #[test]
    fn unfinished_video_is_capped_and_a_window_that_reports_nothing_is_a_stall() {
        let video = ViewerVideoBackpressure::default();
        let never = Duration::from_secs(30);
        assert_eq!(video.wait_for_room(never, &NO_QUEUE), ViewerVideoRoom::Open);
        // 상한까지는 열려 있다 — 넘는 순간부터 읽지 않는다(그래서 실제 최대는 상한 + 한 장)
        video.note_sent(MAX);
        assert_eq!(video.wait_for_room(never, &NO_QUEUE), ViewerVideoRoom::Open);
        video.note_sent(1);
        let started = Instant::now();
        assert_eq!(video.wait_for_room(Duration::from_millis(100), &NO_QUEUE), ViewerVideoRoom::Stalled);
        // 기다린 끝에 나온 판정이어야 한다. Windows 의 대기는 타이머 한 틱(약 16ms)까지 일찍 깰 수 있어 여유를 둔다
        // (전체 테스트를 병렬로 돌릴 때 60ms 대기가 60ms 를 못 채운 적이 있다)
        assert!(started.elapsed() >= Duration::from_millis(70), "{:?}", started.elapsed());

        // 다 본 만큼 돌려받으면 다시 열린다
        video.note_finished(1, None, 0);
        assert_eq!(video.wait_for_room(never, &NO_QUEUE), ViewerVideoRoom::Open);

        // 보낸 것보다 많이 끝냈다는 보고는 보낸 만큼까지만 친다 — 미리 벌어 둔 여유로 상한을 넘기지 못한다
        video.note_finished(u64::MAX, None, 0);
        // 한 문장에서 progress() 를 두 번 부르면 첫 가드가 문장 끝까지 살아 둘째가 영원히 기다린다 — 값을 먼저 꺼낸다
        let progress = *video.progress();
        assert_eq!((progress.sent_bytes, progress.finished_bytes), (MAX + 1, MAX + 1));
        video.note_sent(MAX + 1);
        assert_eq!(video.wait_for_room(Duration::from_millis(20), &NO_QUEUE), ViewerVideoRoom::Stalled);

        // 끝내는 중이면 상한에 걸려 있어도 기다리지 않는다(읽기 스레드가 출력을 비워야 한다)
        video.start_ending();
        assert_eq!(video.wait_for_room(never, &NO_QUEUE), ViewerVideoRoom::Ending);
        assert!(video.is_ending());
    }

    #[test]
    fn a_blocked_reader_wakes_on_frames_done_and_slow_progress_is_not_a_stall() {
        let video = Arc::new(ViewerVideoBackpressure::default());
        video.note_sent(MAX + 5_000);
        let reporter = {
            let video = video.clone();
            std::thread::spawn(move || {
                // 기한(1초)보다 짧은 간격으로 조금씩 — 다 합치면 기한을 넘기지만 보고는 계속 온다
                for _ in 0..5 {
                    std::thread::sleep(Duration::from_millis(250));
                    video.note_finished(1_000, None, 0);
                }
            })
        };
        let started = Instant::now();
        assert_eq!(video.wait_for_room(Duration::from_secs(1), &NO_QUEUE), ViewerVideoRoom::Open);
        // 다섯 번(약 1.25초)을 다 받아야 열린다 — 기한 1초를 넘겼다는 것만 재고, 잠들기가 틱만큼 일찍 깨는 몫은 뺀다
        assert!(started.elapsed() >= Duration::from_millis(1_050), "다섯 번째 보고 전에 열렸다: {:?}", started.elapsed());
        reporter.join().expect("reporter thread");

        // 끝내기가 기다리던 읽기 스레드를 깨운다
        video.note_sent(MAX);
        let ender = {
            let video = video.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                video.start_ending();
            })
        };
        assert_eq!(video.wait_for_room(Duration::from_secs(30), &NO_QUEUE), ViewerVideoRoom::Ending);
        ender.join().expect("ender thread");
    }

    #[test]
    fn the_newest_drawn_frame_wins_when_reports_arrive_out_of_order() {
        let video = ViewerVideoBackpressure::default();
        video.note_sent(10_000);
        video.note_finished(100, Some((2, 500)), 3);
        video.note_finished(100, Some((2, 400)), 9);
        video.note_finished(100, Some((1, 9_000)), 9);
        video.note_finished(100, None, 9);
        let progress = *video.progress();
        // 바이트는 순서와 무관하게 더한다
        assert_eq!(progress.finished_bytes, 400);
        assert_eq!((progress.last_drawn, progress.decode_queue), (Some((2, 500)), 3));
        video.note_finished(0, Some((3, 0)), 1);
        let progress = *video.progress();
        assert_eq!((progress.last_drawn, progress.decode_queue), (Some((3, 0)), 1));
    }

    #[test]
    fn window_messages_carry_the_kind_byte_and_host_text_is_cleaned_again() {
        // `src/lib/remote-video-decoder.ts` 의 parseRemoteViewerLinkMessage 가 푸는 모양이다 — 바꾸면 그쪽도 같이 바꾼다
        let state = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::AwaitingApproval };
        assert_eq!(viewer_window_json_message(&state).unwrap(), [&[1u8][..], &br#"{"type":"State","state":{"phase":"awaitingApproval"}}"#[..]].concat());
        let header = ViewerNetToGuiMessage::VideoHeader(RemoteVideoStreamHeader { run_id: 1, display_id: 2, width: 2560, height: 1440, fps: 60, rung: 0, avcc: "AQ==".into() });
        assert_eq!(
            viewer_window_json_message(&header).unwrap()[1..],
            br#"{"type":"VideoHeader","runId":1,"displayId":2,"width":2560,"height":1440,"fps":60,"rung":0,"avcc":"AQ=="}"#[..]
        );

        // [flags][ts_ms LE][AVCC] 앞에 종류 2 를 붙인다. 길이가 곧 frames_done 의 단위다
        let frame_body = [1u8, 0x10, 0x27, 0, 0, 0xAA, 0xBB];
        assert_eq!(viewer_window_video_message(&frame_body), Some(vec![2, 1, 0x10, 0x27, 0, 0, 0xAA, 0xBB]));
        // 그림이 없는 프레임은 보내지 않는다 — 창이 돌려주지 않을 바이트를 세지 않게
        assert_eq!(viewer_window_video_message(&frame_body[..VIDEO_FRAME_META_BYTES]), None);
        assert_eq!(viewer_window_video_message(&[]), None);

        let dirty = || Some(format!("libx264\u{202E}\r\n{}", "x".repeat(500)));
        let ViewerNetToGuiMessage::Notice(notice) = viewer_net_message_for_window(ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: dirty() })) else {
            panic!("a Notice must stay a Notice");
        };
        let detail = notice.detail.expect("detail");
        assert!(detail.starts_with("libx264x") && detail.chars().count() == PEER_TEXT_MAX_CHARS, "{detail}");

        let connected = ViewerNetToGuiMessage::State {
            state: RemoteViewerLinkState::Connected {
                minor: 0,
                permission: RemotePermission::Control,
                host_os: RemoteOs::Windows,
                displays: vec![RemoteDisplay { id: 1, width: 2560, height: 1440, primary: true }],
                notices: vec![RemoteHostNotice { kind: RemoteHostNoticeKind::PinFailuresSinceLastSession, detail: dirty() }, RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None }],
            },
        };
        let ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { permission, displays, notices, .. } } = viewer_net_message_for_window(connected) else {
            panic!("a connected State must stay one");
        };
        assert_eq!((permission, displays.len(), notices.len()), (RemotePermission::Control, 1, 2));
        assert_eq!(notices[0].detail.as_ref().map(|detail| detail.chars().count()), Some(PEER_TEXT_MAX_CHARS));
        assert_eq!(notices[1].detail, None);
        // 그 밖의 메시지는 그대로 지나간다
        assert_eq!(viewer_net_message_for_window(state.clone()), state);
    }

    /// 읽기 스레드의 몸통을 프로세스 없이 돌린다 — 입력은 뷰어 net 이 쓰는 그대로(core 의 인코더), 출력은 창이 받는 Channel 메시지.
    /// 세션 번호는 실제 접속이 쓰지 않는 값이라 전역 링크에는 치울 것이 없다.
    fn forward_to_recording_window(net_output: Vec<u8>, window_takes_messages: bool) -> (Vec<Vec<u8>>, u32, Option<Result<(), LocalFrameError>>, ViewerVideoProgress) {
        let forwarded = forward_to_window(net_output, NO_QUEUE, |_, _| window_takes_messages);
        (forwarded.received, forwarded.connections, forwarded.version, forwarded.progress)
    }

    struct ForwardedToWindow {
        received: Vec<Vec<u8>>,
        /// `received` 와 같은 순서 — 창이 그 메시지를 받은 때.
        arrived: Vec<Instant>,
        connections: u32,
        version: Option<Result<(), LocalFrameError>>,
        progress: ViewerVideoProgress,
    }

    /// `window` 는 메시지마다 불려 "받았는가"를 답한다 — 역압 장부를 같이 받아 창의 보고(`frames_done`)를 흉내 낼 수 있다.
    /// `window_queue_bytes` 는 그 창이 Tauri 큐에서 아직 가져가지 않은 바이트다.
    fn forward_to_window(net_output: Vec<u8>, window_queue_bytes: impl Fn() -> u64, mut window: impl FnMut(&ViewerVideoBackpressure, &[u8]) -> bool) -> ForwardedToWindow {
        let video = ViewerVideoBackpressure::default();
        let (version_tx, version_rx) = mpsc::channel();
        let (mut received, mut arrived) = (Vec::new(), Vec::new());
        let connected = std::cell::Cell::new(0u32);
        forward_viewer_net_output(
            std::io::Cursor::new(net_output),
            |bytes| {
                arrived.push(Instant::now());
                let taken = window(&video, &bytes);
                received.push(bytes);
                taken
            },
            window_queue_bytes,
            &video,
            u64::MAX - 7,
            || connected.set(connected.get() + 1),
            version_tx,
        );
        let progress = *video.progress();
        ForwardedToWindow { received, arrived, connections: connected.get(), version: version_rx.try_recv().ok(), progress }
    }

    #[test]
    fn viewer_net_output_reaches_the_window_in_order_and_an_unexplained_end_becomes_connection_lost() {
        let json = |message: &ViewerNetToGuiMessage| encode_local_json_frame(message).unwrap();
        let state = |state| ViewerNetToGuiMessage::State { state };
        let connected = state(RemoteViewerLinkState::Connected { minor: 0, permission: RemotePermission::View, host_os: RemoteOs::Linux, displays: vec![], notices: vec![] });
        let header = ViewerNetToGuiMessage::VideoHeader(RemoteVideoStreamHeader { run_id: 1, display_id: 0, width: 1920, height: 1080, fps: 60, rung: 0, avcc: "AQ==".into() });
        let denied = state(RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Denied { reason: gpv_remote_core::wire::RemoteDeniedReason::Rejected } });
        let lost = viewer_window_json_message(&state(RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::ConnectionLost })).unwrap();
        let keyframe = [1u8, 0x10, 0x27, 0, 0, 0xAA, 0xBB];
        let session_output = |last: Option<&ViewerNetToGuiMessage>| {
            let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
            output.extend(json(&state(RemoteViewerLinkState::Connecting)));
            output.extend(json(&connected));
            output.extend(json(&header));
            output.extend(gpv_remote_core::local_frame::encode_local_video_frame(&keyframe).unwrap());
            // 그림이 없는 프레임 — 창에 가지 않고 상한에도 세지 않는다
            output.extend(gpv_remote_core::local_frame::encode_local_video_frame(&keyframe[..VIDEO_FRAME_META_BYTES]).unwrap());
            // 이 빌드가 모르는 메시지 — 그 한 건만 버리고 계속 읽는다
            output.extend(encode_local_json_frame(&serde_json::json!({ "type": "FromANewerNet" })).unwrap());
            output.extend(last.map(json).unwrap_or_default());
            output
        };
        let forwarded = |window_message: &ViewerNetToGuiMessage| viewer_window_json_message(window_message).unwrap();
        let video_message = vec![2u8, 1, 0x10, 0x27, 0, 0, 0xAA, 0xBB];

        // 뷰어 net 이 사유를 말하고 끝났다 — 그대로 전하고 덧붙이지 않는다
        let (received, connections, version, progress) = forward_to_recording_window(session_output(Some(&denied)), true);
        assert_eq!(version, Some(Ok(())));
        assert_eq!(received, [forwarded(&state(RemoteViewerLinkState::Connecting)), forwarded(&connected), forwarded(&header), video_message.clone(), forwarded(&denied)]);
        assert_eq!(connections, 1, "connected 마다 한 번 — 저장된 PC 의 마지막 접속 시각을 남긴다");
        assert_eq!(progress.sent_bytes, received.iter().map(|message| message.len() as u64).sum::<u64>(), "frames_done 의 단위는 창으로 간 Channel 메시지의 전체 길이다");

        // 사유 없이 끝났다(뷰어 net 이 죽었다 · 시작하지 못했다) — 창이 "연결 중"에 남지 않게 connectionLost 를 만든다
        let (received, _, _, _) = forward_to_recording_window(session_output(None), true);
        assert_eq!(received.len(), 5);
        assert_eq!(received[3..], [video_message.clone(), lost.clone()]);
        let (received, connections, _, _) = forward_to_recording_window(encode_local_version_frame(REMOTE_APP_VERSION).unwrap(), true);
        assert_eq!((received, connections), (vec![lost], 0));

        // 버전이 다르면 아무것도 전하지 않는다 — 그 실패는 connect 커맨드의 오류로 간다
        let mut other_version = encode_local_version_frame("0.0.0-other").unwrap();
        other_version.extend(json(&connected));
        let (received, connections, version, _) = forward_to_recording_window(other_version, true);
        assert!(received.is_empty() && connections == 0);
        assert!(matches!(version, Some(Err(LocalFrameError::VersionMismatch { .. }))), "{version:?}");
        // 첫 프레임 전에 끝났다 — 보내는 쪽을 버리는 것이 신호다
        let (received, _, version, _) = forward_to_recording_window(Vec::new(), true);
        assert!(received.is_empty() && version.is_none());

        // 창이 메시지를 받지 않으면(창이 사라졌다) 그 뒤로는 보내지 않고 출력만 비운다
        let (received, _, _, progress) = forward_to_recording_window(session_output(Some(&denied)), false);
        assert_eq!(received, [forwarded(&state(RemoteViewerLinkState::Connecting))]);
        assert!(progress.ending && progress.sent_bytes == received[0].len() as u64);
    }

    /// 호스트가 고른 속도로 오는 것은 영상만이 아니다 — 알림 · 영상 머리도 같은 길로 창에 간다.
    #[test]
    fn a_flood_of_link_messages_ends_the_session_instead_of_reaching_the_window() {
        let locked = ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None });
        let (notice, notice_for_window) = (encode_local_json_frame(&locked).unwrap(), viewer_window_json_message(&locked).unwrap());
        let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
        for _ in 0..10_000 {
            output.extend_from_slice(&notice);
        }
        let (received, _, _, progress) = forward_to_recording_window(output, true);
        let violation = viewer_window_json_message(&ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::ProtocolViolation } }).unwrap();
        assert!(received.len() <= VIEWER_LINK_MESSAGES_PER_SECOND_MAX as usize + 1, "{} messages reached the window", received.len());
        // 끊긴 것이 아니라 상대가 규약을 어긴 것이다 — 창은 그 사유의 끝 화면으로 가고, 사유 없는 끝(connectionLost)이 덧붙지 않는다
        assert_eq!(received.last(), Some(&violation));
        assert_eq!(received.iter().filter(|message| message.as_slice() != notice_for_window.as_slice()).count(), 1);
        assert!(progress.ending);
    }

    #[test]
    fn the_link_message_rate_is_per_second_and_a_quiet_second_resets_it() {
        let mut rate = ViewerLinkMessageRate::default();
        let start = Instant::now();
        for nth in 0..VIEWER_LINK_MESSAGES_PER_SECOND_MAX {
            assert!(rate.allows_one_more(start + Duration::from_millis(u64::from(nth))), "{nth}");
        }
        assert!(!rate.allows_one_more(start + Duration::from_millis(900)));
        assert!(!rate.allows_one_more(start + Duration::from_millis(999)));
        // 긴 세션이 끊기면 안 된다 — 다음 1초는 다시 처음부터 센다
        assert!(rate.allows_one_more(start + Duration::from_millis(1_000)));
        assert!(rate.allows_one_more(start + Duration::from_secs(3_600)));
    }

    /// VW-8: 탈취된 창은 프레임을 가져가지 않고도 "다 끝냈다"고 보고할 수 있다 — 보고만 보면 상한이 풀려, 안 가져간 프레임이 터미널을
    /// 전부 쥔 이 프로세스의 Tauri 큐에 끝없이 쌓인다. 상한은 Rust 가 세는 큐 잔량에도 걸린다.
    #[test]
    fn room_also_needs_the_window_to_have_taken_its_messages_whatever_it_reports() {
        let video = ViewerVideoBackpressure::default();
        video.note_sent(3 * MAX);
        video.note_finished(u64::MAX, None, 0);
        let never = Duration::from_secs(30);
        // 보고로는 전부 끝났다. 큐도 상한까지는 열려 있다
        assert_eq!(video.wait_for_room(never, &|| MAX), ViewerVideoRoom::Open);
        // 넘으면 보고와 무관하게 읽지 않고, 줄지 않은 채 기한이 지나면 정지다
        let started = Instant::now();
        assert_eq!(video.wait_for_room(Duration::from_millis(120), &|| MAX + 1), ViewerVideoRoom::Stalled);
        assert!(started.elapsed() >= Duration::from_millis(120), "{:?}", started.elapsed());

        // 창이 가져가면 열린다 — 가져가는 것은 읽기 스레드를 깨워 주지 않으므로 스스로 다시 본다. 기한(600ms)보다 짧은 간격으로
        // 조금씩 줄면, 다 합쳐 기한을 넘겨도 정지가 아니다
        let queued = Arc::new(AtomicU64::new(MAX + 4));
        let taker = {
            let queued = queued.clone();
            std::thread::spawn(move || {
                for _ in 0..4 {
                    std::thread::sleep(Duration::from_millis(200));
                    queued.fetch_sub(1, Ordering::SeqCst);
                }
            })
        };
        let started = Instant::now();
        assert_eq!(video.wait_for_room(Duration::from_millis(600), &|| queued.load(Ordering::SeqCst)), ViewerVideoRoom::Open);
        assert!(started.elapsed() >= Duration::from_millis(700), "네 번째로 줄기 전에 열렸다: {:?}", started.elapsed());
        taker.join().expect("taker thread");

        // 끝내기는 큐에 걸려 기다리던 읽기 스레드도 깨운다
        video.start_ending();
        assert_eq!(video.wait_for_room(never, &|| MAX + 1), ViewerVideoRoom::Ending);
    }

    /// 위 조건이 읽기 루프에 실제로 걸려 있는가: 받는 족족 "끝냈다"고 보고하면서 하나도 가져가지 않는 창.
    #[test]
    fn the_reader_holds_back_while_the_window_leaves_its_messages_in_the_tauri_queue() {
        let frame = encode_local_video_frame(&[1u8, 0x10, 0x27, 0, 0, 0xAA, 0xBB]).unwrap();
        let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
        for _ in 0..6 {
            output.extend_from_slice(&frame);
        }
        // 한 장이 큐에 상한의 1/4 남짓을 남긴다고 친다 — 넉 장이면 넘는다. 루프는 큐 잔량을 이 값으로만 아니 큰 프레임을 만들 것까지는 없다
        let left_in_queue_per_message = MAX / 4 + 1;
        let queued = Arc::new(AtomicU64::new(0));
        // 큐가 상한을 넘은 것을 본 뒤 300ms 있다가 한꺼번에 가져간다(못 보면 10초 뒤 그냥 끝난다 — 아래 단언이 잡는다)
        let taker = {
            let queued = queued.clone();
            std::thread::spawn(move || {
                for _ in 0..2_000 {
                    if queued.load(Ordering::SeqCst) > MAX {
                        std::thread::sleep(Duration::from_millis(300));
                        queued.store(0, Ordering::SeqCst);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        let forwarded = forward_to_window(
            output,
            || queued.load(Ordering::SeqCst),
            |video, message| {
                video.note_finished(message.len() as u64, None, 0);
                queued.fetch_add(left_in_queue_per_message, Ordering::SeqCst);
                true
            },
        );
        taker.join().expect("taker thread");
        // 여섯 장 + (사유 없이 끝났으므로) connectionLost — 끊지 않고 기다렸다가 이어 간다
        assert_eq!(forwarded.received.len(), 7);
        assert_eq!(forwarded.progress.finished_bytes, forwarded.progress.sent_bytes, "창의 보고로는 밀린 것이 없었다");
        let held = forwarded.arrived[4].duration_since(forwarded.arrived[3]);
        assert!(held >= Duration::from_millis(250), "창이 큐를 비우기 전에 다섯째 장을 보냈다: {held:?}");
    }

    #[test]
    fn window_messages_past_the_per_second_count_are_put_off_to_the_next_second() {
        let mut pace = ViewerWindowMessagePace::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        for nth in 0..VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX {
            assert_eq!(pace.delay_before_next(at(u64::from(nth) / 10)), Duration::ZERO, "{nth}");
        }
        // 넘는 건은 그 1초가 끝날 때까지 미룬다 — 그리고 다음 1초의 첫 건으로 센다
        assert_eq!(pace.delay_before_next(at(40)), Duration::from_millis(960));
        for nth in 1..VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX {
            assert_eq!(pace.delay_before_next(at(1_000)), Duration::ZERO, "{nth}");
        }
        assert_eq!(pace.delay_before_next(at(1_500)), Duration::from_millis(500));
        // 조용한 1초 뒤에는 처음부터 센다
        assert_eq!(pace.delay_before_next(at(3_000)), Duration::ZERO);
        // 정상 세션(60fps + JSON 몇 건)은 몇 시간을 가도 한 번도 미뤄지지 않는다
        let mut pace = ViewerWindowMessagePace::default();
        for nth in 0..64 * 3_600 {
            assert_eq!(pace.delay_before_next(start + Duration::from_micros(nth * 15_625)), Duration::ZERO, "{nth}");
        }
    }

    /// GW-2 의 남은 변종: 1KiB 미만 영상 프레임은 JSON 상한도 바이트 상한도 지나치고 건마다 메인 이벤트 루프의 eval 이 된다 —
    /// 건수로 늦추되 끊지는 않는다(역압이 풀린 직후의 몰림도 같은 모양이다).
    #[test]
    fn a_burst_of_tiny_video_frames_is_slowed_down_but_every_frame_still_reaches_the_window() {
        let limit = VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX as usize;
        let tiny_frame = encode_local_video_frame(&[0u8, 0x10, 0x27, 0, 0, 0xAA]).unwrap();
        let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
        for _ in 0..limit + 40 {
            output.extend_from_slice(&tiny_frame);
        }
        let forwarded = forward_to_window(output, NO_QUEUE, |_, _| true);
        // 전부 + (사유 없이 끝났으므로) connectionLost
        assert_eq!(forwarded.received.len(), limit + 41);
        assert!(forwarded.received[..limit + 40].iter().all(|message| message.as_slice() == [2, 0, 0x10, 0x27, 0, 0, 0xAA]));
        let since_first = |nth: usize| forwarded.arrived[nth].duration_since(forwarded.arrived[0]);
        assert!(since_first(limit - 1) < Duration::from_millis(900), "상한 안의 프레임이 미뤄졌다: {:?}", since_first(limit - 1));
        assert!(since_first(limit) >= Duration::from_millis(950), "상한을 넘은 프레임이 그 1초 안에 나갔다: {:?}", since_first(limit));
    }

    /// 끝난 접속이 Tauri 큐에 남긴 것은 버린다(창을 닫아도 남는다) — 단, 살아 있는 접속의 몫에는 손대지 않는다. 큐는 라벨로만
    /// 갈리고 다시 연 창도 같은 라벨이라, 늦게 끝난 옛 접속의 정리가 새 접속의 프레임을 지우면 새 Channel 이 그 순번에서 영영 멎는다.
    #[test]
    fn an_ended_session_clears_its_window_queue_only_when_no_other_session_could_own_it() {
        let discards = Arc::new(AtomicUsize::new(0));
        let session = |connect_seq: u64| {
            // 곧바로 끝나는 프로세스면 된다(이 테스트 실행 파일의 목록 출력) — 끝내기는 그 종료를 거둔 뒤에 큐를 본다
            let process = Command::new(std::env::current_exe().expect("test exe"))
                .arg("--list")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn the test exe");
            let discards = discards.clone();
            ViewerNetSession { connect_seq, process, to_net: mpsc::sync_channel(1).0, video: Arc::default(), discard_window_queue: Box::new(move || discards.fetch_add(1, Ordering::SeqCst)) }
        };
        // 접속을 띄우는 중이다(게이트를 누가 쥐고 있다) — 그 접속이 새 Channel 을 쓰기 전에 스스로 비운다
        let connecting = VIEWER_CONNECT_GATE.lock().unwrap_or_else(|e| e.into_inner());
        end_viewer_net_session(session(u64::MAX - 11));
        assert_eq!(discards.load(Ordering::SeqCst), 0);
        drop(connecting);
        // 새 접속이 이미 들어와 있다(창을 닫고 곧바로 다시 열었다 — 옛 접속의 정리는 net 의 종료를 기다리느라 늦는다)
        viewer_link().session = Some(session(u64::MAX - 12));
        end_viewer_net_session(session(u64::MAX - 13));
        let live = viewer_link().session.take().expect("the live session is still linked");
        assert_eq!(discards.load(Ordering::SeqCst), 0);
        // 띄우는 접속도 들여놓은 접속도 없다 — 버린다
        end_viewer_net_session(live);
        assert_eq!(discards.load(Ordering::SeqCst), 1);
    }

    /// 큰 JSON(영상 머리는 256KiB 까지 온다)도 Tauri 의 큐에 선다 — 영상만 세면 그 몫은 상한도 정지 감지도 지나친다.
    #[test]
    fn json_messages_count_toward_the_unfinished_cap() {
        let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
        for run_id in 1..=3 {
            let header = RemoteVideoStreamHeader { run_id, display_id: 0, width: 1920, height: 1080, fps: 60, rung: 0, avcc: "A".repeat(200_000) };
            output.extend(encode_local_json_frame(&ViewerNetToGuiMessage::VideoHeader(header)).unwrap());
        }
        output.extend(gpv_remote_core::local_frame::encode_local_video_frame(&[1u8, 0x10, 0x27, 0, 0, 0xAA, 0xBB]).unwrap());
        let (received, _, _, progress) = forward_to_recording_window(output, true);
        // 머리 셋 + 프레임 하나 + (사유 없이 끝났으므로) connectionLost
        assert_eq!(received.len(), 5);
        assert!(received[0].len() > 200_000 && received[0][0] == LocalFrameKind::Json as u8);
        // frames_done 의 단위: 종류를 가리지 않고 창으로 간 Channel 메시지의 전체 길이(종류 바이트 포함)
        assert_eq!(progress.sent_bytes, received.iter().map(|message| message.len() as u64).sum::<u64>());
    }

    /// 뷰어 창은 상대가 보낸 비트스트림을 푸는 창이다 — 메인 창과 localStorage 를 같이 쓰면 그 창의 스크립트가 커맨드 가드를
    /// 지나지 않고 터미널 초기 입력 예약(`gp:term-initial-input`)을 적어 명령을 실행시킨다.
    #[test]
    fn the_viewer_window_does_not_share_web_storage_with_the_other_windows() {
        let commands = production_source("src/commands/remote.rs");
        let builder_start = "WebviewWindowBuilder::new(&builder_app, REMOTE_VIEWER_WINDOW_LABEL";
        assert_eq!(commands.matches(builder_start).count(), 1, "뷰어 창을 만드는 곳은 한 군데여야 한다");
        let builder = commands.split(builder_start).nth(1).and_then(|rest| rest.split(".build()").next()).expect("the viewer window builder chain");
        // wry 0.55.1: Windows 는 InPrivate 프로필(webview2 `SetIsInPrivateModeEnabled`), Linux 는 일회용 WebContext
        // (webkitgtk `WebContext::new_ephemeral`), macOS 는 `nonPersistentDataStore` — 셋 다 다른 창의 저장소와 갈린다
        assert!(builder.contains(".incognito(true)"), "뷰어 창이 다른 창과 같은 웹 저장소를 쓴다:{builder}");
        // 유저데이터 폴더와 브라우저 인자는 다른 창과 같아야 한다(다르면 WebView2 가 그 창의 초기화를 거절한다)
        assert!(builder.contains(".gpv_webview_env()"), "{builder}");
    }

    /// net 의 stderr 에는 상대가 고른 문구가 실릴 수 있다(QUIC 닫기 프레임의 사유가 오류 문구에 그대로 나온다).
    #[test]
    fn net_stderr_reaches_the_app_log_only_through_the_cleaner() {
        for (file, reader) in [("src/remote_viewer_link.rs", "fn log_viewer_net_stderr("), ("src/remote_host_link.rs", "fn log_host_net_stderr(")] {
            let source = production_source(file);
            let body = source.split(reader).nth(1).and_then(|rest| rest.split("\n}\n").next()).unwrap_or_else(|| panic!("{file}: {reader} 가 없다"));
            assert!(body.contains("remote_net_stderr_line_for_log(&line)"), "{file}: stderr 줄이 정리 없이 로그로 간다");
            assert!(!body.contains("from_utf8_lossy"), "{file}: stderr 줄을 정리 함수 밖에서 문자열로 바꾼다");
        }
    }

    #[test]
    fn viewer_net_args_follow_the_process_contract() {
        let args = |local_test_relay| -> Vec<String> { viewer_net_args(Path::new("data/remote-viewer.key"), local_test_relay).iter().map(|a| a.to_string_lossy().into_owned()).collect() };
        assert_eq!(args(false), ["--viewer", "--key-file", "data/remote-viewer.key"]);
        // 피처 없는 net 은 dev 플래그를 "알 수 없는 인자"로 거절한다 — 꺼져 있으면 하나도 나가지 않는다
        assert_eq!(args(true), ["--viewer", "--key-file", "data/remote-viewer.key", "--dev-insecure-relay"]);
    }

    #[test]
    fn connect_attempts_begun_before_a_cancel_stay_cancelled() {
        let mut link = ViewerLink { target: None, session: None, connects_begun: 0, connects_cancelled_through: 0 };
        link.connects_begun += 1;
        let before_close = link.connects_begun;
        assert!(!link.connect_is_cancelled(before_close));
        // 창이 닫혔다 — 띄우는 중이던 시도는 세션을 들여놓지 못한다
        assert!(link.cancel_connects_in_flight().is_none());
        assert!(link.connect_is_cancelled(before_close));
        // 다시 연 창의 접속은 새 번호라 걸리지 않는다
        link.connects_begun += 1;
        assert!(!link.connect_is_cancelled(link.connects_begun));
        // 앱 종료 뒤에는 어떤 번호도 통과하지 못한다
        link.connects_cancelled_through = u64::MAX;
        link.connects_begun += 1;
        assert!(link.connect_is_cancelled(link.connects_begun));
        // 종료 정리가 닫은 뷰어 창의 Destroyed 훅이 뒤따라와도 그대로다
        assert!(link.cancel_connects_in_flight().is_none());
        link.connects_begun += 1;
        assert!(link.connect_is_cancelled(link.connects_begun));
    }
}
