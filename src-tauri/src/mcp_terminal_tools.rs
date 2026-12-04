//! MCP 터미널 도구 — 쓰기 4개(`open_terminal`·`close_terminal`·`send_terminal`·`create_worktree`)와 읽기 1개
//! (`wait_terminals`). 설계: `DOCS/agent-worktree-orchestration-design.md` §4.
//!
//! 쓰기 토글(`mcp_allow_writes`)은 여기서 보지 않는다 — `mcp.rs` 의 `dispatch` 가 정의의 `readOnlyHint` 로 가른다.
//! 여기 있는 것은 터미널 고유 규칙뿐이다: MCP 가 연 터미널 장부, 동시 상한, SSH 를 열 길이 없음(인자 자체가 없다).
//!
//! 터미널은 Rust 가 직접 만들지 않는다 — PTY 만 만들면 화면에 탭이 없는 유령 세션이 된다(§4.3). id 를 먼저 정해 메인
//! 창에 열어 달라고 보내고, `state.terminals` 에 그 id 가 나타나기를 기다린다(응답용 IPC 커맨드를 따로 두지 않는다).

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::commands::TermSnapshot;
use crate::mcp::{project_arg_schema, render_terminal_lines, resolve_one, tool_def};
use crate::state::AppState;

/// MCP 가 연 살아 있는 터미널 상한. 워커가 또 워커를 여는데 호출자를 구분할 수 없어(HTTP) 깊이 대신 총량으로 막는다 —
/// 에이전트 하나가 수백 MB 다(2026-08 OOM 사건, DOCS/process-leak-postmortem.md).
const MAX_MCP_TERMINALS: usize = 6;
/// 붙여넣기 틀을 깨는 거대 입력·실수로 파일 통째 보내기를 막는다(§4.4).
const MAX_SEND_BYTES: usize = 64 * 1024;
/// 글자와 Enter 를 한 덩어리로 보내면 Codex TUI 가 붙여넣기로 취급해 제출하지 않는다(§4.4).
const SUBMIT_DELAY: Duration = Duration::from_millis(150);
/// 한 번에 누를 수 있는 이름 붙은 키 수 — 메뉴 몇 칸 이동이면 충분하다.
const MAX_SEND_KEYS: usize = 32;
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const APPEAR_POLL: Duration = Duration::from_millis(100);
const WAIT_POLL: Duration = Duration::from_secs(1);
/// "일하는 중" 표시를 본 적 없는 터미널(셸 명령·막 뜬 TUI)은 화면이 이만큼 그대로면 한가하다고 본다(§4.5).
const IDLE_STABLE: Duration = Duration::from_secs(3);
const WAIT_DEFAULT_S: u64 = 60;
const WAIT_MAX_S: u64 = 300;
const WAIT_SCREEN_LINES: usize = 30;

/// MCP 가 연 터미널 id 장부 — `send_terminal`·`close_terminal` 은 여기 있는 것에만 동작한다(§4.7 1번: 사용자가 연 세션은
/// 권한 확인을 끈 채일 수 있어, 한 에이전트가 읽은 악성 문서가 그 세션으로 명령을 실행시키는 통로가 된다).
/// 저장하지 않는다 — 앱을 다시 켜면 비워지고, 복원된 터미널에는 더 못 쓴다(의도한 제한).
static MCP_OPENED_TERMINALS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

const AGENTS: &[&str] = &["claude", "codex", "opencode"];

