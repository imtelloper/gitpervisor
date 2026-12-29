//! 세션 하나가 고친 파일(DOCS/code-map-design.md §4.4) — Claude 는 Edit · Write · MultiEdit · NotebookEdit 호출,
//! Codex 는 apply_patch 본문. 셸 명령으로 바꾼 파일은 도구 입력만으로 결정적으로 알 수 없어 빠진다(화면에 적는다).
//!
//! 세션 파일은 수십~수백 MB 이고 한 줄이 수 MB 일 수 있다 — 줄 단위로 흘려 읽고 바이트로 먼저 거른 뒤 그 줄만 JSON 파싱한다
//! (`claude_sessions::line_kinds` · `session_search/turns.rs` 와 같은 방식).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use memchr::memmem;
use serde_json::Value;

use crate::claude_sessions::line_kinds;
use crate::codex_sessions::{for_each_line_capped_at, open_rollout, strip_verbatim};

/// 모으는 한 줄의 상한(turns.rs 와 같은 값). 넘는 줄은 Write 로 거대한 파일을 쓴 호출이거나 그림 · compact 줄이다 —
/// 앞쪽은 놓치지만 메모리를 파일 크기만큼 잡지 않는다.
const SESSION_LINE_MAX_BYTES: usize = 32 * 1024 * 1024;
const CLAUDE_EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];
const CLAUDE_EDIT_NEEDLES: &[&[u8]] = &[br#""name":"Edit""#, br#""name":"Write""#, br#""name":"MultiEdit""#, br#""name":"NotebookEdit""#];
const CODEX_PATCH_MARKERS: &[&str] = &["*** Add File:", "*** Update File:", "*** Delete File:", "*** Move to:"];

/// 절대경로(세션에 적힌 그대로) → 고친 횟수. 부모 전사와 **`<세션 id>/subagents/agent-*.jsonl` 전부**를 읽는다 —
/// 서브에이전트의 편집은 부모 파일에 없다(§2 관찰 5 — 표본 세션은 부모 24개 · 서브에이전트만 고친 것 130개).
pub(crate) fn claude_session_edits(transcript: &Path) -> std::io::Result<BTreeMap<String, u32>> {
    let mut edits = BTreeMap::new();
    // 같은 tool_use 가 다른 줄 종류(api-request-blob 등)에 되풀이되므로 id 로 한 번만 센다.
    let mut seen_ids = HashSet::new();
    claude_edits_in(transcript, &mut seen_ids, &mut edits)?;
    let subagents = transcript.with_extension("").join("subagents");
    let rd = match std::fs::read_dir(&subagents) {
        Ok(rd) => rd,
        // 서브에이전트를 안 띄운 세션은 폴더가 없다.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(edits),
        Err(e) => return Err(e),
    };
    let mut files: Vec<_> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("agent-") && n.ends_with(".jsonl")))
        .collect();
    files.sort();
    for f in files {
        claude_edits_in(&f, &mut seen_ids, &mut edits)?;
    }
    Ok(edits)
}

fn claude_edits_in(file: &Path, seen_ids: &mut HashSet<String>, edits: &mut BTreeMap<String, u32>) -> std::io::Result<()> {
    for_each_line_capped_at(std::fs::File::open(file)?, SESSION_LINE_MAX_BYTES, |_, line, _| {
        if let Some(line) = line {
            claude_edit_line(line, seen_ids, edits);
        }
        true
    })
}

fn claude_edit_line(line: &[u8], seen_ids: &mut HashSet<String>, edits: &mut BTreeMap<String, u32>) {
    if !line_kinds(line).assistant
        || memmem::find(line, br#""type":"tool_use""#).is_none()
        || !CLAUDE_EDIT_NEEDLES.iter().any(|n| memmem::find(line, n).is_some())
    {
        return;
    }
    // 쓰는 중인 마지막 줄은 잘려 있을 수 있다 — 못 읽는 줄은 건너뛴다.
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return };
    // 도구 정의 · 요청 사본(api-request-blob)에도 같은 블록이 실린다 — 실제 호출은 assistant 줄뿐이다.
    if v["type"] != "assistant" {
        return;
    }
    let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) else { return };
    for b in blocks {
        if b["type"] != "tool_use" || !b["name"].as_str().is_some_and(|n| CLAUDE_EDIT_TOOLS.contains(&n)) {
            continue;
        }
        if let Some(id) = b["id"].as_str().filter(|id| !id.is_empty()) {
            if !seen_ids.insert(id.to_string()) {
                continue;
            }
        }
        let path = b["input"]["file_path"].as_str().or_else(|| b["input"]["notebook_path"].as_str());
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            *edits.entry(path.to_string()).or_default() += 1;
        }
    }
}

