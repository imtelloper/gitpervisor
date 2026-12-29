//! 에이전트 채팅 보기(DOCS/agent-chat-view-design.md) — 터미널에서 도는 Claude Code·Codex 의 대화 기록을 채팅 항목으로 읽는다.
//!
//! 조회 하나뿐이다. 보내기는 프런트가 xterm 입력으로 한다. 어느 파일을 읽을지는 `term_id` 로 여기서 정한다 — 경로를 프런트에서
//! 받지 않는다. 호출과 결과의 짝은 프런트가 짓는다(결과는 보통 다음 조회에 온다) — 여기엔 대화 상태를 두지 않는다.
//!
//! 전사는 수백 MB 다(실측 302MB). 처음에는 끝에서 창 하나만큼, 그 뒤로는 새로 붙은 만큼만 읽는다.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

use crate::agent_chat_edits::{claude_answers, claude_edits, codex_edits, tool_questions, ChatFileEdit, ChatQuestion};
use crate::claude_resume::{claude_reg_status, ClaudeRegStatus, LiveAgent, SessionAgent};
use crate::claude_sessions::{clean_prompt, human_prompt, line_kinds, message_text, parse_rfc3339_ms, truncate_chars, AgentSessionRole};
use crate::codex_sessions::{for_each_line_capped_at, history_message, CodexPick};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_tools;
use crate::state::AppState;

/// 처음 여는 창 — 이만큼에서 사람 말이 `FIRST_PROMPTS` 개가 안 나오면 두 배씩 넓힌다. 실측: 최근 20개가 8~20MB.
const FIRST_WINDOW: u64 = 2 << 20;
const MAX_WINDOW: u64 = 32 << 20;
const FIRST_PROMPTS: usize = 12;
/// 한 번에 이어 읽는 상한 — 앱이 오래 자다 깨면 그 사이 붙은 것이 수백 MB 일 수 있다. 넘으면 처음 여는 것처럼 다시 읽는다.
const MAX_APPEND: u64 = MAX_WINDOW;
/// 이보다 긴 줄(그림 base64·큰 파일)은 모으지 않고 건너뛴다.
const LINE_MAX_BYTES: usize = 8 << 20;
const TOOL_SUMMARY_CHARS: usize = 300;
const TOOL_PREVIEW_CHARS: usize = 2_000;
/// 터미널 → 세션 찾기는 프로세스 표를 훑는다(Windows 16ms). 그동안은 상태 파일만 다시 읽는다.
const RESOLVE_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatCursor {
    pub session_id: String,
    pub offset: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatNoticeKind {
    Compacted,
    Interrupted,
    ApiError,
}

/// 채팅 항목 하나. `id` 는 파일 안에서 바뀌지 않는다(줄 위치 + 줄 안 순서) — 프런트가 겹침을 걸러낸다.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatItem {
    UserPrompt { id: String, text: String, at_ms: Option<i64> },
    AgentReply { id: String, markdown: String, at_ms: Option<i64> },
    ToolCall {
        id: String,
        call_id: String,
        name: String,
        summary: String,
        at_ms: Option<i64>,
        /// 사람에게 묻는 도구일 때만.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        questions: Vec<ChatQuestion>,
    },
    ToolOutcome {
        id: String,
        call_id: String,
        failed: bool,
        preview: String,
        /// 파일을 고친 도구일 때만.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        edits: Vec<ChatFileEdit>,
        /// 질문 → 고른 답.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        answers: BTreeMap<String, String>,
    },
    ChatNotice { id: String, notice: ChatNoticeKind, text: String },
}

/// 에이전트가 사람을 기다리는가. Claude 는 상태 파일이 직접 말한다(실측 2.1.358: 승인·질문·`/model` 메뉴 모두 0.2초 안에
/// `waiting`). Codex 는 그런 파일이 없어 `Unknown` — 프런트가 화면으로 판정한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatAgentState {
    Idle,
    Busy,
    Waiting,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AgentChatRead {
    /// 이 터미널에 에이전트가 없다(끝났거나, 지원하지 않는 종류).
    NoAgent,
    /// 같은 폴더에 Codex 가 여럿이라 어느 대화인지 모른다.
    Ambiguous,
    Page {
        agent: SessionAgent,
        state: ChatAgentState,
        items: Vec<ChatItem>,
        /// 다음 조회의 `after`. 기록 파일이 아직 없으면(첫 말을 하기 전) offset 0.
        cursor: ChatCursor,
        /// 이보다 앞에 더 있다 — 다음 `before`. `after` 로 이어 읽은 답에서는 늘 None(프런트가 들고 있는 값을 유지한다).
        older_from: Option<u64>,
        /// 세션이 바뀌었거나 처음 읽었다 — 프런트는 화면을 비우고 `items` 로 다시 그린다.
        reset: bool,
    },
}

// ── 터미널 → 기록 파일 ───────────────────────────────────────────────────────