pub(crate) fn mcp_terminal_tool_defs() -> Vec<Value> {
    let agent = json!({
        "type": "string",
        "enum": AGENTS,
        "description": "Start this coding agent in the new terminal. Omit for a plain shell.",
    });
    let term_id = json!({ "type": "string", "description": "Full terminal id (from open_terminal or list_terminals)." });
    vec![
        tool_def(
            "wait_terminals",
            "Block until at least one of the given terminals is idle (its agent finished a turn, or the screen stopped changing) \
or has exited, then return the state (working/idle/exited) of every given terminal and the last 30 screen lines of each one \
that is not working. An idle terminal may be waiting on a permission or trust question — read its screen. \
On timeout every terminal is reported with `timeout: true` — call again to keep waiting.",
            json!({
                "term_ids": { "type": "array", "items": { "type": "string" }, "description": "Full terminal ids." },
                "timeout_s": { "type": "integer", "description": "Default 60, max 300." },
            }),
            &["term_ids"],
            true,
        ),
        tool_def(
            "open_terminal",
            "Open a new terminal tab in a project (shown to the user, without switching their view), optionally starting a \
coding agent in it. Returns the terminal id. At most 6 terminals opened through this server may be alive at once.",
            json!({ "project": project_arg_schema(), "agent": agent.clone() }),
            &["project"],
            false,
        ),
        tool_def(
            "send_terminal",
            "Type text into a terminal opened through this server, then press the named `keys` in order, then Enter \
(unless `submit` is false). Up to 64 KB of text; control characters other than newline and tab are refused — use `keys` \
for arrows, Escape and the like (e.g. to move through a selection menu). Multi-line text is sent as one bracketed paste, \
and refused if the program in the terminal has not enabled bracketed paste (each line would run on its own).",
            json!({
                "term_id": term_id.clone(),
                "text": { "type": "string", "description": "Default empty." },
                "keys": {
                    "type": "array",
                    "items": { "type": "string", "enum": MCP_KEY_NAMES },
                    "description": "Keys pressed one by one after the text, at most 32."
                },
                "submit": { "type": "boolean", "description": "Press Enter at the end. Default true." },
            }),
            &["term_id"],
            false,
        ),
        tool_def(
            "close_terminal",
            "Close a terminal opened through this server (ends its shell and anything running in it).",
            json!({ "term_id": term_id }),
            &["term_id"],
            false,
        ),
        tool_def(
            "create_worktree",
            "Create a git worktree of a project on a new branch `name` (from `base`, default the current HEAD) and register it \
as a new project, optionally opening a terminal with a coding agent in it. Returns the new project id, its path and the \
terminal id.",
            json!({
                "project": project_arg_schema(),
                "name": { "type": "string", "description": "Branch and folder name." },
                "base": { "type": "string", "description": "Branch, tag or commit to start from. Default: HEAD." },
                "agent": agent,
            }),
            &["project", "name"],
            false,
        ),
    ]
}