/// apply_patch 의 경로는 세션 cwd 기준 상대경로로 오는 일이 많다(실측: `*** Update File: tools/x.py`) — `cwd` 로 붙인다.
pub(crate) fn codex_session_edits(rollout: &Path, cwd: Option<&str>) -> std::io::Result<BTreeMap<String, u32>> {
    let mut edits = BTreeMap::new();
    for_each_line_capped_at(open_rollout(rollout, 0)?, SESSION_LINE_MAX_BYTES, |_, line, _| {
        if let Some(line) = line {
            for p in codex_patch_paths(line) {
                let abs = match cwd {
                    Some(cwd) if !looks_absolute(&p) => format!("{}/{p}", cwd.trim_end_matches(['/', '\\'])),
                    _ => p,
                };
                *edits.entry(abs).or_default() += 1;
            }
        }
        true
    })?;
    Ok(edits)
}

/// 도구 호출(response_item 의 custom_tool_call · function_call)만 본다 — 같은 패치가 이벤트 줄(FileChange)에도 다시 실려
/// 거기까지 세면 두 번이 된다. 2026-12-14 이 기계 rollout 실측: apply_patch 는 `exec` 도구의 입력(JS) 안에 들어 있다.
/// 옛 판의 `function_call` 은 `arguments` 가 JSON 문자열이라 한 번 더 풀어 문자열 값을 모두 본다.
fn codex_patch_paths(line: &[u8]) -> Vec<String> {
    if memmem::find(line, b"*** Begin Patch").is_none() || memmem::find(line, br#""type":"response_item""#).is_none() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return Vec::new() };
    let p = &v["payload"];
    if v["type"] != "response_item" || !matches!(p["type"].as_str(), Some("custom_tool_call" | "function_call")) {
        return Vec::new();
    }
    let mut texts = Vec::new();
    for key in ["input", "arguments"] {
        let Some(s) = p[key].as_str() else { continue };
        match serde_json::from_str::<Value>(s) {
            Ok(inner) => collect_strings(&inner, &mut texts),
            Err(_) => texts.push(s.to_string()),
        }
    }
    let mut paths = Vec::new();
    for text in texts.iter().filter(|t| t.contains("*** Begin Patch")) {
        for l in text.lines() {
            let l = l.trim_start();
            if let Some(rest) = CODEX_PATCH_MARKERS.iter().find_map(|m| l.strip_prefix(m)) {
                let path = rest.trim();
                if !path.is_empty() {
                    paths.push(path.to_string());
                }
            }
        }
    }
    paths
}

fn collect_strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => items.iter().for_each(|i| collect_strings(i, out)),
        Value::Object(m) => m.values().for_each(|i| collect_strings(i, out)),
        _ => {}
    }
}

/// 이 기계의 OS 와 무관하게 판정한다 — 세션은 다른 OS 에서 만든 것일 수도 있고 테스트가 세 OS 에서 같게 돈다.
fn looks_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/') || p.starts_with('\\') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

fn normalize_path_for_match(p: &str) -> String {
    strip_verbatim(p).replace('\\', "/").trim_end_matches('/').to_string()
}

