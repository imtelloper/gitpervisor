//! 원격 뷰어 쪽 클립보드 텍스트 동기화(DOCS/remote-desktop-design.md §7.7).
//!
//! 로컬 클립보드는 이 Rust 메인 프로세스가 다룬다 — 뷰어 창에는 클립보드 플러그인 권한을 주지 않는다(그 창은 상대가 보낸
//! 비트스트림을 푸는 창이다, T11). 창은 "이 탭이 보이는가 · 토글이 켜졌는가"만 허용 목록 커맨드로 알린다. 창의 포커스는 Linux ·
//! macOS 는 둘로 안다 — 폴링마다 읽는 창 수준 포커스(`is_focused`)와 lib.rs 의 Focused 훅. Windows 는 전경 창(`GetForegroundWindow`)
//! 하나로만 안다(Focused 이벤트는 다시 읽을 계기일 뿐 — `focused_viewer_window` 주석). 제어 권한은 창이 아니라 뷰어 net 이 알린
//! `Connected` 로 안다.
//!
//! 규칙(§7.7):
//! - 보낼 곳(대상)은 **포커스를 가진 뷰어 창에서 보이는 탭** 하나뿐이고, 그 탭이 제어 접속 · 토글 켬일 때만이다. 다른 일을 하며 복사한
//!   것(암호 등)이 원격 PC 로 흘러가지 않게 — 대상이 없는 동안에는 로컬 클립보드를 읽지도 않는다.
//! - 대상이 생기면(포커스 · 탭 전환 · 접속) 로컬 텍스트가 그 탭이 아는 것과 다르면 보낸다. 새 접속은 아무것도 모르므로 처음에 한 번 간다.
//! - 호스트가 보낸 것은 대상이면 바로(다음 폴링에) 넣고, 아니면 마지막 것만 들고 있다가 대상이 될 때 넣는다 — 그 사이 로컬
//!   클립보드가 더 나중에 바뀌었으면 로컬이 이긴다(들고 있던 것을 버리고 로컬 것을 보낸다).
//! - 넣은 것이 다음 폴링에서 "바뀐 것"으로 잡혀 되돌아가지 않게, 탭마다 마지막으로 주고받은 내용의 지문을 기억한다.
//!
//! 폴링 스레드는 제어 접속이 하나라도 있을 때만 돈다. 판정은 OS 없이 `ViewerClipboardSync`(순수)가 하고, 스레드는 그 답대로 읽고 쓰고
//! 보낸다 — 읽기 · 쓰기 동안 상태 락을 쥐지 않는다(X11 읽기는 소유자가 답할 때까지 멈춘다).

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(windows))]
use std::sync::OnceLock;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use gpv_remote_core::local_frame::GuiToViewerNetMessage;
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::clipboard_text_is_sendable;

#[cfg(not(windows))]
use tauri::Manager;

#[cfg(not(windows))]
use crate::remote_viewer_link::is_remote_viewer_window_label;
use crate::remote_viewer_link::RemoteViewerWindowEvent;

/// 로컬 클립보드를 보는 간격(대상이 있거나 들고 있는 호스트 텍스트가 있을 때만).
const VIEWER_CLIPBOARD_POLL: Duration = Duration::from_millis(400);

/// 클립보드 내용의 지문 — 이 프로세스 안에서만 견준다. 빈 텍스트 · 텍스트 없음은 None.
fn viewer_clipboard_fingerprint(text: Option<&str>) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    text.filter(|text| !text.is_empty()).map(|text| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    })
}

