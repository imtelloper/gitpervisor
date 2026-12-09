//! Windows: 물리 Win 키 가로채기의 GUI 쪽(모듈 머리 주석은 `remote_viewer_system_keys.rs`).
//!
//! 훅 자체는 창 없는 자식 프로세스(`gitpervisor.exe --gpv-win-key-hook` — `remote_viewer_system_keys_hook_child_windows.rs`)가 건다:
//! 이 프로세스의 창이 전경인 동안에는 이 프로세스 안에 건 LL 훅이 키를 받지 못한다(2026-12-09 VM 실측). 여기서는 창 라벨 ↔ 손잡이 ·
//! 무장 상태를 갖고, 어느 뷰어 창에든 보이는 제어 탭이 있는 동안만 자식을 띄워 무장 표를 stdin 으로 보내고, 자식이 stdout 으로 올린
//! 키를 그 탭의 뷰어 net 으로 보낸다 — 평소 이 앱이 떠 있는 것만으로 전역 키 입력에 훅이 끼지 않게.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use gpv_remote_core::local_frame::GuiToViewerNetMessage;
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::RemoteInputEvent;
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::remote_viewer_win_key_hook_child::{
    format_win_key_hook_table_line, parse_win_key_hook_child_line, RemoteViewerWinKeyHookChildLine, REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_ARG,
};
use crate::error::ErrorCode;

/// stdin 을 닫은 자식이 스스로 끝나기를 기다리는 기한 — 넘기면 kill 한다.
const REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_EXIT_GRACE: Duration = Duration::from_secs(2);
/// 이 기한 안에 자식이 이만큼 죽으면 이번 앱 실행 동안 다시 띄우지 않는다 — 곧바로 죽는 자식을 무한히 다시 띄우지 않게.
const REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_DEATH_WINDOW: Duration = Duration::from_secs(10);
const REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_DEATH_LIMIT: usize = 3;

struct RemoteViewerWinKeyWindow {
    label: String,
    /// 그 창의 최상위 손잡이.
    hwnd: isize,
    /// 그 창이 전경일 때 가로챈 키를 보낼 탭. 0 = 가로채지 않는다(세션 id 는 1 부터다 — `remote_viewer_link.rs` 의 `sessions_opened`).
    armed_session: u64,
}

struct RemoteViewerWinKeyHookChild {
    /// 띄울 때마다 올린다 — 읽기 스레드가 EOF 를 봤을 때 자기 자식이 아직 현역인지(= 뜻밖에 죽었는지) 가린다.
    generation: u64,
    process: Child,
    stdin: ChildStdin,
    /// 마지막으로 보낸 표 줄 — 같은 표를 폴링마다 다시 쓰지 않는다.
    sent_table_line: String,
}

struct RemoteViewerWinKeyCapture {
    windows: Vec<RemoteViewerWinKeyWindow>,
    /// Some = 가로채는 중(자식이 떠 있다).
    child: Option<RemoteViewerWinKeyHookChild>,
    generation: u64,
    /// 최근 자식이 뜻밖에 죽은(또는 못 띄운) 시각들.
    recent_child_deaths: Vec<Instant>,
    gave_up: bool,
    shut_down: bool,
}

/// 락 순서: 클립보드 상태(`VIEWER_CLIPBOARD`) · 뷰어 링크(`VIEWER_LINK`) → 이것. 이것을 쥔 채 그 둘을 잡지 않는다(읽기 스레드는 놓고 나서
/// 보낸다). 이것을 쥔 채 기다리지 않는다(자식 거두기는 별도 스레드).
static REMOTE_VIEWER_WIN_KEY_CAPTURE: Mutex<RemoteViewerWinKeyCapture> = Mutex::new(RemoteViewerWinKeyCapture {
    windows: Vec::new(),
    child: None,
    generation: 0,
    recent_child_deaths: Vec::new(),
    gave_up: false,
    shut_down: false,
});

fn win_key_capture() -> MutexGuard<'static, RemoteViewerWinKeyCapture> {
    REMOTE_VIEWER_WIN_KEY_CAPTURE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn remember_window(label: &str, hwnd: isize) {
    let mut capture = win_key_capture();
    match capture.windows.iter_mut().find(|window| window.label == label) {
        Some(window) if window.hwnd == hwnd => return,
        Some(window) => window.hwnd = hwnd,
        // 대상은 다음 set_capturing 이 쓴다
        None => capture.windows.push(RemoteViewerWinKeyWindow { label: label.to_string(), hwnd, armed_session: 0 }),
    }
    sync_win_key_hook_child(&mut capture);
}

pub(super) fn forget_window(label: &str) {
    let mut capture = win_key_capture();
    let before = capture.windows.len();
    capture.windows.retain(|window| window.label != label);
    if capture.windows.len() != before {
        sync_win_key_hook_child(&mut capture);
    }
}