/// 저장소 루트 · 살아 있는 워크트리 루트를 벗긴 상대경로. 어느 루트에도 안 맞으면 None(저장소 밖). 긴 루트부터 본다 —
/// 워크트리가 저장소 안(`.claude/worktrees/x`)에 있을 수 있다. 대소문자는 ASCII 만 접는다(드라이브 문자 · 폴더 이름).
fn repo_relative_path(path: &str, roots: &[String], ignore_case: bool) -> Option<String> {
    let path = normalize_path_for_match(path);
    let mut roots: Vec<String> = roots.iter().map(|r| normalize_path_for_match(r)).filter(|r| !r.is_empty()).collect();
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let rest = roots.iter().find_map(|root| {
        let (pb, rb) = (path.as_bytes(), root.as_bytes());
        let head_matches = if ignore_case { pb.get(..rb.len())?.eq_ignore_ascii_case(rb) } else { pb.starts_with(rb) };
        // 바이트가 (ASCII 대소문자 말고는) 같으니 rb.len() 은 path 의 글자 경계다.
        (head_matches && pb.get(rb.len()) == Some(&b'/')).then(|| &path[rb.len() + 1..])
    })?;
    let mut parts = Vec::new();
    for part in rest.split('/').filter(|s| !s.is_empty() && *s != ".") {
        // 루트 밖으로 나가는 경로는 지도 칸으로 만들지 않는다(diff 열기 경로로도 쓰인다).
        if part == ".." {
            return None;
        }
        parts.push(part);
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(crate) struct MappedSessionEdits {
    /// 저장소 상대경로 → 고친 횟수. 저장소와 워크트리의 같은 파일은 합친다.
    pub on_map: BTreeMap<String, u32>,
    /// 저장소 밖 경로(정렬됨, 중복 없음).
    pub off_map: Vec<String>,
}

pub(crate) fn map_session_edits(edits: &BTreeMap<String, u32>, roots: &[String]) -> MappedSessionEdits {
    let ignore_case = cfg!(any(windows, target_os = "macos"));
    map_session_edits_with_case(edits, roots, ignore_case)
}

fn map_session_edits_with_case(edits: &BTreeMap<String, u32>, roots: &[String], ignore_case: bool) -> MappedSessionEdits {
    let mut on_map: BTreeMap<String, u32> = BTreeMap::new();
    let mut off_map = Vec::new();
    for (abs, n) in edits {
        match repo_relative_path(abs, roots, ignore_case) {
            Some(rel) => *on_map.entry(rel).or_default() += n,
            None => off_map.push(abs.clone()),
        }
    }
    off_map.sort();
    off_map.dedup();
    MappedSessionEdits { on_map, off_map }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool_use(id: &str, name: &str, input: Value) -> String {
        json!({"type": "assistant", "isSidechain": false,
            "message": {"role": "assistant", "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
        .to_string()
    }

    fn write_lines(path: &Path, lines: &[String]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    }

    #[test]
    fn code_map_claude_session_reads_parent_and_subagents() {
        let dir = tempfile::tempdir().unwrap();
        let id = "0b27c88e-e2d8-4570-9ea4-8a119e0f5005";
        let parent = dir.path().join(format!("{id}.jsonl"));
        write_lines(
            &parent,
            &[
                json!({"type": "user", "message": {"role": "user", "content": "고쳐 줘"}}).to_string(),
                tool_use("t1", "Edit", json!({"file_path": "F:\\repo\\src\\a.rs", "old_string": "x", "new_string": "y"})),
                tool_use("t2", "Write", json!({"file_path": "F:\\repo\\src\\a.rs", "content": "z"})),
                tool_use("t3", "Read", json!({"file_path": "F:\\repo\\src\\read-only.rs"})),
                tool_use("t4", "NotebookEdit", json!({"notebook_path": "F:\\repo\\nb.ipynb"})),
                // 같은 호출의 요청 사본 — 세면 두 번이 된다.
                json!({"type": "api-request-blob", "message": {"content": [{"type": "tool_use", "id": "t9", "name": "Edit", "input": {"file_path": "F:\\repo\\blob-only.rs"}}]}}).to_string(),
                // 같은 id 가 또 나와도 한 번.
                tool_use("t1", "Edit", json!({"file_path": "F:\\repo\\src\\a.rs"})),
                "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Edit\"".to_string(),
            ],
        );
        let sub = dir.path().join(id).join("subagents");
        write_lines(&sub.join("agent-a1.jsonl"), &[tool_use("s1", "MultiEdit", json!({"file_path": "F:\\repo\\src\\sub.rs"}))]);
        write_lines(&sub.join("agent-a2.jsonl"), &[tool_use("s2", "Write", json!({"file_path": "F:\\repo\\src\\a.rs"}))]);
        std::fs::write(sub.join("agent-a1.meta.json"), r#"{"description":"x"}"#).unwrap();

        let edits = claude_session_edits(&parent).unwrap();
        assert_eq!(edits.get("F:\\repo\\src\\a.rs"), Some(&3), "{edits:?}");
        assert_eq!(edits.get("F:\\repo\\src\\sub.rs"), Some(&1), "서브에이전트 편집 빠짐: {edits:?}");
        assert_eq!(edits.get("F:\\repo\\nb.ipynb"), Some(&1));
        assert_eq!(edits.len(), 3, "{edits:?}");

        // 서브에이전트 폴더가 없는 세션
        let lone = dir.path().join("11111111-2222-3333-4444-555555555555.jsonl");
        write_lines(&lone, &[tool_use("x", "Edit", json!({"file_path": "/r/a"}))]);
        assert_eq!(claude_session_edits(&lone).unwrap().len(), 1);
    }

    #[test]
    fn code_map_codex_apply_patch_paths() {
        let dir = tempfile::tempdir().unwrap();
        let rollout = dir.path().join("rollout.jsonl");
        // 실측 모양: exec 도구의 JS 입력 안에 패치가 있다.
        let exec_input = "text(await tools.apply_patch(`*** Begin Patch\n*** Add File: tools/new.py\n+x\n*** Update File: src/old.rs\n*** Move to: src/moved.rs\n@@\n-a\n+b\n*** Delete File: F:\\repo\\gone.txt\n*** End Patch`))";
        // 옛 판: function_call 의 arguments 가 JSON 문자열.
        let args = json!({"command": ["apply_patch", "*** Begin Patch\n*** Update File: src/old.rs\n*** End Patch"]}).to_string();
        write_lines(
            &rollout,
            &[
                json!({"type": "session_meta", "payload": {"id": "x", "cwd": "F:\\repo"}}).to_string(),
                json!({"type": "response_item", "payload": {"type": "custom_tool_call", "name": "exec", "input": exec_input}}).to_string(),
                json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": args}}).to_string(),
                // 이벤트 줄의 같은 패치는 세지 않는다.
                json!({"type": "event_msg", "payload": {"type": "patch_apply_begin", "text": "*** Begin Patch\n*** Update File: src/old.rs"}}).to_string(),
            ],
        );
        let edits = codex_session_edits(&rollout, Some("F:\\repo")).unwrap();
        let want: BTreeMap<String, u32> = [
            ("F:\\repo/tools/new.py", 1),
            ("F:\\repo/src/old.rs", 2),
            ("F:\\repo/src/moved.rs", 1),
            ("F:\\repo\\gone.txt", 1),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        assert_eq!(edits, want);
        let mapped = map_session_edits_with_case(&edits, &["F:\\repo".to_string()], true);
        let rels: Vec<&str> = mapped.on_map.keys().map(String::as_str).collect();
        assert_eq!(rels, ["gone.txt", "src/moved.rs", "src/old.rs", "tools/new.py"]);
    }

    #[test]
    fn code_map_session_paths_become_repo_relative() {
        let roots = vec!["F:/gitpervisor".to_string(), "F:\\gitpervisor\\.claude\\worktrees\\wt1\\".to_string(), "/home/u/repo".to_string()];
        let rel = |p: &str| repo_relative_path(p, &roots, true);
        // 백슬래시 · 대소문자가 다른 절대경로
        assert_eq!(rel("f:\\GitPervisor\\src-tauri\\src\\lib.rs").as_deref(), Some("src-tauri/src/lib.rs"));
        assert_eq!(rel(r"\\?\F:\gitpervisor\src\a.ts").as_deref(), Some("src/a.ts"));
        // 저장소 안의 워크트리는 그 루트를 벗긴다(긴 루트 먼저).
        assert_eq!(rel("F:\\gitpervisor\\.claude\\worktrees\\wt1\\src\\b.ts").as_deref(), Some("src/b.ts"));
        assert_eq!(rel("/home/u/repo/./a/b.rs").as_deref(), Some("a/b.rs"));
        // 저장소 밖 · 이름만 겹치는 형제 폴더 · 루트 자체 · 위로 나가는 경로
        assert_eq!(rel("F:\\gitpervisor-wl\\src\\lib.rs"), None);
        assert_eq!(rel("C:\\Users\\me\\.claude\\x.md"), None);
        assert_eq!(rel("F:\\gitpervisor"), None);
        assert_eq!(rel("F:\\gitpervisor\\..\\other\\x"), None);
        // 대소문자를 가리는 OS
        assert_eq!(repo_relative_path("/HOME/u/repo/a", &roots, false), None);

        let edits: BTreeMap<String, u32> = [
            ("F:\\gitpervisor\\src\\a.ts", 2),
            ("F:\\gitpervisor\\.claude\\worktrees\\wt1\\src\\a.ts", 1),
            ("C:\\Temp\\x.txt", 1),
            ("F:\\gitpervisor-wl\\y.rs", 4),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let m = map_session_edits_with_case(&edits, &roots, true);
        assert_eq!(m.on_map.get("src/a.ts"), Some(&3), "워크트리와 저장소의 같은 파일은 합친다");
        assert_eq!(m.on_map.len(), 1);
        assert_eq!(m.off_map, ["C:\\Temp\\x.txt", "F:\\gitpervisor-wl\\y.rs"]);
    }
}