/// 로컬 클립보드의 "판" — 바뀌면 달라지는 값. Windows · macOS 는 OS 의 변경 순번(내용을 읽지 않는다), Linux 는 내용의 지문이다.
fn local_clipboard_version_of_text(text: Option<&str>) -> u64 {
    viewer_clipboard_fingerprint(text).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocalClipboardText {
    /// 지금 판의 내용을 아직 읽지 않았다.
    Unknown,
    Known(Option<u64>),
}

struct PendingHostClipboardText {
    text: String,
    /// 받은 뒤 처음 본 로컬 판 — 이 판에서 달라졌으면 로컬이 더 나중에 바뀐 것이다. 받은 순간에는 모른다(그 순간 클립보드를 읽지
    /// 않는다 — 뷰어 net 출력을 옮기는 스레드다), 다음 폴링이 적는다.
    local_version_at_arrival: Option<u64>,
}

struct ViewerClipboardTab {
    session_id: u64,
    /// 창이 마지막으로 알린 자기 라벨 — 대상 판정은 포커스를 가진 창과 견준다.
    window: String,
    visible: bool,
    enabled: bool,
    /// 살아 있는 **제어** 접속의 번호. None = 접속이 없거나 보기 전용이다.
    control_connect: Option<u64>,
    /// 이 접속과 마지막으로 주고받은(또는 보내지 않기로 한) 내용의 지문.
    known: Option<u64>,
    pending: Option<PendingHostClipboardText>,
    /// 창이 호스트에 일시정지를 걸어 두었다 — 클립보드는 상관없고 Win 키 가로채기(`remote_viewer_system_keys.rs`)의 조건이다.
    paused: bool,
}

impl ViewerClipboardTab {
    fn new(session_id: u64) -> Self {
        Self { session_id, window: String::new(), visible: false, enabled: true, control_connect: None, known: None, pending: None, paused: false }
    }
}

/// 폴링 한 번에 할 일.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ViewerClipboardPoll {
    Idle,
    /// 대상 탭이 들고 있던 호스트 텍스트를 로컬 클립보드에 넣는다.
    WriteLocal { session_id: u64, text: String },
    /// 로컬 텍스트를 읽어 `local_text_read` 에 넘긴다.
    ReadLocal,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ViewerClipboardSend {
    ToHost { session_id: u64, text: String },
    /// 너무 커서 보내지 않았다 — 그 탭의 창에 한 번 알린다.
    TooLarge { session_id: u64, bytes: usize },
}

pub(crate) struct ViewerClipboardSync {
    /// Focused 훅이 마지막으로 알린 뷰어 창. Windows 에서는 늘 None 이다(이벤트의 값을 쓰지 않는다).
    event_focused_window: Option<String>,
    /// 마지막으로 읽은 포커스를 가진 뷰어 창 — Linux · macOS 는 창 수준 포커스(`is_focused`), Windows 는 전경 창.
    polled_focused_window: Option<String>,
    tabs: Vec<ViewerClipboardTab>,
    local_version: Option<u64>,
    local_text: LocalClipboardText,
}

impl ViewerClipboardSync {
    const fn new() -> Self {
        Self { event_focused_window: None, polled_focused_window: None, tabs: Vec::new(), local_version: None, local_text: LocalClipboardText::Unknown }
    }

    fn tab_mut(&mut self, session_id: u64) -> &mut ViewerClipboardTab {
        if let Some(at) = self.tabs.iter().position(|tab| tab.session_id == session_id) {
            return &mut self.tabs[at];
        }
        self.tabs.push(ViewerClipboardTab::new(session_id));
        self.tabs.last_mut().expect("just pushed")
    }

    /// Windows 는 이 값을 쓰지 않는다(`focused_viewer_window` 주석) — 테스트만 이벤트로 포커스를 준다.
    #[cfg(any(test, not(windows)))]
    pub(crate) fn window_focus(&mut self, window: &str, focused: bool) {
        if focused {
            self.event_focused_window = Some(window.to_string());
        } else if self.event_focused_window.as_deref() == Some(window) {
            self.event_focused_window = None;
        }
    }

    /// 폴링이 읽은 창 수준 포커스 — 포커스를 가진 뷰어 창(없으면 None).
    pub(crate) fn window_focus_polled(&mut self, window: Option<String>) {
        self.polled_focused_window = window;
    }

    /// 포커스를 가진 뷰어 창. 폴링이 읽은 값이 먼저고, 없으면 Focused 이벤트다(이 구조체는 OS 를 모른다 — 무엇을 넣는지는 바깥 함수가 정한다).
    /// - Linux(GTK `is_active`) · macOS(`isKeyWindow`): 창 수준 포커스가 웹뷰 포커스를 포함해 폴링 하나로도 맞고, 이벤트는 폴링 사이를 메운다.
    /// - Windows: 둘 다 믿을 수 없어 전경 창(`GetForegroundWindow` 가 그 뷰어 창의 최상위 손잡이인가)만 폴링 자리에 넣고 이벤트 자리는
    ///   비워 둔다. tao `is_focused` 는 웹뷰(자식 창)가 포커스를 가지면 false 고(최상위 창이 WM_KILLFOCUS 를 받는다), tauri-runtime-wry
    ///   2.11.2 의 `Focused` 는 WebView2 GotFocus/LostFocus 로 만들어져 오지 않거나 뒤집혀 온다 — 2026-12-02 실기는 `set_focus` 로 올린
    ///   창이 "포커스 없음"이었고, 2026-12-09 실기는 캔버스를 클릭한(웹뷰가 포커스를 가진 평소) 상태가 "포커스 없음"이 되어 Win 키
    ///   가로채기가 꺼졌으며, 다른 앱이 전경인데 "포커스 있음"으로 4분 남기도 했다.
    fn focused_viewer_window(&self) -> Option<&str> {
        self.polled_focused_window.as_deref().or(self.event_focused_window.as_deref())
    }

    /// 창이 알린 그 탭의 상태. 한 창에서 보이는 탭은 하나다 — 앞 탭의 "숨음"이 늦게 와도(또는 옮겨 가 오지 않아도) 둘이 겹치지 않게
    /// 같은 창의 다른 탭은 숨은 것으로 친다.
    pub(crate) fn tab_view(&mut self, session_id: u64, window: &str, visible: bool, enabled: bool) {
        if visible {
            for other in self.tabs.iter_mut().filter(|tab| tab.window == window && tab.session_id != session_id) {
                other.visible = false;
            }
        }
        let tab = self.tab_mut(session_id);
        tab.window = window.to_string();
        tab.visible = visible;
        tab.enabled = enabled;
        if !enabled {
            tab.pending = None;
        }
    }

    /// 탭이 다른 창으로 옮겨 간다 — 새 창이 알리기 전까지는 대상이 아니다.
    pub(crate) fn tab_moved(&mut self, session_id: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session_id == session_id) {
            tab.visible = false;
        }
    }

    pub(crate) fn forget_tab(&mut self, session_id: u64) {
        self.tabs.retain(|tab| tab.session_id != session_id);
    }

    /// 새 제어 접속 — 호스트는 아무것도 모른다(새 도우미다).
    pub(crate) fn control_connected(&mut self, session_id: u64, connect_seq: u64) {
        let tab = self.tab_mut(session_id);
        tab.control_connect = Some(connect_seq);
        tab.known = None;
        tab.pending = None;
        // 새 접속은 일시정지 없이 시작한다 — 숨은 탭이면 창이 접속 뒤에 다시 건다
        tab.paused = false;
    }

    /// 그 접속이 끝났다. 같은 탭의 다음 접속이 먼저 섰으면 건드리지 않는다.
    pub(crate) fn connection_ended(&mut self, session_id: u64, connect_seq: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session_id == session_id && tab.control_connect == Some(connect_seq)) {
            tab.control_connect = None;
            tab.pending = None;
        }
    }

    pub(crate) fn tab_paused(&mut self, session_id: u64, paused: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session_id == session_id) {
            tab.paused = paused;
        }
    }

    /// Win 키를 가로챌 탭들(창 라벨 · 세션) — 뷰어 창마다 보이는 제어 접속 탭이고 일시정지가 아니다. 클립보드 토글 · 포커스와는
    /// 상관없다 — 어느 창이 전경인지는 훅이 키마다 본다.
    pub(crate) fn system_keys_targets(&self) -> Vec<(&str, u64)> {
        self.tabs
            .iter()
            .filter(|tab| tab.control_connect.is_some() && !tab.paused && tab.visible)
            .map(|tab| (tab.window.as_str(), tab.session_id))
            .collect()
    }

    pub(crate) fn has_control_connection(&self) -> bool {
        self.tabs.iter().any(|tab| tab.control_connect.is_some())
    }

    /// 호스트가 보낸 텍스트 — 받아 두면 true. 제어 접속 · 토글 켬이 아니면 버린다.
    pub(crate) fn host_text(&mut self, session_id: u64, connect_seq: u64, text: String) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session_id == session_id && tab.control_connect == Some(connect_seq) && tab.enabled) else {
            return false;
        };
        tab.pending = Some(PendingHostClipboardText { text, local_version_at_arrival: None });
        true
    }

    fn target_index(&self) -> Option<usize> {
        let focused = self.focused_viewer_window()?;
        self.tabs.iter().position(|tab| tab.control_connect.is_some() && tab.enabled && tab.visible && tab.window == focused)
    }

    /// 이번 폴링에 로컬 클립보드를 볼 일이 있는가 — 없으면 판조차 읽지 않는다.
    pub(crate) fn wants_local_clipboard(&self) -> bool {
        self.target_index().is_some() || self.tabs.iter().any(|tab| tab.pending.is_some())
    }

    /// 지금 본 로컬 판으로 할 일을 정한다.
    pub(crate) fn plan(&mut self, local_version: u64) -> ViewerClipboardPoll {
        if self.local_version != Some(local_version) {
            self.local_version = Some(local_version);
            self.local_text = LocalClipboardText::Unknown;
        }
        for pending in self.tabs.iter_mut().filter_map(|tab| tab.pending.as_mut()) {
            pending.local_version_at_arrival.get_or_insert(local_version);
        }
        let local_text = self.local_text;
        let Some(at) = self.target_index() else { return ViewerClipboardPoll::Idle };
        let tab = &mut self.tabs[at];
        if let Some(pending) = tab.pending.take() {
            // 받은 뒤로 로컬이 바뀌지 않았다 — 호스트 것이 더 나중이다. 바뀌었으면 로컬이 이긴다(아래에서 로컬을 본다)
            if pending.local_version_at_arrival == Some(local_version) {
                let incoming = viewer_clipboard_fingerprint(Some(&pending.text));
                if incoming.is_none() || local_text == LocalClipboardText::Known(incoming) {
                    tab.known = incoming;
                    return ViewerClipboardPoll::Idle;
                }
                return ViewerClipboardPoll::WriteLocal { session_id: tab.session_id, text: pending.text };
            }
        }
        match local_text {
            LocalClipboardText::Unknown => ViewerClipboardPoll::ReadLocal,
            LocalClipboardText::Known(Some(seen)) if Some(seen) != tab.known => ViewerClipboardPoll::ReadLocal,
            LocalClipboardText::Known(_) => ViewerClipboardPoll::Idle,
        }
    }

    /// `ReadLocal` 로 읽은 것. 그 사이 판이 바뀌었으면(다른 폴링이 앞섰다) 버린다 — 다음 폴링이 다시 읽는다.
    pub(crate) fn local_text_read(&mut self, local_version: u64, text: Option<&str>) -> Option<ViewerClipboardSend> {
        if self.local_version != Some(local_version) {
            return None;
        }
        let seen = viewer_clipboard_fingerprint(text);
        self.local_text = LocalClipboardText::Known(seen);
        let at = self.target_index()?;
        let tab = &mut self.tabs[at];
        let text = text.filter(|_| seen.is_some() && seen != tab.known)?;
        // 너무 큰 것도 "다룬 것"으로 친다 — 같은 것을 폴링마다 다시 읽고 알리지 않게
        tab.known = seen;
        Some(if clipboard_text_is_sendable(text) {
            ViewerClipboardSend::ToHost { session_id: tab.session_id, text: text.to_string() }
        } else {
            ViewerClipboardSend::TooLarge { session_id: tab.session_id, bytes: text.len() }
        })
    }

    /// `WriteLocal` 을 넣었다 — 넣은 뒤의 판과 내용을 적어 되돌아가지 않게 한다.
    pub(crate) fn local_written(&mut self, session_id: u64, local_version_after: u64, text: &str) {
        let written = viewer_clipboard_fingerprint(Some(text));
        self.local_version = Some(local_version_after);
        self.local_text = LocalClipboardText::Known(written);
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session_id == session_id) {
            tab.known = written;
        }
    }
}

