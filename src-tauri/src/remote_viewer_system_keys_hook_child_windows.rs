//! Windows: Win 키 저수준 훅(`WH_KEYBOARD_LL`)을 거는 **창 없는 자식 프로세스**(`gitpervisor.exe --gpv-win-key-hook`).
//!
//! 왜 자식인가 — 2026-12-09 VM 실측: 이 앱의 창(뷰어든 메인 창이든)이 전경인 동안에는 같은 프로세스 안 스레드에 건 LL 훅이 키를 받지
//! 못했다(콜백 통계 0, Win+E 가 뷰어 PC 에서 열림). 별도 탐침은 우리 훅이 새로 걸릴 때마다 키를 못 봤다 — Windows 가 응답하지 못한
//! 훅과 그 뒤 체인을 건너뛴 것이다. 같은 측정에서 창 없는 별도 프로세스의 LL 훅은 뷰어 창이 전경이어도 Win · E 를 정상으로 봤다.
//!
//! 줄 프로토콜(UTF-8, 줄 끝 `\n`):
//! - GUI → 자식(stdin): `table [<hwnd 16진>:<세션 10진> ...]` — 무장된 창의 전체 스냅숏. 빈 `table` = 가로채지 않는다.
//! - 자식 → GUI(stdout): `key <세션> <code> <down 0|1> <repeat 0|1>` (삼킨 키마다 — code 는 `KeyboardEvent.code`, Win 은 `MetaLeft` ·
//!   `MetaRight`, 삼킨 Win 이 눌린 동안의 다른 키는 그 키) · `log <텍스트>` (진단).
//!
//! 훅은 **전용 스레드**가 메시지 루프와 함께 갖는다 — 콜백은 그 루프에서 돌고 그동안 PC 전체의 키 입력이 기다린다. 콜백은 원자값만
//! 읽고, 보낼 것은 넘치면 버리는 대기열(`try_send`)로 쓰기 스레드에 넘긴다(stdout 쓰기는 부모가 안 읽으면 막힌다).

use std::cell::Cell;
use std::ffi::OsStr;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, Sender, SyncSender};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_RWIN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, KillTimer, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK,
    KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_TIMER, WM_USER,
};

use super::{RemoteViewerWinKey, RemoteViewerWinKeyLedger, RemoteViewerWinKeyPress, RemoteViewerWinKeyVerdict};

pub(super) const REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_ARG: &str = "--gpv-win-key-hook";

// ponytail: 무장된 뷰어 창 8개까지만 가로챈다 — 넘는 창은 Win 키가 이 PC 에 남는다(자식이 경고 줄). 늘리려면 이 수만 올리면 된다(콜백은
// 표를 끝까지 훑으니 수십 개까지는 비용이 없다).
pub(super) const REMOTE_VIEWER_WIN_KEY_HOOK_TABLE_SLOTS: usize = 8;

/// 무장된 뷰어 창 하나의 자리 — 콜백이 락 없이 읽는다.
struct RemoteViewerWinKeyHookSlot {
    /// 그 창의 최상위 손잡이. 0 = 빈 자리.
    hwnd: AtomicIsize,
    /// 그 창이 전경일 때 가로챈 키를 보낼 탭. 0 = 가로채지 않는다(세션 id 는 1 부터다).
    armed_session: AtomicU64,
}

static REMOTE_VIEWER_WIN_KEY_HOOK_TABLE: [RemoteViewerWinKeyHookSlot; REMOTE_VIEWER_WIN_KEY_HOOK_TABLE_SLOTS] =
    [const { RemoteViewerWinKeyHookSlot { hwnd: AtomicIsize::new(0), armed_session: AtomicU64::new(0) } }; REMOTE_VIEWER_WIN_KEY_HOOK_TABLE_SLOTS];

/// 훅을 다시 거는 간격. Windows 는 콜백이 `LowLevelHooksTimeout` 안에 답하지 못한 저수준 훅을 **알리지 않고 뗀다** — 떨어진 채 남으면
/// 그 세션의 Win 키는 끝까지 이 PC 로 간다. 떨어져도 이 간격 안에 되살아난다.
const REMOTE_VIEWER_WIN_KEY_REHOOK_MS: u32 = 5000;
/// 콜백 · 훅 스레드 → 쓰기 스레드. 차면 버린다 — 콜백은 기다리지 않는다.
const REMOTE_VIEWER_WIN_KEY_HOOK_OUTBOX_SLOTS: usize = 64;
static REMOTE_VIEWER_WIN_KEY_HOOK_OUTBOX: OnceLock<SyncSender<RemoteViewerWinKeyHookChildOutput>> = OnceLock::new();

