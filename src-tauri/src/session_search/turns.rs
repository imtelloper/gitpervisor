//! 세션 기록 파일 → 턴(사람 프롬프트 하나부터 다음 사람 프롬프트 직전까지, DOCS/session-search-design.md §3).
//!
//! 턴마다 본문 둘을 만든다: `answer_text`(프롬프트 앞부분 + 마지막 답 앞부분 — 결과 표시·M2 임베딩)와 `keyword_text`(프롬프트 +
//! 모든 답 + 서브에이전트 보고 + 도구 호출 입력 — 키워드 색인). 도구 **결과**는 넣지 않는다 — 파일 내용·빌드 로그가 식별자
//! 검색을 흐린다. 서브에이전트 결과·작업 알림만 예외다(사람이 읽으라고 쓴 보고라서).
//!
//! 세션 파일은 수백 MB 다 — 줄 단위로 흘려 읽고, JSON 파싱 전에 바이트로 줄 종류를 가린다(claude_sessions 의 `line_kinds`).
//! 파일 중간(어느 턴의 프롬프트 줄 시작)부터 읽을 수 있어야 증분 갱신이 마지막 턴만 다시 만든다.

use std::io::Read;

use memchr::memmem;
use serde_json::Value;

use crate::claude_sessions::{assistant_text, human_prompt, line_kinds, message_text, truncate_chars, AgentSessionRole};
use crate::codex_sessions::{for_each_line_capped_at, history_message};

pub(crate) const ANSWER_PROMPT_CHARS: usize = 600;
pub(crate) const ANSWER_REPLY_CHARS: usize = 1_800;
/// 긴 자율 작업 턴("그래 마저 다해봐" 한 번에 몇 시간)의 뒷부분(나중 작업·결론)까지 담는다 — 20KB 일 때 턴의 12.5% 가 상한에
/// 닿아 실제 수정(`try_clone`, 7b43b79)이 잘려 나갔다(M0 실측 최대 152KB). 이 열은 식별자 길만 쓰고 AND 로 거르므로 길어져도
/// 자연어 순위가 묽어지지 않는다.
pub(crate) const KEYWORD_TEXT_MAX_BYTES: usize = 200_000;
const TOOL_INPUT_CHARS: usize = 500;
/// 모으는 한 줄의 상한 — 넘는 줄(그림 base64·큰 파일을 담은 tool_result·Codex compacted)은 메모리에 모으지 않고 건너뛴다.
/// 스크린샷을 붙인 사람 프롬프트 줄이 수 MB 라 넉넉히 둔다.
const TURN_LINE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// 도구 호출 입력 중 키워드 색인에 넣는 키 — 명령·경로·패턴·질의 같은 식별자가 사는 곳. 파일 내용(`content`·`new_string`)은 뺀다.
const TOOL_INPUT_KEYS: &[&str] = &["command", "file_path", "path", "pattern", "query", "url", "description", "prompt", "message"];
/// 결과가 글로 쓴 보고인 도구(서브에이전트). 옛 이름 `Task`, 새 이름 `Agent`.
const SUBAGENT_TOOLS: &[&str] = &["Agent", "Task"];