// ── 로컬 클립보드(OS) ────────────────────────────────────────────────────────
// 터미널 붙여넣기(commands/terminal.rs 의 term_paste)와 같은 길: Windows 는 clipboard-win, Linux(X11) · macOS 는 arboard.
// Linux 의 arboard 는 쓴 내용을 앱 전역 문맥(클립보드 플러그인이 앱 수명 내내 쥔 것)이 내준다 — 여기서 연 인스턴스를 놓아도 남는다.

/// Windows · macOS 의 변경 순번. Linux 에는 내용을 읽지 않고 알 길이 없다(None — 내용으로 잰다).
#[cfg(windows)]
fn local_clipboard_change_count() -> Option<u64> {
    clipboard_win::raw::seq_num().map(|sequence| u64::from(sequence.get()))
}

#[cfg(target_os = "macos")]
fn local_clipboard_change_count() -> Option<u64> {
    Some(objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as u64)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn local_clipboard_change_count() -> Option<u64> {
    None
}

/// `Ok(None)` = 텍스트가 없다(빈 클립보드 · 이미지 · 파일). `Err` = 못 읽었다(다른 프로그램이 열어 둠 · 소유자 무응답 — 흔하다).
#[cfg(windows)]
fn read_local_clipboard_text() -> Result<Option<String>, String> {
    use clipboard_win::{formats, get_clipboard, raw};
    match get_clipboard::<String, _>(formats::Unicode) {
        Ok(text) => Ok(Some(text)),
        // term_paste 와 같은 판별: 열지 못한 것과 텍스트 형식이 없는 것을 둘 다 Err 로 준다
        Err(_) if !raw::is_format_avail(formats::CF_UNICODETEXT) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(windows)]
fn write_local_clipboard_text(text: &str) -> Result<(), String> {
    clipboard_win::set_clipboard_string(text).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn read_local_clipboard_text() -> Result<Option<String>, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    match clipboard.get_text() {
        Ok(text) => Ok(Some(text)),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(not(windows))]
fn write_local_clipboard_text(text: &str) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text)).map_err(|e| e.to_string())
}