enum RemoteViewerWinKeyHookChildOutput {
    Key(u64, RemoteViewerWinKeyPress),
    Log(String),
    /// 쓰기 스레드를 끝낸다 — 앞서 넣은 줄을 다 쓴 뒤다.
    Exit,
}

/// 실기 진단 — 콜백이 불렸는지 · injected 로 흘려보냈는지 · 전경 창이 표의 손잡이와 달랐는지를 가린다. 콜백은 원자값만 쓰고, 적는 것은
/// 훅 스레드가 다시 걸기 타이머에서(값이 바뀌었을 때만) 한다.
struct RemoteViewerSystemKeysHookStats {
    win_keys_seen: AtomicU64,
    injected_seen: AtomicU64,
    swallowed: AtomicU64,
    last_foreground: AtomicIsize,
}
static REMOTE_VIEWER_SYSTEM_KEYS_HOOK_STATS: RemoteViewerSystemKeysHookStats =
    RemoteViewerSystemKeysHookStats { win_keys_seen: AtomicU64::new(0), injected_seen: AtomicU64::new(0), swallowed: AtomicU64::new(0), last_foreground: AtomicIsize::new(0) };

thread_local! {
    /// 훅 스레드만 쓴다 — 콜백이 그 스레드의 메시지 루프에서 돈다(주기적으로 다시 거는 훅도 이 장부를 이어 쓴다 — 눌린 Win 의 짝이
    /// 다시 걸기를 넘어가도 맞는다).
    static REMOTE_VIEWER_SYSTEM_KEYS_LEDGER: Cell<RemoteViewerWinKeyLedger> = const { Cell::new(RemoteViewerWinKeyLedger::new()) };
}

// ── 줄 프로토콜(순수) ─────────────────────────────────────────────────────────

/// GUI 가 쓰는 표 줄. 손잡이는 부호 없는 16진(음수 isize 도 왕복한다).
pub(super) fn format_win_key_hook_table_line(entries: &[(isize, u64)]) -> String {
    let mut line = String::from("table");
    for (hwnd, session_id) in entries {
        line.push_str(&format!(" {:x}:{session_id}", *hwnd as usize));
    }
    line
}

/// 자식이 읽는 표 줄 → (앞 8칸, 버린 항목 수). 표 줄이 아니거나 항목 하나라도 틀리면 None — 옛 표를 그대로 둔다.
pub(super) fn parse_win_key_hook_table_line(line: &str) -> Option<(Vec<(isize, u64)>, usize)> {
    let mut words = line.split_ascii_whitespace();
    if words.next()? != "table" {
        return None;
    }
    let mut entries = Vec::new();
    for word in words {
        let (hwnd, session_id) = word.split_once(':')?;
        let hwnd = usize::from_str_radix(hwnd, 16).ok()? as isize;
        entries.push((hwnd, session_id.parse::<u64>().ok()?));
    }
    let dropped = entries.len().saturating_sub(REMOTE_VIEWER_WIN_KEY_HOOK_TABLE_SLOTS);
    entries.truncate(REMOTE_VIEWER_WIN_KEY_HOOK_TABLE_SLOTS);
    Some((entries, dropped))
}

fn format_win_key_hook_key_line(session_id: u64, press: RemoteViewerWinKeyPress) -> String {
    format!("key {session_id} {} {} {}", press.code, u8::from(press.down), u8::from(press.repeat))
}

