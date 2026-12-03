//! Windows: 저수준 키보드 훅(`WH_KEYBOARD_LL`)으로 물리 Win 키를 가로챈다(모듈 머리 주석은 `remote_viewer_system_keys.rs`).
//!
//! 훅은 **전용 스레드**가 메시지 루프와 함께 갖는다 — 저수준 훅 콜백은 훅을 건 스레드의 메시지 루프에서 돌고, 그동안 PC 전체의
//! 키 입력이 기다린다. GUI 메인 스레드에 걸면 메인이 바쁠 때 모든 키가 늦는다. 스레드는 가로챌 조건이 선 동안만 살아 있다
//! (조건이 서면 띄워 훅을 걸고, 풀리면 `WM_QUIT` → 훅을 풀고 끝난다) — 평소 이 앱이 떠 있는 것만으로 전역 키 입력에 훅이 끼지 않게.
//! 콜백은 원자값만 읽고, 원격으로 보낼 것은 넘치면 버리는 대기열(`try_send`)로 **전송 스레드**에 넘긴다(뷰어 net 으로 보내는
//! 길은 `VIEWER_LINK` 락을 잡는다).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Mutex, MutexGuard, OnceLock};

use gpv_remote_core::local_frame::GuiToViewerNetMessage;
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::RemoteInputEvent;
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_RWIN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PM_NOREMOVE, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_USER,
};

use super::{RemoteViewerWinKey, RemoteViewerWinKeyLedger, RemoteViewerWinKeyPress, RemoteViewerWinKeyVerdict};
use crate::error::ErrorCode;

/// 가로챌 뷰어 창의 손잡이. 0 = 가로채지 않는다. 콜백이 전경 창과 견준다.
static REMOTE_VIEWER_SYSTEM_KEYS_ARMED_HWND: AtomicIsize = AtomicIsize::new(0);
/// 가로챈 키를 보낼 탭. 손잡이보다 먼저 쓴다 — 콜백이 새 손잡이와 옛 세션을 같이 읽어도 그 창이 막 고른 탭의 바로 앞 탭이다.
static REMOTE_VIEWER_SYSTEM_KEYS_ARMED_SESSION: AtomicU64 = AtomicU64::new(0);
static REMOTE_VIEWER_SYSTEM_KEYS_SHUT_DOWN: AtomicBool = AtomicBool::new(false);
/// 콜백 → 전송 스레드. 차면 버린다 — 콜백은 기다리지 않는다. 전송 스레드는 기다리지 않는 보내기만 해서 사실상 차지 않는다.
static REMOTE_VIEWER_SYSTEM_KEYS_OUTBOX: OnceLock<SyncSender<(u64, RemoteViewerWinKeyPress)>> = OnceLock::new();
const REMOTE_VIEWER_SYSTEM_KEYS_OUTBOX_SLOTS: usize = 64;

thread_local! {
    /// 훅 스레드만 쓴다 — 콜백이 그 스레드의 메시지 루프에서 돈다. 스레드가 새로 뜨면(훅을 새로 걸면) 빈 장부다.
    static REMOTE_VIEWER_SYSTEM_KEYS_LEDGER: Cell<RemoteViewerWinKeyLedger> = const { Cell::new(RemoteViewerWinKeyLedger::new()) };
}

struct RemoteViewerSystemKeysHookThread {
    /// 띄울 때마다 올린다 — 등록하기 전에 조건이 풀렸다 다시 선 스레드는 자기가 옛것임을 알고 훅을 걸지 않는다.
    generation: u64,
    /// 조건이 서 있다(스레드를 띄웠다). 훅 설치가 실패해도 조건이 풀릴 때까지 그대로 둔다 — 폴링마다 다시 띄우지 않게.
    running: bool,
    /// 메시지 큐를 만든 스레드의 id — 이것이 있어야 `WM_QUIT` 를 보낼 수 있다.
    thread_id: Option<u32>,
}

/// 락 순서: 클립보드 상태(`VIEWER_CLIPBOARD`) → 이것 · `VIEWER_WINDOWS`. 이것을 쥔 채 기다리지 않는다(스레드를 띄우기만 한다).
static REMOTE_VIEWER_SYSTEM_KEYS_HOOK_THREAD: Mutex<RemoteViewerSystemKeysHookThread> =
    Mutex::new(RemoteViewerSystemKeysHookThread { generation: 0, running: false, thread_id: None });
static REMOTE_VIEWER_SYSTEM_KEYS_WINDOWS: Mutex<Vec<(String, isize)>> = Mutex::new(Vec::new());

fn hook_thread_slot() -> MutexGuard<'static, RemoteViewerSystemKeysHookThread> {
    REMOTE_VIEWER_SYSTEM_KEYS_HOOK_THREAD.lock().unwrap_or_else(|e| e.into_inner())
}