/// 어느 스레드에서 불러도 된다 — 메인 스레드에 묻지 않는다.
pub(super) fn foreground_viewer_window_label() -> Option<String> {
    // SAFETY: 인자 없는 조회다.
    let foreground = unsafe { GetForegroundWindow() } as isize;
    if foreground == 0 {
        return None;
    }
    win_key_capture().windows.iter().find(|window| window.hwnd == foreground).map(|window| window.label.clone())
}

pub(super) fn set_capturing(targets: &[(&str, u64)]) {
    let mut capture = win_key_capture();
    let shut_down = capture.shut_down;
    for window in capture.windows.iter_mut() {
        window.armed_session = if shut_down { 0 } else { targets.iter().find(|(target, _)| *target == window.label).map_or(0, |&(_, session_id)| session_id) };
    }
    sync_win_key_hook_child(&mut capture);
}

pub(super) fn shutdown() {
    let mut capture = win_key_capture();
    capture.shut_down = true;
    for window in capture.windows.iter_mut() {
        window.armed_session = 0;
    }
    sync_win_key_hook_child(&mut capture);
}

/// 무장 상태에 맞춰 자식을 띄우거나 내리고, 바뀐 표를 보낸다. 기다리지 않는다.
fn sync_win_key_hook_child(capture: &mut RemoteViewerWinKeyCapture) {
    // 손잡이를 모르는 창은 기억하지 않으므로 여기 없다 — 창을 만들 때 기억한다
    let armed: Vec<(isize, u64)> = capture.windows.iter().filter(|window| window.armed_session != 0).map(|window| (window.hwnd, window.armed_session)).collect();
    if armed.is_empty() {
        stop_win_key_hook_child(capture);
        return;
    }
    if capture.child.is_none() && !start_win_key_hook_child(capture) {
        return;
    }
    let line = format_win_key_hook_table_line(&armed);
    let Some(child) = capture.child.as_mut() else { return };
    if child.sent_table_line == line {
        return;
    }
    // 파이프 버퍼에 들어가고 끝난다 — 자식은 stdin 을 쉬지 않고 읽는다
    match writeln!(child.stdin, "{line}").and_then(|()| child.stdin.flush()) {
        Ok(()) => child.sent_table_line = line,
        Err(e) => {
            log::warn!("[remote-viewer] could not update the Windows key hook child (pid {}) — the Windows key goes to this PC: {e}", child.process.id());
            stop_win_key_hook_child(capture);
        }
    }
}

/// 띄웠으면 true. 못 띄운 것도 죽은 횟수로 센다 — 폴링마다 다시 시도하지 않게.
fn start_win_key_hook_child(capture: &mut RemoteViewerWinKeyCapture) -> bool {
    if capture.gave_up || capture.shut_down {
        return false;
    }
    match spawn_win_key_hook_child() {
        Ok((process, stdin, stdout)) => {
            capture.generation += 1;
            let generation = capture.generation;
            let pid = process.id();
            if let Err(e) = std::thread::Builder::new().name("gpv-viewer-win-key-hook-read".into()).spawn(move || read_win_key_hook_child(generation, stdout)) {
                log::warn!("[remote-viewer] the Windows key hook reader thread did not start — the Windows key stays with this PC: {e}");
                reap_win_key_hook_child_in_background(process, Some(stdin));
                note_win_key_hook_child_death(capture);
                return false;
            }
            capture.child = Some(RemoteViewerWinKeyHookChild { generation, process, stdin, sent_table_line: String::new() });
            log::info!("[remote-viewer] Windows key capture on (hook child pid {pid})");
            true
        }
        Err(e) => {
            log::warn!("[remote-viewer] the Windows key hook child did not start — the Windows key stays with this PC: {e}");
            note_win_key_hook_child_death(capture);
            false
        }
    }
}

fn spawn_win_key_hook_child() -> std::io::Result<(Child, ChildStdin, ChildStdout)> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command.arg(REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_ARG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut process = command.spawn()?;
    let (Some(stdin), Some(stdout)) = (process.stdin.take(), process.stdout.take()) else {
        reap_win_key_hook_child_in_background(process, None);
        return Err(std::io::Error::other("the hook child has no stdin/stdout pipe"));
    };
    Ok((process, stdin, stdout))
}

fn stop_win_key_hook_child(capture: &mut RemoteViewerWinKeyCapture) {
    let Some(child) = capture.child.take() else { return };
    log::info!("[remote-viewer] Windows key capture off (hook child pid {})", child.process.id());
    // stdin 을 닫으면 자식이 훅을 풀고 스스로 끝난다
    reap_win_key_hook_child_in_background(child.process, Some(child.stdin));
}