/// 줄바꿈이 섞이면 GUI 쪽에서 모르는 줄로 갈라진다 — 한 줄로 접는다.
fn format_win_key_hook_log_line(text: &str) -> String {
    format!("log {}", text.replace(['\r', '\n'], " "))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RemoteViewerWinKeyHookChildLine<'a> {
    /// code 는 줄에 적힌 그대로다 — 표에 있는지는 GUI 가 보낼 때 본다.
    Key { session_id: u64, code: &'a str, down: bool, repeat: bool },
    Log(&'a str),
}

/// GUI 가 읽는 자식의 줄. 모르는 줄은 None.
pub(super) fn parse_win_key_hook_child_line(line: &str) -> Option<RemoteViewerWinKeyHookChildLine<'_>> {
    if let Some(text) = line.strip_prefix("log ") {
        return Some(RemoteViewerWinKeyHookChildLine::Log(text));
    }
    let mut words = line.strip_prefix("key ")?.split(' ');
    let session_id = words.next()?.parse::<u64>().ok()?;
    let code = words.next().filter(|code| !code.is_empty())?;
    let flag = |word: Option<&str>| match word? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    };
    let down = flag(words.next())?;
    let repeat = flag(words.next())?;
    if words.next().is_some() {
        return None;
    }
    Some(RemoteViewerWinKeyHookChildLine::Key { session_id, code, down, repeat })
}

// ── 자식 프로세스 ────────────────────────────────────────────────────────────

/// 앱 진입점(lib.rs run)이 다른 도우미 분기 옆에서 부른다. 인자가 정확히 `--gpv-win-key-hook` 하나일 때만 Some(종료 코드).
pub(crate) fn run_remote_viewer_win_key_hook_child() -> Option<i32> {
    // args_os: 다른 도우미 분기와 같은 이유(UTF-16 이 깨진 인자에서 args() 가 패닉한다).
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(REMOTE_VIEWER_WIN_KEY_HOOK_CHILD_ARG)) || args.next().is_some() {
        return None;
    }
    Some(win_key_hook_child_main())
}

fn win_key_hook_child_main() -> i32 {
    let (outbox, inbox) = sync_channel(REMOTE_VIEWER_WIN_KEY_HOOK_OUTBOX_SLOTS);
    // 새 프로세스라 비어 있다 — 이 함수는 한 번만 돈다
    let _ = REMOTE_VIEWER_WIN_KEY_HOOK_OUTBOX.set(outbox.clone());
    let writer = match std::thread::Builder::new().name("gpv-win-key-hook-out".into()).spawn(move || write_win_key_hook_output(inbox)) {
        Ok(writer) => writer,
        Err(_) => return 1, // 알릴 길(stdout 쓰기 스레드)이 없다 — GUI 는 EOF 로 알고 warn 한다
    };
    let (thread_id_tx, thread_id_rx) = std::sync::mpsc::channel();
    let hook_outbox = outbox.clone();
    let hook_thread = match std::thread::Builder::new().name("gpv-win-key-hook".into()).spawn(move || run_win_key_hook_thread(thread_id_tx, hook_outbox)) {
        Ok(thread) => thread,
        Err(e) => {
            child_log(&outbox, format!("the hook thread did not start — the Windows key stays with this PC: {e}"));
            finish_win_key_hook_output(outbox, writer);
            return 1;
        }
    };
    let Ok(thread_id) = thread_id_rx.recv() else {
        finish_win_key_hook_output(outbox, writer);
        return 1;
    };
    // stdin 이 끝나면(EOF · 읽기 오류) 끝낸다 — 부모 GUI 가 죽으면 파이프가 닫혀 여기로 온다. 이것이 고아 자식을 남기지 않는 길이다
    // (부모의 정상 종료도 stdin 을 닫는 것으로 알린다).
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match parse_win_key_hook_table_line(&line) {
            Some((entries, dropped)) => {
                store_win_key_hook_table(&entries);
                if dropped > 0 {
                    child_log(&outbox, format!("{dropped} armed viewer window(s) beyond {REMOTE_VIEWER_WIN_KEY_HOOK_TABLE_SLOTS} — the Windows key stays with this PC there"));
                }
            }
            None => child_log(&outbox, format!("ignoring unknown line: {line}")),
        }
    }
    store_win_key_hook_table(&[]);
    // SAFETY: 인자는 값뿐이다. 훅 스레드가 메시지 큐를 만든 뒤에 받은 id 다.
    if unsafe { PostThreadMessageW(thread_id, WM_QUIT, 0, 0) } == 0 {
        child_log(&outbox, format!("could not stop the hook thread {thread_id}: {}", std::io::Error::last_os_error()));
    } else if hook_thread.join().is_err() {
        child_log(&outbox, "the hook thread panicked".to_string());
    }
    finish_win_key_hook_output(outbox, writer);
    0
}