// ── 상태와 폴링 스레드 ───────────────────────────────────────────────────────

/// 락 순서는 `remote_viewer_link` 의 `VIEWER_LINK` → 이것뿐이다 — 이것을 쥔 채 `VIEWER_LINK` 를 잡지 않는다(폴링 스레드는 놓고 나서
/// 보낸다). 이것을 쥔 채 OS 클립보드에 손대지 않는다.
static VIEWER_CLIPBOARD: Mutex<ViewerClipboardSync> = Mutex::new(ViewerClipboardSync::new());
/// 폴링 스레드가 돌고 있다 — `VIEWER_CLIPBOARD` 아래에서만 바꾼다(끝나는 스레드와 새 접속이 엇갈려 스레드가 없는 채 남지 않게).
static VIEWER_CLIPBOARD_POLLING: AtomicBool = AtomicBool::new(false);

/// 폴링이 뷰어 창들의 창 수준 포커스를 읽는 함수(Linux · macOS) — `remote_viewer_clipboard_sync` 커맨드가 처음 불릴 때 앱 손잡이로
/// 만들어 넣는다. 손잡이를 직접 두지 않고 함수로 감싼 것은 lib 테스트 exe 때문이다: 폴링 스레드는 테스트에서도 닿는 길
/// (`forward_viewer_net_output` → 제어 접속)이라, 여기서 Wry 창 API 를 바로 부르면 tao 의 메뉴 코드까지 링크된다(Windows 테스트 exe 가
/// comctl32 v6 매니페스트 없이 뜨지 못한 STATUS_ENTRYPOINT_NOT_FOUND — lib.rs 의 `tauri_channel_queue_patch_is_wired` 주석).
#[cfg(not(windows))]
type PolledViewerFocus = Box<dyn Fn() -> Option<String> + Send + Sync>;
#[cfg(not(windows))]
static VIEWER_CLIPBOARD_FOCUS_PROBE: OnceLock<PolledViewerFocus> = OnceLock::new();

fn viewer_clipboard() -> MutexGuard<'static, ViewerClipboardSync> {
    VIEWER_CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// 탭 상태가 바뀔 때마다 Win 키 가로채기의 대상을 다시 정한다. 이 락 아래에서 부른다 — 늦게 계산한 옛 대상이 새것을 덮지 않게
/// (저쪽은 기다리지 않는다).
fn update_viewer_system_keys(sync: &ViewerClipboardSync) {
    crate::remote_viewer_system_keys::remote_viewer_system_keys_set_capturing(&sync.system_keys_targets());
}