pub(crate) async fn call_mcp_terminal_tool(
    app: &AppHandle,
    state: &AppState,
    name: &str,
    args: &Value,
) -> Result<String, String> {
    let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
    match name {
        "wait_terminals" => {
            let ids: Vec<String> = args
                .get("term_ids")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let timeout = args.get("timeout_s").and_then(Value::as_u64).unwrap_or(WAIT_DEFAULT_S).clamp(1, WAIT_MAX_S);
            wait_terminals(state, ids, Duration::from_secs(timeout))
        }
        "open_terminal" => {
            let project = resolve_one(state, s("project").as_deref())?;
            let agent = parse_agent(s("agent").as_deref())?;
            let term_id = open_mcp_terminal(app, state, &project.id, agent)?;
            Ok(json!({ "term_id": term_id }).to_string())
        }
        "close_terminal" => {
            let id = s("term_id").ok_or("`term_id` is required")?;
            require_mcp_opened(&id)?;
            log::info!("[mcp] close_terminal {id}"); // i18n-ok: 로그
            app.emit_to("main", "mcp://close-terminal", json!({ "paneId": id })).map_err(|e| e.to_string())?;
            if !wait_until(CLOSE_TIMEOUT, || !terminal_alive(state, &id)) {
                return Err(format!(
                    "terminal `{id}` did not close within 5 s — its tab may have been moved to a separate window"
                ));
            }
            MCP_OPENED_TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            Ok(format!("closed {id}"))
        }
        "send_terminal" => {
            let id = s("term_id").ok_or("`term_id` is required")?;
            let text = s("text").unwrap_or_default();
            let key_names: Vec<String> = match args.get("keys") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|k| k.as_str().map(str::to_string).ok_or("`keys` must be an array of key names"))
                    .collect::<Result<_, _>>()?,
                Some(_) => return Err("`keys` must be an array of key names".into()),
            };
            let submit = args.get("submit").and_then(Value::as_bool).unwrap_or(true);
            require_mcp_opened(&id)?;
            let snap = snapshot_of(state, &id).ok_or_else(|| format!("terminal `{id}` has exited"))?;
            let bytes = mcp_send_payload(&text, snap.bracketed_paste)?;
            let keys = mcp_send_keys(&key_names)?;
            let chars = text.chars().count();
            log::info!("[mcp] send_terminal {id} {chars}자 키 {}개", keys.len()); // i18n-ok: 로그
            // 글자 · 키 · Enter 를 따로 쓴다 — 한 덩어리면 TUI 가 붙여넣기로 받거나 ESC 를 뒤 글자와 묶어 다른 키로 읽는다.
            let mut writes: Vec<&[u8]> = Vec::new();
            if !bytes.is_empty() {
                writes.push(&bytes);
            }
            writes.extend(keys.iter().copied());
            if submit {
                writes.push(b"\r");
            }
            for (i, w) in writes.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(SUBMIT_DELAY);
                }
                crate::commands::term_write_to_session(state, &id, w).map_err(|e| e.to_string())?;
            }
            Ok(format!(
                "sent {chars} characters{}{}",
                if key_names.is_empty() { String::new() } else { format!(", keys {}", key_names.join(" ")) },
                if submit { " and pressed Enter" } else { "" }
            ))
        }
        "create_worktree" => {
            let project = resolve_one(state, s("project").as_deref())?;
            let name = s("name").filter(|n| !n.trim().is_empty()).ok_or("`name` is required")?;
            let agent = parse_agent(s("agent").as_deref())?;
            // 워크트리를 만든 뒤에 상한으로 거절하면 폴더·브랜치만 남는다 — 먼저 본다.
            if agent.is_some() {
                check_terminal_cap(state)?;
            }
            log::info!("[mcp] create_worktree project={} name={name}", project.id); // i18n-ok: 로그
            let created = crate::commands::worktree_create_in(app, state, &project.id, &name, s("base").as_deref())
                .await
                .map_err(|e| e.to_string())?;
            let mut out = json!({ "project_id": created.id, "path": created.path });
            if agent.is_some() {
                match open_mcp_terminal(app, state, &created.id, agent) {
                    Ok(term_id) => out["term_id"] = json!(term_id),
                    // 워크트리는 이미 생겼다 — 실패로 돌려주면 모델이 같은 이름으로 다시 만들려다 막힌다.
                    Err(e) => out["terminal_error"] = json!(e),
                }
            }
            Ok(out.to_string())
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

fn parse_agent(v: Option<&str>) -> Result<Option<&'static str>, String> {
    match v.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(a) => AGENTS
            .iter()
            .find(|k| **k == a)
            .map(|k| Some(*k))
            .ok_or_else(|| format!("unknown agent `{a}` — use claude, codex or opencode, or omit it for a shell")),
    }
}

fn require_mcp_opened(id: &str) -> Result<(), String> {
    if MCP_OPENED_TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).contains(id) {
        Ok(())
    } else {
        Err(format!(
            "`{id}` was not opened by this server — only terminals opened through this server (open_terminal, create_worktree) \
can be written to or closed"
        ))
    }
}

fn live_terminal_ids(state: &AppState) -> HashSet<String> {
    state.terminals.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect()
}

fn terminal_alive(state: &AppState, id: &str) -> bool {
    state.terminals.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
}

fn mcp_terminal_cap_reached(ledger: &HashSet<String>, alive: &HashSet<String>) -> bool {
    ledger.intersection(alive).count() >= MAX_MCP_TERMINALS
}

// ponytail: 확인과 열기 사이에 락이 없다 — 동시에 여는 요청 수(연결 상한 8)만큼 넘칠 수 있다. 넘치면 예약 카운터로.
fn check_terminal_cap(state: &AppState) -> Result<(), String> {
    let alive = live_terminal_ids(state);
    let ledger = MCP_OPENED_TERMINALS.lock().unwrap_or_else(|e| e.into_inner());
    if mcp_terminal_cap_reached(&ledger, &alive) {
        return Err(format!(
            "{MAX_MCP_TERMINALS} terminals opened through this server are still running — close_terminal one first"
        ));
    }
    Ok(())
}