/// 진단 줄. 넘치면 버린다 — 키 줄을 막지 않는 것이 먼저다.
fn child_log(outbox: &SyncSender<RemoteViewerWinKeyHookChildOutput>, text: String) {
    let _ = outbox.try_send(RemoteViewerWinKeyHookChildOutput::Log(text));
}

/// 앞서 넣은 줄을 다 쓰고 쓰기 스레드를 끝낸다.
fn finish_win_key_hook_output(outbox: SyncSender<RemoteViewerWinKeyHookChildOutput>, writer: std::thread::JoinHandle<()>) {
    // 쓰기 스레드가 이미 끝났으면(stdout 실패 → 프로세스가 끝나는 중) 보낼 곳이 없다
    if outbox.send(RemoteViewerWinKeyHookChildOutput::Exit).is_ok() {
        let _ = writer.join(); // 쓰기 스레드는 패닉하지 않는다 — 결과를 볼 것이 없다
    }
}

fn write_win_key_hook_output(inbox: Receiver<RemoteViewerWinKeyHookChildOutput>) {
    let mut stdout = std::io::stdout().lock();
    for output in inbox {
        let line = match output {
            RemoteViewerWinKeyHookChildOutput::Key(session_id, press) => format_win_key_hook_key_line(session_id, press),
            RemoteViewerWinKeyHookChildOutput::Log(text) => format_win_key_hook_log_line(&text),
            RemoteViewerWinKeyHookChildOutput::Exit => return,
        };
        if writeln!(stdout, "{line}").and_then(|()| stdout.flush()).is_err() {
            // 읽을 부모가 없다 — 삼킨 키를 보낼 곳이 없으니 훅을 남겨 둘 이유도 없다(프로세스가 끝나면 Windows 가 훅을 푼다)
            std::process::exit(0);
        }
    }
}

fn store_win_key_hook_table(entries: &[(isize, u64)]) {
    for (at, slot) in REMOTE_VIEWER_WIN_KEY_HOOK_TABLE.iter().enumerate() {
        let (hwnd, session_id) = entries.get(at).copied().unwrap_or((0, 0));
        // 세션 먼저 비운다 — 콜백이 바뀌는 자리를 읽어도 새 손잡이에 옛 세션이 붙지 않게
        slot.armed_session.store(0, Ordering::SeqCst);
        slot.hwnd.store(hwnd, Ordering::SeqCst);
        slot.armed_session.store(session_id, Ordering::SeqCst);
    }
}

/// 지난번에 적은 뒤로 콜백이 Win 키를 봤으면 한 줄 남긴다. 훅 스레드의 타이머 · 종료에서만 부른다(콜백이 아니다).
fn log_win_key_hook_stats_if_changed(outbox: &SyncSender<RemoteViewerWinKeyHookChildOutput>, logged_seen: &mut u64) {
    let stats = &REMOTE_VIEWER_SYSTEM_KEYS_HOOK_STATS;
    let seen = stats.win_keys_seen.load(Ordering::SeqCst);
    if seen == *logged_seen {
        return;
    }
    *logged_seen = seen;
    let armed: Vec<String> = REMOTE_VIEWER_WIN_KEY_HOOK_TABLE
        .iter()
        .filter(|slot| slot.hwnd.load(Ordering::SeqCst) != 0)
        .map(|slot| format!("{:#x}→#{}", slot.hwnd.load(Ordering::SeqCst), slot.armed_session.load(Ordering::SeqCst)))
        .collect();
    child_log(
        outbox,
        format!(
            "{seen} Win key event(s) seen, {} injected; {} key(s) swallowed (Win and keys pressed with it); last foreground {:#x}; viewer windows [{}]",
            stats.injected_seen.load(Ordering::SeqCst),
            stats.swallowed.load(Ordering::SeqCst),
            stats.last_foreground.load(Ordering::SeqCst),
            armed.join(", ")
        ),
    );
}