/// 창 수준 포커스를 가진 뷰어 창을 읽는 함수를 넣는다(Linux · macOS — Windows 는 전경 창을 읽어 앱 손잡이가 필요 없다). 그 함수는
/// 메인 스레드에 묻는 호출이라 폴링 스레드에서만 부른다(메인 스레드에서 부르면 스스로를 기다린다).
pub(crate) fn remember_viewer_clipboard_app(app: &tauri::AppHandle) {
    #[cfg(windows)]
    let _ = app;
    #[cfg(not(windows))]
    {
        if VIEWER_CLIPBOARD_FOCUS_PROBE.get().is_some() {
            return;
        }
        let app = app.clone();
        let probe: PolledViewerFocus = Box::new(move || {
            app.webview_windows().into_iter().find_map(|(label, window)| {
                // 묻는 사이 창이 닫혔으면 오류다 — 닫힌 창은 포커스를 가진 창이 아니다
                let focused = is_remote_viewer_window_label(&label) && window.is_focused().unwrap_or(false);
                focused.then_some(label)
            })
        });
        // 두 커맨드가 동시에 넣으려 했으면 먼저 넣은 것이 같은 앱의 것이다 — 나중 것은 버린다
        let _ = VIEWER_CLIPBOARD_FOCUS_PROBE.set(probe);
    }
}

#[cfg(windows)]
fn polled_focused_viewer_window() -> Option<String> {
    crate::remote_viewer_system_keys::remote_viewer_system_keys_foreground_window()
}

#[cfg(not(windows))]
fn polled_focused_viewer_window() -> Option<String> {
    VIEWER_CLIPBOARD_FOCUS_PROBE.get().and_then(|probe| probe())
}

/// Windows 는 이벤트의 값을 쓰지 않고 전경 창을 지금 다시 읽는다 — 이벤트는 "다시 볼 계기"일 뿐이다(`focused_viewer_window` 주석).
/// 락 순서: 클립보드 상태 → Win 키 가로채기의 창 목록(허용된 순서다).
pub(crate) fn note_viewer_window_focus(window: &str, focused: bool) {
    let mut sync = viewer_clipboard();
    #[cfg(windows)]
    {
        let _ = (window, focused);
        sync.window_focus_polled(polled_focused_viewer_window());
    }
    #[cfg(not(windows))]
    sync.window_focus(window, focused);
    update_viewer_system_keys(&sync);
}

pub(crate) fn note_viewer_tab_view(session_id: u64, window: &str, visible: bool, enabled: bool) {
    let mut sync = viewer_clipboard();
    sync.tab_view(session_id, window, visible, enabled);
    update_viewer_system_keys(&sync);
}

pub(crate) fn note_viewer_tab_paused(session_id: u64, paused: bool) {
    let mut sync = viewer_clipboard();
    sync.tab_paused(session_id, paused);
    update_viewer_system_keys(&sync);
}

pub(crate) fn note_viewer_tab_moved(session_id: u64) {
    let mut sync = viewer_clipboard();
    sync.tab_moved(session_id);
    update_viewer_system_keys(&sync);
}

pub(crate) fn forget_viewer_clipboard_tabs(session_ids: &[u64]) {
    let mut sync = viewer_clipboard();
    for session_id in session_ids {
        sync.forget_tab(*session_id);
    }
    update_viewer_system_keys(&sync);
}

pub(crate) fn note_viewer_control_connected(session_id: u64, connect_seq: u64) {
    let mut sync = viewer_clipboard();
    sync.control_connected(session_id, connect_seq);
    update_viewer_system_keys(&sync);
    if !VIEWER_CLIPBOARD_POLLING.swap(true, Ordering::SeqCst) {
        let spawned = std::thread::Builder::new().name("gpv-viewer-clipboard".into()).spawn(poll_viewer_clipboard);
        if let Err(e) = spawned {
            VIEWER_CLIPBOARD_POLLING.store(false, Ordering::SeqCst);
            log::warn!("[remote-viewer] the clipboard thread did not start — clipboard sync is off until the next control connection: {e}");
        }
    }
}

pub(crate) fn note_viewer_connection_ended(session_id: u64, connect_seq: u64) {
    let mut sync = viewer_clipboard();
    sync.connection_ended(session_id, connect_seq);
    update_viewer_system_keys(&sync);
}

/// 뷰어 net 이 넘긴 호스트의 클립보드 텍스트. 내용은 로그에 남기지 않는다(§11.6).
pub(crate) fn note_viewer_host_clipboard_text(session_id: u64, connect_seq: u64, text: String) {
    let bytes = text.len();
    if !viewer_clipboard().host_text(session_id, connect_seq, text) {
        log::info!("[remote-viewer] dropped a {bytes}-byte host clipboard text for session #{session_id} (sync off or no control connection)");
    }
}

/// 읽기 · 쓰기 실패는 흔하다 — 연속 실패의 첫 번째만 남긴다.
#[derive(Default)]
struct ViewerClipboardFailureLog {
    failing: bool,
}

impl ViewerClipboardFailureLog {
    fn note<T>(&mut self, result: Result<T, String>, what: &str) -> Option<T> {
        match result {
            Ok(value) => {
                self.failing = false;
                Some(value)
            }
            Err(e) => {
                if !self.failing {
                    log::warn!("[remote-viewer] the local clipboard could not be {what} (retrying quietly until it works again): {e}");
                }
                self.failing = true;
                None
            }
        }
    }
}

fn send_viewer_clipboard(send: ViewerClipboardSend) {
    match send {
        ViewerClipboardSend::ToHost { session_id, text } => {
            let bytes = text.len();
            match crate::remote_viewer_link::viewer_net_send_to_session(session_id, &GuiToViewerNetMessage::ClipboardText { text: Redacted::new(text) }) {
                Ok(()) => log::info!("[remote-viewer] sent a {bytes}-byte clipboard text to session #{session_id}"),
                Err(e) => log::warn!("[remote-viewer] a {bytes}-byte clipboard text for session #{session_id} was not sent: {}", e.message),
            }
        }
        ViewerClipboardSend::TooLarge { session_id, bytes } => {
            log::info!("[remote-viewer] a {bytes}-byte clipboard text is over the limit and was not sent to session #{session_id}");
            crate::remote_viewer_link::notify_viewer_tab_window(session_id, RemoteViewerWindowEvent::ClipboardTooLarge { session_id, bytes: bytes as u64 });
        }
    }
}