#[derive(Clone)]
struct ChatTarget {
    agent: SessionAgent,
    session_id: String,
    /// Codex 는 고를 때 이미 안다. Claude 는 처음 말하기 전까지 파일이 없을 수 있어 필요할 때 찾는다.
    path: Option<PathBuf>,
    /// Claude 프로세스 — 상태 파일 `sessions/<pid>.json` 의 이름이다.
    pid: Option<u32>,
    /// 에이전트가 일하는 폴더.
    cwd: PathBuf,
}

#[derive(Clone)]
enum Resolved {
    None,
    Ambiguous,
    Target(ChatTarget),
}

static RESOLVED: Mutex<Option<(Instant, HashMap<String, Resolved>)>> = Mutex::new(None);

fn resolve_all(state: &AppState) -> HashMap<String, Resolved> {
    let pids = crate::commands::term_shell_pids(state);
    crate::claude_resume::live_agents_with_pid(&pids)
        .into_iter()
        .map(|(term, agent, pid)| {
            let r = match agent {
                LiveAgent::Claude(rec) => {
                    Resolved::Target(ChatTarget { agent: SessionAgent::Claude, session_id: rec.session_id, path: None, pid, cwd: rec.cwd.into() })
                }
                LiveAgent::Codex(CodexPick::Thread(t), _) => {
                    Resolved::Target(ChatTarget { agent: SessionAgent::Codex, session_id: t.id, path: Some(t.rollout), pid: None, cwd: t.cwd.into() })
                }
                // 첫 말을 하기 전이라 기록이 없다 — 빈 대화로 보인다. 말을 하면 다음 회차에 스레드가 잡혀 갈아탄다.
                LiveAgent::Codex(CodexPick::Fresh, start) => {
                    Resolved::Target(ChatTarget { agent: SessionAgent::Codex, session_id: String::new(), path: None, pid: None, cwd: start.cwd.into() })
                }
                LiveAgent::Codex(CodexPick::Unknown, _) => Resolved::Ambiguous,
            };
            (term, r)
        })
        .collect()
}

/// 이 터미널의 대상. 표는 창·칸이 몇이든 5초에 한 번만 새로 훑는다. `fresh` 는 그 캐시를 건너뛴다 — 에이전트가 막 끝났을 때와,
/// 프런트가 글을 보내기 직전(5초 전의 답을 믿으면 이미 셸로 돌아간 터미널에 명령을 치게 된다).
fn resolve(state: &AppState, term_id: &str, fresh: bool) -> Resolved {
    with_resolved(state, fresh, |m| m.get(term_id).cloned()).unwrap_or(Resolved::None)
}

fn with_resolved<T>(state: &AppState, fresh: bool, pick: impl FnOnce(&HashMap<String, Resolved>) -> T) -> T {
    let mut cache = RESOLVED.lock().unwrap_or_else(|e| e.into_inner());
    match &*cache {
        Some((at, map)) if !fresh && at.elapsed() < RESOLVE_EVERY => pick(map),
        _ => {
            let map = resolve_all(state);
            let got = pick(&map);
            *cache = Some((Instant::now(), map));
            got
        }
    }
}

/// 이 터미널의 에이전트가 어디서 무엇을 하는가 — 입력칸의 `/` · `@` 목록과 파일 찾기가 쓴다(agent_chat_assist.rs).
pub(crate) struct ChatPlace {
    pub(crate) agent: SessionAgent,
    pub(crate) session_id: String,
    pub(crate) cwd: PathBuf,
}

pub(crate) fn chat_place(state: &AppState, term_id: &str) -> Option<ChatPlace> {
    let Resolved::Target(t) = resolve(state, term_id, false) else { return None };
    // `/clear` 뒤에는 같은 프로세스의 세션 id 가 다르다.
    let session_id = t.pid.and_then(claude_reg_status).map_or(t.session_id, |r| r.session_id);
    Some(ChatPlace { agent: t.agent, session_id, cwd: t.cwd })
}

/// 채팅으로 볼 수 있는 터미널 — 전환 버튼이 이것으로 뜬다. 없는 터미널에는 에이전트가 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatTermAgent {
    Ready,
    /// 같은 폴더에 Codex 가 여럿이라 어느 대화인지 모른다 — 버튼을 흐리게 두고 이유를 말한다.
    Ambiguous,
}

#[tauri::command(async)]
pub fn agent_chat_terms(state: State<'_, AppState>) -> Result<BTreeMap<String, ChatTermAgent>, IpcError> {
    Ok(with_resolved(state.inner(), false, |m| {
        m.iter()
            .filter_map(|(term, r)| match r {
                Resolved::Target(_) => Some((term.clone(), ChatTermAgent::Ready)),
                Resolved::Ambiguous => Some((term.clone(), ChatTermAgent::Ambiguous)),
                Resolved::None => None,
            })
            .collect()
    }))
}