fn run_win_key_hook_thread(thread_id_tx: Sender<u32>, outbox: SyncSender<RemoteViewerWinKeyHookChildOutput>) {
    // SAFETY: MSG 는 C 구조체라 0 으로 채워도 유효하다.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // 메시지 큐를 먼저 만든다 — 그래야 id 를 넘긴 뒤의 `WM_QUIT` 가 사라지지 않는다.
    // SAFETY: msg 는 살아 있는 지역 변수다. PM_NOREMOVE 라 아무것도 꺼내지 않는다.
    unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: 인자 없는 조회다.
    if thread_id_tx.send(unsafe { GetCurrentThreadId() }).is_err() {
        return;
    }
    let mut hook = install_win_key_hook();
    if hook.is_null() {
        // 기존 동작으로 남는다(Win 키는 이 PC 의 셸이 먹는다) — 다시 걸기 타이머가 계속 시도한다
        child_log(&outbox, format!("SetWindowsHookExW(WH_KEYBOARD_LL) failed — the Windows key stays with this PC until a retry works: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: 창 없는 스레드 타이머다 — 콜백 없이 WM_TIMER 가 이 스레드 큐로 온다.
    let rehook_timer = unsafe { SetTimer(std::ptr::null_mut(), 0, REMOTE_VIEWER_WIN_KEY_REHOOK_MS, None) };
    if rehook_timer == 0 {
        child_log(&outbox, format!("SetTimer for re-hooking the Windows key failed — a hook Windows drops stays dropped: {}", std::io::Error::last_os_error()));
    }
    let mut rehook_failing = hook.is_null();
    let mut logged_seen = REMOTE_VIEWER_SYSTEM_KEYS_HOOK_STATS.win_keys_seen.load(Ordering::SeqCst);
    loop {
        // 저수준 훅 콜백은 여기서(메시지를 기다리는 동안) 불린다 — 이 루프는 기다리는 것과 훅을 다시 거는 것 말고는 하지 않는다
        // SAFETY: msg 는 살아 있는 지역 변수다.
        match unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } {
            0 => break,
            -1 => {
                child_log(&outbox, format!("the hook thread lost its message queue: {}", std::io::Error::last_os_error()));
                break;
            }
            _ => {}
        }
        if msg.message != WM_TIMER {
            continue;
        }
        log_win_key_hook_stats_if_changed(&outbox, &mut logged_seen);
        // 새 훅을 먼저 걸고 옛 훅을 푼다 — 틈이 없다. 잠깐 겹쳐도 두 콜백이 이 스레드 · 이 장부를 같이 쓴다: 새 훅이 먼저 불려 삼킨 키는
        // 거기서 끝나고, 흘려보낸 키는 옛 훅이 한 번 더 보지만 판정이 같다(장부 테스트가 고정한다)
        let fresh = install_win_key_hook();
        if fresh.is_null() {
            if !rehook_failing {
                child_log(&outbox, format!("re-hooking the Windows key failed (keeping the old hook, retrying quietly): {}", std::io::Error::last_os_error()));
            }
            rehook_failing = true;
            continue;
        }
        rehook_failing = false;
        if !hook.is_null() {
            uninstall_win_key_hook(&outbox, hook);
        }
        hook = fresh;
    }
    if rehook_timer != 0 {
        // SAFETY: 위에서 이 스레드가 건 스레드 타이머다.
        unsafe { KillTimer(std::ptr::null_mut(), rehook_timer) };
    }
    if !hook.is_null() {
        uninstall_win_key_hook(&outbox, hook);
    }
    log_win_key_hook_stats_if_changed(&outbox, &mut logged_seen);
}

/// 실패하면 null.
fn install_win_key_hook() -> HHOOK {
    // SAFETY: null = 이 exe 의 모듈 손잡이 조회다.
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    // SAFETY: 콜백은 'static 함수이고, 이 스레드가 메시지 루프를 돌리는 동안만 걸려 있다(run_win_key_hook_thread 가 끝날 때 푼다).
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(remote_viewer_system_keys_hook_proc), module, 0) }
}

fn uninstall_win_key_hook(outbox: &SyncSender<RemoteViewerWinKeyHookChildOutput>, hook: HHOOK) {
    // SAFETY: 이 스레드가 건 훅이다. Windows 가 이미 뗀 훅이면 실패만 돌려준다.
    if unsafe { UnhookWindowsHookEx(hook) } == 0 {
        child_log(outbox, format!("UnhookWindowsHookEx failed: {}", std::io::Error::last_os_error()));
    }
}

