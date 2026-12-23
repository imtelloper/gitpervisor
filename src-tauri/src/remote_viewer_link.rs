//! 뷰어 net(`gitpervisor-remote-net --viewer`) 링크와 뷰어 창의 커맨드 가드
//! (DOCS/remote-desktop-design.md §6.5 · §9.2 · §9.3 · §11.4).
//!
//! GUI 는 뷰어 net 을 자식으로 띄워 그 stdout 프레임을 뷰어 창의 Channel 로 옮기고, 창이 보낸 것을 stdin 으로 넘길 뿐이다 —
//! 인터넷 바이트를 푸는 것은 저쪽 프로세스다(메인 exe 는 네트워크 크레이트를 링크하지 않는다).
//!
//! 접속 하나 = 탭 하나 = 뷰어 net 프로세스 하나다(D-U5 개정, 2026-12-01). 뷰어 창은 여럿일 수 있고(`remote-viewer-<n>`) 창마다
//! 탭이 여럿이다. 탭(세션)은 자기를 연 창 하나에만 묶이고(`owner_window`), 새 창으로 옮기면 그 묶음이 바뀐다.
//! **같은 뷰어 키의 프로세스가 동시에 여럿 뜬다** — 두 호스트가 같은 릴레이를 쓰고 한쪽이 중계 전용이면 나중에 붙은 쪽이 릴레이
//! 수신을 가져간다(§9.3 `[실측 ① A3]`). 한 탭 안의 다시 접속은 여전히 앞 프로세스가 끝난 뒤에만 띄운다.
//!
//! 뷰어 창은 상대가 보낸 비트스트림을 푸는 창이다(T11). 디코더 결함으로 그 창의 스크립트 실행을 얻어도 닿는 곳을 좁히려고
//! 셋을 한다: 그 창이 부를 수 있는 앱 커맨드는 `REMOTE_VIEWER_WINDOW_COMMANDS` 뿐이고, 접속 대상은 메인 창이 탭을 열 때
//! 정해 둔 것으로만 정해지며(커맨드 인자로 받지 않는다), 세션 id 를 받는 커맨드는 **부른 창이 그 세션의 주인일 때만** 듣는다
//! (창 A 의 스크립트가 창 B 의 접속에 입력을 넣지 못하게).

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use gpv_remote_core::file_wire::{FileRpcOp, FileRpcReply};
use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, split_local_view_video_body, FileTransferResult, GuiToViewerNetMessage,
    LocalFrameError, LocalFrameKind, RemoteViewerDisconnectReason, RemoteViewerLinkState, ViewerNetToGuiMessage,
};
use gpv_remote_core::peer_text::{sanitize_peer_text, PEER_TEXT_MAX_CHARS};
use gpv_remote_core::wire::{RemoteHostNotice, RemotePermission, RemoteScreenProfile, REMOTE_EXTRA_VIEWS_MAX, VIDEO_FRAME_META_BYTES, VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT};
use serde::Serialize;
use tauri::ipc::{Channel, Response};
use tauri::Manager;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_remote;
use crate::remote_host_link::{read_local_frame, remote_binary_paths, remote_dev_tools, remote_net_stderr_line_for_log, wait_or_kill_remote_child};

/// 뷰어 창 라벨의 줄기 — 창마다 `remote-viewer-<n>` 이고 n 은 앱이 떠 있는 동안 다시 쓰지 않는다. 다시 쓰면 닫히는 창의 Destroyed
/// 훅이 같은 라벨로 새로 연 창의 탭을 치우고, 라벨로만 갈리는 Tauri Channel 큐에서 옛 창의 몫이 새 창에 섞인다.
/// **`float-` · `doc-` 로 시작하면 안 된다** — Destroyed 훅의 float 분기는 라벨 뒷부분을 PTY id 로 보고 세션을 죽이고,
/// capabilities/default.json 의 `float-*` · `doc-*` 는 이 창에 플러그인 권한을 통째로 준다(구조 테스트가 본다).
pub(crate) const REMOTE_VIEWER_WINDOW_LABEL_STEM: &str = "remote-viewer";

/// 줄기만 본다(뒤의 `-<n>` 까지 맞춰 보지 않는다) — 커맨드 가드는 넓게 걸릴수록 안전하다.
pub(crate) fn is_remote_viewer_window_label(label: &str) -> bool {
    label.starts_with(REMOTE_VIEWER_WINDOW_LABEL_STEM)
}

fn remote_viewer_window_label(nth: u64) -> String {
    format!("{REMOTE_VIEWER_WINDOW_LABEL_STEM}-{nth}")
}

/// 뷰어 창이 부를 수 있는 앱 커맨드 — **이름 목록**이다. 접두사(`remote_viewer_`)로 걸면 저장된 PC 의 릴레이 URL 을 바꾸는
/// `remote_viewer_edit_host` 와 그 형제들이 같이 열린다. 여기 더하는 커맨드는 "부른 창의 탭(세션)"에만 작용해야 한다.
pub(crate) const REMOTE_VIEWER_WINDOW_COMMANDS: [&str; 28] = [
    "remote_viewer_bootstrap",
    "remote_viewer_window_attach",
    "remote_viewer_connect",
    "remote_viewer_input",
    "remote_viewer_frames_done",
    "remote_viewer_video_stats",
    // 화면 코덱 사건을 앱 로그 한 줄로 — 정해진 종류 · 숫자만 받고 1분 상한이 있다(remote_viewer_screen_log.rs). 탭 · 세션에 작용하지 않는다
    "remote_viewer_screen_event",
    "remote_viewer_release_all",
    "remote_viewer_pause",
    "remote_viewer_resume",
    "remote_viewer_select_display",
    // 모니터 고르기 카드의 축소 화면을 청한다 — 그 탭의 세션에만 간다(호스트 net 이 세션 · 3초 간격을 본다)
    "remote_viewer_display_thumbnails",
    // 그 탭의 다른 모니터를 새 창(보조 화면)으로 연다 — 주인 창만. 보조 창은 붙을 때 자기 세션 · 화면 번호를 Rust 에서 받는다(창이 고르지 않는다)
    "remote_viewer_open_display_window",
    "remote_viewer_view_attach",
    // 그 탭이 연결한 원격 PC 를 잠근다 · 끝날 때 잠글지 정한다(원격 도입 설계서 §8-K) — 제어 세션만 지나간다(뷰어 net · 호스트 net 이 거른다)
    "remote_viewer_lock_host",
    "remote_viewer_lock_on_end",
    // 그 탭이 연결한 원격 PC 모니터의 해상도를 바꾼다(§8-N) — 제어 세션만 지나간다(뷰어 net · 호스트 net 이 거른다)
    "remote_viewer_set_display_mode",
    // 영상에 커서를 그릴지 바꾼다(§10-P) — 제어 세션만 지나간다(뷰어 net · 호스트 net 이 거른다)
    "remote_viewer_video_cursor",
    // 화면 코덱의 장 요청 · 초기화 · [화면] 단계 — 그 탭이 받는 영상에만 작용한다(보기 전용 세션도 지나간다)
    "remote_viewer_screen_request",
    "remote_viewer_screen_reset",
    "remote_viewer_screen_profile",
    "remote_viewer_disconnect",
    "remote_viewer_close_tab",
    "remote_viewer_move_tab_to_new_window",
    "remote_viewer_close_window",
    "remote_viewer_clipboard_sync",
    // 파일 창(별도 문서 창)을 여는 것뿐이다 — 파일 커맨드(`fm_*`)는 이 창에 열지 않는다(파일 전송 설계서 R-K9)
    "remote_viewer_open_files",
    // PNG 바이트를 받아 Rust 가 저장 대화상자를 띄워 쓴다(remote_viewer_snapshot.rs) — 창은 파일 권한을 받지 않는다. 세션 · 탭에 작용하지 않는다.
    "remote_viewer_save_snapshot",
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
/// 뷰어 net 도 호스트의 알림 · 영상 run · 커서 모양 빈도를 스스로 거른다 — 이 값은 그 위의 두 번째 겹이라, 그쪽이 통과시키는 몰림
/// (10초 몫이 한꺼번에 와도 알림 · 영상 run 80건 + 커서 모양 150건 = 230건)에는 닿지 않게 잡았다. 정상 호스트의 커서 모양은 초당 10건까지다.
const VIEWER_LINK_MESSAGES_PER_SECOND_MAX: u32 = 256;
/// 창으로 가는 메시지(영상 · JSON 전부)의 1초 건수. 넘으면 **끊지 않고** 다음 1초까지 읽기를 미룬다 — 쉬는 동안 뷰어 net · QUIC 수신 창 ·
/// 호스트 송신이 차례로 막힌다. 위의 JSON 상한이 못 보는 것을 막는다: 1KiB 미만 영상 프레임도 건마다 메인 이벤트 루프의 eval 이고,
/// 십수 바이트짜리 유효 프레임은 8MiB 안에 수십만 건이 선다.
/// 값은 60fps 의 5배다(가정 — 실측 없음). 정상 세션은 초당 60장 + JSON 한두 건(커서를 바꾸는 동안은 + 커서 모양 10건)이고, 뷰어 net 이
/// 한꺼번에 넘길 수 있는 JSON(10초 몫 230건)이 겹쳐도 290건이라 닿지 않는다. 닿는 것은 역압이 풀린 직후의 몰림뿐이고, 그때도 밀린 프레임을 실시간의 4배(초당 240장)로
/// 따라잡는다 — 10초 치(600장)가 2.5초. JSON 상한보다는 커야 한다: 작으면 JSON 폭주가 여기서 늦춰져 그 상한에 영영 닿지 않는다.
const VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX: u32 = 300;
const _: () = assert!(VIEWER_WINDOW_MESSAGES_PER_SECOND_MAX > VIEWER_LINK_MESSAGES_PER_SECOND_MAX);
/// 창이 큐에서 가져갔는지 다시 보는 간격 — 가져가는 것(Tauri 안의 fetch)은 읽기 스레드를 깨워 주지 않는다.
const VIEWER_WINDOW_QUEUE_POLL: Duration = Duration::from_millis(50);

// ── 뷰어 창의 커맨드 가드 ────────────────────────────────────────────────────

fn remote_viewer_window_may_call(webview_label: &str, window_label: &str, command: &str) -> bool {
    // 창 라벨도 본다 — 그 창에 얹힌 다른 webview 가 있어도 같은 제한 아래에 둔다
    let from_viewer_window = is_remote_viewer_window_label(webview_label) || is_remote_viewer_window_label(window_label);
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
            let command = invoke.message.command();
            // 오피스 도구 창도 자기 허용 목록만 부른다(commands/office_app.rs) — 가드는 이 한 곳이다
            remote_viewer_window_may_call(webview.label(), window.label(), command)
                && crate::commands::office_app_window_may_call(webview.label(), command)
                && crate::commands::office_app_window_may_call(window.label(), command)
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
    /// 뷰어 net 에 마지막으로 `VideoDrawn` 을 넘긴 때.
    drawn_reported_at: Option<Instant>,
    /// 세션을 끝내는 중이다 — 창에 더 보내지 않고 뷰어 net 의 출력만 비운다.
    ending: bool,
}

/// 뷰어 net 에 넘기는 `VideoDrawn` 의 최소 간격. 창은 250ms 마다 보고한다(`REMOTE_FRAMES_DONE_INTERVAL_MS`) — 이 간격은 그 박자를
/// 거르지 않고(타이머가 몇 ms 일찍 와도 넘긴다) 창이 보고를 몰아칠 때만 막는다.
const VIEWER_VIDEO_DRAWN_MIN_GAP: Duration = Duration::from_millis(100);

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

    /// 그린 프레임이 나아갔으면 뷰어 net 에 넘길 `VideoDrawn` 을 돌려준다(B-4 video-2 — 호스트 사다리가 "넘긴 것"이 아니라 "그린 것"을 본다).
    fn note_finished(&self, bytes: u64, last_drawn: Option<(u32, u32)>, decode_queue: u32, now: Instant) -> Option<GuiToViewerNetMessage> {
        let mut progress = self.progress();
        // 보낸 것보다 많이 끝냈다고는 쳐 주지 않는다 — 창이 숫자를 부풀려 상한을 미리 벌어 두지 못하게
        progress.finished_bytes = progress.finished_bytes.saturating_add(bytes).min(progress.sent_bytes);
        let advanced = last_drawn.filter(|drawn| progress.last_drawn.is_none_or(|known| *drawn > known));
        // 호출은 순서가 뒤바뀌어 도착할 수 있다 — 가장 새 프레임만 남긴다
        if last_drawn.is_some_and(|drawn| progress.last_drawn.is_none_or(|known| drawn >= known)) {
            progress.last_drawn = last_drawn;
            progress.decode_queue = decode_queue;
        }
        let report = match advanced {
            Some((run_id, ts_ms)) if progress.drawn_reported_at.is_none_or(|at| now.saturating_duration_since(at) >= VIEWER_VIDEO_DRAWN_MIN_GAP) => {
                progress.drawn_reported_at = Some(now);
                Some(GuiToViewerNetMessage::VideoDrawn { run_id, ts_ms, decode_queue })
            }
            _ => None,
        };
        drop(progress);
        self.progress_changed.notify_all();
        report
    }

    #[cfg(test)]
    fn note_finished_now(&self, bytes: u64, last_drawn: Option<(u32, u32)>, decode_queue: u32) -> Option<GuiToViewerNetMessage> {
        self.note_finished(bytes, last_drawn, decode_queue, Instant::now())
    }

    fn start_ending(&self) {
        self.progress().ending = true;
        self.progress_changed.notify_all();
    }

    /// 세션이 다른 창으로 옮겨 갔다 — 옛 창이 끝냈다고 돌려주지 않은 몫은 이제 돌아오지 않는다. 남겨 두면 그만큼이 새 창의 상한에 영구히 선다.
    fn forget_unfinished(&self) {
        let mut progress = self.progress();
        progress.finished_bytes = progress.sent_bytes;
        drop(progress);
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
        let mut last_advance = (Instant::now(), self.progress().finished_bytes, u64::MAX);
        loop {
            // 락 순서는 창 → progress 다(옮기기는 창 락 아래에서 progress 를 고친다) — 큐 조회는 창 락을 잡으므로 progress 를 놓고 한다.
            // 그 사이의 보고는 아래에서 다시 읽고, 큐 변화는 어차피 폴링으로 본다
            let queued = window_queue_bytes();
            let progress = self.progress();
            if progress.ending {
                return ViewerVideoRoom::Ending;
            }
            if progress.sent_bytes - progress.finished_bytes <= VIEWER_VIDEO_UNFINISHED_MAX_BYTES && queued <= VIEWER_VIDEO_UNFINISHED_MAX_BYTES {
                return ViewerVideoRoom::Open;
            }
            if progress.finished_bytes != last_advance.1 || queued < last_advance.2 {
                last_advance = (Instant::now(), progress.finished_bytes, queued);
            }
            let Some(left) = stall_timeout.checked_sub(last_advance.0.elapsed()).filter(|left| !left.is_zero()) else {
                return ViewerVideoRoom::Stalled;
            };
            drop(self.progress_changed.wait_timeout(progress, left.min(VIEWER_WINDOW_QUEUE_POLL)).unwrap_or_else(|e| e.into_inner()));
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

// ── 탭(세션)과 그 주인 창 ────────────────────────────────────────────────────

/// 탭이 붙을 대상 — 메인 창이 `open_remote_viewer_window` 로 정한다. `host_id` 는 저장된 PC 의 키다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteViewerTarget {
    pub host_id: String,
    pub want: RemotePermission,
}

/// 뷰어 창의 탭 하나 — `src/lib/ipc.ts` 의 `RemoteViewerTab`. 이름은 내가 붙인 것이다(§5.1 — 상대에게서 받지 않는다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteViewerTab {
    pub session_id: u64,
    pub host_name: String,
    pub want: RemotePermission,
    /// 이 탭의 [화면] 단계와 H.264 안전망 — 창이 마지막으로 `remote_viewer_screen_profile` 에 넘긴 값. 새 창으로 옮긴 탭이 이 값으로
    /// 시작한다(안 그러면 새 창이 글자 우선으로 시작해 호스트를 되돌렸다). 단계는 늘 아는 넷 중 하나다(`known` 을 거쳐 적는다).
    pub screen_profile: RemoteScreenProfile,
    pub h264_fallback: bool,
}

/// 뷰어 창이 `remote_viewer_window_attach` 로 받는 알림 — `src/lib/ipc.ts` 의 `RemoteViewerWindowEvent`. 이 창은 이벤트 권한이
/// 없어 Channel 로 받는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum RemoteViewerWindowEvent {
    /// 이 탭이 이 창의 것이다 — 없으면 붙이고, 있으면 고른다(끝난 탭이면 거기서 다시 접속한다).
    FocusTab { tab: RemoteViewerTab },
    /// 복사한 텍스트가 상한(128KiB)을 넘어 그 탭의 호스트로 보내지 않았다(§7.7). 내용은 싣지 않는다.
    ClipboardTooLarge { session_id: u64, bytes: u64 },
}

/// 세션의 메시지가 가는 곳 — 탭을 새 창으로 옮기면 통째로 바뀐다. 함수로 들고 있는 것은 테스트가 창 없이 세션을 만들려는 것이다.
struct ViewerWindowSink {
    label: String,
    send: Box<dyn Fn(Vec<u8>) -> bool + Send>,
    /// 이 창이 Tauri 큐에서 아직 가져가지 않은 바이트(라벨로 센다 — 같은 창의 다른 탭 몫도 들어 있다).
    queued_bytes: Box<dyn Fn() -> u64 + Send>,
    /// 이 창 몫으로 남은 큐 항목을 버리고 그 수를 돌려준다. 창이 사라진 뒤에도 된다(라벨로 지운다).
    discard_queue: Box<dyn Fn() -> usize + Send>,
}

fn viewer_window_sink(webview: &tauri::Webview, to_window: Channel<Response>) -> ViewerWindowSink {
    let (queue_view, discard_view) = (webview.clone(), webview.clone());
    ViewerWindowSink {
        label: webview.label().to_string(),
        send: Box::new(move |bytes| send_to_viewer_window(&to_window, bytes)),
        queued_bytes: Box::new(move || queue_view.pending_channel_data_bytes() as u64),
        discard_queue: Box::new(move || discard_view.discard_pending_channel_data()),
    }
}