#[tauri::command(async)]
pub fn agent_chat_read(
    state: State<'_, AppState>,
    term_id: String,
    after: Option<ChatCursor>,
    before: Option<u64>,
    fresh: bool,
) -> Result<AgentChatRead, IpcError> {
    let mut resolved = resolve(state.inner(), &term_id, fresh);
    let mut chat_state = ChatAgentState::Unknown;
    // 상태 파일은 매번 다시 읽는다 — `/clear`·`/resume` 은 같은 프로세스의 sessionId 를 바꾸고, 끝나면 파일이 사라진다.
    if let Resolved::Target(t) = &mut resolved {
        if let Some(pid) = t.pid {
            match claude_reg_status(pid) {
                Some(reg) => {
                    chat_state = state_of(&reg);
                    t.session_id = reg.session_id;
                }
                None => resolved = resolve(state.inner(), &term_id, true),
            }
        }
    }
    let target = match resolved {
        Resolved::None => return Ok(AgentChatRead::NoAgent),
        Resolved::Ambiguous => return Ok(AgentChatRead::Ambiguous),
        Resolved::Target(t) => t,
    };
    let path = match (&target.path, target.agent) {
        (Some(p), _) => Some(p.clone()),
        (None, SessionAgent::Claude) => crate::claude_usage::claude_config_dir()
            .and_then(|r| crate::claude_term_model::transcript_path(&r.join("projects"), &target.session_id)),
        (None, SessionAgent::Codex) => None,
    };
    let Some(path) = path else {
        let reset = after.as_ref().is_none_or(|c| c.session_id != target.session_id);
        let cursor = ChatCursor { session_id: target.session_id, offset: 0 };
        return Ok(AgentChatRead::Page { agent: target.agent, state: chat_state, items: Vec::new(), cursor, older_from: None, reset });
    };
    let read = read_chat(&path, target.agent, &target.session_id, after.as_ref(), before)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_tools::claude_session_read_failed(&path.display().to_string(), &e)))?;
    Ok(AgentChatRead::Page {
        agent: target.agent,
        state: chat_state,
        items: read.items,
        cursor: ChatCursor { session_id: target.session_id, offset: read.next },
        older_from: read.older_from,
        reset: read.reset,
    })
}

fn state_of(reg: &ClaudeRegStatus) -> ChatAgentState {
    match reg.status.as_deref() {
        Some("waiting") => ChatAgentState::Waiting,
        Some("busy") => ChatAgentState::Busy,
        // `shell` = 답은 끝났고 백그라운드 명령만 돈다 — 새 말을 받을 수 있다.
        Some("idle" | "shell") => ChatAgentState::Idle,
        _ => ChatAgentState::Unknown,
    }
}

// ── 기록 파일 → 항목 ─────────────────────────────────────────────────────────

struct ChatPage {
    items: Vec<ChatItem>,
    /// 다음에 이어 읽을 자리 — 마지막으로 **완전한** 줄의 끝.
    next: u64,
    older_from: Option<u64>,
    reset: bool,
}

fn read_chat(path: &Path, agent: SessionAgent, session_id: &str, after: Option<&ChatCursor>, before: Option<u64>) -> std::io::Result<ChatPage> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if let Some(end) = before {
        // 이어 읽기 자리는 건드리지 않는다 — 프런트는 이 답의 cursor 를 쓰지 않는다.
        let (items, from) = read_window_back(&mut file, agent, end.min(len))?;
        return Ok(ChatPage { items, next: end, older_from: (from > 0).then_some(from), reset: false });
    }
    // 같은 세션이고 파일이 줄지 않았으면 붙은 만큼만.
    if let Some(c) = after.filter(|c| c.session_id == session_id && c.offset <= len && len - c.offset <= MAX_APPEND) {
        let (items, next) = read_range(&mut file, agent, c.offset, len)?;
        return Ok(ChatPage { items, next, older_from: None, reset: false });
    }
    let (items, from) = read_window_back(&mut file, agent, len)?;
    let next = last_line_end(&mut file, from, len)?;
    Ok(ChatPage { items, next, older_from: (from > 0).then_some(from), reset: true })
}

/// `end` 에서 거꾸로 — 사람 말이 `FIRST_PROMPTS` 개 나올 때까지 창을 두 배씩 넓힌다. 돌려주는 위치는 읽기 시작한 줄의 머리다.
fn read_window_back(file: &mut std::fs::File, agent: SessionAgent, end: u64) -> std::io::Result<(Vec<ChatItem>, u64)> {
    let mut window = FIRST_WINDOW;
    loop {
        let mut from = match end.saturating_sub(window) {
            0 => 0,
            at => next_line_start(file, at, end)?,
        };
        if from >= end && window >= MAX_WINDOW {
            // 줄 하나가 가장 큰 창보다 길다 — 그 줄의 머리로 물러나야 다음 회차가 앞으로 나아간다(그 줄 자체는 상한에 걸려 빠진다).
            from = last_line_end(file, 0, end - 1)?;
        }
        let (items, _) = read_range(file, agent, from, end)?;
        let prompts = items.iter().filter(|i| matches!(i, ChatItem::UserPrompt { .. })).count();
        if prompts >= FIRST_PROMPTS || from == 0 || window >= MAX_WINDOW {
            return Ok((items, from));
        }
        window *= 2;
    }
}

