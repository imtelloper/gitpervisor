//! 채팅 보기의 "무엇을 고쳤나"와 "무엇을 물었나" — 도구 줄의 JSON 을 화면이 그릴 모양으로 줄인다(DOCS/agent-chat-view-design.md §7).
//! 근거는 2026-12-29 실제 기록: Claude Code 2.1.358 `toolUseResult` · Codex 0.180.0 `FileChange`.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::claude_sessions::truncate_chars;

/// 파일 하나에서 보이는 줄 — 넘으면 자르고 `cut` 으로 알린다(전체는 파일을 열어 본다).
const MAX_EDIT_LINES: usize = 300;
const MAX_EDIT_LINE_CHARS: usize = 400;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEditHunk {
    pub old_start: u64,
    pub new_start: u64,
    /// ` ` 그대로 · `-` 뺌 · `+` 넣음 으로 시작한다.
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatFileEdit {
    pub path: String,
    /// 자르기 전의 줄 수.
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<ChatEditHunk>,
    pub cut: bool,
}

fn file_edit(path: &str, hunks: Vec<ChatEditHunk>) -> ChatFileEdit {
    let count = |c: char| hunks.iter().flat_map(|h| &h.lines).filter(|l| l.starts_with(c)).count();
    let (added, removed) = (count('+'), count('-'));
    let mut left = MAX_EDIT_LINES;
    let mut kept = Vec::new();
    let mut cut = false;
    for mut h in hunks {
        if left == 0 {
            cut = true;
            break;
        }
        cut |= h.lines.len() > left;
        h.lines.truncate(left);
        left -= h.lines.len();
        for l in &mut h.lines {
            *l = truncate_chars(l, MAX_EDIT_LINE_CHARS);
        }
        kept.push(h);
    }
    ChatFileEdit { path: path.to_string(), added, removed, hunks: kept, cut }
}

/// 새 파일 · 지운 파일 — 줄 전부가 한 덩어리다.
fn whole_file(content: &str, sign: char) -> Vec<ChatEditHunk> {
    let lines: Vec<String> = content.lines().map(|l| format!("{sign}{l}")).collect();
    if lines.is_empty() {
        return Vec::new();
    }
    vec![ChatEditHunk { old_start: 1, new_start: 1, lines }]
}

/// Claude 결과 줄의 `toolUseResult` — 파일을 고친 도구가 아니면 빈 목록.
pub fn claude_edits(result: &Value) -> Vec<ChatFileEdit> {
    let Some(path) = result["filePath"].as_str() else { return Vec::new() };
    let mut hunks: Vec<ChatEditHunk> = result["structuredPatch"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| ChatEditHunk {
            old_start: h["oldStart"].as_u64().unwrap_or(1),
            new_start: h["newStart"].as_u64().unwrap_or(1),
            lines: h["lines"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
        })
        .collect();
    // 새 파일은 patch 가 비어 있고 본문만 온다.
    if hunks.is_empty() && result["type"] == "create" {
        hunks = whole_file(result["content"].as_str().unwrap_or_default(), '+');
    }
    if hunks.is_empty() {
        return Vec::new();
    }
    vec![file_edit(path, hunks)]
}

/// Codex `FileChange` 의 `changes` — 경로 → `add` · `update`(unified diff) · `delete`.
pub fn codex_edits(changes: &Value) -> Vec<ChatFileEdit> {
    changes
        .as_object()
        .into_iter()
        .flatten()
        .map(|(path, c)| {
            let hunks = match c["type"].as_str() {
                Some("add") => whole_file(c["content"].as_str().unwrap_or_default(), '+'),
                Some("delete") => whole_file(c["content"].as_str().unwrap_or_default(), '-'),
                _ => unified_hunks(c["unified_diff"].as_str().unwrap_or_default()),
            };
            file_edit(c["move_path"].as_str().unwrap_or(path), hunks)
        })
        .collect()
}

fn unified_hunks(diff: &str) -> Vec<ChatEditHunk> {
    let start = |s: Option<&str>| s.and_then(|s| s.get(1..)?.split(',').next()?.parse().ok()).unwrap_or(1);
    let mut hunks: Vec<ChatEditHunk> = Vec::new();
    for line in diff.lines() {
        if let Some(head) = line.strip_prefix("@@ ") {
            let mut parts = head.split(' ');
            hunks.push(ChatEditHunk { old_start: start(parts.next()), new_start: start(parts.next()), lines: Vec::new() });
        } else if let Some(h) = hunks.last_mut() {
            h.lines.push(line.to_string());
        }
    }
    hunks
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatQuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatQuestion {
    pub question: String,
    /// Codex 의 비동기 질문에는 없다(빈 글).
    pub header: String,
    pub multi_select: bool,
    pub options: Vec<ChatQuestionOption>,
    /// 보기마다 미리보기 그림이 딸렸다 — 카드로는 못 보이므로 터미널에서 답하게 한다.
    pub has_preview: bool,
}

/// 사람에게 고르게 하는 도구의 물음. 다른 도구면 빈 목록.
pub fn tool_questions(name: &str, input: &Value) -> Vec<ChatQuestion> {
    if !matches!(name, "AskUserQuestion" | "request_user_input" | "request_user_input_async") {
        return Vec::new();
    }
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| {
            let options = q["options"].as_array().map(Vec::as_slice).unwrap_or_default();
            ChatQuestion {
                question: text(if q["question"].is_string() { &q["question"] } else { &q["title"] }),
                header: text(&q["header"]),
                multi_select: q["multiSelect"] == true,
                options: options
                    .iter()
                    .map(|o| match o {
                        Value::String(s) => ChatQuestionOption { label: s.clone(), description: String::new() },
                        _ => ChatQuestionOption { label: text(&o["label"]), description: text(&o["description"]) },
                    })
                    .collect(),
                has_preview: options.iter().any(|o| o["preview"].is_string()),
            }
        })
        .collect()
}

/// 질문 → 고른 답(여럿이면 쉼표로 이어져 있다). Claude 결과 줄에만 있다.
pub fn claude_answers(result: &Value) -> BTreeMap<String, String> {
    result["answers"].as_object().into_iter().flatten().filter_map(|(q, a)| Some((q.clone(), a.as_str()?.to_string()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_edits_from_claude_results() {
        let r = json!({"filePath":"F:\\r\\a.ts","structuredPatch":[{"oldStart":3,"newStart":4,"lines":[" 앞","-옛","+새","+더"]}]});
        let e = claude_edits(&r);
        assert_eq!((e[0].path.as_str(), e[0].added, e[0].removed, e[0].cut), ("F:\\r\\a.ts", 2, 1, false));
        assert_eq!((e[0].hunks[0].old_start, e[0].hunks[0].new_start), (3, 4));

        let created = claude_edits(&json!({"type":"create","filePath":"n.ts","structuredPatch":[],"content":"하나\n둘\n"}));
        assert_eq!(created[0].hunks[0].lines, ["+하나", "+둘"], "새 파일은 본문 전부가 넣은 줄");
        assert!(claude_edits(&json!({"stdout":"ok"})).is_empty() && claude_edits(&Value::Null).is_empty(), "다른 도구의 결과");
    }

    #[test]
    fn chat_edits_from_codex_changes() {
        let e = codex_edits(&json!({
            "C:\\r\\a.ts": {"type":"update","unified_diff":"@@ -1,2 +1,2 @@\n-const a = 1;\n+const a = 10;\n const b = 2;\n@@ -9 +9,2 @@ fn x\n 끝\n+줄\n","move_path":null},
            "C:\\r\\b.ts": {"type":"add","content":"새\n"},
            "C:\\r\\c.ts": {"type":"delete","content":"옛\n"},
            "C:\\r\\d.ts": {"type":"update","unified_diff":"","move_path":"C:\\r\\e.ts"},
        }));
        let brief: Vec<_> = e.iter().map(|e| (e.path.rsplit('\\').next().unwrap(), e.added, e.removed, e.hunks.len())).collect();
        assert_eq!(brief, [("a.ts", 2, 1, 2), ("b.ts", 1, 0, 1), ("c.ts", 0, 1, 1), ("e.ts", 0, 0, 0)]);
        assert_eq!((e[0].hunks[1].old_start, e[0].hunks[1].new_start), (9, 9));
    }

    #[test]
    fn chat_edits_are_capped_but_counted_in_full() {
        let hunk = |n: usize| json!({"oldStart":1,"newStart":1,"lines": vec!["+줄"; n]});
        let e = claude_edits(&json!({"filePath":"a","structuredPatch":[hunk(200), hunk(200), hunk(200)]}));
        assert_eq!((e[0].added, e[0].cut), (600, true));
        assert_eq!(e[0].hunks.iter().map(|h| h.lines.len()).collect::<Vec<_>>(), [200, 100]);
        let long = claude_edits(&json!({"filePath":"a","structuredPatch":[{"lines":["+".to_string() + &"가".repeat(5000)]}]}));
        assert!(long[0].hunks[0].lines[0].chars().count() <= MAX_EDIT_LINE_CHARS + 1 && !long[0].cut);
    }

    #[test]
    fn chat_questions_from_both_agents() {
        let claude = tool_questions(
            "AskUserQuestion",
            &json!({"questions":[{"question":"색은?","header":"색","multiSelect":true,"options":[{"label":"파랑","description":"차분"},{"label":"빨강","description":"강함","preview":"+--+"}]}]}),
        );
        assert_eq!((claude[0].question.as_str(), claude[0].header.as_str(), claude[0].multi_select, claude[0].has_preview), ("색은?", "색", true, true));
        assert_eq!(claude[0].options[0], ChatQuestionOption { label: "파랑".into(), description: "차분".into() });
        let codex = tool_questions("request_user_input_async", &json!({"questions":[{"title":"크기","options":["작게 — S","크게 — L"]}]}));
        assert_eq!((codex[0].question.as_str(), codex[0].options[1].label.as_str(), codex[0].has_preview), ("크기", "크게 — L", false));
        assert!(tool_questions("Bash", &json!({"questions":[{"question":"?"}]})).is_empty());
        assert_eq!(claude_answers(&json!({"answers":{"색은?":"파랑, 빨강"}}))["색은?"], "파랑, 빨강");
    }
}
