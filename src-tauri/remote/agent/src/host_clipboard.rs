//! 제어 세션 동안의 호스트 클립보드 텍스트 동기화(설계서 §7.7).
//!
//! 세션 하나에 스레드 하나: 뷰어가 보낸 텍스트를 호스트 클립보드에 넣고, `HOST_CLIPBOARD_POLL_MS` 마다 호스트 클립보드를 읽어
//! 바뀌었으면 net 에 보낸다. 주 스레드가 아니라 따로 도는 것은 읽기가 멈출 수 있어서다 — X11 은 선택 영역 주인이 답할 때까지
//! (arboard 는 최대 4초) 기다리고, Windows 는 다른 프로그램이 클립보드를 열어 둔 동안 열리지 않는다. 주 스레드가 거기 묶이면
//! 입력 주입과 세션 종료 정리가 밀린다.
//!
//! 세션이 끝나면(`HostClipboardSync` 를 놓으면) 스레드는 기다리지 않고 스스로 끝난다 — 읽기 도중이면 그 읽기가 끝난 뒤다. X11 에서
//! 도우미가 넣은 내용은 도우미(arboard 의 창)가 선택 영역의 주인이라, 끝날 때 클립보드 매니저가 받아 가지 않으면 사라진다.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use gpv_remote_core::local_frame::AgentToNetMessage;
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::clipboard_text_is_sendable;

use crate::NetFrameWriter;

/// 호스트 클립보드를 보는 간격. 복사한 뒤 뷰어에서 붙여넣기까지 사람이 걸리는 시간보다 짧으면 된다.
pub(crate) const HOST_CLIPBOARD_POLL_MS: u64 = 400;

/// 클립보드 내용의 지문 — 같은 프로세스 안에서만 견준다(같은 키의 `DefaultHasher`).
fn clipboard_text_fingerprint(text: Option<&str>) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    text.filter(|text| !text.is_empty()).map(|text| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    })
}

/// 되돌아오기 방지: 마지막으로 보았거나 넣은 내용. 뷰어가 보낸 것을 넣으면 그것이 다음 읽기에서 "바뀐 것"으로 잡히는데, 그대로 보내면
/// 뷰어로 되돌아가고 뷰어는 그것을 또 넣는다.
#[derive(Debug, Default)]
pub(crate) struct HostClipboardEcho {
    last: Option<u64>,
}

impl HostClipboardEcho {
    /// 읽은 내용 — 보낼 것이면 true. 빈 클립보드 · 텍스트가 아닌 내용은 보내지 않지만 "본 것"으로는 친다(다음에 같은 텍스트를 다시
    /// 복사하면 바뀐 것이다).
    pub(crate) fn observe(&mut self, text: Option<&str>) -> bool {
        let seen = clipboard_text_fingerprint(text);
        let changed = seen != self.last;
        self.last = seen;
        changed && seen.is_some()
    }

    /// 뷰어가 보낸 것을 넣었다.
    pub(crate) fn note_applied(&mut self, text: &str) {
        self.last = clipboard_text_fingerprint(Some(text));
    }
}

/// 한 번 읽은 결과.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HostClipboardRead {
    /// 마지막으로 읽은 뒤 바뀌지 않았다(Windows 의 순번으로 내용을 읽지 않고 안다). 다른 OS 는 매번 내용을 읽어 이 답이 없다.
    #[cfg_attr(not(windows), allow(dead_code))]
    Unchanged,
    /// None = 텍스트가 없다(빈 클립보드 · 이미지 · 파일).
    Content(Option<String>),
}

/// 스레드가 다루는 클립보드. 실제 클립보드는 스레드 안에서 연다(X11 의 arboard 는 연 스레드가 들고 있어야 선택 영역을 내준다).
pub(crate) enum HostClipboardAccess {
    Os,
    #[cfg(feature = "fake-agent")]
    Fake(FakeHostClipboard),
}

enum OpenedHostClipboard {
    Os(OsHostClipboard),
    #[cfg(feature = "fake-agent")]
    Fake(FakeHostClipboard),
}

impl OpenedHostClipboard {
    fn open(access: HostClipboardAccess) -> Result<Self, String> {
        match access {
            HostClipboardAccess::Os => OsHostClipboard::open().map(Self::Os),
            #[cfg(feature = "fake-agent")]
            HostClipboardAccess::Fake(fake) => Ok(Self::Fake(fake)),
        }
    }