fn viewer_windows() -> MutexGuard<'static, Vec<(String, isize)>> {
    REMOTE_VIEWER_SYSTEM_KEYS_WINDOWS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn remember_window(label: &str, hwnd: isize) {
    let mut windows = viewer_windows();
    match windows.iter_mut().find(|(known, _)| known == label) {
        Some(entry) => entry.1 = hwnd,
        None => windows.push((label.to_string(), hwnd)),
    }
}

pub(super) fn forget_window(label: &str) {
    viewer_windows().retain(|(known, _)| known != label);
}

pub(super) fn set_capturing(target: Option<(&str, u64)>) {
    // 손잡이를 모르는 창(Focused 훅이 아직 안 왔다)이면 걸지 않는다 — 콜백이 전경 창을 견줄 수 없다
    let armed = target.and_then(|(label, session_id)| viewer_windows().iter().find(|(known, _)| known == label).map(|(_, hwnd)| (*hwnd, session_id)));
    let mut slot = hook_thread_slot();
    match armed {
        Some((hwnd, session_id)) if !REMOTE_VIEWER_SYSTEM_KEYS_SHUT_DOWN.load(Ordering::SeqCst) => arm(&mut slot, hwnd, session_id),
        _ => disarm(&mut slot),
    }
}

pub(super) fn shutdown() {
    REMOTE_VIEWER_SYSTEM_KEYS_SHUT_DOWN.store(true, Ordering::SeqCst);
    disarm(&mut hook_thread_slot());
}

fn arm(slot: &mut RemoteViewerSystemKeysHookThread, hwnd: isize, session_id: u64) {
    REMOTE_VIEWER_SYSTEM_KEYS_ARMED_SESSION.store(session_id, Ordering::SeqCst);
    REMOTE_VIEWER_SYSTEM_KEYS_ARMED_HWND.store(hwnd, Ordering::SeqCst);
    if slot.running {
        return;
    }
    if !start_sender_thread() {
        REMOTE_VIEWER_SYSTEM_KEYS_ARMED_HWND.store(0, Ordering::SeqCst);
        return;
    }
    slot.generation += 1;
    slot.running = true;
    slot.thread_id = None;
    let generation = slot.generation;
    if let Err(e) = std::thread::Builder::new().name("gpv-viewer-win-key-hook".into()).spawn(move || run_hook_thread(generation)) {
        slot.running = false;
        REMOTE_VIEWER_SYSTEM_KEYS_ARMED_HWND.store(0, Ordering::SeqCst);
        log::warn!("[remote-viewer] the Windows key hook thread did not start — the Windows key stays with this PC: {e}");
    }
}

fn disarm(slot: &mut RemoteViewerSystemKeysHookThread) {
    REMOTE_VIEWER_SYSTEM_KEYS_ARMED_HWND.store(0, Ordering::SeqCst);
    if !slot.running {
        return;
    }
    slot.running = false;
    // 아직 등록 전인 스레드는 등록할 때 running 이 꺼진 것을 보고 스스로 그만둔다
    if let Some(thread_id) = slot.thread_id.take() {
        // SAFETY: 인자는 값뿐이다. 그 id 의 스레드가 이미 끝났으면 실패만 돌려준다.
        if unsafe { PostThreadMessageW(thread_id, WM_QUIT, 0, 0) } == 0 {
            log::warn!("[remote-viewer] could not stop the Windows key hook thread {thread_id}: {}", std::io::Error::last_os_error());
        }
    }
}

/// 한 번만 띄우고 앱이 끝날 때까지 둔다(받을 것이 없으면 잠들어 있다). 띄우지 못했으면 false.
fn start_sender_thread() -> bool {
    if REMOTE_VIEWER_SYSTEM_KEYS_OUTBOX.get().is_some() {
        return true;
    }
    let (outbox, inbox) = sync_channel(REMOTE_VIEWER_SYSTEM_KEYS_OUTBOX_SLOTS);
    match std::thread::Builder::new().name("gpv-viewer-win-key-send".into()).spawn(move || send_captured_win_keys(inbox)) {
        Ok(_) => {
            // 훅 스레드 슬롯 락 아래에서만 부른다 — 둘이 동시에 넣지 않는다
            let _ = REMOTE_VIEWER_SYSTEM_KEYS_OUTBOX.set(outbox);
            true
        }
        Err(e) => {
            log::warn!("[remote-viewer] the Windows key send thread did not start — the Windows key stays with this PC: {e}");
            false
        }
    }
}