fn open_mcp_terminal(app: &AppHandle, state: &AppState, project_id: &str, agent: Option<&str>) -> Result<String, String> {
    check_terminal_cap(state)?;
    let pane_id = uuid::Uuid::new_v4().to_string();
    // 보내기 전에 장부에 넣는다 — 10초를 넘겨 늦게 뜬 터미널(OpenCode 첫 다운로드 등)도 MCP 가 연 것이라 다룰 수 있어야 한다.
    MCP_OPENED_TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).insert(pane_id.clone());
    log::info!("[mcp] open_terminal {pane_id} project={project_id} agent={}", agent.unwrap_or("-")); // i18n-ok: 로그
    let payload = json!({ "projectId": project_id, "paneId": pane_id, "agent": agent });
    app.emit_to("main", "mcp://open-terminal", payload).map_err(|e| e.to_string())?;
    if wait_until(OPEN_TIMEOUT, || terminal_alive(state, &pane_id)) {
        Ok(pane_id)
    } else {
        Err(format!(
            "terminal `{pane_id}` did not start within 10 s — the Gitpervisor main window may be closed, or the user \
cancelled the OpenCode setup"
        ))
    }
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(APPEAR_POLL);
    }
}

fn snapshot_of(state: &AppState, id: &str) -> Option<TermSnapshot> {
    crate::commands::term_snapshots(state).into_iter().find(|t| t.term_id == id)
}

fn replay_screen(t: &TermSnapshot) -> vt100::Parser {
    let mut p = vt100::Parser::new(t.rows.max(2), t.cols.max(2), 0);
    p.process(&t.tail);
    p
}

const MCP_KEY_NAMES: [&str; 8] = ["up", "down", "left", "right", "enter", "escape", "tab", "backspace"];

/// 이름 붙은 키 → 바이트. 고정 목록만 받는다 — 임의 이스케이프를 허용하면 붙여넣기 틀 닫기(§4.4)가 다시 열린다.
/// 필요한 이유: Claude 의 폴더 신뢰 질문은 기본이 "No, exit" 이고 숫자 키로 못 고른다(설계 §7, 2026-12-04 실측).
fn mcp_send_keys(names: &[String]) -> Result<Vec<&'static [u8]>, String> {
    if names.len() > MAX_SEND_KEYS {
        return Err(format!("{} keys — at most {MAX_SEND_KEYS} per call", names.len()));
    }
    names
        .iter()
        .map(|n| match n.as_str() {
            "up" => Ok(&b"\x1b[A"[..]),
            "down" => Ok(&b"\x1b[B"[..]),
            "right" => Ok(&b"\x1b[C"[..]),
            "left" => Ok(&b"\x1b[D"[..]),
            "enter" => Ok(&b"\r"[..]),
            "escape" => Ok(&b"\x1b"[..]),
            "tab" => Ok(&b"\t"[..]),
            "backspace" => Ok(&b"\x7f"[..]),
            other => Err(format!("unknown key `{other}` — one of {}", MCP_KEY_NAMES.join(", "))),
        })
        .collect()
}