/// `at` 이 줄 한가운데면 다음 줄의 머리. `end` 까지 줄바꿈이 없으면(줄 하나가 창보다 크다) `end`.
fn next_line_start(file: &mut std::fs::File, at: u64, end: u64) -> std::io::Result<u64> {
    let mut pos = at - 1; // 바로 앞이 줄바꿈이면 `at` 이 곧 줄머리다
    file.seek(SeekFrom::Start(pos))?;
    let mut buf = [0u8; 64 * 1024];
    while pos < end {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if let Some(i) = memchr::memchr(b'\n', &buf[..n]) {
            return Ok((pos + i as u64 + 1).min(end));
        }
        pos += n as u64;
    }
    Ok(end)
}

/// `from..end` 에서 마지막 줄바꿈 바로 뒤 — 쓰는 중인 마지막 줄은 다음에 읽는다.
fn last_line_end(file: &mut std::fs::File, from: u64, end: u64) -> std::io::Result<u64> {
    let mut hi = end;
    let mut buf = vec![0u8; 64 * 1024];
    while hi > from {
        let lo = hi.saturating_sub(buf.len() as u64).max(from);
        let part = &mut buf[..(hi - lo) as usize];
        file.seek(SeekFrom::Start(lo))?;
        file.read_exact(part)?;
        if let Some(i) = memchr::memrchr(b'\n', part) {
            return Ok(lo + i as u64 + 1);
        }
        hi = lo;
    }
    Ok(from)
}

/// `from`(줄머리)부터 `end` 까지의 완전한 줄을 항목으로. 둘째 값은 마지막 완전한 줄의 끝.
fn read_range(file: &mut std::fs::File, agent: SessionAgent, from: u64, end: u64) -> std::io::Result<(Vec<ChatItem>, u64)> {
    if from >= end {
        return Ok((Vec::new(), from));
    }
    file.seek(SeekFrom::Start(from))?;
    let mut items = Vec::new();
    for_each_line_capped_at(file.by_ref().take(end - from), LINE_MAX_BYTES, |at, line, complete| {
        if let (Some(line), true) = (line, complete) {
            match agent {
                SessionAgent::Claude => claude_chat_line(from + at, line, &mut items),
                SessionAgent::Codex => codex_chat_line(from + at, line, &mut items),
            }
        }
        true
    })?;
    let next = last_line_end(file, from, end)?;
    Ok((items, next))
}

fn at_ms(v: &Value) -> Option<i64> {
    v["timestamp"].as_str().and_then(parse_rfc3339_ms)
}

/// 도구가 무엇을 하는지 한 줄 — 앞에서부터 처음 있는 문자열 값. 순서가 곧 우선순위다(Bash 는 설명보다 명령).
const SUMMARY_KEYS: &[&str] =
    &["command", "file_path", "notebook_path", "path", "pattern", "query", "url", "description", "summary", "skill", "message", "prompt", "task_id", "cell_id"];

fn tool_summary(input: &Value) -> String {
    let pick = match input {
        Value::String(s) => Some(s.as_str()),
        // 질문은 물음 자체가 가장 쓸모 있다.
        _ => input
            .pointer("/questions/0/question")
            .or_else(|| input.pointer("/questions/0/title"))
            .and_then(Value::as_str)
            .or_else(|| SUMMARY_KEYS.iter().find_map(|k| input[*k].as_str().filter(|s| !s.trim().is_empty()))),
    };
    truncate_chars(&crate::claude_sessions::collapse_ws(pick.unwrap_or_default()), TOOL_SUMMARY_CHARS)
}

/// 도구 결과의 글 — 문자열이거나 `[{type, text}]`. 그림은 빠진다.
fn outcome_text(content: &Value) -> String {
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    truncate_chars(text.trim(), TOOL_PREVIEW_CHARS)
}

/// 사용자가 멈춘 자리에 Claude Code 가 넣는 글(`[Request interrupted by user]`·`… for tool use]`).
const INTERRUPTED_PREFIX: &str = "[Request interrupted by user";