    fn read(&mut self) -> Result<HostClipboardRead, String> {
        match self {
            Self::Os(os) => os.read(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => Ok(fake.read()),
        }
    }

    fn write(&mut self, text: &str) -> Result<(), String> {
        match self {
            Self::Os(os) => os.write(text),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                fake.write(text);
                Ok(())
            }
        }
    }
}

/// Windows · X11 · macOS 가 같은 코드다(arboard). Windows 는 `GetClipboardSequenceNumber` 로 "안 바뀜"을 먼저 가려 매번 텍스트를
/// 읽지 않는다 — 다른 OS 에는 그만큼 싼 질의가 arboard 에 없어 매번 읽는다.
struct OsHostClipboard {
    clipboard: arboard::Clipboard,
    /// 마지막으로 내용을 읽었거나 쓴 때의 순번. 0(그 창 스테이션에 권한이 없다)이면 늘 읽는다.
    #[cfg(windows)]
    read_at_sequence: u32,
}

#[cfg(windows)]
fn windows_clipboard_sequence_number() -> u32 {
    // 인자가 없고 실패해도 0 을 돌려줄 뿐인 질의다.
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

impl OsHostClipboard {
    fn open() -> Result<Self, String> {
        let clipboard = arboard::Clipboard::new().map_err(|error| format!("the clipboard could not be opened: {error}"))?;
        Ok(Self {
            clipboard,
            #[cfg(windows)]
            read_at_sequence: 0,
        })
    }

    fn read(&mut self) -> Result<HostClipboardRead, String> {
        #[cfg(windows)]
        let sequence = windows_clipboard_sequence_number();
        #[cfg(windows)]
        if sequence != 0 && sequence == self.read_at_sequence {
            return Ok(HostClipboardRead::Unchanged);
        }
        let content = match self.clipboard.get_text() {
            Ok(text) => Some(text),
            // 텍스트가 없다(빈 클립보드 · 이미지 · 파일) — arboard 는 "형식 없음"과 "비었음"을 한 변형으로 준다.
            Err(arboard::Error::ContentNotAvailable) => None,
            Err(error) => return Err(error.to_string()),
        };
        // 읽은 뒤에만 적는다 — 열리지 않아 못 읽은 변화를 다음 폴링이 놓치지 않게.
        #[cfg(windows)]
        {
            self.read_at_sequence = sequence;
        }
        Ok(HostClipboardRead::Content(content))
    }

    fn write(&mut self, text: &str) -> Result<(), String> {
        self.clipboard.set_text(text).map_err(|error| error.to_string())?;
        #[cfg(windows)]
        {
            self.read_at_sequence = windows_clipboard_sequence_number();
        }
        Ok(())
    }
}

/// 가짜 모드(e2e 용): 실제 클립보드에 손대지 않는다. 받은 텍스트는 가짜 입력 기록에 `{"marker":"clipboardText","text":…}` 한 줄로
/// 적고, `copied_after_start` 가 있으면 세션이 시작된 뒤 호스트에서 그것을 복사한 것처럼 한 번 보인다(호스트 → 뷰어 시험).
#[cfg(feature = "fake-agent")]
pub(crate) struct FakeHostClipboard {
    input_log_path: std::path::PathBuf,
    input_log: std::fs::File,
    content: Option<String>,
    copied_after_start: Option<String>,
}

#[cfg(feature = "fake-agent")]
impl FakeHostClipboard {
    pub(crate) fn open(input_log_path: &std::path::Path, copied_after_start: Option<String>) -> std::io::Result<Self> {
        // 가짜 데스크톱과 같은 파일에 이어 쓴다 — 줄 하나가 write 한 번이라 두 핸들의 줄이 섞이지 않는다.
        let input_log = std::fs::OpenOptions::new().create(true).append(true).open(input_log_path)?;
        Ok(Self { input_log_path: input_log_path.to_path_buf(), input_log, content: None, copied_after_start })
    }

    /// 첫 읽기(세션 시작의 기준)는 지금 내용을 주고, 그 뒤에 "복사"가 일어난다.
    fn read(&mut self) -> HostClipboardRead {
        let now = self.content.clone();
        if let Some(copied) = self.copied_after_start.take() {
            self.content = Some(copied);
        }
        HostClipboardRead::Content(now)
    }

    fn write(&mut self, text: &str) {
        use std::io::Write;
        self.content = Some(text.to_string());
        let mut line = serde_json::json!({ "marker": "clipboardText", "text": text }).to_string();
        line.push('\n');
        if let Err(error) = self.input_log.write_all(line.as_bytes()) {
            agent_log!("fake input log {} was not written: {error}", self.input_log_path.display());
        }
    }
}

#[derive(Default)]
struct HostClipboardInbox {
    /// 뷰어가 보낸 것 중 아직 넣지 않은 마지막 것 — 밀린 것은 마지막 것만 의미가 있다(큐가 자라지 않는다).
    to_apply: Option<String>,
    stopped: bool,
}

struct HostClipboardShared {
    inbox: Mutex<HostClipboardInbox>,
    wake: Condvar,
}

impl HostClipboardShared {
    fn inbox(&self) -> std::sync::MutexGuard<'_, HostClipboardInbox> {
        self.inbox.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 제어 세션 하나의 클립보드 스레드. 놓으면 스레드가 끝난다.
pub(crate) struct HostClipboardSync {
    shared: Arc<HostClipboardShared>,
}

impl HostClipboardSync {
    /// 스레드를 띄우지 못하면 None — 그 세션은 클립보드 없이 간다.
    pub(crate) fn start(access: HostClipboardAccess, net: NetFrameWriter) -> Option<Self> {
        let shared = Arc::new(HostClipboardShared { inbox: Mutex::new(HostClipboardInbox::default()), wake: Condvar::new() });
        let thread_shared = Arc::clone(&shared);
        match std::thread::Builder::new().name("gpv-agent-clipboard".into()).spawn(move || sync_host_clipboard(access, &net, &thread_shared)) {
            Ok(_) => Some(Self { shared }),
            Err(error) => {
                agent_log!("the clipboard thread did not start, so this session has no clipboard sync: {error}");
                None
            }
        }
    }

    pub(crate) fn apply(&self, text: String) {
        self.shared.inbox().to_apply = Some(text);
        self.shared.wake.notify_one();
    }
}

impl Drop for HostClipboardSync {
    fn drop(&mut self) {
        self.shared.inbox().stopped = true;
        self.shared.wake.notify_one();
    }
}

/// 읽기 실패는 흔하다(다른 프로그램이 클립보드를 열어 둔 동안) — 다음 폴링이 다시 읽는다. 로그는 연속 실패의 첫 번째만.
#[derive(Default)]
struct HostClipboardFailureLog {
    failing: bool,
}

impl HostClipboardFailureLog {
    fn note(&mut self, result: Result<(), String>, what: &str) {
        match result {
            Ok(()) => self.failing = false,
            Err(error) => {
                if !self.failing {
                    agent_log!("the clipboard could not be {what} (retrying quietly until it works again): {error}");
                }
                self.failing = true;
            }
        }
    }
}

fn sync_host_clipboard(access: HostClipboardAccess, net: &NetFrameWriter, shared: &HostClipboardShared) {
    let mut clipboard = match OpenedHostClipboard::open(access) {
        Ok(clipboard) => clipboard,
        Err(error) => {
            agent_log!("this session has no clipboard sync: {error}");
            return;
        }
    };
    let mut echo = HostClipboardEcho::default();
    let mut read_failures = HostClipboardFailureLog::default();
    let mut write_failures = HostClipboardFailureLog::default();
    // 세션이 시작될 때 있던 것은 변화가 아니다 — 뷰어는 제 클립보드를 먼저 보낸다(§7.7, 둘이 엇갈려 덮지 않게).
    match clipboard.read() {
        Ok(HostClipboardRead::Content(text)) => {
            echo.observe(text.as_deref());
        }
        Ok(HostClipboardRead::Unchanged) => {}
        Err(error) => read_failures.note(Err(error), "read"),
    }
    loop {
        let to_apply = {
            let inbox = shared.inbox();
            let (mut inbox, _) = shared
                .wake
                .wait_timeout_while(inbox, Duration::from_millis(HOST_CLIPBOARD_POLL_MS), |inbox| !inbox.stopped && inbox.to_apply.is_none())
                .unwrap_or_else(|e| e.into_inner());
            if inbox.stopped {
                return;
            }
            inbox.to_apply.take()
        };
        if let Some(text) = to_apply {
            let written = clipboard.write(&text);
            if written.is_ok() {
                echo.note_applied(&text);
            } else {
                // 넣지 못한 것은 다시 시도하지 않는다 — 그 사이 뷰어 쪽이 새것을 보낼 수 있고, 옛것이 그것을 덮으면 안 된다.
                agent_log!("a {}-byte clipboard text from the viewer was not put on the host clipboard", text.len());
            }
            write_failures.note(written, "written");
            continue;
        }
        let text = match clipboard.read() {
            Ok(HostClipboardRead::Unchanged) => continue,
            Ok(HostClipboardRead::Content(text)) => {
                read_failures.note(Ok(()), "read");
                text
            }
            Err(error) => {
                read_failures.note(Err(error), "read");
                continue;
            }
        };
        if !echo.observe(text.as_deref()) {
            continue;
        }
        let Some(text) = text else { continue };
        if !clipboard_text_is_sendable(&text) {
            agent_log!("a {}-byte host clipboard text is over the limit and was not sent", text.len());
            continue;
        }
        // 세션이 그 사이 끝났으면 보내지 않는다 — 끝난 세션의 것이 다음 메시지들 틈에 끼지 않게.
        if shared.inbox().stopped {
            return;
        }
        net.send_message(&AgentToNetMessage::ClipboardText { text: Redacted::new(text) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_applied_or_already_seen_is_not_sent_back() {
        let mut echo = HostClipboardEcho::default();
        // 세션 시작의 기준 — 변화가 아니다(observe 의 답은 버린다)
        echo.observe(Some("before the session"));
        assert!(!echo.observe(Some("before the session")));
        // 호스트에서 새로 복사했다
        assert!(echo.observe(Some("copied on the host")));
        assert!(!echo.observe(Some("copied on the host")));
        // 뷰어가 보낸 것을 넣었다 — 다음 읽기에 그것이 보여도 되돌려 보내지 않는다
        echo.note_applied("from the viewer");
        assert!(!echo.observe(Some("from the viewer")));
        // 빈 클립보드 · 텍스트가 아닌 내용은 보내지 않되, 그 뒤에 같은 텍스트를 다시 복사하면 변화다
        assert!(!echo.observe(None));
        assert!(!echo.observe(Some("")));
        assert!(echo.observe(Some("from the viewer")));
    }

    #[cfg(feature = "fake-agent")]
    #[test]
    fn the_fake_clipboard_shows_its_copy_only_after_the_baseline_read() {
        let input_log = crate::test_support::TempFakeInputLog::new("fake-clipboard");
        let mut fake = FakeHostClipboard::open(&input_log.0, Some("copied later".into())).unwrap();
        assert_eq!(fake.read(), HostClipboardRead::Content(None));
        assert_eq!(fake.read(), HostClipboardRead::Content(Some("copied later".into())));
        fake.write("pasted");
        assert_eq!(fake.read(), HostClipboardRead::Content(Some("pasted".into())));
        assert_eq!(input_log.lines(), [serde_json::json!({ "marker": "clipboardText", "text": "pasted" })]);
    }

    /// 실제 클립보드에 넣고 읽어 본다(Windows · X11 · macOS). **이 PC 의 클립보드를 쓴다** — 평소에는 돌지 않고, 돌린 뒤에는 원래
    /// 텍스트를 되돌린다(텍스트가 아니던 내용은 되돌리지 못한다): `cargo test -p gpv-remote-agent -- --ignored the_real_clipboard`
    #[test]
    #[ignore = "writes the real clipboard of this PC"]
    fn the_real_clipboard_round_trips_text() {
        let mut clipboard = OsHostClipboard::open().unwrap();
        let original = match clipboard.read().expect("the real clipboard is readable") {
            HostClipboardRead::Content(text) => text,
            HostClipboardRead::Unchanged => unreachable!("the first read always reads"),
        };
        let probe = format!("gpv clipboard probe {} 한글 ✓", std::process::id());
        clipboard.write(&probe).unwrap();
        // 쓴 직후의 읽기: Windows 는 제가 쓴 순번이라 읽지 않는다
        let after_write = clipboard.read().expect("the real clipboard is readable");
        let mut fresh = OsHostClipboard::open().unwrap();
        let read_back = fresh.read().expect("the real clipboard is readable");
        if let Some(original) = &original {
            clipboard.write(original).unwrap();
        }
        if cfg!(windows) {
            assert_eq!(after_write, HostClipboardRead::Unchanged);
        }
        assert_eq!(read_back, HostClipboardRead::Content(Some(probe)));
    }
}