fn poll_viewer_clipboard() {
    let mut read_failures = ViewerClipboardFailureLog::default();
    let mut write_failures = ViewerClipboardFailureLog::default();
    loop {
        std::thread::sleep(VIEWER_CLIPBOARD_POLL);
        // 상태 락 밖에서 묻는다 — Linux · macOS 는 메인 스레드를 기다리는 호출이고, 메인 스레드의 Focused 훅이 그 락을 잡는다
        let polled_focus = polled_focused_viewer_window();
        let wanted = {
            let mut sync = viewer_clipboard();
            if !sync.has_control_connection() {
                VIEWER_CLIPBOARD_POLLING.store(false, Ordering::SeqCst);
                return;
            }
            sync.window_focus_polled(polled_focus);
            update_viewer_system_keys(&sync);
            sync.wants_local_clipboard()
        };
        if !wanted {
            continue;
        }
        // Linux 는 판을 재려면 내용을 읽어야 한다 — 읽은 것을 아래에서 그대로 쓴다
        let (local_version, already_read) = match local_clipboard_change_count() {
            Some(count) => (count, None),
            None => match read_failures.note(read_local_clipboard_text(), "read") {
                Some(text) => (local_clipboard_version_of_text(text.as_deref()), Some(text)),
                None => continue,
            },
        };
        let plan = viewer_clipboard().plan(local_version);
        match plan {
            ViewerClipboardPoll::Idle => {}
            ViewerClipboardPoll::WriteLocal { session_id, text } => {
                if write_failures.note(write_local_clipboard_text(&text), "written").is_some() {
                    let after = local_clipboard_change_count().unwrap_or_else(|| local_clipboard_version_of_text(Some(&text)));
                    viewer_clipboard().local_written(session_id, after, &text);
                    log::info!("[remote-viewer] put a {}-byte clipboard text from session #{session_id} on the local clipboard", text.len());
                }
            }
            ViewerClipboardPoll::ReadLocal => {
                let text = match already_read {
                    Some(text) => text,
                    None => match read_failures.note(read_local_clipboard_text(), "read") {
                        Some(text) => text,
                        None => continue,
                    },
                };
                let send = viewer_clipboard().local_text_read(local_version, text.as_deref());
                if let Some(send) = send {
                    send_viewer_clipboard(send);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: &str = "remote-viewer-1";

    /// 포커스를 가진 창에서 보이는 제어 탭 하나.
    fn focused_control_tab(session_id: u64) -> ViewerClipboardSync {
        let mut sync = ViewerClipboardSync::new();
        sync.window_focus(WINDOW, true);
        sync.tab_view(session_id, WINDOW, true, true);
        sync.control_connected(session_id, 1);
        sync
    }

    /// 로컬 판이 `version` 이고 내용이 `text` 일 때 폴링 한 번이 보내는 것.
    fn poll_reading(sync: &mut ViewerClipboardSync, version: u64, text: Option<&str>) -> Option<ViewerClipboardSend> {
        match sync.plan(version) {
            ViewerClipboardPoll::ReadLocal => sync.local_text_read(version, text),
            ViewerClipboardPoll::Idle => None,
            write => panic!("expected a read, got {write:?}"),
        }
    }

    fn to_host(session_id: u64, text: &str) -> Option<ViewerClipboardSend> {
        Some(ViewerClipboardSend::ToHost { session_id, text: text.into() })
    }

    #[test]
    fn local_text_goes_out_once_when_a_control_tab_becomes_the_target_and_again_only_when_it_changes() {
        let mut sync = focused_control_tab(7);
        assert!(sync.wants_local_clipboard());
        // 새 접속은 아무것도 모른다 — 지금 로컬 것이 한 번 간다
        assert_eq!(poll_reading(&mut sync, 10, Some("before")), to_host(7, "before"));
        // 바뀌지 않았으면 읽지도 않는다
        assert_eq!(sync.plan(10), ViewerClipboardPoll::Idle);
        // 바뀌었다
        assert_eq!(poll_reading(&mut sync, 11, Some("after")), to_host(7, "after"));
        // 판은 바뀌었지만 같은 내용(같은 것을 다시 복사)·빈 클립보드는 보내지 않는다
        assert_eq!(poll_reading(&mut sync, 12, Some("after")), None);
        assert_eq!(poll_reading(&mut sync, 13, None), None);
        assert_eq!(poll_reading(&mut sync, 14, Some("")), None);
    }

    #[test]
    fn nothing_is_read_or_sent_without_focus_a_visible_control_tab_or_the_toggle() {
        let mut sync = focused_control_tab(7);
        sync.window_focus(WINDOW, false);
        assert!(!sync.wants_local_clipboard());
        assert_eq!(sync.plan(10), ViewerClipboardPoll::Idle);
        // 다른 창이 포커스를 잃은 것은 이 창과 상관없다
        sync.window_focus(WINDOW, true);
        sync.window_focus("remote-viewer-2", false);
        assert!(sync.wants_local_clipboard());
        // 숨은 탭
        sync.tab_view(7, WINDOW, false, true);
        assert!(!sync.wants_local_clipboard());
        // 토글 끔
        sync.tab_view(7, WINDOW, true, false);
        assert!(!sync.wants_local_clipboard());
        // 보기 전용(제어 접속이 없다)
        let mut view_only = ViewerClipboardSync::new();
        view_only.window_focus(WINDOW, true);
        view_only.tab_view(3, WINDOW, true, true);
        assert!(!view_only.wants_local_clipboard());
        assert!(!view_only.has_control_connection());
        assert!(!view_only.host_text(3, 1, "host".into()));
    }

    #[test]
    fn the_polled_window_focus_counts_even_when_the_focus_event_says_otherwise() {
        // Windows: 창을 set_focus 로 올렸지만 웹뷰가 포커스를 받지 않았다 — 훅은 "포커스 없음", 창 수준 포커스는 이 창
        let mut sync = focused_control_tab(7);
        sync.window_focus(WINDOW, false);
        assert!(!sync.wants_local_clipboard());
        sync.window_focus_polled(Some(WINDOW.into()));
        assert!(sync.wants_local_clipboard());
        assert_eq!(poll_reading(&mut sync, 10, Some("typed after set_focus")), to_host(7, "typed after set_focus"));
        // 다른 앱으로 갔다: 둘 다 아니다
        sync.window_focus_polled(None);
        assert!(!sync.wants_local_clipboard());
        // 폴링이 없다고 하면 이벤트가 메운다(Linux · macOS 의 폴링 사이)
        sync.window_focus(WINDOW, true);
        assert!(sync.wants_local_clipboard());
        // 폴링이 다른 뷰어 창을 가리키면 그쪽이다(훅이 옛 창에 남아 있어도)
        sync.window_focus_polled(Some("remote-viewer-2".into()));
        assert!(!sync.wants_local_clipboard());
    }

    #[test]
    fn focus_regained_sends_what_was_copied_meanwhile() {
        let mut sync = focused_control_tab(7);
        assert_eq!(poll_reading(&mut sync, 10, Some("first")), to_host(7, "first"));
        sync.window_focus(WINDOW, false);
        // 다른 앱에서 복사한 동안에는 읽지 않는다(판조차 보지 않는다)
        assert!(!sync.wants_local_clipboard());
        sync.window_focus(WINDOW, true);
        assert_eq!(poll_reading(&mut sync, 15, Some("copied elsewhere")), to_host(7, "copied elsewhere"));
    }

    #[test]
    fn host_text_is_applied_once_and_not_sent_back() {
        let mut sync = focused_control_tab(7);
        assert_eq!(poll_reading(&mut sync, 10, Some("local")), to_host(7, "local"));
        assert!(sync.host_text(7, 1, "from host".into()));
        assert_eq!(sync.plan(10), ViewerClipboardPoll::WriteLocal { session_id: 7, text: "from host".into() });
        sync.local_written(7, 11, "from host");
        // 넣은 판에서는 할 일이 없다 — 되돌려 보내지 않는다
        assert_eq!(sync.plan(11), ViewerClipboardPoll::Idle);
        // Linux 처럼 판이 내용이라 다시 읽어도 같은 내용이면 보내지 않는다
        assert_eq!(poll_reading(&mut sync, 12, Some("from host")), None);
        // 이미 로컬에 있는 것과 같은 것이 오면 쓰지 않는다
        assert!(sync.host_text(7, 1, "from host".into()));
        assert_eq!(sync.plan(12), ViewerClipboardPoll::Idle);
    }

    #[test]
    fn host_text_received_without_focus_waits_and_the_later_local_copy_wins() {
        // 호스트 것이 나중: 포커스를 얻을 때 넣는다
        let mut sync = focused_control_tab(7);
        assert_eq!(poll_reading(&mut sync, 10, Some("local")), to_host(7, "local"));
        sync.window_focus(WINDOW, false);
        assert!(sync.host_text(7, 1, "older host".into()));
        assert!(sync.host_text(7, 1, "newest host".into()));
        // 들고 있는 동안에는 판을 본다(받은 뒤 로컬이 바뀌는지 알아야 한다) — 그래도 아무것도 하지 않는다
        assert!(sync.wants_local_clipboard());
        assert_eq!(sync.plan(10), ViewerClipboardPoll::Idle);
        sync.window_focus(WINDOW, true);
        assert_eq!(sync.plan(10), ViewerClipboardPoll::WriteLocal { session_id: 7, text: "newest host".into() });

        // 로컬 것이 나중: 들고 있던 것을 버리고 로컬 것을 보낸다
        let mut sync = focused_control_tab(7);
        assert_eq!(poll_reading(&mut sync, 10, Some("local")), to_host(7, "local"));
        sync.window_focus(WINDOW, false);
        assert!(sync.host_text(7, 1, "from host".into()));
        assert_eq!(sync.plan(10), ViewerClipboardPoll::Idle);
        // 다른 앱에서 복사했다(판이 바뀌었다) — 포커스를 얻는다
        sync.window_focus(WINDOW, true);
        assert_eq!(poll_reading(&mut sync, 11, Some("copied later")), to_host(7, "copied later"));
        assert_eq!(sync.plan(11), ViewerClipboardPoll::Idle);
    }

    #[test]
    fn the_toggle_view_only_and_stale_connections_drop_host_text() {
        let mut sync = focused_control_tab(7);
        sync.tab_view(7, WINDOW, true, false);
        assert!(!sync.host_text(7, 1, "while off".into()));
        // 켜 둔 채 숨은 동안 받은 것도 끄면 버린다
        sync.tab_view(7, WINDOW, false, true);
        assert!(sync.host_text(7, 1, "kept".into()));
        sync.tab_view(7, WINDOW, false, false);
        sync.tab_view(7, WINDOW, true, true);
        assert_eq!(poll_reading(&mut sync, 10, Some("local")), to_host(7, "local"));
        // 끝난 접속의 늦은 것 · 다음 접속이 선 뒤의 옛 접속 끝은 무시한다
        sync.control_connected(7, 2);
        assert!(!sync.host_text(7, 1, "old connection".into()));
        sync.connection_ended(7, 1);
        assert!(sync.has_control_connection());
        sync.connection_ended(7, 2);
        assert!(!sync.has_control_connection());
        assert!(!sync.host_text(7, 2, "after the end".into()));
    }

    #[test]
    fn switching_tabs_hands_the_clipboard_to_the_newly_visible_host() {
        let mut sync = focused_control_tab(7);
        sync.tab_view(8, WINDOW, false, true);
        sync.control_connected(8, 2);
        assert_eq!(poll_reading(&mut sync, 10, Some("shared")), to_host(7, "shared"));
        // 8 이 보이면 7 은 숨은 것으로 친다(7 의 "숨음"이 늦게 와도)
        sync.tab_view(8, WINDOW, true, true);
        assert_eq!(poll_reading(&mut sync, 10, Some("shared")), to_host(8, "shared"));
        // 옮겨 가는 탭은 새 창이 알릴 때까지 대상이 아니다
        sync.tab_moved(8);
        assert!(!sync.wants_local_clipboard());
        sync.forget_tab(8);
        sync.forget_tab(7);
        assert!(!sync.has_control_connection());
    }

    #[test]
    fn a_text_over_the_limit_is_noticed_once_and_not_sent() {
        let mut sync = focused_control_tab(7);
        let big = "a".repeat(gpv_remote_core::wire::CLIPBOARD_TEXT_MAX_BYTES + 1);
        assert_eq!(poll_reading(&mut sync, 10, Some(&big)), Some(ViewerClipboardSend::TooLarge { session_id: 7, bytes: big.len() }));
        // 같은 것을 다시 읽고 알리지 않는다
        assert_eq!(sync.plan(10), ViewerClipboardPoll::Idle);
        assert_eq!(poll_reading(&mut sync, 11, Some(&big)), None);
        assert_eq!(poll_reading(&mut sync, 12, Some("small")), to_host(7, "small"));
    }

    #[test]
    fn the_windows_key_targets_are_every_windows_visible_unpaused_control_tab_whatever_the_focus_or_toggle() {
        let mut sync = focused_control_tab(7);
        assert_eq!(sync.system_keys_targets(), vec![(WINDOW, 7)]);
        // 클립보드 토글은 상관없다
        sync.tab_view(7, WINDOW, true, false);
        assert_eq!(sync.system_keys_targets(), vec![(WINDOW, 7)]);
        sync.tab_paused(7, true);
        assert!(sync.system_keys_targets().is_empty());
        sync.tab_paused(7, false);
        // 포커스가 없어도 대상이다 — 전경 창인지는 훅이 키마다 본다(2026-12-09: 캔버스를 클릭하면 포커스 판정이 꺼졌다)
        sync.window_focus(WINDOW, false);
        sync.window_focus_polled(None);
        assert_eq!(sync.system_keys_targets(), vec![(WINDOW, 7)]);
        // 숨은 탭은 빠진다
        sync.tab_view(7, WINDOW, false, true);
        assert!(sync.system_keys_targets().is_empty());
        sync.tab_view(7, WINDOW, true, true);
        // 다른 탭이 보이면 그 탭이다 — 보기 전용이면 아무것도 아니다
        sync.tab_view(8, WINDOW, true, true);
        assert!(sync.system_keys_targets().is_empty());
        sync.control_connected(8, 2);
        assert_eq!(sync.system_keys_targets(), vec![(WINDOW, 8)]);
        // 창이 둘이면 둘 다 나온다
        sync.tab_view(9, "remote-viewer-2", true, true);
        sync.control_connected(9, 4);
        assert_eq!(sync.system_keys_targets(), vec![(WINDOW, 8), ("remote-viewer-2", 9)]);
        sync.forget_tab(9);
        // 새 접속은 일시정지가 풀린 채 시작한다
        sync.tab_paused(8, true);
        sync.control_connected(8, 3);
        assert_eq!(sync.system_keys_targets(), vec![(WINDOW, 8)]);
        sync.connection_ended(8, 3);
        assert!(sync.system_keys_targets().is_empty());
    }

    #[test]
    fn a_read_that_lost_the_race_to_a_newer_version_is_dropped() {
        let mut sync = focused_control_tab(7);
        assert_eq!(sync.plan(10), ViewerClipboardPoll::ReadLocal);
        assert_eq!(sync.plan(11), ViewerClipboardPoll::ReadLocal);
        assert_eq!(sync.local_text_read(10, Some("stale")), None);
        assert_eq!(sync.local_text_read(11, Some("fresh")), to_host(7, "fresh"));
    }
}