/// 창으로 가는 메시지 중 새 창에 다시 보여 줘야 하는 것 — 옮겨 간 창은 그 세션이 어디까지 왔는지 모른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewerWindowMessageKind {
    State,
    /// 끊김(Disconnected) — 마지막 상태이고, 이 뒤로 그 접속은 다른 Channel 로 갈아탈 수 없다.
    Ended,
    Displays,
    Other,
    /// 보조 화면(모니터를 새 창으로)의 것 — 그 창으로 간다. 붙은 창이 없으면 버린다.
    View(u8),
}

/// 읽기 스레드와 "다른 창으로 옮기기"가 같이 쓴다. 락 순서는 `VIEWER_LINK` → 이것 → `ViewerVideoBackpressure::progress` 다(거꾸로
/// 잡지 않는다) — 옮기기는 끝난 접속 판정 · 받는 곳 교체 · 다시 보낸 몫의 셈을 이 락 하나 아래에서 해야 보내기와 엇갈리지 않는다.
struct ViewerWindowLink {
    sink: ViewerWindowSink,
    /// 마지막 `State` 와 그 뒤의 마지막 `Displays` — 창 메시지 그대로.
    last_state: Option<Vec<u8>>,
    last_displays: Option<Vec<u8>>,
    /// 탭을 새 창으로 옮기는 중이다 — 새 창이 붙기 전에 옛 창이 닫혀 보내기가 실패해도 세션을 끝내지 않는다(그 사이 것은 버린다).
    moving: bool,
    /// 창에 끊김을 보냈다. 뷰어 net 은 그 뒤 엔드포인트를 닫느라 ~1초 더 살아 있다 — 그 사이의 [다시 접속]이 이 접속에 갈아타면
    /// 새 시도는 끊김만 다시 받고 호스트에는 아무것도 가지 않는다(2026-12-01 e2e 74). 이 락 아래에서 판정해야 보내기와 엇갈리지 않는다.
    ended: bool,
    /// 이 접속의 보조 화면 창들(모니터를 새 창으로) — 접속과 같이 산다: 접속이 끝나면 그 창들도 닫는다.
    views: Vec<ViewerViewWindowLink>,
}

/// 보조 화면 창 하나. `sink` 는 그 창의 페이지가 붙은 뒤에 생긴다(`viewer_view_window_attached`).
struct ViewerViewWindowLink {
    view: u8,
    label: String,
    display_id: u32,
    display_number: u32,
    sink: Option<ViewerWindowSink>,
}

impl ViewerWindowLink {
    fn new(sink: ViewerWindowSink) -> Self {
        Self { sink, last_state: None, last_displays: None, moving: false, ended: false, views: Vec::new() }
    }

    /// 보조 화면 몫은 여기로 오지 않는다(`send_view`).
    fn send(&mut self, bytes: Vec<u8>, kind: ViewerWindowMessageKind) -> bool {
        match kind {
            ViewerWindowMessageKind::State => (self.last_state, self.last_displays) = (Some(bytes.clone()), None),
            ViewerWindowMessageKind::Ended => {
                (self.last_state, self.last_displays, self.ended) = (Some(bytes.clone()), None, true);
                // 보조 화면 창도 끊김을 본다(받으면 스스로 닫는다). 역압 셈에는 넣지 않는다 — 창이 돌려주는 몫은 보낸 것 이하로 잘린다
                for sink in self.views.iter().filter_map(|view| view.sink.as_ref()) {
                    (sink.send)(bytes.clone());
                }
            }
            ViewerWindowMessageKind::Displays => self.last_displays = Some(bytes.clone()),
            ViewerWindowMessageKind::Other | ViewerWindowMessageKind::View(_) => {}
        }
        (self.sink.send)(bytes) || self.moving
    }

    /// false = 받을 창이 없다(아직 붙지 않았다 · 사라졌다) — 부른 쪽이 그 바이트를 역압 셈에서 뺀다. 세션은 끝내지 않는다.
    fn send_view(&mut self, view: u8, bytes: Vec<u8>) -> bool {
        let Some(link) = self.views.iter_mut().find(|link| link.view == view) else { return false };
        let Some(sink) = &link.sink else { return false };
        if (sink.send)(bytes) {
            return true;
        }
        link.sink = None;
        false
    }

    /// 이 접속의 창들(주 창 · 보조 창)이 Tauri 큐에서 아직 가져가지 않은 바이트.
    fn queued_bytes(&self) -> u64 {
        self.views.iter().filter_map(|link| link.sink.as_ref()).fold((self.sink.queued_bytes)(), |sum, sink| sum.saturating_add((sink.queued_bytes)()))
    }

    fn view_for_label(&self, label: &str) -> Option<u8> {
        self.views.iter().find(|link| link.label == label).map(|link| link.view)
    }
}

fn lock_viewer_window(window: &Mutex<ViewerWindowLink>) -> MutexGuard<'_, ViewerWindowLink> {
    window.lock().unwrap_or_else(|e| e.into_inner())
}

struct ViewerNetSession {
    session_id: u64,
    connect_seq: u64,
    process: Child,
    to_net: mpsc::SyncSender<Vec<u8>>,
    video: Arc<ViewerVideoBackpressure>,
    window: Arc<Mutex<ViewerWindowLink>>,
    /// 호스트가 이 접속에 파일을 허락했다(`Connected.files` — 제어 세션 ∧ 호스트가 지원). 읽기 스레드가 그 메시지로 켜고 끊김에 끈다 —
    /// 창이 하는 말로 정하지 않는다(창은 제어 권한을 꾸며 말할 수 있다).
    files: Arc<AtomicBool>,
}

impl ViewerNetSession {
    fn window(&self) -> MutexGuard<'_, ViewerWindowLink> {
        lock_viewer_window(&self.window)
    }
}

struct ViewerTab {
    tab: RemoteViewerTab,
    host_id: String,
    owner_window: String,
    /// 한 탭의 접속은 한 번에 하나만 띄운다 — 앞 뷰어 net 이 끝나기 전에 같은 키 · 같은 호스트의 다음 것이 붙지 않게.
    connect_gate: Arc<Mutex<()>>,
    /// 뷰어 net 을 띄우는 중인 접속 수 — 그 접속은 곧 이 창의 Tauri 큐를 쓴다.
    connecting: u32,
    net: Option<ViewerNetSession>,
}

struct ViewerLink {
    /// 연 순서 그대로 — 창이 탭 줄을 이 순서로 그린다.
    tabs: Vec<ViewerTab>,
    sessions_opened: u64,
    windows_opened: u64,
    connects_begun: u64,
    window_events: Vec<(String, Channel<RemoteViewerWindowEvent>)>,
    last_focused_window: Option<String>,
    /// 앱 종료 정리가 돌았다 — 이 뒤의 탭 · 접속은 전부 거절한다.
    shut_down: bool,
}

impl ViewerLink {
    const fn new() -> Self {
        Self { tabs: Vec::new(), sessions_opened: 0, windows_opened: 0, connects_begun: 0, window_events: Vec::new(), last_focused_window: None, shut_down: false }
    }

    /// 부른 창이 다룰 수 있는 탭 — 없으면 NotFound, 다른 창의 것이면 PermissionDenied.
    fn tab_owned_by(&mut self, session_id: u64, window: &str) -> Result<&mut ViewerTab, IpcError> {
        let tab = self
            .tabs
            .iter_mut()
            .find(|tab| tab.tab.session_id == session_id)
            .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_remote::remote_viewer_tab_not_found(session_id)))?;
        if tab.owner_window != window {
            return Err(IpcError::new(ErrorCode::PermissionDenied, text_remote::remote_viewer_tab_not_yours(session_id)));
        }
        Ok(tab)
    }

    /// 위와 같되 이미 닫힌 탭은 `None` — 끊기 · 닫기 · 늦은 보고는 바라던 상태가 이미 된 것이다.
    fn tab_owned_by_unless_gone(&mut self, session_id: u64, window: &str) -> Result<Option<&mut ViewerTab>, IpcError> {
        match self.tab_owned_by(session_id, window) {
            Ok(tab) => Ok(Some(tab)),
            Err(e) if e.code == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 탭이 닫혔거나 앱이 끝난다 — 띄우는 중이던 접속은 세션을 들여놓지 않는다(볼 창이 없는 접속이 남는다).
    fn connect_is_cancelled(&self, session_id: u64) -> bool {
        self.shut_down || !self.tabs.iter().any(|tab| tab.tab.session_id == session_id)
    }

    /// 이 창 몫의 Tauri 큐를 지금 쓰는(또는 곧 쓸) 접속이 있는가. 있으면 큐를 버리지 않는다 — 큐는 라벨로만 갈려, 버리면 그 접속의
    /// Channel 이 가져갈 항목을 잃고 그 순번에서 영영 멎는다(뒤따르는 메시지가 창 안에 쌓이기만 한다).
    fn window_queue_in_use(&self, window: &str, except_connecting_session: Option<u64>) -> bool {
        self.tabs.iter().any(|tab| {
            let connecting_here = tab.connecting > 0 && tab.owner_window == window && Some(tab.tab.session_id) != except_connecting_session;
            connecting_here || tab.net.as_ref().is_some_and(|net| net.window().sink.label == window)
        })
    }

    fn remove_tab_owned_by(&mut self, session_id: u64, window: &str) -> Result<Option<ViewerTab>, IpcError> {
        if self.tab_owned_by_unless_gone(session_id, window)?.is_none() {
            return Ok(None);
        }
        Ok(self.tabs.iter().position(|tab| tab.tab.session_id == session_id).map(|at| self.tabs.remove(at)))
    }

    fn take_net(&mut self, connect_seq: u64) -> Option<ViewerNetSession> {
        self.tabs.iter_mut().find_map(|tab| tab.net.take_if(|net| net.connect_seq == connect_seq))
    }

    /// 보조 화면 창의 라벨인가 — 그 창은 탭을 받지 않는다(새 탭 · 포커스 기억에서 뺀다).
    fn is_view_window(&self, label: &str) -> bool {
        self.tabs.iter().filter_map(|tab| tab.net.as_ref()).any(|net| net.window().view_for_label(label).is_some())
    }

    /// 부른 창이 그 탭의 주인(0)이거나 그 탭 접속의 보조 화면 창(번호)인가. 보조 창은 입력 · 다 본 바이트 · 화면 당김만 이것으로 말한다.
    fn tab_owned_or_viewed_by(&mut self, session_id: u64, window: &str) -> Result<(&mut ViewerTab, u8), IpcError> {
        let view = self
            .tabs
            .iter()
            .find(|tab| tab.tab.session_id == session_id)
            .and_then(|tab| tab.net.as_ref())
            .and_then(|net| net.window().view_for_label(window))
            .unwrap_or(0);
        if view != 0 {
            let tab = self.tabs.iter_mut().find(|tab| tab.tab.session_id == session_id).expect("found just above under the same lock");
            return Ok((tab, view));
        }
        Ok((self.tab_owned_by(session_id, window)?, 0))
    }

    fn next_window_label(&mut self) -> String {
        self.windows_opened += 1;
        remote_viewer_window_label(self.windows_opened)
    }

    fn send_window_event(&self, window: &str, event: RemoteViewerWindowEvent) {
        // 아직 붙지 않은 창(로드 중 · 다시 로드 중)은 붙을 때 받는 탭 목록에서 본다
        let Some((_, channel)) = self.window_events.iter().find(|(label, _)| label == window) else {
            return;
        };
        if let Err(e) = channel.send(event) {
            log::warn!("[remote-viewer] could not notify the viewer window {window}: {e}");
        }
    }
}

/// **이 락을 쥔 채 기다리지 않는다** — 창의 Destroyed 훅(메인 이벤트 루프)과 초당 수십 번 오는 입력·`frames_done` 이 같이 쓴다.
static VIEWER_LINK: Mutex<ViewerLink> = Mutex::new(ViewerLink::new());

fn viewer_link() -> MutexGuard<'static, ViewerLink> {
    VIEWER_LINK.lock().unwrap_or_else(|e| e.into_inner())
}

/// 새 탭을 둘 창 — 마지막으로 포커스된 뷰어 창이 아직 열려 있으면 그것, 아니면 열린 것 중 가장 나중에 만든 것. 없으면 새 창(None).
fn choose_viewer_window_for_new_tab(last_focused: Option<&str>, open_windows: &[String]) -> Option<String> {
    match last_focused {
        Some(focused) if open_windows.iter().any(|open| open == focused) => Some(focused.to_string()),
        // 라벨 끝의 번호가 만든 순서다 — 길이를 먼저 견줘 "-10" 이 "-9" 뒤에 온다
        _ => open_windows.iter().max_by_key(|label| (label.len(), label.as_str())).cloned(),
    }
}

/// `place_remote_viewer_tab` 의 답 — 그 탭이 사는 창과, 그 창을 새로 만들어야 하는가.
pub(crate) struct RemoteViewerTabPlacement {
    pub window: String,
    pub tab: RemoteViewerTab,
    pub new_window: bool,
}

/// 메인 창의 [접속]. 같은 PC 의 탭이 이미 있으면 새 접속 대신 그 탭(그 창이 고르고, 끝난 탭이면 다시 접속한다), 없으면 새 탭을
/// 마지막으로 포커스된 뷰어 창에 — 그것도 없으면 새 창에 둔다. 다른 탭의 접속은 건드리지 않는다.
/// `open_windows` 는 지금 떠 있는 뷰어 창의 라벨이다.
pub(crate) fn place_remote_viewer_tab(target: RemoteViewerTarget, host_name: &str, open_windows: &[String]) -> Result<RemoteViewerTabPlacement, IpcError> {
    let (placement, (stale, stale_tab)) = {
        let mut link = viewer_link();
        if link.shut_down {
            return Err(IpcError::new(ErrorCode::Cancelled, text_remote::remote_viewer_connect_cancelled()));
        }
        let (mut stale, mut stale_tab) = (None, None);
        if let Some(at) = link.tabs.iter().position(|tab| tab.host_id == target.host_id) {
            if open_windows.contains(&link.tabs[at].owner_window) {
                let known = &mut link.tabs[at];
                // 다음 접속부터 듣는다 — 살아 있는 접속의 권한은 승인 때 정해졌다
                known.tab.want = target.want;
                let placement = RemoteViewerTabPlacement { window: known.owner_window.clone(), tab: known.tab.clone(), new_window: false };
                link.send_window_event(&placement.window, RemoteViewerWindowEvent::FocusTab { tab: placement.tab.clone() });
                return Ok(placement);
            }
            // 그 탭의 창이 막 닫혔다(Destroyed 훅이 아직 치우지 않았다) — 사라질 창으로 보내지 않고 새로 연다
            log::info!("[remote-viewer] session #{} belonged to {}, which is gone — opening a new tab", link.tabs[at].tab.session_id, link.tabs[at].owner_window);
            let removed = link.tabs.remove(at);
            stale_tab = Some(removed.tab.session_id);
            stale = removed.net;
        }
        let tab_windows: Vec<String> = open_windows.iter().filter(|label| !link.is_view_window(label)).cloned().collect();
        let existing = choose_viewer_window_for_new_tab(link.last_focused_window.as_deref(), &tab_windows);
        let new_window = existing.is_none();
        let window = existing.unwrap_or_else(|| link.next_window_label());
        link.sessions_opened += 1;
        let tab = RemoteViewerTab { session_id: link.sessions_opened, host_name: host_name.to_string(), want: target.want, screen_profile: RemoteScreenProfile::TextFirst, h264_fallback: false };
        link.tabs.push(ViewerTab { tab: tab.clone(), host_id: target.host_id, owner_window: window.clone(), connect_gate: Arc::default(), connecting: 0, net: None });
        if !new_window {
            link.send_window_event(&window, RemoteViewerWindowEvent::FocusTab { tab: tab.clone() });
        }
        log::info!("[remote-viewer] session #{} opened in {window}", tab.session_id);
        (RemoteViewerTabPlacement { window, tab, new_window }, (stale, stale_tab))
    };
    close_viewer_file_windows(stale_tab.as_slice());
    if let Some(stale) = stale {
        end_viewer_net_session(stale);
    }
    Ok(placement)
}

/// 탭을 새 창으로 옮긴다 — 접속은 끊지 않는다. 주인을 새 라벨로 바꿔 두면 새 창이 `remote_viewer_connect` 로 그 세션에 붙는다
/// (`rebind_viewer_net_session`). 돌려주는 값: 새 창의 라벨과 그 탭.
pub(crate) fn move_viewer_tab_to_new_window(caller_window: &str, session_id: u64) -> Result<(String, RemoteViewerTab), IpcError> {
    let mut link = viewer_link();
    if link.shut_down {
        return Err(IpcError::new(ErrorCode::Cancelled, text_remote::remote_viewer_connect_cancelled()));
    }
    // 주인 검사가 먼저다 — 남의 탭을 옮기려던 호출이 창 번호를 쓰지 않게
    link.tab_owned_by(session_id, caller_window)?;
    let window = link.next_window_label();
    let tab = link.tab_owned_by(session_id, caller_window)?;
    tab.owner_window = window.clone();
    if let Some(net) = &tab.net {
        net.window().moving = true;
    }
    log::info!("[remote-viewer] session #{session_id} moving from {caller_window} to {window}");
    crate::remote_viewer_clipboard::note_viewer_tab_moved(session_id);
    Ok((window, tab.tab.clone()))
}

/// 새 창을 만들지 못했다 — 옮기려던 탭을 원래 창으로 되돌린다(그 창의 페이지는 성공 답을 받은 뒤에만 탭을 지운다).
pub(crate) fn restore_viewer_tab_owner(session_id: u64, moved_to: &str, back_to: &str) {
    let mut link = viewer_link();
    let Some(tab) = link.tabs.iter_mut().find(|tab| tab.tab.session_id == session_id && tab.owner_window == moved_to) else {
        return;
    };
    tab.owner_window = back_to.to_string();
    if let Some(net) = &tab.net {
        let mut window = net.window();
        window.moving = window.sink.label != back_to;
    }
}