/// 서브에이전트에게 준 지시(`Agent`/`Task` 의 `prompt`, `SendMessage` 의 `message`)는 자르지 않는다 — 식별자가 500자 뒤에
/// 있었다(§3.2, `the_real_primary_display` 0턴 → 6턴). 턴 상한(`KEYWORD_TEXT_MAX_BYTES`)만 받는다.
fn is_subagent_instruction(tool: &str, key: &str) -> bool {
    (SUBAGENT_TOOLS.contains(&tool) && key == "prompt") || (tool == "SendMessage" && key == "message")
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SessionTurn {
    pub turn_no: u32,
    /// 그 턴의 프롬프트 줄이 시작하는 파일 안 바이트 위치 — 다음 갱신은 마지막 턴의 이 위치부터 다시 읽는다.
    pub start_offset: u64,
    pub ts_ms: Option<i64>,
    pub answer_text: String,
    pub keyword_text: String,
    /// Claude 는 프롬프트 줄의 `cwd`(세션 목록은 첫 프롬프트의 것을 쓴다), Codex 는 None(세션 메타에서 따로 얻는다).
    pub cwd: Option<String>,
}

/// 글자 경계에서 잘라 `KEYWORD_TEXT_MAX_BYTES` 를 넘지 않게 붙인다.
fn push_keyword(buf: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() || buf.len() >= KEYWORD_TEXT_MAX_BYTES {
        return;
    }
    if !buf.is_empty() {
        buf.push('\n');
    }
    let mut end = text.len().min(KEYWORD_TEXT_MAX_BYTES - buf.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    buf.push_str(&text[..end]);
}

struct TurnBuilder {
    turn_no: u32,
    start_offset: u64,
    ts_ms: Option<i64>,
    prompt: String,
    cwd: Option<String>,
    last_reply: Option<String>,
    keyword: String,
    /// 이 턴에서 띄운 서브에이전트 호출 id — 그 tool_result 만 키워드에 넣는다.
    subagent_calls: Vec<String>,
}

impl TurnBuilder {
    fn new(turn_no: u32, start_offset: u64, ts_ms: Option<i64>, prompt: String, cwd: Option<String>) -> Self {
        let mut keyword = String::new();
        push_keyword(&mut keyword, &prompt);
        Self { turn_no, start_offset, ts_ms, prompt, cwd, last_reply: None, keyword, subagent_calls: Vec::new() }
    }

    fn reply(&mut self, text: &str) {
        push_keyword(&mut self.keyword, text);
        self.last_reply = Some(text.to_string());
    }

    fn finish(self) -> SessionTurn {
        let reply = self.last_reply.as_deref().map_or_else(String::new, |r| truncate_chars(r, ANSWER_REPLY_CHARS));
        SessionTurn {
            turn_no: self.turn_no,
            start_offset: self.start_offset,
            ts_ms: self.ts_ms,
            answer_text: format!("{}\n{}", truncate_chars(&self.prompt, ANSWER_PROMPT_CHARS), reply),
            keyword_text: self.keyword,
            cwd: self.cwd,
        }
    }
}

/// 턴 목록을 모은다. `start` 는 새 턴을 연다(앞 턴을 닫는다).
struct TurnCollector {
    first_turn_no: u32,
    turns: Vec<SessionTurn>,
    cur: Option<TurnBuilder>,
}

impl TurnCollector {
    fn start(&mut self, offset: u64, ts_ms: Option<i64>, prompt: String, cwd: Option<String>) {
        if let Some(t) = self.cur.take() {
            self.turns.push(t.finish());
        }
        let turn_no = self.first_turn_no + self.turns.len() as u32;
        self.cur = Some(TurnBuilder::new(turn_no, offset, ts_ms, prompt, cwd));
    }

    fn finish(mut self) -> Vec<SessionTurn> {
        self.turns.extend(self.cur.take().map(TurnBuilder::finish));
        self.turns
    }
}

/// `rd` 는 파일의 `start_offset` 위치에 있어야 한다. 줄바꿈으로 끝나지 않은 마지막 줄(쓰는 중)은 건너뛴다.
fn collect_turns(
    rd: impl Read,
    start_offset: u64,
    first_turn_no: u32,
    mut on_line: impl FnMut(&mut TurnCollector, u64, &[u8]),
) -> std::io::Result<Vec<SessionTurn>> {
    let mut c = TurnCollector { first_turn_no, turns: Vec::new(), cur: None };
    for_each_line_capped_at(rd, TURN_LINE_MAX_BYTES, |at, line, complete| {
        if let (Some(line), true) = (line, complete) {
            on_line(&mut c, start_offset + at, line);
        }
        true
    })?;
    Ok(c.finish())
}

// ── Claude Code 전사 ────────────────────────────────────────────────────────

pub(crate) fn claude_turns(rd: impl Read, start_offset: u64, first_turn_no: u32) -> std::io::Result<Vec<SessionTurn>> {
    collect_turns(rd, start_offset, first_turn_no, claude_line)
}

fn claude_line(c: &mut TurnCollector, offset: u64, line: &[u8]) {
    let k = line_kinds(line);
    if k.user && !k.tool_result {
        let note = memmem::find(line, b"<task-notification>").is_some();
        // 잘린 줄·깨진 줄은 읽을 수 없으니 건너뛴다.
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        if let Some(p) = human_prompt(&v) {
            c.start(offset, p.at_ms, p.text, p.cwd);
        } else if let Some(t) = c.cur.as_mut() {
            // 서브에이전트 보고가 tool_result 가 아니라 user 줄(`isMeta`·`turnOrigin:"peer"` — human_prompt 가 거른다)로 오는 경로.
            // 보고 원문만 `origin.handbackReportText` 에 따로 있다(2026-12-14 이 기계 241/241). 머리의 안내문은 넣지 않는다.
            let report = v.pointer("/origin/handbackReportText").and_then(Value::as_str).map(str::to_owned);
            if let Some(text) = report.or_else(|| if note { message_text(&v) } else { None }) {
                push_keyword(&mut t.keyword, &text);
            }
        }
    } else if k.user {
        let Some(t) = c.cur.as_mut() else { return };
        // 서브에이전트 결과가 아닌 tool_result(파일 내용·명령 출력)는 파싱조차 하지 않는다.
        if !t.subagent_calls.iter().any(|id| memmem::find(line, id.as_bytes()).is_some()) {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) else { return };
        for b in blocks {
            let id = b["tool_use_id"].as_str().unwrap_or_default();
            if b["type"] != "tool_result" || !t.subagent_calls.iter().any(|c| c == id) {
                continue;
            }
            match &b["content"] {
                Value::String(s) => push_keyword(&mut t.keyword, s),
                Value::Array(parts) => {
                    for s in parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()) {
                        push_keyword(&mut t.keyword, s);
                    }
                }
                _ => {}
            }
        }
    } else if k.assistant {
        let Some(t) = c.cur.as_mut() else { return };
        // thinking 만 든 줄은 색인할 것이 없다 — 파싱하지 않는다.
        if memmem::find(line, br#""type":"text""#).is_none() && memmem::find(line, br#""type":"tool_use""#).is_none() {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
        if v["isSidechain"] == true {
            return;
        }
        if let Some((_, text)) = assistant_text(&v) {
            t.reply(&text);
        }
        let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) else { return };
        for b in blocks.iter().filter(|b| b["type"] == "tool_use") {
            let name = b["name"].as_str().unwrap_or_default();
            for key in TOOL_INPUT_KEYS {
                if let Some(s) = b["input"][key].as_str() {
                    if is_subagent_instruction(name, key) {
                        push_keyword(&mut t.keyword, s);
                    } else {
                        push_keyword(&mut t.keyword, &truncate_chars(s, TOOL_INPUT_CHARS));
                    }
                }
            }
            if let Some(id) = b["id"].as_str() {
                if SUBAGENT_TOOLS.contains(&name) && !id.is_empty() {
                    t.subagent_calls.push(id.to_string());
                }
            }
        }
    }
}

// ── Codex rollout ───────────────────────────────────────────────────────────

pub(crate) fn codex_turns(rd: impl Read, start_offset: u64, first_turn_no: u32) -> std::io::Result<Vec<SessionTurn>> {
    collect_turns(rd, start_offset, first_turn_no, codex_line)
}

fn codex_line(c: &mut TurnCollector, offset: u64, line: &[u8]) {
    if let Some(m) = history_message(line) {
        match m.role {
            AgentSessionRole::User => c.start(offset, m.at_ms, m.text, None),
            AgentSessionRole::Assistant => {
                if let Some(t) = c.cur.as_mut() {
                    t.reply(&m.text);
                }
            }
        }
    } else if let Some(t) = c.cur.as_mut() {
        for s in codex_tool_inputs(line) {
            push_keyword(&mut t.keyword, &truncate_chars(&s, TOOL_INPUT_CHARS));
        }
    }
}

/// `event_msg/item_completed` 의 CommandExecution(`parsed_cmd[].cmd`, 없으면 `command` 배열)·FileChange(`changes` 의 경로) —
/// 2026-12-14 이 기계의 대화형 rollout(codex-cli 0.171) 실측. 출력(`aggregated_output`)·바뀐 내용은 넣지 않는다.
fn codex_tool_inputs(line: &[u8]) -> Vec<String> {
    let command = memmem::find(line, br#""type":"CommandExecution""#).is_some();
    if (!command && memmem::find(line, br#""type":"FileChange""#).is_none()) || memmem::find(line, b"item_completed").is_none() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return Vec::new() };
    let item = &v["payload"]["item"];
    if v["type"] != "event_msg" || v["payload"]["type"] != "item_completed" {
        return Vec::new();
    }
    match item["type"].as_str() {
        Some("CommandExecution") => {
            let parsed: Vec<String> =
                item["parsed_cmd"].as_array().into_iter().flatten().filter_map(|p| p["cmd"].as_str()).map(str::to_owned).collect();
            if !parsed.is_empty() {
                return parsed;
            }
            let argv: Vec<&str> = item["command"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if argv.is_empty() { Vec::new() } else { vec![argv.join(" ")] }
        }
        Some("FileChange") => item["changes"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(content: Value, extra: Value) -> Value {
        let mut v = json!({"isSidechain": false, "type": "user", "message": {"role": "user", "content": content},
            "timestamp": "2026-12-01T00:01:00.000Z", "cwd": "F:\\repo"});
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        v
    }

    fn assistant(blocks: Value) -> Value {
        json!({"isSidechain": false, "type": "assistant", "timestamp": "2026-12-01T00:02:00.000Z",
            "message": {"model": "claude-opus-5-5", "role": "assistant", "content": blocks}})
    }

    fn text(t: &str) -> Value {
        assistant(json!([{"type": "text", "text": t}]))
    }

    fn jsonl(lines: &[Value]) -> String {
        lines.iter().map(|l| format!("{l}\n")).collect()
    }

    fn claude_sample() -> Vec<Value> {
        vec![
            json!({"type": "mode", "mode": "normal"}),
            user(json!("첫 질문 try_clone 은?\n<system-reminder>reminder-noise</system-reminder>"), json!({"turnOrigin": "human"})),
            text("중간 답 middle-reply"),
            assistant(json!([{"type": "tool_use", "id": "tu1", "name": "Bash", "input": {"command": "cargo test --lib zzcmd", "timeout": 5}}])),
            user(json!([{"type": "tool_result", "tool_use_id": "tu1", "content": "plain-tool-output-secret"}]), json!({})),
            assistant(json!([{"type": "tool_use", "id": "ag1", "name": "Agent", "input": {"description": "리뷰", "prompt": "subagent-prompt"}}])),
            user(json!([{"type": "tool_result", "tool_use_id": "ag1", "content": [{"type": "text", "text": "subagent-final-report"}]}]), json!({})),
            user(json!("<task-notification>\n<result>notification-body</result>\n</task-notification>"), json!({"turnOrigin": "task_notification"})),
            // 사이드체인·메타 줄은 턴을 열지 않는다.
            user(json!("sidechain-prompt"), json!({"isSidechain": true})),
            user(json!("meta-prompt"), json!({"isMeta": true})),
            text("마지막 답 final-reply"),
            user(json!("둘째 질문"), json!({"turnOrigin": "human", "timestamp": "2026-12-01T01:00:00.000Z"})),
            text("둘째 답"),
        ]
    }

    #[test]
    fn session_search_claude_turns_split_and_fill_bodies() {
        let body = jsonl(&claude_sample());
        let turns = claude_turns(body.as_bytes(), 0, 0).unwrap();
        assert_eq!(turns.len(), 2, "{turns:#?}");
        let t0 = &turns[0];
        assert_eq!(t0.turn_no, 0);
        assert_eq!(t0.ts_ms, crate::claude_sessions::parse_rfc3339_ms("2026-12-01T00:01:00.000Z"));
        assert_eq!(t0.answer_text, "첫 질문 try_clone 은?\n마지막 답 final-reply", "마지막 답만 answer_text 에");
        assert_eq!(t0.cwd.as_deref(), Some("F:\\repo"), "프롬프트 줄의 cwd");
        for want in ["첫 질문", "middle-reply", "final-reply", "cargo test --lib zzcmd", "subagent-final-report", "subagent-prompt", "리뷰", "notification-body"] {
            assert!(t0.keyword_text.contains(want), "keyword_text 에 {want:?} 없음: {}", t0.keyword_text);
        }
        for absent in ["plain-tool-output-secret", "reminder-noise", "sidechain-prompt", "meta-prompt", "둘째"] {
            assert!(!t0.keyword_text.contains(absent), "keyword_text 에 {absent:?} 가 있으면 안 된다: {}", t0.keyword_text);
        }
        assert!(!t0.answer_text.contains("middle-reply"));
        let second_line = body.find(r#""둘째 질문""#).map(|i| body[..i].rfind('\n').unwrap() + 1).unwrap();
        assert_eq!(turns[1].turn_no, 1);
        assert_eq!(turns[1].start_offset, second_line as u64, "프롬프트 줄의 시작 바이트");
        assert_eq!(turns[1].answer_text, "둘째 질문\n둘째 답");
        assert_eq!(t0.start_offset, (body.find('\n').unwrap() + 1) as u64, "첫 줄(mode)은 턴 밖, 둘째 줄이 첫 프롬프트");
    }

    #[test]
    fn session_search_claude_turns_resume_from_offset_and_skip_partial_line() {
        let body = jsonl(&claude_sample());
        let all = claude_turns(body.as_bytes(), 0, 0).unwrap();
        let off = all[1].start_offset as usize;
        let again = claude_turns(&body.as_bytes()[off..], off as u64, 1).unwrap();
        assert_eq!(again, all[1..], "턴 시작 위치부터 다시 읽으면 같은 턴");

        // 쓰는 중인 마지막 줄(줄바꿈 없음, 잘림)은 턴을 열지 않는다.
        let partial = format!("{body}{}", &user(json!("셋째 질문"), json!({"turnOrigin": "human"})).to_string()[..40]);
        assert_eq!(claude_turns(partial.as_bytes(), 0, 0).unwrap().len(), 2);
        // 완결된 줄이지만 줄바꿈 전이면 역시 건너뛴다 — 다음 갱신이 그 턴부터 다시 읽는다.
        let unterminated = format!("{body}{}", user(json!("셋째 질문"), json!({"turnOrigin": "human"})));
        assert_eq!(claude_turns(unterminated.as_bytes(), 0, 0).unwrap().len(), 2);
        let complete = format!("{unterminated}\n");
        assert_eq!(claude_turns(complete.as_bytes(), 0, 0).unwrap().len(), 3);
    }

    #[test]
    fn session_search_claude_keyword_text_is_capped_at_char_boundary() {
        let lines = vec![user(json!("시작"), json!({"turnOrigin": "human"})), text(&"가".repeat(70_000)), text("tail-marker")];
        let turns = claude_turns(jsonl(&lines).as_bytes(), 0, 0).unwrap();
        let kw = &turns[0].keyword_text;
        assert!(kw.len() <= KEYWORD_TEXT_MAX_BYTES && kw.len() > KEYWORD_TEXT_MAX_BYTES - 4, "{}", kw.len());
        assert!(kw.starts_with("시작\n가가"));
        assert!(!kw.contains("tail-marker"), "상한을 넘은 뒤의 글은 버린다");
        assert!(turns[0].answer_text.ends_with("tail-marker"), "answer_text 는 상한과 별개로 마지막 답");
        let long_prompt = vec![user(json!("나".repeat(1000)), json!({})), text(&"다".repeat(3000))];
        let t = &claude_turns(jsonl(&long_prompt).as_bytes(), 0, 0).unwrap()[0];
        let (p, r) = t.answer_text.split_once('\n').unwrap();
        assert_eq!((p.chars().count(), r.chars().count()), (ANSWER_PROMPT_CHARS, ANSWER_REPLY_CHARS));
    }

    /// 서브에이전트 hand-back 은 user 줄로 온다 — 턴을 열지 않고, 보고 원문(500자 뒤 식별자 포함)이 그 턴의 keyword_text 에 든다.
    #[test]
    fn session_search_claude_subagent_handback_feeds_the_current_turn() {
        let report = format!("{} zz_handback_ident", "x".repeat(700));
        let lines = vec![
            user(json!("시작"), json!({"turnOrigin": "human"})),
            text("맡겼습니다"),
            user(
                json!(format!("Another Claude session sent a message:\n<agent-message from=\"a1\">\n[Subagent hand-back] 안내문\n  {report}")),
                json!({"isMeta": true, "turnOrigin": "peer", "origin": {"kind": "peer", "handbackReportText": report}}),
            ),
            text("정리했습니다"),
        ];
        let turns = claude_turns(jsonl(&lines).as_bytes(), 0, 0).unwrap();
        assert_eq!(turns.len(), 1, "hand-back 줄은 턴을 열지 않는다");
        assert!(turns[0].keyword_text.contains("zz_handback_ident"));
        assert!(!turns[0].keyword_text.contains("[Subagent hand-back]"), "머리 안내문은 넣지 않는다");
    }

    #[test]
    fn session_search_claude_subagent_instructions_are_not_cut_at_500_chars() {
        let pad = "x".repeat(700);
        let lines = vec![
            user(json!("시작"), json!({"turnOrigin": "human"})),
            assistant(json!([
                {"type": "tool_use", "id": "a1", "name": "Agent", "input": {"prompt": format!("{pad} zz_agent_ident")}},
                {"type": "tool_use", "id": "s1", "name": "SendMessage", "input": {"message": format!("{pad} zz_send_ident")}},
                {"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": format!("{pad} zz_bash_ident")}},
            ])),
        ];
        let kw = &claude_turns(jsonl(&lines).as_bytes(), 0, 0).unwrap()[0].keyword_text;
        assert!(kw.contains("zz_agent_ident") && kw.contains("zz_send_ident"), "서브에이전트 지시는 통째로: {}", kw.len());
        assert!(!kw.contains("zz_bash_ident"), "다른 도구 입력은 500자에서 자른다");
    }

    #[test]
    fn session_search_codex_turns_from_interactive_rollout() {
        let item = |kind: &str, t: &str, ts: &str| {
            let content = if kind == "UserMessage" {
                json!([{"type": "text", "text": t, "text_elements": []}])
            } else {
                json!([{"type": "Text", "text": t}])
            };
            json!({"timestamp": ts, "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": kind, "id": "i", "content": content}}})
        };
        let lines = vec![
            json!({"timestamp": "2026-11-25T08:14:57.225Z", "type": "session_meta", "payload": {"id": "01a20635-598b-7000-8000-000000000001", "originator": "codex-tui", "cwd": "F:\\w"}}),
            json!({"type": "turn_context", "payload": {"model": "gpt-6-sol"}}),
            item("UserMessage", "codex 질문 하나", "2026-11-25T08:15:00.000Z"),
            item("AgentMessage", "codex-commentary", "2026-11-25T08:15:01.000Z"),
            json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "CommandExecution", "command": ["pwsh.exe", "-Command", "git status"],
                "parsed_cmd": [{"type": "unknown", "cmd": "git status --short"}], "aggregated_output": "codex-output-secret"}}}),
            json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "FileChange", "changes": {"F:\\w\\armor.py": {"type": "add", "content": "codex-file-content"}}}}}),
            json!({"type": "response_item", "payload": {"type": "custom_tool_call", "input": "custom-call-input"}}),
            item("AgentMessage", "codex-final", "2026-11-25T08:16:00.000Z"),
            item("UserMessage", "codex 질문 둘", "2026-11-25T08:20:00.000Z"),
        ];
        let turns = codex_turns(jsonl(&lines).as_bytes(), 0, 5).unwrap();
        assert_eq!(turns.iter().map(|t| t.turn_no).collect::<Vec<_>>(), [5, 6]);
        let t = &turns[0];
        assert_eq!(t.answer_text, "codex 질문 하나\ncodex-final");
        assert_eq!(t.ts_ms, crate::claude_sessions::parse_rfc3339_ms("2026-11-25T08:15:00.000Z"));
        for want in ["codex-commentary", "git status --short", "armor.py"] {
            assert!(t.keyword_text.contains(want), "{want:?}: {}", t.keyword_text);
        }
        for absent in ["codex-output-secret", "codex-file-content", "custom-call-input"] {
            assert!(!t.keyword_text.contains(absent), "{absent:?}: {}", t.keyword_text);
        }
        assert_eq!(turns[1].answer_text, "codex 질문 둘\n");
    }
}