/// 가로챈 키를 그 탭의 뷰어 net 으로 — canvas 입력과 같은 `Input` 메시지라 뷰어 net 의 `key_fixups`(수식키 자리 바꿈 · ⌘ keyup
/// 보정)가 그대로 걸린다. 창이 부르는 길이 아니라 주인 창 검사는 없다 — 대상은 Rust 가 정했다.
fn send_captured_win_keys(inbox: Receiver<(u64, RemoteViewerWinKeyPress)>) {
    for (session_id, press) in inbox {
        let event = RemoteInputEvent::Key { code: press.key.code().to_string(), down: press.down, repeat: press.repeat };
        let input = GuiToViewerNetMessage::Input { events: Redacted::new(vec![event]) };
        let Err(e) = crate::remote_viewer_link::viewer_net_send_to_session(session_id, &input) else {
            continue;
        };
        log::warn!("[remote-viewer] a captured Windows key for session #{session_id} was not sent: {}", e.message);
        // 잃은 것이 up 이면 원격에 Win 이 눌린 채 남는다 — 창의 입력 길과 같이 전부 떼게 한다. 접속이 없으면 호스트가 이미 뗐다
        if e.code != ErrorCode::NotFound {
            if let Err(e) = crate::remote_viewer_link::viewer_net_send_to_session(session_id, &GuiToViewerNetMessage::ReleaseAll) {
                log::warn!("[remote-viewer] release-all after a lost Windows key for session #{session_id} was not sent either: {}", e.message);
            }
        }
    }
}

fn run_hook_thread(generation: u64) {
    // SAFETY: MSG 는 C 구조체라 0 으로 채워도 유효하다.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // 메시지 큐를 먼저 만든다 — 그래야 등록 뒤의 `WM_QUIT` 가 사라지지 않는다.
    // SAFETY: msg 는 살아 있는 지역 변수다. PM_NOREMOVE 라 아무것도 꺼내지 않는다.
    unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE) };
    // SAFETY: 인자 없는 조회다.
    let thread_id = unsafe { GetCurrentThreadId() };
    {
        let mut slot = hook_thread_slot();
        if slot.generation != generation || !slot.running {
            return;
        }
        slot.thread_id = Some(thread_id);
    }
    // SAFETY: null = 이 exe 의 모듈 손잡이 조회다.
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    // SAFETY: 콜백은 'static 함수이고, 이 스레드가 메시지 루프를 돌리는 동안만 걸려 있다(아래에서 푼다).
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(remote_viewer_system_keys_hook_proc), module, 0) };
    if hook.is_null() {
        // 기존 동작으로 남는다 — Win 키는 이 PC 의 셸이 먹는다
        log::warn!("[remote-viewer] SetWindowsHookExW(WH_KEYBOARD_LL) failed — the Windows key stays with this PC: {}", std::io::Error::last_os_error());
        let mut slot = hook_thread_slot();
        if slot.generation == generation {
            slot.thread_id = None;
        }
        return;
    }
    log::info!("[remote-viewer] Windows key capture on");
    loop {
        // 저수준 훅 콜백은 여기서(메시지를 기다리는 동안) 불린다 — 이 루프는 아무것도 하지 않고 기다리기만 해야 한다
        // SAFETY: msg 는 살아 있는 지역 변수다.
        match unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } {
            0 => break,
            -1 => {
                log::warn!("[remote-viewer] the Windows key hook thread lost its message queue: {}", std::io::Error::last_os_error());
                break;
            }
            _ => {}
        }
    }
    // SAFETY: 위에서 이 스레드가 건 훅이다.
    if unsafe { UnhookWindowsHookEx(hook) } == 0 {
        log::warn!("[remote-viewer] UnhookWindowsHookEx failed: {}", std::io::Error::last_os_error());
    }
    log::info!("[remote-viewer] Windows key capture off");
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
        if let Some(win_key) = win_key {
            let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let injected = key.flags & LLKHF_INJECTED != 0;
            // 조건이 풀린 직후(스레드가 아직 WM_QUIT 를 못 받았다)와 다른 창이 앞으로 온 순간을 여기서 한 번 더 거른다
            let armed_hwnd = REMOTE_VIEWER_SYSTEM_KEYS_ARMED_HWND.load(Ordering::SeqCst);
            // SAFETY: 인자 없는 조회다.
            let capturing = armed_hwnd != 0 && unsafe { GetForegroundWindow() } as isize == armed_hwnd;
            let session_id = REMOTE_VIEWER_SYSTEM_KEYS_ARMED_SESSION.load(Ordering::SeqCst);
            let verdict = REMOTE_VIEWER_SYSTEM_KEYS_LEDGER.with(|ledger| {
                let mut next = ledger.get();
                let verdict = next.decide(win_key, down, injected, capturing);
                ledger.set(next);
                verdict
            });
            if let RemoteViewerWinKeyVerdict::Swallow(press) = verdict {
                // 넘치면 버린다 — 삼킨 키를 잃는 것이 PC 전체 입력을 세우는 것보다 낫다(창 blur 의 release_all 이 원격을 뗀다)
                if let Some(outbox) = REMOTE_VIEWER_SYSTEM_KEYS_OUTBOX.get() {
                    let _ = outbox.try_send((session_id, press));
                }
                return 1;
            }
        }
    }
    // SAFETY: 받은 인자를 그대로 넘긴다. 첫 인자(훅 손잡이)는 무시된다.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}