/// 뷰어 창의 포커스(lib.rs 의 Focused 훅) — 다음 [접속]의 새 탭이 이 창에 붙는다.
pub(crate) fn note_viewer_window_focused(window: &str) {
    if is_remote_viewer_window_label(window) {
        let mut link = viewer_link();
        if !link.is_view_window(window) {
            link.last_focused_window = Some(window.to_string());
        }
    }
}

/// 뷰어 창의 페이지가 (다시) 떴다 — 알림 Channel 을 갈아 끼우고 이 창의 탭 목록을 준다. 같은 락 아래라 그 사이에 열린 탭이 빠지지 않는다.
/// 이 창 몫의 Tauri 큐는 여기서 버린다: 큐에 남은 것은 전부 앞 페이지의 Channel 몫이고(새 페이지는 붙은 뒤에만 접속 Channel 을
/// 넘긴다), 아무도 가져가지 않은 채 남으면 이 창 탭들의 역압 상한을 영구히 차지한다.
pub(crate) fn viewer_window_attached(webview: &tauri::Webview, on_event: Channel<RemoteViewerWindowEvent>) -> Result<Vec<RemoteViewerTab>, IpcError> {
    let window = webview.label().to_string();
    if !is_remote_viewer_window_label(&window) {
        return Err(IpcError::new(ErrorCode::PermissionDenied, text_remote::remote_viewer_connect_wrong_window()));
    }
    let mut link = viewer_link();
    link.window_events.retain(|(label, _)| *label != window);
    link.window_events.push((window.clone(), on_event));
    let tabs = link.tabs.iter().filter(|tab| tab.owner_window == window).map(|tab| tab.tab.clone()).collect();
    let discarded = webview.discard_pending_channel_data();
    if discarded > 0 {
        log::info!("[remote-viewer] dropped {discarded} queued messages the previous page of {window} never took");
    }
    Ok(tabs)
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

/// 뷰어 net 을 띄우고 `Version` 을 맞춰 본 뒤 `Start` 까지 보낸 세션. 이후 진행은 전부 `to_window` 로 간다(다른 창으로 옮기기 전까지).
fn start_viewer_net_session(
    webview: &tauri::Webview,
    session_id: u64,
    connect_seq: u64,
    target: &RemoteViewerTarget,
    to_window: Channel<Response>,
    handover: bool,
    requested: RemoteViewerConnectVideo,
) -> Result<ViewerNetSession, IpcError> {
    let app = webview.app_handle();
    let host = crate::commands::saved_remote_viewer_host(app, &target.host_id)?;
    let start = GuiToViewerNetMessage::Start {
        host: crate::commands::saved_remote_viewer_host_address(&host)?,
        want: target.want,
        max_width: VIEWER_MAX_WIDTH_DEFAULT,
        max_height: VIEWER_MAX_HEIGHT_DEFAULT,
        // macOS 키체인(M1c)이 붙기 전에는 세 OS 모두 뷰어 net 이 키 파일을 읽는다
        viewer_key: None,
        handover,
        hide_video_cursor: requested.hide_video_cursor,
        screen_codec: requested.screen_codec,
        h264_fallback: requested.h264_fallback,
        screen_profile: requested.screen_profile,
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
    let window = Arc::new(Mutex::new(ViewerWindowLink::new(viewer_window_sink(webview, to_window))));
    let files = Arc::new(AtomicBool::new(false));
    let (version_tx, version_rx) = mpsc::channel();
    let (to_net, from_window) = mpsc::sync_channel::<Vec<u8>>(VIEWER_NET_COMMAND_QUEUE);
    let (reader_app, reader_video, reader_window, reader_files, host_id) = (app.clone(), video.clone(), window.clone(), files.clone(), target.host_id.clone());
    std::thread::spawn(move || {
        forward_viewer_net_output(
            stdout,
            |bytes, kind| {
                let len = bytes.len() as u64;
                let mut window = lock_viewer_window(&reader_window);
                let ViewerWindowMessageKind::View(view) = kind else { return window.send(bytes, kind) };
                if !window.send_view(view, bytes) {
                    // 받을 창이 없다 — 돌려받을 곳이 없는 몫이라 보낸 셈에서 바로 뺀다(락 순서 창 → progress 그대로)
                    reader_video.note_finished(len, None, 0, Instant::now());
                }
                true
            },
            || lock_viewer_window(&reader_window).queued_bytes(),
            &reader_video,
            &reader_files,
            (session_id, connect_seq),
            |host_minor, host_app| crate::commands::mark_remote_viewer_host_connected(&reader_app, &host_id, host_minor, host_app),
            version_tx,
        )
    });
    std::thread::spawn(move || log_viewer_net_stderr(stderr));
    std::thread::spawn(move || write_viewer_net_input(stdin, from_window));

    let refused = match version_rx.recv_timeout(VIEWER_NET_HANDSHAKE_TIMEOUT) {
        Ok(Ok(())) => {
            log::info!("[remote-viewer] viewer net started (pid {}, connect #{connect_seq}, session #{session_id})", process.id());
            return Ok(ViewerNetSession { session_id, connect_seq, process, to_net, video, window, files });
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
    let ViewerNetSession { session_id, connect_seq, mut process, to_net, video, window, files } = session;
    crate::remote_viewer_clipboard::note_viewer_connection_ended(session_id, connect_seq);
    // 파일 창이 기다리던 답 · 전송을 먼저 깨운다 — 뷰어 net 의 종료(최대 2초)까지 기다리게 하지 않는다
    files.store(false, Ordering::SeqCst);
    forget_viewer_file_waiters(connect_seq);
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
        Ok(Some(status)) => log::info!("[remote-viewer] viewer net ended (connect #{connect_seq}, session #{session_id}, {status}) — {video_summary}"),
        Ok(None) => log::warn!(
            "[remote-viewer] viewer net was still running {}ms after Stop — killed (connect #{connect_seq}, session #{session_id}) — {video_summary}",
            VIEWER_NET_EXIT_GRACE.as_millis()
        ),
        Err(e) => log::warn!("[remote-viewer] could not reap viewer net (pid {}, connect #{connect_seq}, session #{session_id}): {e}", process.id()),
    }
    // 창이 가져가지 않은 프레임은 Tauri 큐에 남는다 — 여기 말고는 지울 곳이 없다(창을 닫아도 남는다). 같은 창의 다른 탭이 그 큐를
    // 쓰고 있거나 곧 쓸 참이면(띄우는 중) 버리지 않는다 — 띄우는 쪽은 새 Channel 을 쓰기 전에 스스로 버린다(`viewer_net_connect`).
    let link = viewer_link();
    let mut window = lock_viewer_window(&window);
    if !link.window_queue_in_use(&window.sink.label, None) {
        log_discarded_viewer_window_queue((window.sink.discard_queue)(), session_id, connect_seq);
    }
    // 보조 화면은 이 접속의 것이다 — 접속이 끝나면 볼 것이 없다. 창은 끊김을 받으면 스스로 닫는다(여기서 창을 부수면 테스트 실행
    // 파일까지 창 코드가 딸려 와 comctl32 v6 매니페스트 없이는 뜨지 않는다 — 2026-12-17)
    let stopped = viewer_window_json_message(&ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Stopped } });
    for view in std::mem::take(&mut window.views) {
        if let (Some(sink), Ok(stopped)) = (&view.sink, &stopped) {
            (sink.send)(stopped.clone());
        }
    }
}

fn log_discarded_viewer_window_queue(discarded: usize, session_id: u64, connect_seq: u64) {
    if discarded > 0 {
        log::info!("[remote-viewer] dropped {discarded} queued messages the viewer window never took (connect #{connect_seq}, session #{session_id})");
    }
}

/// 읽기 스레드가 세션을 끝내야 할 때. 끝내기는 뷰어 net 의 종료를 기다리는데, 그 net 은 이 스레드가 출력을 계속 읽어 줘야
/// Stop 을 처리하고 끝난다 — 그래서 따로 돈다.
fn end_viewer_net_session_from_reader(connect_seq: u64, video: &ViewerVideoBackpressure) {
    video.start_ending();
    std::thread::spawn(move || {
        let session = viewer_link().take_net(connect_seq);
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
        ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { minor, app, permission, host_os, displays, notices, files, auto_approved, can_lock } } => ViewerNetToGuiMessage::State {
            state: RemoteViewerLinkState::Connected { minor, app, permission, host_os, displays, notices: notices.into_iter().map(cleaned).collect(), files, auto_approved, can_lock },
        },
        other => other,
    }
}

/// 로그에 남길 파일 메시지의 종류 — 경로 · 이름이 든 본문은 적지 않는다.
fn remote_viewer_file_message_kind(message: &ViewerNetToGuiMessage) -> &'static str {
    match message {
        ViewerNetToGuiMessage::FileRpcReply { .. } => "FileRpcReply",
        ViewerNetToGuiMessage::FileTransferProgress { .. } => "FileTransferProgress",
        ViewerNetToGuiMessage::FileZipStarted { .. } => "FileZipStarted",
        ViewerNetToGuiMessage::FileTransferEnded { .. } => "FileTransferEnded",
        _ => "other",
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

/// 영상 프레임이 **이 프로세스에 닿은** 시각의 밀림(2026-12-03 — 뷰어 창이 재는 "그린 시각의 밀림"과 견줘 어디서 밀리는지 가른다).
/// 닿은 시각 − 호스트 캡쳐 시각(ts)의 차가 이 실행에서 가장 작았던 장을 0 으로 본다(두 PC 시계를 맞추지 않는다). 여기서 이미 크면
/// 호스트 · 망 · 뷰어 net 쪽이고, 여기는 작은데 창의 숫자만 크면 Channel · WebView · 디코드 쪽이다.
#[derive(Debug, Default)]
struct ViewerVideoArrivalLag {
    run_min_offset_ms: Option<i64>,
    frames: u32,
    lag_total_ms: u64,
    lag_max_ms: u64,
    window_started_ms: i64,
}

const VIEWER_ARRIVAL_LAG_REPORT_MS: i64 = 10_000;

impl ViewerVideoArrivalLag {
    /// 새 캡쳐 실행 — ts 가 0 근처에서 다시 시작한다.
    fn on_video_header(&mut self) {
        self.run_min_offset_ms = None;
    }

    /// `now_ms` = 이 접속이 시작된 뒤 지난 시간. 알릴 때가 됐으면 (장 수, 평균 밀림, 최대 밀림)을 돌려주고 새로 센다.
    fn on_video_frame(&mut self, now_ms: i64, ts_ms: u32) -> Option<(u32, u64, u64)> {
        let offset = now_ms - i64::from(ts_ms);
        let min = self.run_min_offset_ms.map_or(offset, |min| min.min(offset));
        self.run_min_offset_ms = Some(min);
        let lag = (offset - min) as u64;
        self.frames += 1;
        self.lag_total_ms += lag;
        self.lag_max_ms = self.lag_max_ms.max(lag);
        if now_ms - self.window_started_ms < VIEWER_ARRIVAL_LAG_REPORT_MS {
            return None;
        }
        let report = (self.frames, self.lag_total_ms / u64::from(self.frames), self.lag_max_ms);
        (self.frames, self.lag_total_ms, self.lag_max_ms, self.window_started_ms) = (0, 0, 0, now_ms);
        Some(report)
    }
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

fn send_viewer_link_message(to_window: &mut impl FnMut(Vec<u8>, ViewerWindowMessageKind) -> bool, message: &ViewerNetToGuiMessage) -> bool {
    let kind = match message {
        ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { .. } } => ViewerWindowMessageKind::Ended,
        ViewerNetToGuiMessage::State { .. } => ViewerWindowMessageKind::State,
        ViewerNetToGuiMessage::Displays { .. } => ViewerWindowMessageKind::Displays,
        ViewerNetToGuiMessage::VideoHeader(header) if header.view != 0 => ViewerWindowMessageKind::View(header.view),
        ViewerNetToGuiMessage::ViewEnded { view } => ViewerWindowMessageKind::View(*view),
        _ => ViewerWindowMessageKind::Other,
    };
    match viewer_window_json_message(message) {
        Ok(bytes) => to_window(bytes, kind),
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
    mut send_to_window: impl FnMut(Vec<u8>, ViewerWindowMessageKind) -> bool,
    window_queue_bytes: impl Fn() -> u64,
    video: &ViewerVideoBackpressure,
    files_allowed: &AtomicBool,
    (session_id, connect_seq): (u64, u64),
    // 접속이 섰다 — 호스트의 (`HelloAck.minor`, 걸러 낸 앱 판)
    on_connected: impl Fn(u16, Option<&str>),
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
    let arrival_clock = Instant::now();
    let mut arrival_lag = ViewerVideoArrivalLag::default();
    // 품질 단 · boost 가 바뀐 실행만 적는다 — 흐림 · 밀림 보고를 로그로 거꾸로 짚을 때 "그때 몇 단이었나"(session-15)
    let mut logged_quality: Option<(u8, bool, bool)> = None;
    let mut to_window = |bytes: Vec<u8>, kind: ViewerWindowMessageKind| {
        // 건수 상한에 걸리면 다음 1초까지 쉰다 — 끊지 않는다(역압이 풀린 직후의 몰림은 정상이다). 쉬는 사이 끝내기가 시작됐으면
        // 보내지 않는다(받았다고 치고 넘어가면 아래 루프가 남은 출력을 비운다)
        if video.pause_unless_ending(window_message_pace.delay_before_next(Instant::now())) {
            return true;
        }
        video.note_sent(bytes.len() as u64);
        send_to_window(bytes, kind)
    };
    let mut link_message_rate = ViewerLinkMessageRate::default();
    // 시작도 못 한 접속의 실패는 connect 커맨드의 오류로 간다 — 창에 따로 알리지 않는다
    let mut window_heard_the_end = !version_matches;
    while version_matches {
        // 여기서 멈추는 것이 역압이다: 읽지 않으면 뷰어 net 의 대기열과 QUIC 수신 창이 차서 호스트 송신이 막힌다
        if video.wait_for_room(VIEWER_FRAMES_DONE_STALL_TIMEOUT, &window_queue_bytes) == ViewerVideoRoom::Stalled {
            log::warn!(
                "[remote-viewer] the viewer window neither finished nor took any message for {}s with over {VIEWER_VIDEO_UNFINISHED_MAX_BYTES} B outstanding ({} B still queued for it) — ending the session (connect #{connect_seq}, session #{session_id})",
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
                "[remote-viewer] viewer net sent more than {VIEWER_LINK_MESSAGES_PER_SECOND_MAX} messages within a second — ending the session (connect #{connect_seq}, session #{session_id})"
            );
            let flooded = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::ProtocolViolation } };
            send_viewer_link_message(&mut to_window, &flooded);
            window_heard_the_end = true;
            end_viewer_net_session_from_reader(connect_seq, video);
            continue;
        }
        let delivered = match kind {
            LocalFrameKind::Json => match decode_local_json_body::<ViewerNetToGuiMessage>(&body) {
                // 창으로 넘기지 않는다 — 로컬 클립보드는 이 프로세스가 넣는다(§7.7)
                Ok(ViewerNetToGuiMessage::ClipboardText { text }) => {
                    crate::remote_viewer_clipboard::note_viewer_host_clipboard_text(session_id, connect_seq, text.into_inner());
                    true
                }
                // 파일 RPC 의 답 · 전송 진행 · 끝은 파일 창(doc-fm-rd-*)의 몫이다 — 뷰어 창으로는 넘기지 않고 GUI 안의 대기자에게 준다
                // (파일 전송 설계서 R-K9). 위의 JSON 건수 상한에는 같이 세어진다 — 그 계산은 `ViewerFileWaiters` 주석
                Ok(message @ (ViewerNetToGuiMessage::FileRpcReply { .. } | ViewerNetToGuiMessage::FileTransferProgress { .. } | ViewerNetToGuiMessage::FileZipStarted { .. } | ViewerNetToGuiMessage::FileTransferEnded { .. })) => {
                    deliver_viewer_file_message((session_id, connect_seq), message);
                    true
                }
                Ok(message) => {
                    let message = viewer_net_message_for_window(message);
                    match &message {
                        ViewerNetToGuiMessage::VideoHeader(header) if header.view == 0 => {
                            arrival_lag.on_video_header();
                            if logged_quality != Some((header.rung, header.boost, header.screen.is_some())) {
                                logged_quality = Some((header.rung, header.boost, header.screen.is_some()));
                                log::info!(
                                    "[remote-viewer] quality rung {} boost {} codec {} ({}x{} @{}fps, run {}, connect #{connect_seq}, session #{session_id})",
                                    header.rung, header.boost, header.screen.as_ref().map_or("h264", |screen| screen.codec.as_str()), header.width, header.height, header.fps, header.run_id
                                );
                            }
                        }
                        ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { minor, app, permission, files, .. } } => {
                            log::info!("[remote-viewer] connected (connect #{connect_seq}, session #{session_id}, permission {permission:?}, files {files})");
                            // 뷰어 net 이 이미 보기 전용에는 끈 값이다 — 여기서도 제어일 때만 믿는다
                            files_allowed.store(*files && *permission == RemotePermission::Control, Ordering::SeqCst);
                            on_connected(*minor, app.as_deref());
                            // 클립보드 동기화의 권한 판정은 창이 아니라 이 메시지로 한다 — 창은 제어 권한을 꾸며 말할 수 있다
                            if *permission == RemotePermission::Control {
                                crate::remote_viewer_clipboard::note_viewer_control_connected(session_id, connect_seq);
                            }
                        }
                        ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason } } => {
                            log::info!("[remote-viewer] disconnected (connect #{connect_seq}, session #{session_id}): {reason:?}");
                            window_heard_the_end = true;
                            files_allowed.store(false, Ordering::SeqCst);
                            crate::remote_viewer_clipboard::note_viewer_connection_ended(session_id, connect_seq);
                        }
                        // 원격 PC 가 보기 전용으로 낮췄다(session-7) — 연결은 그대로지만 제어 세션의 몫(파일 · 클립보드 동기화 · Win 키
                        // 가로채기)은 끊긴 것과 같이 거둔다. 뷰어 net 은 낮추는 것만 넘긴다
                        ViewerNetToGuiMessage::PermissionChanged { permission } => {
                            log::info!("[remote-viewer] the host changed the permission to {permission:?} (connect #{connect_seq}, session #{session_id})");
                            files_allowed.store(false, Ordering::SeqCst);
                            crate::remote_viewer_clipboard::note_viewer_connection_ended(session_id, connect_seq);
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
                Some(message) => {
                    // 본문 머리 `[flags][ts_ms LE]`(VIDEO_FRAME_META_BYTES) — 길이는 위에서 확인됐다
                    let ts_ms = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
                    if let Some((frames, avg_ms, max_ms)) = arrival_lag.on_video_frame(arrival_clock.elapsed().as_millis() as i64, ts_ms) {
                        log::info!("[remote-viewer] arrival stats (connect #{connect_seq}, session #{session_id}): {frames} frames, lag avg +{avg_ms} ms max +{max_ms} ms, {} B queued for the window", window_queue_bytes());
                    }
                    to_window(message, ViewerWindowMessageKind::Other)
                }
                None => {
                    log::warn!("[remote-viewer] viewer net sent a video frame without picture data — dropped");
                    true
                }
            },
            LocalFrameKind::ViewVideo => match split_local_view_video_body(&body).and_then(|(view, frame)| Some((view, viewer_window_video_message(frame)?))) {
                Some((view, message)) => to_window(message, ViewerWindowMessageKind::View(view)),
                None => {
                    log::warn!("[remote-viewer] viewer net sent an extra-view video frame without a view or picture data — dropped");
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
        link.take_net(connect_seq)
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

/// 살아 있는 세션의 받는 곳을 새 창(의 새 Channel)으로 바꾼다 — 접속 · 승인은 그대로다. 그 창은 이 세션이 어디까지 왔는지 모르므로
/// 마지막 상태를 먼저 보내고, 영상은 새 캡쳐 run(키프레임부터)을 청한다(창의 디코더 복구와 같은 pause → resume — 연결 전이면 뷰어
/// net 이 둘 다 버린다). 옛 창이 끝냈다고 돌려주지 않은 몫은 셈에서 뺀다. 돌려주는 값: 옛 받는 곳(그 창의 큐를 치울지는 부른 쪽이 본다).
/// 끊김이 이미 창에 갔으면 None — 갈아타지 않는다(부른 쪽이 새로 건다).
fn rebind_viewer_net_session(session: &ViewerNetSession, sink: ViewerWindowSink) -> Option<ViewerWindowSink> {
    let mut window = session.window();
    if window.ended {
        log::info!("[remote-viewer] session #{} (connect #{}) already ended — not rebinding it to {}", session.session_id, session.connect_seq, sink.label);
        return None;
    }
    let previous = std::mem::replace(&mut window.sink, sink);
    window.moving = false;
    session.video.forget_unfinished();
    for replay in [window.last_state.clone(), window.last_displays.clone()].into_iter().flatten() {
        session.video.note_sent(replay.len() as u64);
        if !(window.sink.send)(replay) {
            break;
        }
    }
    drop(window);
    for message in [GuiToViewerNetMessage::Pause, GuiToViewerNetMessage::Resume] {
        let queued = encode_local_json_frame(&message).map_err(|e| e.to_string()).and_then(|frame| session.to_net.try_send(frame).map_err(|e| e.to_string()));
        // 못 넣으면 새 창은 다음 키프레임(호스트의 주기 키프레임 · 다음 run)까지 빈 화면이다 — 세션은 그대로 간다
        if let Err(e) = queued {
            log::warn!("[remote-viewer] could not ask for a fresh capture run after moving session #{}: {e}", session.session_id);
        }
    }
    log::info!("[remote-viewer] session #{} now reaches {} (was {})", session.session_id, session.window().sink.label, previous.label);
    Some(previous)
}

/// 접속이 청하는 영상 — 뷰어 net 의 `Start` 에 그대로 실린다.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RemoteViewerConnectVideo {
    /// 창의 커서 선택이 "원격 모양"이다(§10-P).
    pub hide_video_cursor: bool,
    /// 창의 화면 코덱 디코더가 떴다.
    pub screen_codec: bool,
    /// 화면 코덱이 거듭 실패해 H.264 로 받는다(실패 3번째의 안전망).
    pub h264_fallback: bool,
    /// 이 탭의 [화면] 단계.
    pub screen_profile: RemoteScreenProfile,
}

/// 그 탭의 접속을 시작하고 곧바로 돌아온다 — 이후 진행은 `to_window` 로 간다. 그 탭의 접속이 이미 살아 있으면(새 창으로 옮겼다 ·
/// 창이 리로드됐다) 새로 걸지 않고 받는 곳만 이 Channel 로 바꾼다 — 승인을 다시 받지 않는다. 끝이 정해진 접속(끊김이 창에 갔다 ·
/// 끝내는 중)은 뷰어 net 이 아직 떠 있어도 살아 있는 것이 아니다 — 그것을 끝내고 새로 건다. 판정은 창이 보낸 의도가 아니라 접속의
/// 상태로 한다(창은 남의 접속이나 끝난 접속을 붙잡아 둘 수 없다).
///
/// 뷰어 창만, 그 탭의 주인 창만 부를 수 있다: 접속이 끝나면 **그 창 몫의 Tauri 큐를 버리는데**(다른 탭이 쓰지 않을 때), 그 창에 다른
/// Channel(메인 창이라면 터미널 출력)이 있으면 그것들이 멎는다. 뷰어 창의 큰 Channel 메시지는 탭들의 접속 몫뿐이다(창 알림은 작다).
pub(crate) fn viewer_net_connect(webview: tauri::Webview, session_id: u64, to_window: Channel<Response>, handover: bool, requested: RemoteViewerConnectVideo) -> Result<(), IpcError> {
    let window = webview.label().to_string();
    if !is_remote_viewer_window_label(&window) {
        return Err(IpcError::new(ErrorCode::PermissionDenied, text_remote::remote_viewer_connect_wrong_window()));
    }
    let gate = viewer_link().tab_owned_by(session_id, &window)?.connect_gate.clone();
    let _one_connect_per_tab = gate.lock().unwrap_or_else(|e| e.into_inner());
    let cancelled = || IpcError::new(ErrorCode::Cancelled, text_remote::remote_viewer_connect_cancelled());
    let (connect_seq, target, previous) = {
        let mut link = viewer_link();
        if link.shut_down {
            return Err(cancelled());
        }
        link.connects_begun += 1;
        let connect_seq = link.connects_begun;
        let tab = link.tab_owned_by(session_id, &window)?;
        // Channel 의 복제는 같은 받는 곳을 가리킨다 — 갈아타지 못하면(끝난 접속) 원본으로 새로 건다
        let rebound = tab.net.as_ref().filter(|net| !net.video.is_ending()).and_then(|live| rebind_viewer_net_session(live, viewer_window_sink(&webview, to_window.clone())));
        if let Some(previous_sink) = rebound {
            // 옛 창이 이미 닫혔으면 그 몫을 가져갈 페이지가 없다 — 그 창을 쓰는 접속이 더 없을 때만 치운다
            if previous_sink.label != window && !link.window_queue_in_use(&previous_sink.label, None) {
                log_discarded_viewer_window_queue((previous_sink.discard_queue)(), session_id, connect_seq);
            }
            return Ok(());
        }
        tab.connecting += 1;
        (connect_seq, RemoteViewerTarget { host_id: tab.host_id.clone(), want: tab.tab.want }, tab.net.take())
    };
    let started = (|| {
        if let Some(previous) = previous {
            end_viewer_net_session(previous);
        }
        {
            // 앞 접속들이 이 창의 큐에 남긴 것을 새 Channel 이 쓰기 전에 버린다 — 같은 창의 다른 탭이 쓰고 있으면 두고
            let link = viewer_link();
            if !link.window_queue_in_use(&window, Some(session_id)) {
                log_discarded_viewer_window_queue(webview.discard_pending_channel_data(), session_id, connect_seq);
            }
            if link.connect_is_cancelled(session_id) {
                return Err(cancelled());
            }
        }
        start_viewer_net_session(&webview, session_id, connect_seq, &target, to_window, handover, requested)
    })();
    // 띄우는 사이에 탭이 닫혔다 · 앱이 끝난다 — 볼 창이 없는 접속을 남기지 않는다. 읽기 스레드가 이미 끝을 봤다(뷰어 net 이 곧바로
    // 끝났다 · 창이 첫 메시지조차 받지 않았다)면 사유는 Channel 로 갔다
    let mut link = viewer_link();
    let cancelled_meanwhile = link.connect_is_cancelled(session_id);
    let tab = link.tabs.iter_mut().find(|tab| tab.tab.session_id == session_id);
    let unused = match (tab, started) {
        (Some(tab), Ok(session)) if !cancelled_meanwhile && !session.video.is_ending() => {
            tab.connecting = tab.connecting.saturating_sub(1);
            // 띄우는 사이에 탭이 새 창으로 옮겨 갔다 — 새 창이 붙을 때까지 옛 창이 닫혀도 끝내지 않는다
            if tab.owner_window != window {
                session.window().moving = true;
            }
            tab.net = Some(session);
            return Ok(());
        }
        (tab, started) => {
            if let Some(tab) = tab {
                tab.connecting = tab.connecting.saturating_sub(1);
            }
            started?
        }
    };
    drop(link);
    end_viewer_net_session(unused);
    if cancelled_meanwhile {
        Err(cancelled())
    } else {
        Ok(())
    }
}

/// 그 탭의 뷰어 net 에 메시지 하나를 넘긴다. 기다리지 않는다 — 대기열이 차 있으면 실패한다.
pub(crate) fn viewer_net_send(window: &str, session_id: u64, message: &GuiToViewerNetMessage) -> Result<(), IpcError> {
    let frame = encode_viewer_net_message(message)?;
    let mut link = viewer_link();
    let session = link.tab_owned_by(session_id, window)?.net.as_ref().ok_or_else(viewer_net_not_connected)?;
    viewer_net_try_send(session, frame)
}

/// 주인 창 · 보조 화면 창이 자기 화면의 메시지를 넘긴다 — 화면 번호는 부른 창의 라벨로 정한다(창이 남의 화면 번호를 고르지 못한다).
pub(crate) fn viewer_net_send_for_window_view(window: &str, session_id: u64, message: impl FnOnce(u8) -> GuiToViewerNetMessage) -> Result<(), IpcError> {
    let mut link = viewer_link();
    let (tab, view) = link.tab_owned_or_viewed_by(session_id, window)?;
    let session = tab.net.as_ref().ok_or_else(viewer_net_not_connected)?;
    viewer_net_try_send(session, encode_viewer_net_message(&message(view))?)
}

/// 탭의 [화면] 단계 · H.264 안전망을 적고 그 탭의 뷰어 net 에 넘긴다. 보내기가 실패해도(대기열이 참) 탭의 선택은 이 값이다 — 창이 다시 보낸다.
pub(crate) fn viewer_net_send_screen_profile(window: &str, session_id: u64, profile: RemoteScreenProfile, h264_fallback: bool) -> Result<(), IpcError> {
    let profile = profile.known();
    let frame = encode_viewer_net_message(&GuiToViewerNetMessage::ScreenProfile { profile, h264_fallback })?;
    let mut link = viewer_link();
    let tab = link.tab_owned_by(session_id, window)?;
    tab.tab.screen_profile = profile;
    tab.tab.h264_fallback = h264_fallback;
    let session = tab.net.as_ref().ok_or_else(viewer_net_not_connected)?;
    viewer_net_try_send(session, frame)
}

/// 클립보드 동기화(remote_viewer_clipboard.rs) · 파일 창(file_manager/remote_desktop.rs)이 그 탭의 뷰어 net 에 보낸다 — 창이 부르는 길이
/// 아니라서 주인 창을 보지 않는다(파일 창은 탭의 주인이 아니다).
pub(crate) fn viewer_net_send_to_session(session_id: u64, message: &GuiToViewerNetMessage) -> Result<(), IpcError> {
    let frame = encode_viewer_net_message(message)?;
    let link = viewer_link();
    let session = link.tabs.iter().find(|tab| tab.tab.session_id == session_id).and_then(|tab| tab.net.as_ref()).ok_or_else(viewer_net_not_connected)?;
    viewer_net_try_send(session, frame)
}

fn encode_viewer_net_message(message: &GuiToViewerNetMessage) -> Result<Vec<u8>, IpcError> {
    encode_local_json_frame(message).map_err(|e| IpcError::new(ErrorCode::Io, e.to_string()))
}

fn viewer_net_not_connected() -> IpcError {
    IpcError::new(ErrorCode::NotFound, text_remote::remote_viewer_not_connected())
}

/// 기다리지 않는다 — 대기열이 차 있으면 실패한다.
fn viewer_net_try_send(session: &ViewerNetSession, frame: Vec<u8>) -> Result<(), IpcError> {
    session.to_net.try_send(frame).map_err(|e| match e {
        mpsc::TrySendError::Full(_) => IpcError::new(ErrorCode::Busy, text_remote::remote_viewer_net_not_reading()),
        // 뷰어 net 이 끝나 쓰기 스레드가 떠났다 — 세션은 읽기 스레드가 곧 치운다
        mpsc::TrySendError::Disconnected(_) => viewer_net_not_connected(),
    })
}

// ── 파일 창의 응답 대기(DOCS/remote-file-transfer-design.md §7) ─────────────────

/// 파일 전송 하나의 소식(뷰어 net 의 `FileTransferProgress` · `FileZipStarted` · `FileTransferEnded`).
#[derive(Debug)]
pub(crate) enum ViewerFileTransferNews {
    /// 이 전송에서 지금까지 오간 바이트.
    Progress(u64),
    /// zip 의 호스트가 원본을 다 걸었다 — 묶을 바이트의 합. zip 전송에만, 진행보다 먼저 한 번 온다.
    ZipStarted(u64),
    Ended(FileTransferResult),
}

/// 파일 창(file_manager/remote_desktop.rs)이 기다리는 뷰어 net 의 답. 키는 `(접속 번호, id)` — id 는 여기서 매긴다(뷰어 net 은 받은 id 를
/// 그대로 돌려줄 뿐이다). 접속이 끝나면 그 접속의 것을 통째로 버린다: 보내는 쪽이 사라지면 받는 쪽은 "세션이 끝났다"를 안다.
/// 락 순서는 `VIEWER_LINK` → 이것이다(요청은 접속을 찾은 그 락 아래에서 대기자를 넣고 보내야, 그 사이에 끝난 접속의 정리를 비껴가지 않는다).
///
/// 뷰어 net 이 올리는 JSON 은 초당 `VIEWER_LINK_MESSAGES_PER_SECOND_MAX`(256)건을 넘으면 세션이 끊기고, 파일 메시지도 거기 같이 센다.
/// 폴더 걷기는 정상적으로 수천 건의 `list` · `stat` 을 낸다 — 그래도 닿지 않는다: 파일 창의 요청은 답을 받고 다음 것을 보내고(엔진 ·
/// 화면 모두 await), 호스트는 RPC 를 초당 `FILE_RPC_PER_SECOND_MAX`(50)건으로 늦춘다. 폴더 크기 스캔(`fm_dir_sizes`)이 화면 · 전송과
/// 나란히 순차 사슬을 하나 더 돌려도 같다 — 뷰어 net 은 접속의 RPC 를 스트림 하나로 보내고(`run_viewer_file_rpc`) 호스트는 접속마다
/// RPC 스트림을 하나만 받아(`HostFileStreamSlot`) 그 스트림에서 늦추므로, 사슬 수와 무관하게 접속 전체가 50건이다. 답은 요청 수를 넘지
/// 못하므로 초당 50건 + 진행 통지
/// (전송 하나 · 초당 10건) + 평소 몫(경로 · 상태 초당 한두 건) ≈ 62건이다. 호스트가 늦추기를 어기고 즉시 답하면 왕복 시간이 4ms 아래일 때
/// 넘을 수 있는데, 그것은 규약을 어긴 호스트라 끊는 것이 맞다.
#[derive(Default)]
struct ViewerFileWaiters {
    last_id: u32,
    rpcs: HashMap<(u64, u32), tokio::sync::oneshot::Sender<FileRpcReply>>,
    transfers: HashMap<(u64, u32), tokio::sync::mpsc::UnboundedSender<ViewerFileTransferNews>>,
}

impl ViewerFileWaiters {
    /// 이 접속에서 아직 쓰이지 않은 id.
    fn next_id(&mut self, connect_seq: u64) -> u32 {
        loop {
            self.last_id = self.last_id.wrapping_add(1);
            let key = (connect_seq, self.last_id);
            if !self.rpcs.contains_key(&key) && !self.transfers.contains_key(&key) {
                return self.last_id;
            }
        }
    }

    fn add_rpc(&mut self, connect_seq: u64) -> (u32, tokio::sync::oneshot::Receiver<FileRpcReply>) {
        let id = self.next_id(connect_seq);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rpcs.insert((connect_seq, id), tx);
        (id, rx)
    }

    fn add_transfer(&mut self, connect_seq: u64) -> (u32, tokio::sync::mpsc::UnboundedReceiver<ViewerFileTransferNews>) {
        let id = self.next_id(connect_seq);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.transfers.insert((connect_seq, id), tx);
        (id, rx)
    }

    /// 접속이 끝났다 — 그 접속의 대기자를 버려 받는 쪽을 깨운다.
    fn forget_connection(&mut self, connect_seq: u64) {
        self.rpcs.retain(|(seq, _), _| *seq != connect_seq);
        self.transfers.retain(|(seq, _), _| *seq != connect_seq);
    }

    /// 대기자에게 넘겼는가. 받는 쪽이 이미 떠났으면(그 커맨드가 끝났다 · 창이 닫혔다) 넘길 곳이 없을 뿐이다.
    fn deliver(&mut self, connect_seq: u64, message: ViewerNetToGuiMessage) -> bool {
        match message {
            ViewerNetToGuiMessage::FileRpcReply { id, reply } => self.rpcs.remove(&(connect_seq, id)).map(|tx| drop(tx.send(reply))).is_some(),
            ViewerNetToGuiMessage::FileTransferProgress { transfer_id, bytes_done } => {
                self.transfers.get(&(connect_seq, transfer_id)).map(|tx| drop(tx.send(ViewerFileTransferNews::Progress(bytes_done)))).is_some()
            }
            ViewerNetToGuiMessage::FileZipStarted { transfer_id, total_bytes } => {
                self.transfers.get(&(connect_seq, transfer_id)).map(|tx| drop(tx.send(ViewerFileTransferNews::ZipStarted(total_bytes)))).is_some()
            }
            ViewerNetToGuiMessage::FileTransferEnded { transfer_id, result } => {
                self.transfers.remove(&(connect_seq, transfer_id)).map(|tx| drop(tx.send(ViewerFileTransferNews::Ended(result)))).is_some()
            }
            _ => false,
        }
    }
}

static VIEWER_FILE_WAITERS: LazyLock<Mutex<ViewerFileWaiters>> = LazyLock::new(Mutex::default);

fn viewer_file_waiters() -> MutexGuard<'static, ViewerFileWaiters> {
    VIEWER_FILE_WAITERS.lock().unwrap_or_else(|e| e.into_inner())
}

fn forget_viewer_file_waiters(connect_seq: u64) {
    viewer_file_waiters().forget_connection(connect_seq);
}

fn deliver_viewer_file_message((session_id, connect_seq): (u64, u64), message: ViewerNetToGuiMessage) {
    let kind = remote_viewer_file_message_kind(&message);
    if !viewer_file_waiters().deliver(connect_seq, message) {
        // 기다리는 쪽이 없다 — 접속이 끝나 버린 뒤의 늦은 답이거나, 뷰어 net 이 주지 않은 id 로 답했다
        log::debug!("[remote-viewer] a file message had nobody waiting for it (connect #{connect_seq}, session #{session_id}): {kind}");
    }
}

/// 파일 창이 쓸 수 있는 그 탭과 접속 — 접속이 살아 있고(끝내는 중이 아니다) 호스트가 이 접속에 파일을 허락했다.
fn viewer_file_session(link: &ViewerLink, session_id: u64) -> Result<(&ViewerTab, &ViewerNetSession), IpcError> {
    let ended = || IpcError::new(ErrorCode::NotFound, text_remote::remote_viewer_files_session_ended());
    let tab = link.tabs.iter().find(|tab| tab.tab.session_id == session_id).ok_or_else(ended)?;
    let session = tab.net.as_ref().filter(|net| !net.video.is_ending()).ok_or_else(ended)?;
    if !session.files.load(Ordering::SeqCst) {
        return Err(IpcError::new(ErrorCode::PermissionDenied, text_remote::remote_viewer_files_not_allowed()));
    }
    Ok((tab, session))
}

/// 그 탭의 접속이 지금 파일을 쓸 수 있는가 — 전송이 시작조차 못 했을 때 "접속이 끝나서"인지(재접속 뒤 이어 가기) 다른 까닭(다른 전송이
/// 진행 중 · 뷰어 net 이 바쁨)인지 가른다(file_manager/remote_desktop.rs `fm_rd_transfer_begin_failed`).
pub(crate) fn viewer_file_session_is_open(session_id: u64) -> bool {
    viewer_file_session(&viewer_link(), session_id).is_ok()
}

/// 그 탭의 호스트 이름(내가 붙인 것 — 파일 창 제목)을 주되, 파일을 쓸 수 있는 접속일 때만. `owner_window` 를 주면 그 창이 탭의 주인이어야
/// 한다(뷰어 창의 [파일] — 창 A 의 스크립트가 창 B 의 탭으로 파일 창을 열지 못하게). 파일 창 자신은 주인이 아니라 주지 않는다.
pub(crate) fn viewer_files_host_name(owner_window: Option<&str>, session_id: u64) -> Result<String, IpcError> {
    let mut link = viewer_link();
    if let Some(window) = owner_window {
        link.tab_owned_by(session_id, window)?;
    }
    let (tab, _) = viewer_file_session(&link, session_id)?;
    Ok(tab.tab.host_name.clone())
}

/// 호스트에 파일 RPC 하나를 보낸다 — 답은 돌려준 수신기로 온다(접속이 끝나면 답 없이 닫힌다).
pub(crate) fn viewer_file_rpc_begin(session_id: u64, request: FileRpcOp) -> Result<tokio::sync::oneshot::Receiver<FileRpcReply>, IpcError> {
    let link = viewer_link();
    let (_, session) = viewer_file_session(&link, session_id)?;
    let mut waiters = viewer_file_waiters();
    let (id, reply) = waiters.add_rpc(session.connect_seq);
    if let Err(e) = encode_viewer_net_message(&GuiToViewerNetMessage::FileRpc { id, request }).and_then(|frame| viewer_net_try_send(session, frame)) {
        waiters.rpcs.remove(&(session.connect_seq, id));
        return Err(e);
    }
    Ok(reply)
}

/// 받기 · 보내기 하나를 뷰어 net 에 맡긴다 — `start` 가 이 전송의 id 로 보낼 메시지(`FileDownload` · `FileUpload`)를 만든다. 진행과 끝은
/// 돌려준 수신기로 온다(접속이 끝나면 끝 없이 닫힌다).
pub(crate) fn viewer_file_transfer_begin(
    session_id: u64,
    start: impl FnOnce(u32) -> GuiToViewerNetMessage,
) -> Result<(u32, tokio::sync::mpsc::UnboundedReceiver<ViewerFileTransferNews>), IpcError> {
    let link = viewer_link();
    let (_, session) = viewer_file_session(&link, session_id)?;
    let mut waiters = viewer_file_waiters();
    let (transfer_id, news) = waiters.add_transfer(session.connect_seq);
    if let Err(e) = encode_viewer_net_message(&start(transfer_id)).and_then(|frame| viewer_net_try_send(session, frame)) {
        waiters.transfers.remove(&(session.connect_seq, transfer_id));
        return Err(e);
    }
    Ok((transfer_id, news))
}

/// 탭이 닫힐 때 그 탭의 파일 창을 닫을 앱 손잡이 — 파일 창은 뷰어 창의 [파일](`remote_viewer_open_files`)로만 열리므로 그 전에는 쓸 일이 없다.
static VIEWER_FILES_APP: OnceLock<tauri::AppHandle> = OnceLock::new();

pub(crate) fn remember_viewer_files_app(app: &tauri::AppHandle) {
    // 이미 있으면 같은 앱의 손잡이다
    let _ = VIEWER_FILES_APP.set(app.clone());
}

/// 탭이 사라졌다 — 그 탭의 파일 창(`doc-fm-rd-<id>` 또는 그 docId 를 받은 풀 창)을 닫는다(파일 전송 설계서 §4-4). 진행 중 전송은 그 창의
/// Destroyed 훅이 취소한다. 닫기 확인(전송 중이면 묻는다)을 거치지 않게 부순다 — 묻는 창이 이미 사라진 세션을 붙들고 남지 않게.
fn close_viewer_file_windows(session_ids: &[u64]) {
    let Some(app) = VIEWER_FILES_APP.get() else { return };
    for session_id in session_ids {
        let doc_id = format!("fm-rd-{session_id}");
        for label in std::iter::once(format!("{}{doc_id}", crate::DOC_LABEL_PREFIX)).chain(crate::pool_window_label_for_doc(&doc_id)) {
            if let Some(window) = app.get_webview_window(&label) {
                log::info!("[remote-viewer] session #{session_id} is gone, closing its file window {label}");
                if let Err(e) = window.destroy() {
                    log::warn!("[remote-viewer] could not close the file window {label} of session #{session_id}: {e}");
                }
            }
        }
    }
}

/// 그 탭의 주인 창에 알린다(닫힌 탭이면 할 일이 없다).
pub(crate) fn notify_viewer_tab_window(session_id: u64, event: RemoteViewerWindowEvent) {
    let link = viewer_link();
    if let Some(tab) = link.tabs.iter().find(|tab| tab.tab.session_id == session_id) {
        link.send_window_event(&tab.owner_window, event);
    }
}

/// 창이 알리는 그 탭의 클립보드 동기화 조건(보이는가 · 토글) — 그 탭의 주인 창만 말할 수 있다.
pub(crate) fn viewer_clipboard_view(window: &str, session_id: u64, visible: bool, enabled: bool) -> Result<(), IpcError> {
    let mut link = viewer_link();
    link.tab_owned_by(session_id, window)?;
    crate::remote_viewer_clipboard::note_viewer_tab_view(session_id, window, visible, enabled);
    Ok(())
}

/// 창이 그 탭의 호스트에 일시정지를 건다 · 푼다 — Win 키 가로채기의 조건이다(remote_viewer_system_keys.rs). 보내기 전에 적는다:
/// 보내기가 실패해도 창은 그 상태로 치고 입력 수집을 그에 맞춘다.
pub(crate) fn viewer_tab_paused(window: &str, session_id: u64, paused: bool) -> Result<(), IpcError> {
    let mut link = viewer_link();
    link.tab_owned_by(session_id, window)?;
    crate::remote_viewer_clipboard::note_viewer_tab_paused(session_id, paused);
    Ok(())
}

/// 창이 다 처리한 메시지의 바이트 — 영상은 디코드·표시를 끝냈거나 버린 것, JSON 은 받은 것. 닫힌 탭 · 끝난 접속의 늦은 보고는
/// 쓸 곳이 없다. 다른 창의 탭에는 쳐 주지 않는다(그 창의 역압을 풀어 주는 길이 된다).
pub(crate) fn viewer_video_frames_done(window: &str, session_id: u64, bytes: u64, last_drawn: Option<(u32, u32)>, decode_queue: u32) -> Result<(), IpcError> {
    let mut link = viewer_link();
    let reached = match link.tab_owned_or_viewed_by(session_id, window) {
        Ok((tab, view)) => tab.net.as_ref().map(|net| (net, view)),
        Err(e) if e.code == ErrorCode::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Some((session, view)) = reached {
        // 보조 화면이 그린 것은 호스트 사다리의 재료가 아니다(주 화면 것만) — 바이트만 친다
        let last_drawn = last_drawn.filter(|_| view == 0);
        if let Some(drawn) = session.video.note_finished(bytes, last_drawn, decode_queue, Instant::now()) {
            // 뷰어 net 이 밀려 대기열이 찼으면 버린다 — 다음 보고가 더 새 프레임을 싣고, 그동안 뷰어 net 은 마지막으로 받은 것으로 Ack 한다.
            // 이 보고가 실패해도 창의 frames_done(역압)은 실패가 아니다
            if let Err(e) = encode_viewer_net_message(&drawn).and_then(|frame| viewer_net_try_send(session, frame)) {
                log::debug!("[remote-viewer] video drawn report dropped (session #{session_id}): {}", e.message);
            }
        }
    }
    Ok(())
}

/// 창이 그 탭의 접속을 스스로 끊는다(탭은 남는다 — 끊김 화면 · 다시 접속). 접속이 없어도 된다. 돌아온 시점에는 뷰어 net 이
/// 사라져 있어 바로 다음 접속을 띄울 수 있다.
pub(crate) fn viewer_net_disconnect(window: &str, session_id: u64) -> Result<(), IpcError> {
    let session = viewer_link().tab_owned_by_unless_gone(session_id, window)?.and_then(|tab| tab.net.take());
    if let Some(session) = session {
        end_viewer_net_session(session);
    }
    Ok(())
}

/// 탭 닫기 = 그 접속 끊기. 이미 닫힌 탭이면 할 일이 없다.
pub(crate) fn viewer_tab_close(window: &str, session_id: u64) -> Result<(), IpcError> {
    let Some(closed) = viewer_link().remove_tab_owned_by(session_id, window)? else {
        return Ok(());
    };
    log::info!("[remote-viewer] session #{session_id} closed by {window}");
    crate::remote_viewer_clipboard::forget_viewer_clipboard_tabs(&[session_id]);
    close_viewer_file_windows(&[session_id]);
    if let Some(session) = closed.net {
        end_viewer_net_session(session);
    }
    Ok(())
}

// ── 보조 화면(모니터를 새 창으로) ─────────────────────────────────────────────

/// `remote_viewer_open_display_window` 의 답 — 그 모니터의 창이 이미 있으면 그 라벨(올리기만), 없으면 새로 만들 라벨.
pub(crate) enum ViewerDisplayWindowPlan {
    Existing(String),
    New { label: String, host_name: String },
}

/// 주인 창의 [새 창]. 그 모니터를 보는 창이 이미 있으면 그 창을 쓰고(호스트에 다시 열기를 청한다 — 끝난 화면이면 되살아난다), 없으면
/// 빈 번호(1..=3)를 잡아 둔다. 그 창의 페이지가 붙으면(`viewer_view_window_attached`) 호스트에 연다.
pub(crate) fn viewer_open_display_window(window: &str, session_id: u64, display_id: u32, display_number: u32) -> Result<ViewerDisplayWindowPlan, IpcError> {
    let mut link = viewer_link();
    if link.shut_down {
        return Err(IpcError::new(ErrorCode::Cancelled, text_remote::remote_viewer_connect_cancelled()));
    }
    let tab = link.tab_owned_by(session_id, window)?;
    let host_name = tab.tab.host_name.clone();
    let net = tab.net.as_ref().filter(|net| !net.video.is_ending()).ok_or_else(viewer_net_not_connected)?;
    let net_window = net.window();
    if let Some(existing) = net_window.views.iter().find(|link| link.display_id == display_id) {
        let (view, label) = (existing.view, existing.label.clone());
        drop(net_window);
        viewer_net_try_send(net, encode_viewer_net_message(&GuiToViewerNetMessage::OpenView { view, display_id })?)?;
        return Ok(ViewerDisplayWindowPlan::Existing(label));
    }
    let view = (1..=REMOTE_EXTRA_VIEWS_MAX)
        .find(|view| net_window.views.iter().all(|link| link.view != *view))
        .ok_or_else(|| IpcError::new(ErrorCode::Busy, text_remote::remote_viewer_display_windows_full(REMOTE_EXTRA_VIEWS_MAX)))?;
    drop(net_window);
    let label = link.next_window_label();
    let net = link.tabs.iter().find(|tab| tab.tab.session_id == session_id).and_then(|tab| tab.net.as_ref()).expect("checked above under the same lock");
    net.window().views.push(ViewerViewWindowLink { view, label: label.clone(), display_id, display_number, sink: None });
    log::info!("[remote-viewer] session #{session_id} opens display {display_id} as view {view} in {label}");
    Ok(ViewerDisplayWindowPlan::New { label, host_name })
}

/// 새 창을 만들지 못했다 — 잡아 둔 번호를 놓는다.
pub(crate) fn viewer_display_window_failed(label: &str) {
    let link = viewer_link();
    for net in link.tabs.iter().filter_map(|tab| tab.net.as_ref()) {
        net.window().views.retain(|view| view.label != label);
    }
}

/// `src/lib/ipc.ts` 의 `RemoteViewerViewWindow` — 보조 화면 창이 붙을 때 받는 것. 세션 · 번호 · 모니터는 Rust 가 정한 것이다.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteViewerViewWindow {
    pub session_id: u64,
    pub view: u8,
    pub display_id: u32,
    pub display_number: u32,
    pub host_name: String,
}

/// 보조 화면 창의 페이지가 (다시) 떴다 — 받는 곳을 이 Channel 로 바꾸고 호스트에 연다(다시 뜬 것이면 새 실행 = 키프레임부터).
pub(crate) fn viewer_view_window_attached(webview: &tauri::Webview, to_window: Channel<Response>) -> Result<RemoteViewerViewWindow, IpcError> {
    let label = webview.label().to_string();
    let link = viewer_link();
    let found = link.tabs.iter().find_map(|tab| {
        let net = tab.net.as_ref()?;
        let window = net.window();
        let view = window.views.iter().find(|view| view.label == label)?;
        Some((tab, net, view.view, view.display_id, view.display_number))
    });
    let Some((tab, net, view, display_id, display_number)) = found else {
        return Err(IpcError::new(ErrorCode::NotFound, text_remote::remote_viewer_display_window_gone()));
    };
    let discarded = webview.discard_pending_channel_data();
    if discarded > 0 {
        log::info!("[remote-viewer] dropped {discarded} queued messages the previous page of {label} never took");
    }
    {
        let mut window = net.window();
        // 이 창은 접속이 어디까지 왔는지(권한 · 원격 OS) 모른다 — 주 창이 받은 마지막 상태를 먼저 준다. 역압 셈에는 넣지 않는다
        let last_state = window.last_state.clone();
        let sink = viewer_window_sink(webview, to_window);
        if let Some(last_state) = last_state {
            (sink.send)(last_state);
        }
        if let Some(link) = window.views.iter_mut().find(|link| link.view == view) {
            link.sink = Some(sink);
        }
    }
    // 다시 뜬 페이지: 옛 페이지가 끝냈다고 돌려주지 않은 몫(버린 Channel 데이터 · 디코더에 걸린 장)은 돌아오지 않는다. 남겨 두면 다시 뜰 때마다
    // 세션 하나의 상한에 쌓여 끝내 주 창까지 멎는다(창 닫기 · 탭 옮기기와 같은 너그러움). 옛 sink 가 있었는지로 가르지 않는다 — 보내기 한 번
    // 실패하면 send_view 가 sink 를 비우므로, 그 뒤 다시 뜬 페이지가 첫 붙기처럼 보인다. 첫 붙기에서 한 번 풀어 주는 것은 탭 옮기기만큼만 너그럽다
    net.video.forget_unfinished();
    viewer_net_try_send(net, encode_viewer_net_message(&GuiToViewerNetMessage::OpenView { view, display_id })?)?;
    Ok(RemoteViewerViewWindow { session_id: tab.tab.session_id, view, display_id, display_number, host_name: tab.tab.host_name.clone() })
}

/// 상대 PC 로 보낼 입력 — 주인 창이면 주 화면의 입력, 보조 창이면 그 화면 기준의 입력이다.
pub(crate) fn viewer_net_send_input(window: &str, session_id: u64, events: Vec<gpv_remote_core::wire::RemoteInputEvent>) -> Result<(), IpcError> {
    let mut link = viewer_link();
    let (tab, view) = link.tab_owned_or_viewed_by(session_id, window)?;
    let events = gpv_remote_core::redacted::Redacted::new(events);
    let message = if view == 0 { GuiToViewerNetMessage::Input { events } } else { GuiToViewerNetMessage::ViewInput { view, events } };
    let session = tab.net.as_ref().ok_or_else(viewer_net_not_connected)?;
    viewer_net_try_send(session, encode_viewer_net_message(&message)?)
}

/// 누른 키를 전부 뗀다 — 보조 창도 부른다(그 창에서 누른 채 포커스를 잃었다). 접속 전체의 키보드라 화면을 가리지 않는다.
pub(crate) fn viewer_net_release_all(window: &str, session_id: u64) -> Result<(), IpcError> {
    let mut link = viewer_link();
    let (tab, _view) = link.tab_owned_or_viewed_by(session_id, window)?;
    let session = tab.net.as_ref().ok_or_else(viewer_net_not_connected)?;
    viewer_net_try_send(session, encode_viewer_net_message(&GuiToViewerNetMessage::ReleaseAll)?)
}

/// 보조 화면 창이 닫혔다 — 그 번호를 놓고 호스트에 거두기를 청한다. 창이 가져가지 않은 몫은 돌아오지 않으므로 셈에서 뺀다
/// (주 창의 미처리분도 같이 빠진다 — 탭 옮기기와 같은 너그러움이다). 메인 이벤트 루프 위라 기다리지 않는다.
fn forget_viewer_view_window(link: &ViewerLink, label: &str) {
    for net in link.tabs.iter().filter_map(|tab| tab.net.as_ref()) {
        let mut window = net.window();
        let Some(at) = window.views.iter().position(|view| view.label == label) else { continue };
        let gone = window.views.remove(at);
        drop(window);
        if let Some(sink) = &gone.sink {
            log_discarded_viewer_window_queue((sink.discard_queue)(), net.session_id, net.connect_seq);
        }
        net.video.forget_unfinished();
        log::info!("[remote-viewer] view {} of session #{} closed ({label})", gone.view, net.session_id);
        if let Err(e) = encode_viewer_net_message(&GuiToViewerNetMessage::CloseView { view: gone.view }).and_then(|frame| viewer_net_try_send(net, frame)) {
            // 호스트는 그 화면을 세션 끝까지 계속 보낸다 — 받을 창이 없어 버려질 뿐이다
            log::warn!("[remote-viewer] could not ask the host to close view {} of session #{}: {}", gone.view, net.session_id, e.message);
        }
    }
}

/// 세션 여럿을 한꺼번에 끝낸다 — 하나가 뷰어 net 의 종료를 기한(2초)까지 기다리므로 차례로 하면 탭 수만큼 늘어진다.
fn end_viewer_net_sessions(sessions: Vec<ViewerNetSession>) {
    let enders: Vec<_> = sessions.into_iter().map(|session| std::thread::spawn(move || end_viewer_net_session(session))).collect();
    for ender in enders {
        if ender.join().is_err() {
            log::warn!("[remote-viewer] a viewer net shutdown thread panicked");
        }
    }
}

/// 뷰어 창의 Destroyed 훅 — 그 창의 탭(세션)을 전부 닫는다. 다른 창의 탭은 그대로다. **메인 이벤트 루프 위에서 돈다** — 세션은
/// 여기서 떼어 내기만 하고, 뷰어 net 의 종료를 기다리는 일은 따로 돌린다(기다리면 그동안 모든 창이 멎는다).
pub(crate) fn viewer_window_destroyed(window: &str) {
    let (ended, gone_tabs): (Vec<ViewerNetSession>, Vec<u64>) = {
        let mut link = viewer_link();
        forget_viewer_view_window(&link, window);
        link.window_events.retain(|(label, _)| label != window);
        if link.last_focused_window.as_deref() == Some(window) {
            link.last_focused_window = None;
        }
        let (gone, kept): (Vec<ViewerTab>, Vec<ViewerTab>) = std::mem::take(&mut link.tabs).into_iter().partition(|tab| tab.owner_window == window);
        link.tabs = kept;
        if !gone.is_empty() {
            log::info!("[remote-viewer] {window} closed with {} tab(s)", gone.len());
        }
        let gone_tabs: Vec<u64> = gone.iter().map(|tab| tab.tab.session_id).collect();
        crate::remote_viewer_clipboard::forget_viewer_clipboard_tabs(&gone_tabs);
        crate::remote_viewer_system_keys::remote_viewer_system_keys_forget_window(window);
        (gone.into_iter().filter_map(|tab| tab.net).collect(), gone_tabs)
    };
    if !ended.is_empty() || !gone_tabs.is_empty() {
        // 그 탭들의 파일 창도 여기서 닫지 않는다 — 다른 창의 Destroyed 처리 중에 메인 스레드에서 창을 부수지 않게 같이 뒤로 보낸다
        std::thread::spawn(move || {
            close_viewer_file_windows(&gone_tabs);
            end_viewer_net_sessions(ended);
        });
    }
}

/// 앱 종료 정리(§11.4). 끝날 때까지 기다린다 — 업데이터가 이어서 덮어쓸 exe 를 잠근 채 두지 않는다. 이 뒤의 탭 · 접속 시도는 전부 거절된다.
pub(crate) fn viewer_net_shutdown() {
    let sessions: Vec<ViewerNetSession> = {
        let mut link = viewer_link();
        link.shut_down = true;
        link.tabs.iter_mut().filter_map(|tab| tab.net.take()).collect()
    };
    end_viewer_net_sessions(sessions);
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
    fn viewer_window_reaches_only_the_twenty_eight_viewer_commands() {
        // 허용 목록을 여기 한 번 더 적는다 — 목록에 이름을 더하려면 이 줄도 고쳐야 한다(= 눈으로 한 번 더 본다)
        let mut expected = [
            "remote_viewer_bootstrap",
            "remote_viewer_clipboard_sync",
            "remote_viewer_close_tab",
            "remote_viewer_close_window",
            "remote_viewer_connect",
            "remote_viewer_disconnect",
            "remote_viewer_display_thumbnails",
            "remote_viewer_open_display_window",
            "remote_viewer_view_attach",
            "remote_viewer_frames_done",
            "remote_viewer_input",
            "remote_viewer_lock_host",
            "remote_viewer_lock_on_end",
            "remote_viewer_move_tab_to_new_window",
            "remote_viewer_open_files",
            "remote_viewer_pause",
            "remote_viewer_release_all",
            "remote_viewer_resume",
            "remote_viewer_save_snapshot",
            "remote_viewer_screen_event",
            "remote_viewer_screen_profile",
            "remote_viewer_screen_request",
            "remote_viewer_screen_reset",
            "remote_viewer_select_display",
            "remote_viewer_set_display_mode",
            "remote_viewer_video_cursor",
            "remote_viewer_video_stats",
            "remote_viewer_window_attach",
        ];
        let mut allowed = REMOTE_VIEWER_WINDOW_COMMANDS;
        expected.sort_unstable();
        allowed.sort_unstable();
        assert_eq!(allowed, expected);

        for viewer in ["remote-viewer-1", "remote-viewer-27"] {
            for command in REMOTE_VIEWER_WINDOW_COMMANDS {
                assert!(remote_viewer_window_may_call(viewer, viewer, command), "{viewer}: {command}");
            }
            // 접두사가 같아도 저장된 PC 를 읽고 고치는 것 · 탭을 여는 것 · 호스트 쪽 · 앱의 나머지는 닿지 않는다
            for command in [
                "remote_viewer_identity",
                "remote_viewer_hosts",
                "remote_viewer_hosts_behind",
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
                assert!(!remote_viewer_window_may_call(viewer, viewer, command), "{viewer}: {command}");
            }
            // 그 창에 얹힌 다른 webview 도 같은 제한 아래다
            assert!(!remote_viewer_window_may_call("gpv-browser-1", viewer, "term_open"));
            assert!(!remote_viewer_window_may_call(viewer, "main", "term_open"));
        }
        // 줄기만 맞아도 뷰어 창으로 친다 — 번호 모양이 다른 라벨이 생겨도 가드 밖으로 새지 않는다
        assert!(!remote_viewer_window_may_call("remote-viewer", "remote-viewer", "term_open"));
        // 다른 창은 가드가 건드리지 않는다 — 탭에 작용하는 커맨드도 부를 수는 있다(주인 검사가 거절한다)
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

    /// 보조 창이 붙을 때마다(옛 sink 가 남았든 send_view 실패로 비었든) 돌아오지 않을 몫을 셈에서 뺀다 — 조건 안으로 들어가면 실패 뒤
    /// 다시 뜬 페이지의 몫이 세션 상한에 남아 쌓인다. Webview 없이는 부를 수 없어 소스로 잰다.
    #[test]
    fn viewer_view_window_attach_always_forgets_unfinished_video() {
        let source = production_source("src/remote_viewer_link.rs");
        let start = source.find("pub(crate) fn viewer_view_window_attached(").expect("viewer_view_window_attached 가 없다");
        let body = &source[start..];
        let body = &body[..body.find("\n}\n").expect("함수 끝")];
        assert!(body.contains("\n    net.video.forget_unfinished();\n"), "forget_unfinished 가 붙기 본문의 맨 바깥 단계에 없다");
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
        let snapshot = production_source("src/remote_viewer_snapshot.rs");
        for command in REMOTE_VIEWER_WINDOW_COMMANDS.into_iter().chain(["open_remote_viewer_window"]) {
            // 스냅샷 저장만 commands/remote.rs 밖(remote_viewer_snapshot.rs)에 산다
            let (registered, defined) = if command == "remote_viewer_save_snapshot" {
                (format!("remote_viewer_snapshot::{command},"), snapshot.contains(&format!("pub async fn {command}(")))
            } else {
                (format!("commands::{command},"), commands.contains(&format!("pub fn {command}(")))
            };
            assert!(lib.contains(&registered), "{command} 가 generate_handler! 목록에 없다");
            assert!(defined, "{command} 정의가 없다");
        }
    }

    /// 뷰어 창이 받는 플러그인 권한은 capabilities/remote-viewer.json 하나뿐이고, 그 안은 자기 창 끌기 · 최소화 · 최대화 · 전체 화면뿐이다
    /// (이벤트 emit · 창 닫기 · 로그 · 클립보드 — 전부 다른 창을 건드리는 길이다).
    #[test]
    fn only_the_viewer_capability_reaches_the_viewer_windows() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let mut patterns_seen = 0;
        let mut viewer_capabilities = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("capabilities/").flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let capability: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mut reaches_viewer = false;
            for key in ["windows", "webviews"] {
                for pattern in capability[key].as_array().into_iter().flatten() {
                    let pattern = pattern.as_str().unwrap_or_else(|| panic!("{}: {key} 항목이 문자열이 아니다", path.display()));
                    patterns_seen += 1;
                    // 이 저장소의 패턴은 그대로의 이름이거나 `접두사*` 뿐이다 — 다른 모양이 생기면 아래 판정이 틀리므로 여기서 멈춘다
                    reaches_viewer |= match pattern.strip_suffix('*') {
                        Some(prefix) => {
                            assert!(!prefix.contains(['*', '?', '[']), "{}: 패턴 {pattern:?} 은 이 테스트가 판정하지 못한다", path.display());
                            REMOTE_VIEWER_WINDOW_LABEL_STEM.starts_with(prefix) || prefix.starts_with(REMOTE_VIEWER_WINDOW_LABEL_STEM)
                        }
                        None => {
                            assert!(!pattern.contains(['*', '?', '[']), "{}: 패턴 {pattern:?} 은 이 테스트가 판정하지 못한다", path.display());
                            is_remote_viewer_window_label(pattern)
                        }
                    };
                }
            }
            if reaches_viewer {
                viewer_capabilities.push((path.file_name().unwrap().to_string_lossy().into_owned(), capability));
            }
        }
        assert!(patterns_seen >= 6, "capabilities 의 창 패턴을 못 읽었다 — 아래 단언이 빈 목록을 통과시킨다({patterns_seen}개)");
        let names: Vec<&str> = viewer_capabilities.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["remote-viewer.json"], "뷰어 창에 닿는 capability 는 전용 파일 하나여야 한다");
        let viewer = &viewer_capabilities[0].1;
        assert_eq!(viewer["windows"], serde_json::json!(["remote-viewer-*"]));
        assert!(viewer.get("webviews").is_none());
        let mut permissions: Vec<&str> = viewer["permissions"].as_array().expect("permissions").iter().map(|p| p.as_str().expect("permission name")).collect();
        permissions.sort_unstable();
        assert_eq!(
            permissions,
            [
                "core:window:allow-internal-toggle-maximize",
                "core:window:allow-is-fullscreen",
                "core:window:allow-is-maximized",
                "core:window:allow-minimize",
                "core:window:allow-set-fullscreen",
                "core:window:allow-start-dragging",
                "core:window:allow-toggle-maximize",
            ]
        );
    }

    #[test]
    fn arrival_lag_is_measured_against_the_fastest_frame_of_the_run() {
        let mut lag = ViewerVideoArrivalLag::default();
        // 기준 장: 닿은 시각 1000, ts 0 → 차 1000
        assert_eq!(lag.on_video_frame(1_000, 0), None);
        // 16ms 뒤의 장이 56ms 뒤에 닿았다 → +40
        assert_eq!(lag.on_video_frame(1_056, 16), None);
        // 더 빨리 닿은 장이 기준을 내린다(차 990) — 그 장의 밀림은 0
        assert_eq!(lag.on_video_frame(1_022, 32), None);
        // 알릴 때: 넷째 장은 새 기준보다 +10
        assert_eq!(lag.on_video_frame(11_000, 10_000), Some((4, (0 + 40 + 0 + 10) / 4, 40)));
        // 새 실행은 기준을 버린다
        lag.on_video_header();
        assert_eq!(lag.on_video_frame(11_500, 0), None);
        assert_eq!(lag.on_video_frame(21_100, 9_600), Some((2, 0, 0)));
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
        video.note_finished_now(1, None, 0);
        assert_eq!(video.wait_for_room(never, &NO_QUEUE), ViewerVideoRoom::Open);

        // 보낸 것보다 많이 끝냈다는 보고는 보낸 만큼까지만 친다 — 미리 벌어 둔 여유로 상한을 넘기지 못한다
        video.note_finished_now(u64::MAX, None, 0);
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
                    video.note_finished_now(1_000, None, 0);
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
        video.note_finished_now(100, Some((2, 500)), 3);
        video.note_finished_now(100, Some((2, 400)), 9);
        video.note_finished_now(100, Some((1, 9_000)), 9);
        video.note_finished_now(100, None, 9);
        let progress = *video.progress();
        // 바이트는 순서와 무관하게 더한다
        assert_eq!(progress.finished_bytes, 400);
        assert_eq!((progress.last_drawn, progress.decode_queue), (Some((2, 500)), 3));
        video.note_finished_now(0, Some((3, 0)), 1);
        let progress = *video.progress();
        assert_eq!((progress.last_drawn, progress.decode_queue), (Some((3, 0)), 1));
    }

    #[test]
    fn the_viewer_net_hears_a_drawn_frame_only_when_it_advances_and_not_faster_than_the_gap() {
        let video = ViewerVideoBackpressure::default();
        video.note_sent(10_000);
        let t0 = Instant::now();
        let drawn = |run_id, ts_ms, decode_queue| Some(GuiToViewerNetMessage::VideoDrawn { run_id, ts_ms, decode_queue });
        assert_eq!(video.note_finished(100, None, 0, t0), None);
        assert_eq!(video.note_finished(100, Some((1, 100)), 2, t0), drawn(1, 100, 2));
        // 창의 다음 박자(250ms) — 나아갔으면 넘긴다
        let t1 = t0 + Duration::from_millis(250);
        assert_eq!(video.note_finished(100, Some((1, 350)), 0, t1), drawn(1, 350, 0));
        // 그대로 · 뒤로 · 몰아친 보고는 넘기지 않는다
        let t2 = t1 + Duration::from_millis(250);
        assert_eq!(video.note_finished(100, Some((1, 350)), 0, t2), None);
        assert_eq!(video.note_finished(100, Some((1, 200)), 0, t2), None);
        assert_eq!(video.note_finished(100, Some((1, 400)), 0, t2), drawn(1, 400, 0));
        assert_eq!(video.note_finished(100, Some((1, 450)), 0, t2 + Duration::from_millis(10)), None);
        // 새 실행은 ts 가 0 근처로 돌아가도 나아간 것이다
        assert_eq!(video.note_finished(100, Some((2, 5)), 1, t2 + VIEWER_VIDEO_DRAWN_MIN_GAP), drawn(2, 5, 1));
    }

    #[test]
    fn window_messages_carry_the_kind_byte_and_host_text_is_cleaned_again() {
        // `src/lib/remote-video-decoder.ts` 의 parseRemoteViewerLinkMessage 가 푸는 모양이다 — 바꾸면 그쪽도 같이 바꾼다
        let state = ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::AwaitingApproval };
        assert_eq!(viewer_window_json_message(&state).unwrap(), [&[1u8][..], &br#"{"type":"State","state":{"phase":"awaitingApproval"}}"#[..]].concat());
        let header = ViewerNetToGuiMessage::VideoHeader(RemoteVideoStreamHeader { run_id: 1, display_id: 2, width: 2560, height: 1440, fps: 60, rung: 0, boost: false, view: 0, avcc: "AQ==".into(), screen: None });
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
                app: None,
                permission: RemotePermission::Control,
                host_os: RemoteOs::Windows,
                displays: vec![RemoteDisplay { id: 1, width: 2560, height: 1440, primary: true, modes: Vec::new() }],
                notices: vec![RemoteHostNotice { kind: RemoteHostNoticeKind::PinFailuresSinceLastSession, detail: dirty() }, RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None }],
                files: true,
                auto_approved: true,
                can_lock: true,
            },
        };
        let ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Connected { permission, displays, notices, files, auto_approved, can_lock, .. } } = viewer_net_message_for_window(connected) else {
            panic!("a connected State must stay one");
        };
        assert_eq!((permission, displays.len(), notices.len(), files, auto_approved, can_lock), (RemotePermission::Control, 1, 2, true, true, true));
        assert_eq!(notices[0].detail.as_ref().map(|detail| detail.chars().count()), Some(PEER_TEXT_MAX_CHARS));
        assert_eq!(notices[1].detail, None);
        // 그 밖의 메시지는 그대로 지나간다
        assert_eq!(viewer_net_message_for_window(state.clone()), state);
    }

    /// 읽기 스레드의 몸통을 프로세스 없이 돌린다 — 입력은 뷰어 net 이 쓰는 그대로(core 의 인코더), 출력은 창이 받는 Channel 메시지.
    /// 세션 · 접속 번호는 실제 접속이 쓰지 않는 값이라 전역 링크에는 치울 것이 없다.
    fn forward_to_recording_window(net_output: Vec<u8>, window_takes_messages: bool) -> (Vec<Vec<u8>>, Vec<(u16, Option<String>)>, Option<Result<(), LocalFrameError>>, ViewerVideoProgress) {
        let forwarded = forward_to_window(net_output, NO_QUEUE, |_, _| window_takes_messages);
        (forwarded.received, forwarded.connections, forwarded.version, forwarded.progress)
    }

    struct ForwardedToWindow {
        received: Vec<Vec<u8>>,
        /// `received` 와 같은 순서 — 창이 그 메시지를 받은 때.
        arrived: Vec<Instant>,
        /// connected 마다 저장 함수로 넘어간 (호스트 minor, 호스트 앱 판).
        connections: Vec<(u16, Option<String>)>,
        version: Option<Result<(), LocalFrameError>>,
        progress: ViewerVideoProgress,
    }

    /// `window` 는 메시지마다 불려 "받았는가"를 답한다 — 역압 장부를 같이 받아 창의 보고(`frames_done`)를 흉내 낼 수 있다.
    /// `window_queue_bytes` 는 그 창이 Tauri 큐에서 아직 가져가지 않은 바이트다.
    fn forward_to_window(net_output: Vec<u8>, window_queue_bytes: impl Fn() -> u64, mut window: impl FnMut(&ViewerVideoBackpressure, &[u8]) -> bool) -> ForwardedToWindow {
        let video = ViewerVideoBackpressure::default();
        let (version_tx, version_rx) = mpsc::channel();
        let (mut received, mut arrived) = (Vec::new(), Vec::new());
        let connected = std::cell::RefCell::new(Vec::new());
        forward_viewer_net_output(
            std::io::Cursor::new(net_output),
            |bytes, _kind| {
                arrived.push(Instant::now());
                let taken = window(&video, &bytes);
                received.push(bytes);
                taken
            },
            window_queue_bytes,
            &video,
            &AtomicBool::new(false),
            (u64::MAX - 8, u64::MAX - 7),
            |minor, app| connected.borrow_mut().push((minor, app.map(str::to_string))),
            version_tx,
        );
        let progress = *video.progress();
        ForwardedToWindow { received, arrived, connections: connected.into_inner(), version: version_rx.try_recv().ok(), progress }
    }

    #[test]
    fn viewer_net_output_reaches_the_window_in_order_and_an_unexplained_end_becomes_connection_lost() {
        let json = |message: &ViewerNetToGuiMessage| encode_local_json_frame(message).unwrap();
        let state = |state| ViewerNetToGuiMessage::State { state };
        let connected = state(RemoteViewerLinkState::Connected { minor: 7, app: Some("0.30.0".into()), permission: RemotePermission::View, host_os: RemoteOs::Linux, displays: vec![], notices: vec![], files: false, auto_approved: false, can_lock: false });
        let header = ViewerNetToGuiMessage::VideoHeader(RemoteVideoStreamHeader { run_id: 1, display_id: 0, width: 1920, height: 1080, fps: 60, rung: 0, boost: false, view: 0, avcc: "AQ==".into(), screen: None });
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
        // connected 마다 한 번, 받은 판 그대로 — 저장된 PC 의 마지막 접속 시각 · 판(업데이트 전 경고의 재료)을 남긴다
        assert_eq!(connections, [(7, Some("0.30.0".to_string()))]);
        assert_eq!(progress.sent_bytes, received.iter().map(|message| message.len() as u64).sum::<u64>(), "frames_done 의 단위는 창으로 간 Channel 메시지의 전체 길이다");

        // 사유 없이 끝났다(뷰어 net 이 죽었다 · 시작하지 못했다) — 창이 "연결 중"에 남지 않게 connectionLost 를 만든다
        let (received, _, _, _) = forward_to_recording_window(session_output(None), true);
        assert_eq!(received.len(), 5);
        assert_eq!(received[3..], [video_message.clone(), lost.clone()]);
        let (received, connections, _, _) = forward_to_recording_window(encode_local_version_frame(REMOTE_APP_VERSION).unwrap(), true);
        assert_eq!((received, connections), (vec![lost], vec![]));

        // 버전이 다르면 아무것도 전하지 않는다 — 그 실패는 connect 커맨드의 오류로 간다
        let mut other_version = encode_local_version_frame("0.0.0-other").unwrap();
        other_version.extend(json(&connected));
        let (received, connections, version, _) = forward_to_recording_window(other_version, true);
        assert!(received.is_empty() && connections.is_empty());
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
        video.note_finished_now(u64::MAX, None, 0);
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
                video.note_finished_now(message.len() as u64, None, 0);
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

    /// 테스트용 받는 곳 — 보낸 것을 `sent` 에 적고, 큐를 버린 횟수를 `discards` 에 센다.
    fn recording_sink(label: &str, takes: bool, sent: Arc<Mutex<Vec<Vec<u8>>>>, discards: Arc<AtomicUsize>) -> ViewerWindowSink {
        ViewerWindowSink {
            label: label.to_string(),
            send: Box::new(move |bytes| {
                sent.lock().unwrap_or_else(|e| e.into_inner()).push(bytes);
                takes
            }),
            queued_bytes: Box::new(|| 0),
            discard_queue: Box::new(move || discards.fetch_add(1, Ordering::SeqCst)),
        }
    }

    #[test]
    fn extra_view_messages_reach_only_their_window_and_the_end_reaches_every_window() {
        let recorded = || Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let (main_sent, view_sent) = (recorded(), recorded());
        let mut window = ViewerWindowLink::new(recording_sink("remote-viewer-1", true, main_sent.clone(), Arc::default()));
        window.views.push(ViewerViewWindowLink { view: 2, label: "remote-viewer-2".into(), display_id: 1, display_number: 2, sink: None });
        // 창이 아직 붙지 않았다 — 버린다(부른 쪽이 역압 셈에서 뺀다)
        assert!(!window.send_view(2, vec![2, 1]));
        window.views[0].sink = Some(recording_sink("remote-viewer-2", true, view_sent.clone(), Arc::default()));
        assert!(window.send_view(2, vec![2, 2]));
        assert!(!window.send_view(3, vec![2, 3]), "없는 번호");
        assert_eq!(window.view_for_label("remote-viewer-2"), Some(2));
        assert_eq!(window.view_for_label("remote-viewer-1"), None, "주 창은 보조 화면이 아니다");
        assert!(window.send(vec![1, 9], ViewerWindowMessageKind::Ended));
        assert_eq!(*main_sent.lock().unwrap_or_else(|e| e.into_inner()), [vec![1, 9]]);
        assert_eq!(*view_sent.lock().unwrap_or_else(|e| e.into_inner()), [vec![2, 2], vec![1, 9]]);

        // 뷰어 net 출력의 보조 화면 몫(머리 · 프레임 · 끝)은 View(번호)로 간다 — 주 화면의 도착 통계 · 품질 로그에 섞이지 않는다
        let header = ViewerNetToGuiMessage::VideoHeader(RemoteVideoStreamHeader { run_id: 1, display_id: 1, width: 1280, height: 720, fps: 30, rung: 0, boost: false, view: 2, avcc: "AQ==".into(), screen: None });
        let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
        output.extend(encode_local_json_frame(&header).unwrap());
        output.extend(gpv_remote_core::local_frame::encode_local_view_video_frame(2, &[1u8, 0x10, 0x27, 0, 0, 0xAA]).unwrap());
        output.extend(encode_local_json_frame(&ViewerNetToGuiMessage::ViewEnded { view: 2 }).unwrap());
        let mut kinds = Vec::new();
        let (version_tx, _version_rx) = mpsc::channel();
        forward_viewer_net_output(
            std::io::Cursor::new(output),
            |bytes, kind| {
                kinds.push((kind, bytes));
                true
            },
            NO_QUEUE,
            &ViewerVideoBackpressure::default(),
            &AtomicBool::new(false),
            (u64::MAX - 6, u64::MAX - 5),
            |_, _| {},
            version_tx,
        );
        assert_eq!(kinds[0], (ViewerWindowMessageKind::View(2), viewer_window_json_message(&header).unwrap()));
        assert_eq!(kinds[1], (ViewerWindowMessageKind::View(2), vec![2u8, 1, 0x10, 0x27, 0, 0, 0xAA]));
        assert_eq!(kinds[2], (ViewerWindowMessageKind::View(2), viewer_window_json_message(&ViewerNetToGuiMessage::ViewEnded { view: 2 }).unwrap()));
    }

    /// 곧바로 끝나는 프로세스를 단 세션(이 테스트 실행 파일의 목록 출력) — 끝내기는 그 종료를 거둔 뒤에 큐를 본다.
    fn test_session(session_id: u64, sink: ViewerWindowSink) -> (ViewerNetSession, mpsc::Receiver<Vec<u8>>) {
        let process = Command::new(std::env::current_exe().expect("test exe"))
            .arg("--list")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the test exe");
        let (to_net, from_gui) = mpsc::sync_channel(8);
        let session = ViewerNetSession {
            session_id,
            connect_seq: session_id,
            process,
            to_net,
            video: Arc::default(),
            window: Arc::new(Mutex::new(ViewerWindowLink::new(sink))),
            files: Arc::default(),
        };
        (session, from_gui)
    }

    fn test_tab(session_id: u64, owner_window: &str) -> ViewerTab {
        ViewerTab {
            tab: RemoteViewerTab { session_id, host_name: format!("host {session_id}"), want: RemotePermission::Control, screen_profile: RemoteScreenProfile::TextFirst, h264_fallback: false },
            host_id: format!("host-{session_id}"),
            owner_window: owner_window.to_string(),
            connect_gate: Arc::default(),
            connecting: 0,
            net: None,
        }
    }

    /// 끝난 접속이 Tauri 큐에 남긴 것은 버린다(창을 닫아도 남는다) — 단, 같은 창의 다른 탭이 그 큐를 쓰거나 곧 쓸 참이면 손대지 않는다.
    /// 큐는 라벨로만 갈려, 늦게 끝난 접속의 정리가 이웃 탭의 프레임을 지우면 그 탭의 Channel 이 그 순번에서 영영 멎는다.
    #[test]
    fn an_ended_session_clears_its_window_queue_only_when_no_other_tab_of_that_window_uses_it() {
        let window = "remote-viewer-test-queue";
        let discards = Arc::new(AtomicUsize::new(0));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let ending = |session_id| test_session(session_id, recording_sink(window, true, sent.clone(), discards.clone())).0;
        let (connecting_id, live_id, other_window_id) = (u64::MAX - 21, u64::MAX - 22, u64::MAX - 23);
        let remove_test_tabs = || viewer_link().tabs.retain(|tab| ![connecting_id, live_id, other_window_id].contains(&tab.tab.session_id));

        // 같은 창의 다른 탭이 접속을 띄우는 중이다 — 그 접속이 새 Channel 을 쓰기 전에 스스로 비운다
        let mut connecting = test_tab(connecting_id, window);
        connecting.connecting = 1;
        viewer_link().tabs.push(connecting);
        end_viewer_net_session(ending(u64::MAX - 31));
        assert_eq!(discards.load(Ordering::SeqCst), 0);
        remove_test_tabs();

        // 같은 창의 다른 탭이 살아 있다
        let mut live = test_tab(live_id, window);
        live.net = Some(test_session(live_id, recording_sink(window, true, sent.clone(), Arc::default())).0);
        viewer_link().tabs.push(live);
        end_viewer_net_session(ending(u64::MAX - 32));
        assert_eq!(discards.load(Ordering::SeqCst), 0);
        let live = viewer_link().tabs.iter_mut().find(|tab| tab.tab.session_id == live_id).and_then(|tab| tab.net.take()).expect("the live session is still linked");
        remove_test_tabs();
        end_viewer_net_session(live);

        // 다른 창의 탭은 이 창의 큐를 쓰지 않는다 — 버린다
        let mut elsewhere = test_tab(other_window_id, "remote-viewer-test-elsewhere");
        elsewhere.connecting = 1;
        viewer_link().tabs.push(elsewhere);
        end_viewer_net_session(ending(u64::MAX - 33));
        assert_eq!(discards.load(Ordering::SeqCst), 1);
        remove_test_tabs();
    }

    /// 화면 당김(`ScreenRequest` · `ScreenReset`)의 화면 번호는 부른 창의 라벨로 정해진다 — 주인 창은 0, 보조 창은 그 번호, 남의 창은 거절.
    #[test]
    fn a_view_window_screen_pull_carries_the_windows_view() {
        let session_id = u64::MAX - 81;
        let (owner, view_label) = ("remote-viewer-test-pull", "remote-viewer-test-pull-view");
        let (session, from_gui) = test_session(session_id, recording_sink(owner, true, Arc::default(), Arc::default()));
        session.window().views.push(ViewerViewWindowLink { view: 2, label: view_label.into(), display_id: 1, display_number: 2, sink: None });
        let mut tab = test_tab(session_id, owner);
        tab.net = Some(session);
        viewer_link().tabs.push(tab);
        let reset = |view| GuiToViewerNetMessage::ScreenReset { view, run_id: 4 };
        let request = |view| GuiToViewerNetMessage::ScreenRequest { view, run_id: 4, drawn: 1, up_to: 3, viewer_ms: 9 };
        assert_eq!(viewer_net_send_for_window_view(owner, session_id, reset).map_err(|e| e.code), Ok(()));
        assert_eq!(viewer_net_send_for_window_view(view_label, session_id, reset).map_err(|e| e.code), Ok(()));
        assert_eq!(viewer_net_send_for_window_view(view_label, session_id, request).map_err(|e| e.code), Ok(()));
        assert_eq!(viewer_net_send_for_window_view("remote-viewer-test-stranger", session_id, reset).map_err(|e| e.code), Err(ErrorCode::PermissionDenied));
        let session = viewer_link().tabs.iter_mut().find(|tab| tab.tab.session_id == session_id).and_then(|tab| tab.net.take()).expect("the test session is still linked");
        viewer_link().tabs.retain(|tab| tab.tab.session_id != session_id);
        let sent: Vec<GuiToViewerNetMessage> = from_gui.try_iter().map(|frame| decode_local_json_body(&frame[gpv_remote_core::local_frame::LOCAL_FRAME_PREFIX_BYTES..]).unwrap()).collect();
        assert_eq!(sent, [reset(0), reset(2), request(2)]);
        end_viewer_net_session(session);
    }

    /// [화면] 단계 · H.264 안전망은 탭에 적힌다 — 새 창으로 옮긴 탭(`move_viewer_tab_to_new_window` 가 주는 사본)이 그 값으로 시작한다.
    /// 접속이 없거나 보내기가 실패해도 적는다(창이 다시 보낸다). 남의 탭이면 적지 않는다. 모르는 단계는 글자 우선으로 적는다 — 탭의 값은
    /// TS 유니온(넷)으로 가므로 `unknown` 이 새면 안 된다.
    #[test]
    fn a_tab_remembers_its_screen_profile_for_the_window_it_moves_to() {
        let session_id = u64::MAX - 51;
        let window = "remote-viewer-test-screen-profile";
        viewer_link().tabs.push(test_tab(session_id, window));
        let remembered = || viewer_link().tabs.iter().find(|tab| tab.tab.session_id == session_id).map(|tab| (tab.tab.screen_profile, tab.tab.h264_fallback));
        assert_eq!(viewer_net_send_screen_profile(window, session_id, RemoteScreenProfile::VideoSmooth, true).map_err(|e| e.code), Err(viewer_net_not_connected().code));
        assert_eq!(
            viewer_net_send_screen_profile("remote-viewer-test-other", session_id, RemoteScreenProfile::SlowLink, false).map_err(|e| e.code),
            Err(ErrorCode::PermissionDenied)
        );
        let after_owner = remembered();
        assert_eq!(viewer_net_send_screen_profile(window, session_id, RemoteScreenProfile::Unknown, false).map_err(|e| e.code), Err(viewer_net_not_connected().code));
        let after_unknown = remembered();
        viewer_link().tabs.retain(|tab| tab.tab.session_id != session_id);
        assert_eq!(after_owner, Some((RemoteScreenProfile::VideoSmooth, true)));
        assert_eq!(after_unknown, Some((RemoteScreenProfile::TextFirst, false)));
    }

    /// 탭을 새 창으로 옮긴다: 새 창은 그 세션의 마지막 상태부터 받고, 영상은 새 캡쳐 run 을 청하며, 옛 창이 끝내지 않은 몫은 셈에서
    /// 빠진다. 옮기는 동안 옛 창이 닫혀(보내기 실패) 세션이 끝나지 않는다.
    #[test]
    fn a_moved_session_replays_its_state_to_the_new_window_and_asks_for_a_fresh_run() {
        let (old_sent, new_sent) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (session, from_gui) = test_session(u64::MAX - 41, recording_sink("remote-viewer-test-old", true, old_sent.clone(), Arc::default()));
        let state = |phase: RemoteViewerLinkState| viewer_window_json_message(&ViewerNetToGuiMessage::State { state: phase }).unwrap();
        let connected = state(RemoteViewerLinkState::Connected { minor: 0, app: None, permission: RemotePermission::Control, host_os: RemoteOs::Windows, displays: vec![], notices: vec![], files: true, auto_approved: false, can_lock: false });
        let displays = |n: u32| {
            let displays = (0..n).map(|id| RemoteDisplay { id, width: 1920, height: 1080, primary: id == 0, modes: Vec::new() }).collect();
            viewer_window_json_message(&ViewerNetToGuiMessage::Displays { displays, capture_display_id: None }).unwrap()
        };
        {
            let mut window = session.window();
            assert!(window.send(state(RemoteViewerLinkState::AwaitingApproval), ViewerWindowMessageKind::State));
            assert!(window.send(displays(1), ViewerWindowMessageKind::Displays));
            // 새 상태는 그 앞의 모니터 목록을 지운다(Connected 가 자기 목록을 싣는다)
            assert!(window.send(connected.clone(), ViewerWindowMessageKind::State));
            assert!(window.send(displays(3), ViewerWindowMessageKind::Displays));
            assert!(window.send(vec![2, 1, 0, 0, 0, 0, 0xAA], ViewerWindowMessageKind::Other));
        }
        assert_eq!(old_sent.lock().unwrap_or_else(|e| e.into_inner()).len(), 5);
        session.video.note_sent(10_000);
        session.video.note_finished_now(4_000, None, 0);

        // 옮기는 중에 옛 창이 사라졌다 — 보내기가 실패해도 세션을 끝낼 일이 아니다
        {
            let mut window = session.window();
            window.sink = recording_sink("remote-viewer-test-old", false, old_sent.clone(), Arc::default());
            window.moving = true;
            assert!(window.send(vec![2, 1, 0, 0, 0, 0, 0xBB], ViewerWindowMessageKind::Other));
        }

        let previous = rebind_viewer_net_session(&session, recording_sink("remote-viewer-test-new", true, new_sent.clone(), Arc::default())).expect("a live session is rebound");
        assert_eq!(previous.label, "remote-viewer-test-old");
        let replayed = [connected, displays(3)];
        assert_eq!(*new_sent.lock().unwrap_or_else(|e| e.into_inner()), replayed, "새 창은 마지막 상태와 그 뒤의 모니터 목록부터 받는다");
        // 밀린 몫은 새 창에 다시 보낸 것뿐이다(그 창이 받으며 돌려준다) — 옛 창이 돌려주지 않은 몫이 새 창의 상한에 남으면 안 된다
        let progress = *session.video.progress();
        assert_eq!(progress.sent_bytes - progress.finished_bytes, replayed.iter().map(|message| message.len() as u64).sum::<u64>());
        let asked: Vec<GuiToViewerNetMessage> = from_gui.try_iter().map(|frame| decode_local_json_body(&frame[gpv_remote_core::local_frame::LOCAL_FRAME_PREFIX_BYTES..]).unwrap()).collect();
        assert_eq!(asked, [GuiToViewerNetMessage::Pause, GuiToViewerNetMessage::Resume]);
        // 붙은 뒤의 실패는 다시 창이 사라졌다는 뜻이다
        let mut window = session.window();
        assert!(!window.moving);
        window.sink = recording_sink("remote-viewer-test-new", false, new_sent.clone(), Arc::default());
        assert!(!window.send(vec![2, 1, 0, 0, 0, 0, 0xCC], ViewerWindowMessageKind::Other));
        drop(window);
        end_viewer_net_session(session);
    }

    /// 호스트가 끊어(Bye) 창에 끊김이 간 뒤, 뷰어 net 이 엔드포인트를 닫느라(~1초) 아직 살아 있는 사이에 [다시 접속]이 오면 새 접속이다.
    /// 갈아타면 새 시도의 Channel 은 끝난 접속의 끊김만 다시 받고 호스트에는 아무것도 가지 않는다(2026-12-01 e2e 74 "다시 접속 → 승인 모달").
    #[test]
    fn a_session_whose_end_reached_the_window_is_not_rebound_while_its_net_is_still_exiting() {
        let (old_sent, new_sent) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (session, from_gui) = test_session(u64::MAX - 51, recording_sink("remote-viewer-test-bye", true, old_sent.clone(), Arc::default()));
        let host_stopped = ViewerNetToGuiMessage::State {
            state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Bye { reason: gpv_remote_core::wire::RemoteSessionEndReason::HostStopped } },
        };
        assert!(send_viewer_link_message(&mut |bytes, kind| session.window().send(bytes, kind), &host_stopped));
        assert_eq!(old_sent.lock().unwrap_or_else(|e| e.into_inner()).len(), 1);
        // 읽기 스레드는 아직 net 의 EOF 를 못 봤다 — 끝내기가 시작되지 않았다
        assert!(!session.video.is_ending());

        let rebound = rebind_viewer_net_session(&session, recording_sink("remote-viewer-test-retry", true, new_sent.clone(), Arc::default()));
        assert!(rebound.is_none(), "끝이 창에 간 접속을 다시 접속 시도에 갈아태웠다");
        assert!(new_sent.lock().unwrap_or_else(|e| e.into_inner()).is_empty(), "새 시도의 Channel 이 끝난 접속의 메시지를 받았다");
        assert_eq!(from_gui.try_iter().count(), 0, "끝난 접속의 net 에 새 run 을 청했다");
        assert_eq!(session.window().sink.label, "remote-viewer-test-bye");
        end_viewer_net_session(session);
    }

    /// 영상이 상한에 걸려 읽기 스레드가 기다리는 중에 탭을 새 창으로 옮긴다 — 둘이 progress · 창 락을 엇갈린 순서로 잡으면 서로를 영영
    /// 기다린다. 읽기 스레드의 첫 큐 조회를 늦춰, 옮기기가 창 락을 먼저 쥐는 엇갈림을 매번 만든다.
    #[test]
    fn moving_a_tab_while_the_reader_waits_for_room_does_not_deadlock() {
        let (session, _from_gui) = test_session(u64::MAX - 61, recording_sink("remote-viewer-test-held", true, Arc::default(), Arc::default()));
        session.window().last_state = Some(viewer_window_json_message(&ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::AwaitingApproval }).unwrap());
        session.video.note_sent(MAX + 1);
        let session = Arc::new(session);
        let (done_tx, done_rx) = mpsc::channel();

        let (video, window, reader_done) = (session.video.clone(), session.window.clone(), done_tx.clone());
        std::thread::spawn(move || {
            let first_look = std::sync::atomic::AtomicBool::new(true);
            let window_queue_bytes = || {
                if first_look.swap(false, Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(150));
                }
                (lock_viewer_window(&window).sink.queued_bytes)()
            };
            let room = video.wait_for_room(Duration::from_secs(1), &window_queue_bytes);
            drop(reader_done.send(format!("reader: {room:?}")));
        });
        std::thread::sleep(Duration::from_millis(40));
        let mover = session.clone();
        std::thread::spawn(move || {
            let rebound = rebind_viewer_net_session(&mover, recording_sink("remote-viewer-test-new", true, Arc::default(), Arc::default()));
            drop(done_tx.send(format!("rebind: {}", rebound.is_some())));
        });

        let mut finished: Vec<String> = (0..2).map(|_| done_rx.recv_timeout(Duration::from_secs(2)).expect("읽기 스레드와 옮기기가 서로를 기다린다(교착)")).collect();
        finished.sort();
        // 옮기기가 옛 창의 미완 몫을 지워 상한이 풀린다 — 기한(Stalled)이 아니라 자리가 나서 돌아온다
        assert_eq!(finished, ["reader: Open", "rebind: true"]);
        let Ok(session) = Arc::try_unwrap(session) else { panic!("the test threads still hold the session") };
        end_viewer_net_session(session);
    }

    /// 큰 JSON(영상 머리는 256KiB 까지 온다)도 Tauri 의 큐에 선다 — 영상만 세면 그 몫은 상한도 정지 감지도 지나친다.
    #[test]
    fn json_messages_count_toward_the_unfinished_cap() {
        let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
        for run_id in 1..=3 {
            let header = RemoteVideoStreamHeader { run_id, display_id: 0, width: 1920, height: 1080, fps: 60, rung: 0, boost: false, view: 0, avcc: "A".repeat(200_000), screen: None };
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
        let builder_start = "WebviewWindowBuilder::new(&builder_app, &label";
        assert_eq!(commands.matches(builder_start).count(), 1, "뷰어 창을 만드는 곳은 한 군데여야 한다");
        let builder = commands.split(builder_start).nth(1).and_then(|rest| rest.split(".build()").next()).expect("the viewer window builder chain");
        // 저장소를 가르는 것은 `isolate_remote_viewer_web_storage` 다 — Windows 는 InPrivate 프로필(webview2 `SetIsInPrivateModeEnabled`),
        // macOS 는 `nonPersistentDataStore`(incognito), Linux 는 이 창만의 data_directory(incognito 는 Linux 에서 tauri:// 를 잃는다 —
        // 그 함수의 주석 · commands/remote.rs 의 구조 테스트)
        assert!(builder.contains("isolate_remote_viewer_web_storage(builder, linux_web_storage)"), "뷰어 창이 다른 창과 같은 웹 저장소를 쓴다:{builder}");
        // 브라우저 인자는 다른 창과 같아야 한다(다르면 WebView2 가 그 창의 초기화를 거절한다) — 격리는 그 뒤에 얹는다(Linux 의 폴더가 이긴다)
        assert!(builder.contains(".gpv_webview_env();"), "{builder}");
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

    /// 세션 id 를 받는 커맨드는 부른 창이 그 탭의 주인일 때만 듣는다 — 창 A 의 스크립트가 창 B 의 접속에 입력을 넣지 못하게.
    #[test]
    fn a_tab_answers_only_to_the_window_that_owns_it() {
        let mut link = ViewerLink::new();
        link.tabs.push(test_tab(1, "remote-viewer-1"));
        link.tabs.push(test_tab(2, "remote-viewer-2"));
        assert_eq!(link.tab_owned_by(1, "remote-viewer-1").map(|tab| tab.tab.session_id).map_err(|e| e.code), Ok(1));
        assert_eq!(link.tab_owned_by(1, "remote-viewer-2").map(|_| ()).map_err(|e| e.code), Err(ErrorCode::PermissionDenied));
        assert_eq!(link.tab_owned_by(1, "main").map(|_| ()).map_err(|e| e.code), Err(ErrorCode::PermissionDenied));
        assert_eq!(link.tab_owned_by(9, "remote-viewer-1").map(|_| ()).map_err(|e| e.code), Err(ErrorCode::NotFound));
        // 이미 닫힌 탭의 끊기 · 닫기 · 늦은 보고는 성공이다 — 남의 탭은 여전히 거절이다
        assert!(matches!(link.tab_owned_by_unless_gone(9, "remote-viewer-1"), Ok(None)));
        assert_eq!(link.tab_owned_by_unless_gone(2, "remote-viewer-1").map(|_| ()).map_err(|e| e.code), Err(ErrorCode::PermissionDenied));
        assert_eq!(link.remove_tab_owned_by(2, "remote-viewer-1").map(|_| ()).map_err(|e| e.code), Err(ErrorCode::PermissionDenied));
        assert_eq!(link.tabs.len(), 2, "거절된 닫기가 탭을 지우면 안 된다");

        // 새 창으로 옮기면 주인이 바뀐다
        link.tabs[0].owner_window = "remote-viewer-3".into();
        assert!(link.tab_owned_by(1, "remote-viewer-1").is_err());
        assert!(link.tab_owned_by(1, "remote-viewer-3").is_ok());

        // 탭이 닫히거나 앱이 끝나면 띄우는 중이던 접속은 들여놓지 않는다
        assert!(!link.connect_is_cancelled(1));
        assert_eq!(link.remove_tab_owned_by(1, "remote-viewer-3").map(|tab| tab.map(|tab| tab.tab.session_id)).map_err(|e| e.code), Ok(Some(1)));
        assert!(link.connect_is_cancelled(1));
        assert!(!link.connect_is_cancelled(2));
        link.shut_down = true;
        assert!(link.connect_is_cancelled(2));
    }

    /// 파일 메시지는 뷰어 창으로 가지 않고 GUI 안의 대기자에게 간다 — 답은 그 id 의 대기자에게, 진행 · 끝은 그 전송의 대기자에게.
    #[test]
    fn file_messages_reach_their_waiters_instead_of_the_viewer_window() {
        use gpv_remote_core::file_wire::FileRpcOk;
        // forward_to_window 가 쓰는 접속 번호 — 다른 테스트는 이 번호로 대기자를 넣지 않는다
        let connect_seq = u64::MAX - 7;
        let (rpc_id, mut reply) = viewer_file_waiters().add_rpc(connect_seq);
        let (transfer_id, mut news) = viewer_file_waiters().add_transfer(connect_seq);
        let json = |message: &ViewerNetToGuiMessage| encode_local_json_frame(message).unwrap();
        let mut output = encode_local_version_frame(REMOTE_APP_VERSION).unwrap();
        output.extend(json(&ViewerNetToGuiMessage::FileZipStarted { transfer_id, total_bytes: 9000 }));
        output.extend(json(&ViewerNetToGuiMessage::FileTransferProgress { transfer_id, bytes_done: 4096 }));
        output.extend(json(&ViewerNetToGuiMessage::FileRpcReply { id: rpc_id, reply: FileRpcReply::Ok(FileRpcOk::Done {}) }));
        // 아무도 기다리지 않는 id(뷰어 net 이 지어낸 답) — 버리고 계속 읽는다
        output.extend(json(&ViewerNetToGuiMessage::FileRpcReply { id: rpc_id.wrapping_add(1_000), reply: FileRpcReply::Ok(FileRpcOk::Done {}) }));
        output.extend(json(&ViewerNetToGuiMessage::FileTransferEnded { transfer_id, result: FileTransferResult::Ok }));
        let forwarded = forward_to_window(output, NO_QUEUE, |_, _| true);
        let lost = viewer_window_json_message(&ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::ConnectionLost } }).unwrap();
        assert_eq!(forwarded.received, [lost], "파일 메시지가 뷰어 창으로 갔다");
        assert_eq!(reply.try_recv(), Ok(FileRpcReply::Ok(FileRpcOk::Done {})));
        assert!(matches!(news.try_recv(), Ok(ViewerFileTransferNews::ZipStarted(9000))));
        assert!(matches!(news.try_recv(), Ok(ViewerFileTransferNews::Progress(4096))));
        assert!(matches!(news.try_recv(), Ok(ViewerFileTransferNews::Ended(FileTransferResult::Ok))));
        // 끝난 전송은 표에서 빠진다(보내는 쪽이 사라졌다)
        assert!(matches!(news.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)));
    }

    /// 파일 요청은 살아 있고 호스트가 파일을 허락한 접속에만 간다. 접속이 끝나면 기다리던 답 · 전송이 전부 깨어난다(답 없이 닫힌다).
    #[test]
    fn file_requests_need_a_live_connection_with_files_and_its_end_wakes_every_waiter() {
        let (session_id, window) = (u64::MAX - 71, "remote-viewer-test-files");
        let (session, from_gui) = test_session(session_id, recording_sink(window, true, Arc::default(), Arc::default()));
        let mut tab = test_tab(session_id, window);
        tab.net = Some(session);
        viewer_link().tabs.push(tab);
        let code = |r: Result<(), IpcError>| r.map_err(|e| e.code);

        // 호스트가 파일을 허락하지 않은 접속(보기 전용 · 옛 호스트)
        assert_eq!(code(viewer_file_rpc_begin(session_id, FileRpcOp::Info).map(drop)), Err(ErrorCode::PermissionDenied));
        assert_eq!(code(viewer_files_host_name(None, session_id).map(drop)), Err(ErrorCode::PermissionDenied));
        assert_eq!(from_gui.try_iter().count(), 0, "허락 없는 접속에 파일 요청이 나갔다");
        if let Some(net) = viewer_link().tabs.iter().find(|tab| tab.tab.session_id == session_id).and_then(|tab| tab.net.as_ref()) {
            net.files.store(true, Ordering::SeqCst);
        }
        // 그 탭의 주인이 아닌 창은 파일 창을 열지 못한다 — 파일 창 자신(주인 없음)은 이름을 받는다
        assert_eq!(code(viewer_files_host_name(Some("remote-viewer-other"), session_id).map(drop)), Err(ErrorCode::PermissionDenied));
        assert_eq!(viewer_files_host_name(Some(window), session_id).map_err(|e| e.code), Ok(format!("host {session_id}")));
        assert_eq!(viewer_files_host_name(None, session_id).map_err(|e| e.code), Ok(format!("host {session_id}")));

        let mut reply = viewer_file_rpc_begin(session_id, FileRpcOp::Roots).expect("rpc");
        let (transfer_id, mut news) = viewer_file_transfer_begin(session_id, |transfer_id| GuiToViewerNetMessage::FileTransferCancel { transfer_id }).expect("transfer");
        let sent: Vec<GuiToViewerNetMessage> = from_gui.try_iter().map(|frame| decode_local_json_body(&frame[gpv_remote_core::local_frame::LOCAL_FRAME_PREFIX_BYTES..]).unwrap()).collect();
        assert!(
            matches!(&sent[..], [GuiToViewerNetMessage::FileRpc { request: FileRpcOp::Roots, .. }, GuiToViewerNetMessage::FileTransferCancel { transfer_id: sent_id }] if *sent_id == transfer_id),
            "{sent:?}"
        );

        let session = viewer_link().tabs.iter_mut().find(|tab| tab.tab.session_id == session_id).and_then(|tab| tab.net.take()).expect("the session is linked");
        end_viewer_net_session(session);
        assert_eq!(reply.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed), "끝난 접속의 답을 기다리는 쪽이 깨어나지 않았다");
        assert!(matches!(news.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)), "끝난 접속의 전송을 기다리는 쪽이 깨어나지 않았다");
        // 끝난 접속에는 보내지 않는다
        assert_eq!(code(viewer_file_rpc_begin(session_id, FileRpcOp::Info).map(drop)), Err(ErrorCode::NotFound));
        viewer_link().tabs.retain(|tab| tab.tab.session_id != session_id);
    }

    #[test]
    fn a_new_tab_goes_to_the_last_focused_viewer_window_or_else_the_newest_one() {
        let open = |labels: &[&str]| labels.iter().map(|label| label.to_string()).collect::<Vec<_>>();
        assert_eq!(choose_viewer_window_for_new_tab(None, &[]), None);
        assert_eq!(choose_viewer_window_for_new_tab(Some("remote-viewer-1"), &[]), None, "닫힌 창에는 붙이지 않는다");
        let windows = open(&["remote-viewer-9", "remote-viewer-10", "remote-viewer-2"]);
        assert_eq!(choose_viewer_window_for_new_tab(Some("remote-viewer-2"), &windows).as_deref(), Some("remote-viewer-2"));
        // 포커스된 창이 닫혔거나 아직 없으면 가장 나중에 만든 창 — "-10" 이 "-9" 뒤다
        assert_eq!(choose_viewer_window_for_new_tab(Some("remote-viewer-4"), &windows).as_deref(), Some("remote-viewer-10"));
        assert_eq!(choose_viewer_window_for_new_tab(None, &windows).as_deref(), Some("remote-viewer-10"));
        // 라벨은 다시 쓰지 않는다
        let mut link = ViewerLink::new();
        assert_eq!((link.next_window_label(), link.next_window_label()), ("remote-viewer-1".to_string(), "remote-viewer-2".to_string()));
    }
}