fn claude_chat_line(offset: u64, line: &[u8], out: &mut Vec<ChatItem>) {
    let k = line_kinds(line);
    // 작업 중에 보낸 말은 user 줄이 아니라 첨부로 남는다(실측 2.1.358: `queued_command`, `origin.kind` = human).
    let queued = !k.user && !k.assistant && memmem::find(line, br#""type":"queued_command""#).is_some();
    let compacted = memmem::find(line, br#""subtype":"compact_boundary""#).is_some();
    if !(k.user || k.assistant || queued || compacted) {
        return;
    }
    // 못 읽는 줄(깨진 줄)은 건너뛴다 — 기록 형식은 공개 규격이 아니다.
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
    if v["isSidechain"] == true {
        return;
    }
    let at = at_ms(&v);
    let id = |n: usize| format!("{offset}:{n}");
    if compacted && v["type"] == "system" {
        return out.push(ChatItem::ChatNotice { id: id(0), notice: ChatNoticeKind::Compacted, text: String::new() });
    }
    if queued && v["type"] == "attachment" {
        let a = &v["attachment"];
        let human = a["type"] == "queued_command" && a["origin"]["kind"] == "human" && a["isMeta"] != true;
        if let Some(text) = human.then(|| outcome_text_full(&a["prompt"])).and_then(|t| clean_prompt(&t)) {
            out.push(ChatItem::UserPrompt { id: id(0), text, at_ms: at });
        }
        return;
    }
    let blocks = v.pointer("/message/content").and_then(Value::as_array);
    if v["type"] == "assistant" {
        if v["isApiErrorMessage"] == true {
            let text = message_text(&v).unwrap_or_default();
            return out.push(ChatItem::ChatNotice { id: id(0), notice: ChatNoticeKind::ApiError, text: truncate_chars(&text, TOOL_PREVIEW_CHARS) });
        }
        for (n, b) in blocks.into_iter().flatten().enumerate() {
            match b["type"].as_str() {
                Some("text") => {
                    let markdown = b["text"].as_str().unwrap_or_default().trim();
                    if !markdown.is_empty() {
                        out.push(ChatItem::AgentReply { id: id(n), markdown: markdown.to_string(), at_ms: at });
                    }
                }
                Some("tool_use") => {
                    let name = b["name"].as_str().unwrap_or_default();
                    out.push(ChatItem::ToolCall {
                        id: id(n),
                        call_id: b["id"].as_str().unwrap_or_default().to_string(),
                        name: name.to_string(),
                        summary: tool_summary(&b["input"]),
                        at_ms: at,
                        questions: tool_questions(name, &b["input"]),
                    });
                }
                _ => {}
            }
        }
        return;
    }
    if v["type"] != "user" {
        return;
    }
    let mut interrupted = v["message"]["content"].as_str().is_some_and(|s| s.starts_with(INTERRUPTED_PREFIX));
    for (n, b) in blocks.into_iter().flatten().enumerate() {
        if b["type"] == "tool_result" {
            out.push(ChatItem::ToolOutcome {
                id: id(n),
                call_id: b["tool_use_id"].as_str().unwrap_or_default().to_string(),
                failed: b["is_error"] == true,
                preview: outcome_text(&b["content"]),
                edits: claude_edits(&v["toolUseResult"]),
                answers: claude_answers(&v["toolUseResult"]),
            });
        }
        interrupted |= b["text"].as_str().is_some_and(|s| s.starts_with(INTERRUPTED_PREFIX));
    }
    if interrupted {
        out.push(ChatItem::ChatNotice { id: id(usize::MAX), notice: ChatNoticeKind::Interrupted, text: String::new() });
    } else if let Some(p) = human_prompt(&v) {
        out.push(ChatItem::UserPrompt { id: id(0), text: p.text, at_ms: p.at_ms });
    }
}

/// 대기열 말의 본문 — 문자열이거나 `[{type:"text", text}]`(그림을 붙인 말).
fn outcome_text_full(prompt: &Value) -> String {
    match prompt {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn codex_chat_line(offset: u64, line: &[u8], out: &mut Vec<ChatItem>) {
    let id = format!("{offset}:0");
    if let Some(m) = history_message(line) {
        return out.push(match m.role {
            AgentSessionRole::User => ChatItem::UserPrompt { id, text: m.text, at_ms: m.at_ms },
            AgentSessionRole::Assistant => ChatItem::AgentReply { id, markdown: m.text, at_ms: m.at_ms },
        });
    }
    let has = |s: &[u8]| memmem::find(line, s).is_some();
    if !(has(b"_call") || has(br#""type":"turn_aborted""#) || has(br#""type":"task_complete""#) || has(br#""type":"compacted""#) || has(br#""type":"FileChange""#)) {
        return;
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
    let p = &v["payload"];
    let call_id = || p["call_id"].as_str().unwrap_or_default().to_string();
    match (v["type"].as_str(), p["type"].as_str()) {
        (Some("response_item"), Some("custom_tool_call" | "function_call")) => {
            // function_call 의 인자는 JSON 문자열이다 — 풀리면 그 안에서 고르고, 아니면 글 그대로.
            let raw = if p["input"].is_string() { &p["input"] } else { &p["arguments"] };
            let input = raw.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()).filter(Value::is_object);
            let name = p["name"].as_str().unwrap_or_default();
            out.push(ChatItem::ToolCall {
                id,
                call_id: call_id(),
                name: name.to_string(),
                summary: tool_summary(input.as_ref().unwrap_or(raw)),
                at_ms: at_ms(&v),
                questions: input.as_ref().map(|i| tool_questions(name, i)).unwrap_or_default(),
            });
        }
        (Some("response_item"), Some("custom_tool_call_output" | "function_call_output")) => {
            // Codex 는 실패를 따로 적지 않는다(출력 글에만 있다) — 지어내지 않고 끝난 것으로만 보인다.
            out.push(ChatItem::ToolOutcome { id, call_id: call_id(), failed: false, preview: outcome_text(&p["output"]), edits: Vec::new(), answers: BTreeMap::new() });
        }
        // 파일을 고친 기록은 부른 줄(`exec` 안의 자바스크립트)과 다른 id 로 따로 온다 — 호출과 결과를 한 번에 낸다.
        (Some("event_msg"), Some("item_completed")) if p["item"]["type"] == "FileChange" => {
            let item = &p["item"];
            let edits = codex_edits(&item["changes"]);
            let call_id = item["id"].as_str().unwrap_or_default().to_string();
            let summary = edits.iter().map(|e| e.path.as_str()).collect::<Vec<_>>().join(", ");
            out.push(ChatItem::ToolCall {
                id,
                call_id: call_id.clone(),
                name: "apply_patch".to_string(),
                summary: truncate_chars(&summary, TOOL_SUMMARY_CHARS),
                at_ms: at_ms(&v),
                questions: Vec::new(),
            });
            out.push(ChatItem::ToolOutcome {
                id: format!("{offset}:1"),
                call_id,
                failed: item["status"] != "completed",
                preview: outcome_text(if item["status"] == "completed" { &item["stdout"] } else { &item["stderr"] }),
                edits,
                answers: BTreeMap::new(),
            });
        }
        (Some("event_msg"), Some("turn_aborted")) => {
            out.push(ChatItem::ChatNotice { id, notice: ChatNoticeKind::Interrupted, text: String::new() });
        }
        // 사용량 한도·접속 실패는 답 줄 없이 여기에만 남는다(실측 0.180.0) — 안 보이면 말을 무시한 것처럼 보인다.
        (Some("event_msg"), Some("task_complete")) => {
            if let Some(text) = p.pointer("/error/message").and_then(Value::as_str) {
                out.push(ChatItem::ChatNotice { id, notice: ChatNoticeKind::ApiError, text: truncate_chars(text, TOOL_PREVIEW_CHARS) });
            }
        }
        (Some("compacted"), _) => out.push(ChatItem::ChatNotice { id, notice: ChatNoticeKind::Compacted, text: String::new() }),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct TempFile(PathBuf);
    impl TempFile {
        fn new(name: &str, lines: &[Value]) -> Self {
            let p = std::env::temp_dir().join(format!("gpv-agent-chat-{name}-{}.jsonl", std::process::id()));
            std::fs::write(&p, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
            Self(p)
        }
        fn append(&self, text: &str) {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(&self.0).unwrap().write_all(text.as_bytes()).unwrap();
        }
    }
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0); // 임시 파일이라 못 지워도 검사에는 영향이 없다
        }
    }

    fn user(text: &str) -> Value {
        json!({"type":"user","timestamp":"2026-12-28T00:00:00.000Z","message":{"role":"user","content":text}})
    }
    fn reply(text: &str) -> Value {
        json!({"type":"assistant","message":{"model":"claude-opus-5-6","content":[{"type":"text","text":text}]}})
    }
    /// 항목을 짧은 글로 — 단언이 읽히게.
    fn brief(items: &[ChatItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                ChatItem::UserPrompt { text, .. } => format!("나:{text}"),
                ChatItem::AgentReply { markdown, .. } => format!("답:{markdown}"),
                ChatItem::ToolCall { name, summary, call_id, .. } => format!("호출:{name}:{summary}:{call_id}"),
                ChatItem::ToolOutcome { call_id, failed, preview, edits, answers, .. } => {
                    let edits: String = edits.iter().map(|e| format!(":{}+{}-{}", e.path, e.added, e.removed)).collect();
                    let answers: String = answers.iter().map(|(q, a)| format!(":{q}={a}")).collect();
                    format!("결과:{call_id}:{failed}:{preview}{edits}{answers}")
                }
                ChatItem::ChatNotice { notice, .. } => format!("알림:{notice:?}"),
            })
            .collect()
    }
    fn first(f: &TempFile, agent: SessionAgent) -> ChatPage {
        read_chat(&f.0, agent, "s1", None, None).unwrap()
    }

    #[test]
    fn agent_chat_reads_claude_lines_people_see() {
        let f = TempFile::new(
            "claude",
            &[
                user("빌드해줘"),
                json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"속생각"},{"type":"text","text":"돌려 보겠습니다"},
                    {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"npm  run\nbuild","description":"빌드"}}]}}),
                json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"실패함"}]}]}}),
                // 작업 중에 보낸 말 — user 줄이 아니라 첨부로 남는다. 앱이 끼운 알림은 같은 꼴이어도 사람 말이 아니다.
                json!({"type":"attachment","attachment":{"type":"queued_command","commandMode":"prompt","origin":{"kind":"human"},"prompt":"테스트도 해줘"}}),
                json!({"type":"attachment","attachment":{"type":"queued_command","commandMode":"task-notification","origin":{"kind":"task-notification"},"prompt":"작업 끝"}}),
                json!({"type":"attachment","attachment":{"type":"queued_command","commandMode":"prompt","isMeta":true,"origin":{"kind":"peer"},"prompt":"다른 세션"}}),
                json!({"type":"user","isMeta":true,"message":{"content":"시스템 안내"}}),
                json!({"type":"user","isCompactSummary":true,"message":{"content":"요약"}}),
                json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"서브에이전트"}]}}),
                json!({"type":"system","subtype":"compact_boundary"}),
                json!({"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}),
                json!({"type":"assistant","isApiErrorMessage":true,"message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error"}]}}),
                json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"q1","name":"AskUserQuestion","input":{"questions":[{"question":"색은?","header":"색","options":[{"label":"파랑"}]}]}}]}}),
                json!({"type":"user","toolUseResult":{"answers":{"색은?":"파랑"}},"message":{"content":[{"type":"tool_result","tool_use_id":"q1","content":"답함"}]}}),
                json!({"type":"user","toolUseResult":{"filePath":"a.ts","structuredPatch":[{"oldStart":1,"newStart":1,"lines":["-옛","+새"]}]},
                    "message":{"content":[{"type":"tool_result","tool_use_id":"e1","content":"고침"}]}}),
            ],
        );
        let p = first(&f, SessionAgent::Claude);
        assert_eq!(
            brief(&p.items),
            [
                "나:빌드해줘",
                "답:돌려 보겠습니다",
                "호출:Bash:npm run build:t1",
                "결과:t1:true:실패함",
                "나:테스트도 해줘",
                "알림:Compacted",
                "알림:Interrupted",
                "알림:ApiError",
                "호출:AskUserQuestion:색은?:q1",
                "결과:q1:false:답함:색은?=파랑",
                "결과:e1:false:고침:a.ts+1-1"
            ]
        );
        assert!(p.reset && p.older_from.is_none());
        assert!(matches!(&p.items[7], ChatItem::ChatNotice { text, .. } if text == "API Error"), "오류 글을 그대로 보인다");
        assert!(matches!(&p.items[8], ChatItem::ToolCall { questions, .. } if questions[0].options[0].label == "파랑"));
        assert!(matches!(&p.items[2], ChatItem::ToolCall { questions, .. } if questions.is_empty()));
    }

    #[test]
    fn agent_chat_reads_codex_lines() {
        let item = |t: &str, content: Value| json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":t,"content":content}}});
        let f = TempFile::new(
            "codex",
            &[
                item("UserMessage", json!([{"type":"local_image","path":"a.png"},{"type":"text","text":"고쳐줘"}])),
                json!({"type":"response_item","payload":{"type":"custom_tool_call","call_id":"c1","name":"exec","input":"const r = 1"}}),
                json!({"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"c1","output":"끝"}}),
                json!({"type":"response_item","payload":{"type":"function_call","call_id":"c2","name":"wait","arguments":"{\"cell_id\":\"1\"}"}}),
                item("AgentMessage", json!([{"type":"Text","text":"고쳤습니다"}])),
                json!({"type":"event_msg","payload":{"type":"task_complete","error":null}}),
                json!({"type":"event_msg","payload":{"type":"task_complete","error":{"message":"You’ve hit your usage limit."}}}),
                json!({"type":"event_msg","payload":{"type":"turn_aborted"}}),
                json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"FileChange","id":"f1","status":"completed","stdout":"됨",
                    "changes":{"a.ts":{"type":"add","content":"하나\n"}}}}}),
                json!({"type":"response_item","payload":{"type":"function_call","call_id":"q1","name":"request_user_input_async",
                    "arguments":"{\"questions\":[{\"title\":\"크기\",\"options\":[\"작게\"]}]}"}}),
            ],
        );
        let items = first(&f, SessionAgent::Codex).items;
        assert_eq!(
            brief(&items),
            [
                "나:고쳐줘", "호출:exec:const r = 1:c1", "결과:c1:false:끝", "호출:wait:1:c2", "답:고쳤습니다", "알림:ApiError", "알림:Interrupted",
                "호출:apply_patch:a.ts:f1", "결과:f1:false:됨:a.ts+1-0", "호출:request_user_input_async:크기:q1"
            ]
        );
        assert!(matches!(items.last(), Some(ChatItem::ToolCall { questions, .. }) if questions[0].question == "크기"));
    }

    #[test]
    fn agent_chat_continues_without_gap_overlap_or_half_lines() {
        let f = TempFile::new("append", &[user("하나"), reply("둘")]);
        let cur = |p: &ChatPage| ChatCursor { session_id: "s1".into(), offset: p.next };
        let read = |c: &ChatCursor| read_chat(&f.0, SessionAgent::Claude, "s1", Some(c), None).unwrap();
        let p = first(&f, SessionAgent::Claude);
        let same = read(&cur(&p));
        assert!(same.items.is_empty() && !same.reset && same.next == p.next, "안 바뀌었으면 빈 답");

        // 쓰는 중인 마지막 줄(줄바꿈 없음)은 넘기지 않고, 다 쓰인 뒤 한 번만 준다.
        let line = reply("셋").to_string();
        let cut = line.char_indices().nth(20).unwrap().0;
        f.append(&line[..cut]);
        let half = read(&cur(&p));
        assert!(half.items.is_empty() && half.next == p.next, "반쪽 줄에서 자리를 옮기지 않는다");
        f.append(&format!("{}\n", &line[cut..]));
        let full = read(&cur(&half));
        assert_eq!(brief(&full.items), ["답:셋"]);
        assert!(read(&cur(&full)).items.is_empty());

        // 다른 세션으로 갈아탔거나(/clear) 파일이 줄었으면 처음부터 다시.
        let other = ChatCursor { session_id: "옛 세션".into(), offset: p.next };
        assert!(read(&other).reset);
        assert!(read(&ChatCursor { session_id: "s1".into(), offset: 1 << 40 }).reset);
    }

    #[test]
    fn agent_chat_opens_from_the_end_and_pages_back_without_gap() {
        // 창(2MB)을 여러 번 넘기는 기록 — 줄마다 0.5MB 짜리 덩치를 붙인다.
        let pad = "x".repeat(500_000);
        let lines: Vec<Value> = (0..40)
            .map(|n| json!({"type":"user","pad":pad,"message":{"content":format!("말 {n}")}}))
            .collect();
        let f = TempFile::new("back", &lines);
        let p = first(&f, SessionAgent::Claude);
        let mut texts = brief(&p.items);
        assert!(texts.len() >= FIRST_PROMPTS && texts.len() < 40, "끝에서 필요한 만큼만: {}", texts.len());
        assert_eq!(texts.last().unwrap(), "나:말 39");
        let mut from = p.older_from;
        let mut rounds = 0;
        while let Some(at) = from {
            let older = read_chat(&f.0, SessionAgent::Claude, "s1", None, Some(at)).unwrap();
            assert!(!older.reset);
            texts.splice(0..0, brief(&older.items));
            from = older.older_from;
            rounds += 1;
            assert!(rounds < 20, "앞으로 나아가지 않는다");
        }
        assert_eq!(texts, (0..40).map(|n| format!("나:말 {n}")).collect::<Vec<_>>(), "빠지거나 겹치지 않는다");
    }

    #[test]
    fn agent_chat_a_line_bigger_than_the_window_does_not_stall_paging() {
        let huge = json!({"type":"user","pad":"y".repeat(9 << 20),"message":{"content":"건너뛰는 줄"}});
        let f = TempFile::new("huge", &[user("앞"), huge, user("뒤")]);
        let p = first(&f, SessionAgent::Claude);
        assert_eq!(brief(&p.items), ["나:앞", "나:뒤"], "상한을 넘는 줄만 빠진다");
        assert!(p.older_from.is_none());
    }

    #[test]
    fn agent_chat_pages_past_a_line_bigger_than_the_largest_window() {
        let f = TempFile::new("giant", &[user("앞")]);
        f.append(&format!("{}\n", json!({"type":"user","pad":"z".repeat(MAX_WINDOW as usize + 1000)})));
        let p = first(&f, SessionAgent::Claude);
        let at = p.older_from.expect("앞에 더 있다");
        assert!(at < p.next, "제자리에 머물지 않는다");
        let older = read_chat(&f.0, SessionAgent::Claude, "s1", None, Some(at)).unwrap();
        assert_eq!(brief(&older.items), ["나:앞"]);
    }

    #[test]
    fn agent_chat_states_follow_the_registry() {
        let s = |v: Option<&str>| state_of(&ClaudeRegStatus { session_id: String::new(), status: v.map(str::to_string) });
        assert_eq!(s(Some("waiting")), ChatAgentState::Waiting);
        assert_eq!(s(Some("busy")), ChatAgentState::Busy);
        assert_eq!(s(Some("shell")), ChatAgentState::Idle);
        assert_eq!(s(Some("새 값")), ChatAgentState::Unknown);
        assert_eq!(s(None), ChatAgentState::Unknown, "옛 버전 — 화면으로 판정한다");
    }

    /// 이 PC 의 가장 큰 기록들로 여는 시간을 잰다 — `cargo test --lib agent_chat_real -- --ignored --nocapture`.
    #[test]
    #[ignore = "실제 ~/.claude 를 읽는다"]
    fn agent_chat_real_transcripts_timing() {
        let root = crate::claude_usage::claude_config_dir().unwrap().join("projects");
        let mut files: Vec<(u64, PathBuf)> = std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .filter_map(|d| std::fs::read_dir(d.path()).ok())
            .flat_map(|d| d.flatten())
            .filter(|f| f.path().extension().is_some_and(|x| x == "jsonl"))
            .filter_map(|f| Some((f.metadata().ok()?.len(), f.path())))
            .collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        for (size, path) in files.iter().take(6) {
            let t = Instant::now();
            let p = read_chat(path, SessionAgent::Claude, "s", None, None).unwrap();
            let first = t.elapsed();
            let prompts = p.items.iter().filter(|i| matches!(i, ChatItem::UserPrompt { .. })).count();
            let t = Instant::now();
            let c = ChatCursor { session_id: "s".into(), offset: p.next };
            assert!(read_chat(path, SessionAgent::Claude, "s", Some(&c), None).unwrap().items.is_empty());
            let window = (p.next - p.older_from.unwrap_or(0)) >> 20;
            println!("{}MB → 처음 {first:?}(끝 {window}MB, 항목 {} · 내 말 {prompts}) · 이어 읽기 {:?}", size >> 20, p.items.len(), t.elapsed());
        }
    }
}