/// 실제로 PTY 에 쓸 바이트(Enter 제외). `bracketed_paste_on` = 그 터미널 프로그램이 지금 붙여넣기 모드를 켰는가.
fn mcp_send_payload(text: &str, bracketed_paste_on: bool) -> Result<Vec<u8>, String> {
    if text.len() > MAX_SEND_BYTES {
        return Err(format!("text is {} bytes — the limit is 64 KB", text.len()));
    }
    // 이스케이프 시퀀스로 붙여넣기 틀(ESC[201~)을 닫고 그 뒤를 명령으로 실행시키는 것을 막는다(§4.4).
    if let Some(c) = text.chars().find(|c| c.is_control() && *c != '\n' && *c != '\t') {
        return Err(format!(
            "control character U+{:04X} is not allowed — only newline and tab (use `keys` for arrows or Escape, `submit` for Enter)",
            c as u32
        ));
    }
    if !text.contains('\n') {
        return Ok(text.as_bytes().to_vec());
    }
    if !bracketed_paste_on {
        return Err("multi-line text refused: the program in this terminal has not enabled bracketed paste, so each line \
would run on its own — send one line at a time"
            .into());
    }
    let mut out = Vec::with_capacity(text.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    Ok(out)
}

/// 화면에 에이전트의 "일하는 중" 표시가 있는가. `src/stores/agentActivity.ts` 의 `CLAUDE_WORKING_RE`·`OPENCODE_WORKING_RE` 를
/// 손으로 옮긴 것이다(regex 크레이트를 들이지 않으려고) — 저쪽을 고치면 여기도 고친다(테스트가 리터럴을 대조한다).
/// 프런트처럼 보이는 화면 전체(스크롤백 제외)를 받는다.
pub(crate) fn agent_screen_is_working(screen_text: &str) -> bool {
    let lower = screen_text.to_lowercase();
    // `esc to interrupt` | `esc (?:again to )?interrupt`
    if ["esc to interrupt", "esc interrupt", "esc again to interrupt"].iter().any(|p| lower.contains(p)) {
        return true;
    }
    let chars: Vec<char> = lower.chars().collect();
    (0..chars.len()).any(|i| matches!(chars[i], '↑' | '↓') && token_counter_follows(&chars[i + 1..]))
}

/// 화살표 뒤가 `\s?[\d.,]+\s?[km]?\s?tokens` 인가. 각 조각의 문자 집합이 서로 겹치지 않아 되돌아가기 없이 탐욕으로 같다.
fn token_counter_follows(rest: &[char]) -> bool {
    let mut i = 0;
    let skip_one = |i: &mut usize, ok: fn(char) -> bool| {
        if rest.get(*i).is_some_and(|&c| ok(c)) {
            *i += 1;
        }
    };
    skip_one(&mut i, char::is_whitespace);
    let digits_from = i;
    while rest.get(i).is_some_and(|&c| c.is_ascii_digit() || c == '.' || c == ',') {
        i += 1;
    }
    if i == digits_from {
        return false;
    }
    skip_one(&mut i, char::is_whitespace);
    skip_one(&mut i, |c| c == 'k' || c == 'm');
    skip_one(&mut i, char::is_whitespace);
    rest[i..].starts_with(&['t', 'o', 'k', 'e', 'n', 's'])
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TermWaitState {
    Working,
    Idle,
    Exited,
}

impl TermWaitState {
    fn as_str(self) -> &'static str {
        match self {
            TermWaitState::Working => "working",
            TermWaitState::Idle => "idle",
            TermWaitState::Exited => "exited",
        }
    }
}

/// 터미널 하나를 이번 `wait_terminals` 호출 동안 지켜본 기록.
struct TermWaitTrack {
    seen_working: bool,
    last_text: String,
    unchanged_since: Instant,
}

/// 한 번 본 화면(`None` = 터미널이 사라졌다)으로 상태를 정한다. 시계를 인자로 받아 단위 테스트가 시간을 흉내 낸다.
fn wait_track_step(track: &mut Option<TermWaitTrack>, screen: Option<&str>, now: Instant) -> TermWaitState {
    let Some(text) = screen else { return TermWaitState::Exited };
    let t = track.get_or_insert_with(|| TermWaitTrack {
        seen_working: false,
        last_text: text.to_string(),
        unchanged_since: now,
    });
    if t.last_text != text {
        t.last_text = text.to_string();
        t.unchanged_since = now;
    }
    if agent_screen_is_working(text) {
        t.seen_working = true;
        return TermWaitState::Working;
    }
    if t.seen_working || now.duration_since(t.unchanged_since) >= IDLE_STABLE {
        TermWaitState::Idle
    } else {
        TermWaitState::Working
    }
}

fn wait_terminals(state: &AppState, ids: Vec<String>, timeout: Duration) -> Result<String, String> {
    let mut seen = HashSet::new();
    let ids: Vec<String> =
        ids.into_iter().map(|i| i.trim().to_string()).filter(|i| !i.is_empty() && seen.insert(i.clone())).collect();
    if ids.is_empty() {
        return Err("`term_ids` must list at least one terminal id".into());
    }
    let alive = live_terminal_ids(state);
    if let Some(missing) = ids.iter().find(|i| !alive.contains(*i)) {
        return Err(format!("no terminal `{missing}` — pass full ids from open_terminal or list_terminals"));
    }
    let deadline = Instant::now() + timeout;
    let mut tracks: HashMap<String, Option<TermWaitTrack>> = ids.iter().map(|i| (i.clone(), None)).collect();
    // 사라진 터미널의 마지막 화면도 돌려줘야 한다 — 끝나기 직전 출력이 답이다.
    let mut last_snap: HashMap<String, TermSnapshot> = HashMap::new();
    loop {
        let now = Instant::now();
        let mut snaps: HashMap<String, TermSnapshot> = crate::commands::term_snapshots(state)
            .into_iter()
            .filter(|t| tracks.contains_key(&t.term_id))
            .map(|t| (t.term_id.clone(), t))
            .collect();
        let mut states = Vec::with_capacity(ids.len());
        for id in &ids {
            let screen = snaps.get(id).map(|t| replay_screen(t).screen().contents());
            let track = tracks.get_mut(id).expect("tracks are built from ids");
            states.push(wait_track_step(track, screen.as_deref(), now));
            if let Some(t) = snaps.remove(id) {
                last_snap.insert(id.clone(), t);
            }
        }
        let timed_out = now >= deadline;
        if timed_out || states.iter().any(|s| *s != TermWaitState::Working) {
            let report: Vec<Value> = ids
                .iter()
                .zip(&states)
                .map(|(id, st)| {
                    let mut v = json!({ "term_id": id, "state": st.as_str() });
                    if timed_out {
                        v["timeout"] = json!(true);
                    }
                    if *st != TermWaitState::Working {
                        if let Some(t) = last_snap.get(id) {
                            let lines = render_terminal_lines(&t.tail, t.rows, t.cols);
                            v["screen"] = json!(lines[lines.len().saturating_sub(WAIT_SCREEN_LINES)..].join("\n"));
                        }
                    }
                    v
                })
                .collect();
            return serde_json::to_string_pretty(&report).map_err(|e| e.to_string());
        }
        std::thread::sleep(WAIT_POLL.min(deadline.saturating_duration_since(Instant::now())).max(APPEAR_POLL));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_terminal_ledger_refuses_ids_not_opened_here() {
        let id = "mcp-ledger-test-not-opened";
        let err = require_mcp_opened(id).unwrap_err();
        assert!(err.contains("only terminals opened through this server"), "{err}");
        MCP_OPENED_TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).insert("mcp-ledger-test-opened".into());
        assert!(require_mcp_opened("mcp-ledger-test-opened").is_ok());
        MCP_OPENED_TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).remove("mcp-ledger-test-opened");
    }

    #[test]
    fn mcp_terminal_cap_counts_only_live_terminals_opened_here() {
        let set = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<HashSet<String>>();
        let ledger = set(&["a", "b", "c", "d", "e", "f", "dead"]);
        // 장부에 7개지만 살아 있는 것은 5개 + 사람이 연 것 → 상한 아님.
        assert!(!mcp_terminal_cap_reached(&ledger, &set(&["a", "b", "c", "d", "e", "user1", "user2"])));
        assert!(mcp_terminal_cap_reached(&ledger, &set(&["a", "b", "c", "d", "e", "f"])));
        assert_eq!(MAX_MCP_TERMINALS, 6);
    }

    #[test]
    fn mcp_terminal_parse_agent_allows_only_three() {
        assert_eq!(parse_agent(None), Ok(None));
        assert_eq!(parse_agent(Some(" ")), Ok(None));
        assert_eq!(parse_agent(Some("codex")), Ok(Some("codex")));
        assert!(parse_agent(Some("ssh")).is_err());
        assert!(parse_agent(Some("bash -c rm")).is_err());
    }

    #[test]
    fn mcp_send_payload_frames_and_refuses() {
        assert_eq!(mcp_send_payload("ls -la\t", false).unwrap(), b"ls -la\t");
        assert_eq!(mcp_send_payload("", false).unwrap(), b"");
        // 여러 줄 + 모드 꺼짐 → 줄마다 따로 실행되므로 거절.
        assert!(mcp_send_payload("a\nb", false).unwrap_err().contains("bracketed paste"));
        assert_eq!(mcp_send_payload("a\nb", true).unwrap(), b"\x1b[200~a\nb\x1b[201~");
        // 붙여넣기 틀을 닫는 이스케이프·CR·DEL·C1 은 모드와 무관하게 거절.
        for bad in ["x\x1b[201~rm -rf /", "a\r\nb", "a\x7f", "a\u{9b}201~", "\x03"] {
            assert!(mcp_send_payload(bad, true).is_err(), "{bad:?}");
        }
        let at_limit = "a".repeat(MAX_SEND_BYTES);
        assert!(mcp_send_payload(&at_limit, false).is_ok());
        assert!(mcp_send_payload(&format!("{at_limit}a"), false).is_err());
    }

    #[test]
    fn mcp_send_keys_maps_only_the_fixed_names() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(mcp_send_keys(&names(&["down", "enter"])).unwrap(), [&b"\x1b[B"[..], b"\r"]);
        // 목록의 모든 이름이 실제로 매핑된다(스키마 enum 과 매핑이 어긋나면 여기서 빨개진다).
        assert_eq!(mcp_send_keys(&names(&MCP_KEY_NAMES)).unwrap().len(), MCP_KEY_NAMES.len());
        // 임의 시퀀스 · 대소문자 변형 · 붙여넣기 틀 닫기는 이름으로도 못 들어온다.
        for bad in ["\x1b[201~", "Down", "ctrl+c", ""] {
            assert!(mcp_send_keys(&names(&[bad])).is_err(), "{bad:?}");
        }
        assert!(mcp_send_keys(&vec!["down".to_string(); MAX_SEND_KEYS]).is_ok());
        assert!(mcp_send_keys(&vec!["down".to_string(); MAX_SEND_KEYS + 1]).is_err());
    }

    #[test]
    fn agent_screen_is_working_matches_frontend_examples() {
        let working = [
            "  Thinking… (esc to interrupt)",
            "✻ Perambulating… (19m 42s · ↓ 65.9k tokens)",
            "· 10m14s · ↓ 1.5m tokens",
            "↑ 1,204 tokens",
            "↓12tokens",
            "ESC TO INTERRUPT",
            "> \n  esc interrupt",
            "  esc again to interrupt",
        ];
        for w in working {
            assert!(agent_screen_is_working(w), "{w:?} 를 일하는 중으로 못 봤다");
        }
        let idle = [
            "> \n  ? for shortcuts",
            "PS C:\\repo> cargo build\n   Finished",
            "Total: 65.9k tokens used",
            "↓ k tokens",
            "press esc to stop the AI mid-response",
            "↓ 12 kb tokens",
            "",
        ];
        for i in idle {
            assert!(!agent_screen_is_working(i), "{i:?} 를 일하는 중으로 봤다");
        }
    }

    /// 프런트의 정규식이 바뀌었는데 이 포팅이 그대로면 두 곳이 다른 답을 낸다 — 리터럴을 글자 그대로 대조한다.
    #[test]
    fn agent_screen_is_working_tracks_frontend_regex_literals() {
        const PORTED: &[(&str, &str)] = &[
            ("CLAUDE_WORKING_RE", r"/esc to interrupt|[↑↓]\s?[\d.,]+\s?[km]?\s?tokens/i"),
            ("OPENCODE_WORKING_RE", r"/esc (?:again to )?interrupt/i"),
        ];
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/stores/agentActivity.ts");
        let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{} 읽기 실패: {e}", path.display()));
        for (name, ported) in PORTED {
            let prefix = format!("const {name} = ");
            let line = src
                .lines()
                .find_map(|l| l.trim().strip_prefix(prefix.as_str()))
                .unwrap_or_else(|| panic!("agentActivity.ts 에서 `{prefix}` 를 못 찾았다 — 옮겼으면 이 테스트도 고쳐라"));
            assert_eq!(
                line.trim_end_matches(';'),
                *ported,
                "agentActivity.ts 의 {name} 가 바뀌었다 — Rust agent_screen_is_working 도 고치고 이 리터럴을 맞춰라"
            );
        }
    }

    #[test]
    fn wait_track_state_transitions() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_millis(s);

        // 표시가 있다가 사라짐 → 바로 idle.
        let mut tr = None;
        assert_eq!(wait_track_step(&mut tr, Some("… (esc to interrupt)"), at(0)), TermWaitState::Working);
        assert_eq!(wait_track_step(&mut tr, Some("… (esc to interrupt)"), at(5000)), TermWaitState::Working);
        assert_eq!(wait_track_step(&mut tr, Some("> done"), at(6000)), TermWaitState::Idle);

        // 표시를 본 적 없음 → 3초 그대로여야 idle.
        let mut tr = None;
        assert_eq!(wait_track_step(&mut tr, Some("$ "), at(0)), TermWaitState::Working);
        assert_eq!(wait_track_step(&mut tr, Some("$ "), at(2999)), TermWaitState::Working);
        assert_eq!(wait_track_step(&mut tr, Some("$ "), at(3000)), TermWaitState::Idle);

        // 화면이 계속 바뀜 → working 유지.
        let mut tr = None;
        for (i, ms) in (0..10u64).map(|i| (i, i * 1000)) {
            let screen = format!("building {i}");
            assert_eq!(wait_track_step(&mut tr, Some(&screen), at(ms)), TermWaitState::Working);
        }

        // 터미널이 사라짐 → exited.
        let mut tr = None;
        assert_eq!(wait_track_step(&mut tr, None, at(0)), TermWaitState::Exited);
    }
}