fn reap_win_key_hook_child_in_background(mut process: Child, stdin: Option<ChildStdin>) {
    drop(stdin);
    let pid = process.id();
    let reaped = std::thread::Builder::new().name("gpv-viewer-win-key-hook-reap".into()).spawn(move || {
        if let Err(e) = crate::remote_host_link::wait_or_kill_remote_child(&mut process, REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_EXIT_GRACE) {
            log::warn!("[remote-viewer] could not reap the Windows key hook child (pid {pid}): {e}");
        }
    });
    if let Err(e) = reaped {
        // stdin 은 이미 닫혔다 — 자식은 스스로 끝나고 좀비 손잡이만 앱 종료까지 남는다
        log::warn!("[remote-viewer] the reaper thread for the Windows key hook child (pid {pid}) did not start: {e}");
    }
}

fn note_win_key_hook_child_death(capture: &mut RemoteViewerWinKeyCapture) {
    let now = Instant::now();
    capture.recent_child_deaths.retain(|at| now.duration_since(*at) < REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_DEATH_WINDOW);
    capture.recent_child_deaths.push(now);
    if capture.recent_child_deaths.len() >= REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_DEATH_LIMIT && !capture.gave_up {
        capture.gave_up = true;
        log::warn!(
            "[remote-viewer] the Windows key hook child failed {REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_DEATH_LIMIT} times within {}s — giving up until the app restarts; the Windows key goes to this PC",
            REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_DEATH_WINDOW.as_secs()
        );
    }
}

/// 자식의 stdout 을 끝까지 읽는다. 끝났는데 그 자식이 아직 현역이면 뜻밖에 죽은 것이다.
fn read_win_key_hook_child(generation: u64, stdout: ChildStdout) {
    let mut warned_unknown_code = false;
    for line in BufReader::new(stdout).lines() {
        let line = match line {
            Ok(line) => line,
            Err(e) => {
                log::warn!("[remote-viewer] reading the Windows key hook child failed: {e}");
                break;
            }
        };
        match parse_win_key_hook_child_line(&line) {
            // 자식은 같은 exe 라 표가 같다 — 모르는 code 는 줄이 깨진 것이다. 버리고 자식마다 한 번만 적는다(키마다 적으면 로그가 넘친다)
            Some(RemoteViewerWinKeyHookChildLine::Key { code, .. }) if !gpv_remote_core::keymap::key_code_is_known(code) => {
                if !warned_unknown_code {
                    warned_unknown_code = true;
                    log::warn!("[remote-viewer] the Windows key hook child sent an unknown key code {code:?} — dropped (further ones are dropped silently)");
                }
            }
            Some(RemoteViewerWinKeyHookChildLine::Key { session_id, code, down, repeat }) => send_captured_win_key(session_id, code, down, repeat),
            Some(RemoteViewerWinKeyHookChildLine::Log(text)) => log::info!("[remote-viewer] Windows key hook child: {text}"),
            None => log::warn!("[remote-viewer] unknown line from the Windows key hook child: {line}"),
        }
    }
    let died = {
        let mut capture = win_key_capture();
        if capture.child.as_ref().is_some_and(|child| child.generation == generation) {
            let child = capture.child.take();
            note_win_key_hook_child_death(&mut capture);
            child
        } else {
            None
        }
    };
    if let Some(child) = died {
        log::warn!("[remote-viewer] the Windows key hook child (pid {}) ended — the Windows key goes to this PC until capture restarts", child.process.id());
        reap_win_key_hook_child_in_background(child.process, Some(child.stdin));
    }
}

/// 가로챈 키를 그 탭의 뷰어 net 으로 — canvas 입력과 같은 `Input` 메시지라 뷰어 net 의 `key_fixups`(수식키 자리 바꿈 · ⌘ keyup
/// 보정)가 그대로 걸린다. 창이 부르는 길이 아니라 주인 창 검사는 없다 — 대상은 Rust 가 정했다.
fn send_captured_win_key(session_id: u64, code: &str, down: bool, repeat: bool) {
    let event = RemoteInputEvent::Key { code: code.to_string(), down, repeat };
    let input = GuiToViewerNetMessage::Input { events: Redacted::new(vec![event]) };
    let Err(e) = crate::remote_viewer_link::viewer_net_send_to_session(session_id, &input) else {
        return;
    };
    log::warn!("[remote-viewer] a key ({code}) captured by the Windows key hook for session #{session_id} was not sent: {}", e.message);
    // 잃은 것이 up 이면 원격에 Win 이 눌린 채 남는다 — 창의 입력 길과 같이 전부 떼게 한다. 접속이 없으면 호스트가 이미 뗐다
    if e.code != ErrorCode::NotFound {
        if let Err(e) = crate::remote_viewer_link::viewer_net_send_to_session(session_id, &GuiToViewerNetMessage::ReleaseAll) {
            log::warn!("[remote-viewer] release-all after a lost captured key for session #{session_id} was not sent either: {}", e.message);
        }
    }
}