/// 전경 창 손잡이에 걸린 세션(0 = 가로채지 않는다). 훅 콜백이 부른다 — 할당 없이 표를 훑기만 한다.
fn remote_viewer_armed_session_for_window(foreground: isize, mut slots: impl Iterator<Item = (isize, u64)>) -> u64 {
    if foreground == 0 {
        return 0;
    }
    slots.find(|&(hwnd, _)| hwnd == foreground).map_or(0, |(_, session_id)| session_id)
}

/// PC 전체의 키 입력 경로다 — 락 · 할당 · 로그 · IPC 금지(lib 테스트 `the_hook_callback_never_blocks` 가 소스로 본다).
unsafe extern "system" fn remote_viewer_system_keys_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: WH_KEYBOARD_LL 이고 code >= 0 이면 lparam 은 KBDLLHOOKSTRUCT 를 가리킨다.
        let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let win_key = match key.vkCode {
            vk if vk == u32::from(VK_LWIN) => Some(RemoteViewerWinKey::Left),
            vk if vk == u32::from(VK_RWIN) => Some(RemoteViewerWinKey::Right),
            _ => None,
        };
        let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let injected = key.flags & LLKHF_INJECTED != 0;
        // 포커스 판정은 여기서만 한다 — 전경 창이 제어 탭을 보이는 뷰어 창이면(웹뷰가 포커스를 가졌든 최상위 창이 가졌든) 가로챈다.
        // 조건이 풀리면 GUI 가 빈 표를 보내거나 stdin 을 닫는다 — 자식은 둘 다 표를 비우는 것으로 받아 세션이 0 이 되고 흘려보낸다
        // SAFETY: 인자 없는 조회다.
        let foreground = unsafe { GetForegroundWindow() } as isize;
        let session_id = remote_viewer_armed_session_for_window(
            foreground,
            REMOTE_VIEWER_WIN_KEY_HOOK_TABLE.iter().map(|slot| (slot.hwnd.load(Ordering::SeqCst), slot.armed_session.load(Ordering::SeqCst))),
        );
        let capturing = session_id != 0;
        let stats = &REMOTE_VIEWER_SYSTEM_KEYS_HOOK_STATS;
        if win_key.is_some() {
            stats.win_keys_seen.fetch_add(1, Ordering::SeqCst);
            if injected {
                stats.injected_seen.fetch_add(1, Ordering::SeqCst);
            }
            stats.last_foreground.store(foreground, Ordering::SeqCst);
        }
        // 스캔코드는 한 바이트다 — 넘는 값(AltGr 이 함께 내는 가짜 왼쪽 Ctrl 의 0x21d 등)은 표에 없는 0 으로 접어 흘려보낸다
        let scancode = match u16::try_from(key.scanCode) {
            Ok(scancode) if scancode <= 0xff => scancode | if key.flags & LLKHF_EXTENDED != 0 { 0xe000 } else { 0 },
            _ => 0,
        };
        let verdict = REMOTE_VIEWER_SYSTEM_KEYS_LEDGER.with(|ledger| {
            let mut next = ledger.get();
            let verdict = match win_key {
                Some(win_key) => next.decide(win_key, down, injected, capturing),
                None => next.decide_other_key(scancode, down, injected, capturing),
            };
            ledger.set(next);
            verdict
        });
        if let RemoteViewerWinKeyVerdict::Swallow(press) = verdict {
            stats.swallowed.fetch_add(1, Ordering::SeqCst);
            // 넘치면 버린다 — 삼킨 키를 잃는 것이 PC 전체 입력을 세우는 것보다 낫다(창 blur 의 release_all 이 원격을 뗀다)
            if let Some(outbox) = REMOTE_VIEWER_WIN_KEY_HOOK_OUTBOX.get() {
                let _ = outbox.try_send(RemoteViewerWinKeyHookChildOutput::Key(session_id, press));
            }
            return 1;
        }
    }
    // SAFETY: 받은 인자를 그대로 넘긴다. 첫 인자(훅 손잡이)는 무시된다.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_armed_session_is_the_one_on_the_foreground_viewer_window() {
        // (손잡이, 세션) — 빈 자리 · 보기 전용 창(세션 0) · 제어 탭 창 둘
        let slots = [(0, 0), (101, 0), (202, 7), (303, 9)];
        assert_eq!(remote_viewer_armed_session_for_window(202, slots.into_iter()), 7);
        assert_eq!(remote_viewer_armed_session_for_window(303, slots.into_iter()), 9);
        // 뷰어 창이지만 가로챌 탭이 없다 · 다른 앱이 전경이다
        assert_eq!(remote_viewer_armed_session_for_window(101, slots.into_iter()), 0);
        assert_eq!(remote_viewer_armed_session_for_window(999, slots.into_iter()), 0);
        // 전경 창이 없다(잠금 화면 · 전환 중) — 빈 자리의 손잡이 0 과 맞아떨어지면 안 된다
        assert_eq!(remote_viewer_armed_session_for_window(0, [(0, 5)].into_iter()), 0);
    }

    #[test]
    fn the_table_line_round_trips() {
        let entries = vec![(0x1a2b_isize, 7_u64), (0x30_0042, 12), (-2, 1)];
        let line = format_win_key_hook_table_line(&entries);
        assert!(line.starts_with("table 1a2b:7 300042:12 "), "{line}");
        assert_eq!(parse_win_key_hook_table_line(&line), Some((entries, 0)));
        // 빈 표 = 가로채지 않는다
        assert_eq!(format_win_key_hook_table_line(&[]), "table");
        assert_eq!(parse_win_key_hook_table_line("table"), Some((Vec::new(), 0)));
        assert_eq!(parse_win_key_hook_table_line("table\r"), Some((Vec::new(), 0)));
    }

    #[test]
    fn a_bad_table_line_is_rejected_whole() {
        for line in ["", "tables 1:2", "tabl", "table 1a2b", "table zz:1", "table 1a:x", "table 1a:-1", "table 1a:1 2b", "key 1 L 1 0"] {
            assert_eq!(parse_win_key_hook_table_line(line), None, "{line:?}");
        }
    }

    #[test]
    fn a_table_beyond_eight_windows_keeps_the_first_eight_and_reports_the_rest() {
        let entries: Vec<(isize, u64)> = (1..=10).map(|n| (n * 0x10, n as u64)).collect();
        let (kept, dropped) = parse_win_key_hook_table_line(&format_win_key_hook_table_line(&entries)).expect("table line");
        assert_eq!(kept, entries[..REMOTE_VIEWER_WIN_KEY_HOOK_TABLE_SLOTS]);
        assert_eq!(dropped, 2);
    }

    #[test]
    fn the_key_and_log_lines_round_trip() {
        for code in [RemoteViewerWinKey::Left.code(), RemoteViewerWinKey::Right.code(), "KeyE", "ArrowRight"] {
            for down in [true, false] {
                for repeat in [true, false] {
                    let line = format_win_key_hook_key_line(42, RemoteViewerWinKeyPress { code, down, repeat });
                    assert_eq!(parse_win_key_hook_child_line(&line), Some(RemoteViewerWinKeyHookChildLine::Key { session_id: 42, code, down, repeat }), "{line}");
                }
            }
        }
        assert_eq!(format_win_key_hook_key_line(3, RemoteViewerWinKeyPress { code: "MetaRight", down: true, repeat: false }), "key 3 MetaRight 1 0");
        assert_eq!(format_win_key_hook_key_line(3, RemoteViewerWinKeyPress { code: "KeyE", down: false, repeat: true }), "key 3 KeyE 0 1");
        let log = format_win_key_hook_log_line("two\nlines\r\nhere");
        assert_eq!(log, "log two lines  here");
        assert_eq!(parse_win_key_hook_child_line(&log), Some(RemoteViewerWinKeyHookChildLine::Log("two lines  here")));
    }

    #[test]
    fn a_bad_child_line_is_rejected() {
        for line in ["", "log", "key", "key 1 KeyE 1", "key 1 KeyE 1 0 9", "key x KeyE 1 0", "key 1  1 0", "key 1 KeyE 2 0", "key 1 KeyE 1 true", "table 1:2"] {
            assert_eq!(parse_win_key_hook_child_line(line), None, "{line:?}");
        }
    }
}
