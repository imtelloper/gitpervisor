//! 채팅 입력칸의 `/` · `@` 목록과 답 속의 파일 경로 찾기(DOCS/agent-chat-view-design.md §7). 모두 조회다.
//! 터미널의 에이전트가 **지금 일하는 폴더**를 기준으로 한다 — 프로젝트 폴더와 다를 수 있다(워크트리 · 하위 폴더).

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use memchr::memmem;
use serde::Serialize;
use serde_json::Value;
use tauri::State;

use crate::agent_chat::chat_place;
use crate::claude_resume::SessionAgent;
use crate::claude_sessions::truncate_chars;
use crate::codex_sessions::for_each_line_capped_at;
use crate::commands::file_kinds::SKIP_DIRS;
use crate::error::IpcError;
use crate::state::AppState;

/// 저장소가 아닌 폴더를 직접 걸을 때 보는 항목 수.
const MAX_WALK: usize = 50_000;
/// 스킬 목록을 찾아 기록 끝에서 거슬러 읽는 한도 · 머리에서 읽는 한도(첫 목록은 첫 말 바로 뒤에 적힌다).
const SKILLS_TAIL_BYTES: u64 = 64 << 20;
const SKILLS_HEAD_BYTES: u64 = 2 << 20;
const DESCRIPTION_CHARS: usize = 200;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatFiles {
    /// 에이전트가 일하는 폴더 기준, `/` 구분.
    pub files: Vec<String>,
    pub truncated: bool,
}

/// `@` 목록.
#[tauri::command]
pub async fn agent_chat_files(state: State<'_, AppState>, term_id: String) -> Result<AgentChatFiles, IpcError> {
    let Some(place) = chat_place(state.inner(), &term_id) else { return Ok(AgentChatFiles::default()) };
    Ok(files_under(&place.cwd).await)
}

async fn files_under(dir: &Path) -> AgentChatFiles {
    match crate::commands::tree::git_visible_files(dir).await {
        Ok((files, truncated)) => AgentChatFiles { files, truncated },
        // 저장소가 아닌 폴더 — 직접 걷는다.
        Err(_) => walk_files(dir),
    }
}

/// 너비 우선 — 한도에 걸리면 깊은 데이터 더미가 잘린다(file_kinds.rs 와 같은 까닭). 링크 · 정션은 따라가지 않는다.
fn walk_files(root: &Path) -> AgentChatFiles {
    let mut out = AgentChatFiles::default();
    let mut seen = 0;
    let mut queue = VecDeque::from([(root.to_path_buf(), String::new())]);
    while let Some((dir, rel)) = queue.pop_front() {
        // 권한 없는 폴더는 목록에서 빠질 뿐이다.
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            seen += 1;
            if seen > MAX_WALK {
                out.truncated = true;
                return out;
            }
            let (Ok(name), Ok(kind)) = (e.file_name().into_string(), e.file_type()) else { continue };
            let child = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if kind.is_file() {
                out.files.push(child);
            } else if kind.is_dir() && !SKIP_DIRS.contains(&name.as_str()) {
                queue.push_back((e.path(), child));
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatFileHit {
    pub project_id: String,
    /// 그 프로젝트 기준, `/` 구분.
    pub path: String,
}

/// 답 속의 경로가 가리키는 파일 — 등록된 프로젝트 안에 있어야 한다(뷰어가 여는 범위와 같다). 없거나 여럿이라 모르면 None.
#[tauri::command]
pub async fn agent_chat_find_file(state: State<'_, AppState>, term_id: String, path: String) -> Result<Option<ChatFileHit>, IpcError> {
    let Some(place) = chat_place(state.inner(), &term_id) else { return Ok(None) };
    let projects: Vec<(String, PathBuf)> = {
        let list = state.projects.read().unwrap_or_else(|e| e.into_inner());
        list.iter().map(|p| (p.id.clone(), PathBuf::from(&p.path))).collect()
    };
    // 없어진 폴더는 후보에서 빠진다.
    let roots: Vec<(String, PathBuf)> = projects.into_iter().filter_map(|(id, p)| Some((id, dunce::canonicalize(p).ok()?))).collect();
    // 하위 폴더에서 일해도 저장소 기준으로 적는 일이 많다.
    let base = root_of(&place.cwd, &roots).map_or_else(|| place.cwd.clone(), |(_, root)| root.clone());
    if let Some(hit) = [&place.cwd, &base].into_iter().find_map(|dir| project_file(&dir.join(&path), &roots)) {
        return Ok(Some(hit));
    }
    let listed = files_under(&base).await;
    Ok(only_match(&listed.files, &path).and_then(|rel| project_file(&base.join(rel), &roots)))
}

/// `path` 를 담은 프로젝트 — 겹쳐 있으면 가장 안쪽.
fn root_of<'a>(path: &Path, roots: &'a [(String, PathBuf)]) -> Option<&'a (String, PathBuf)> {
    let real = dunce::canonicalize(path).ok()?;
    roots.iter().filter(|(_, root)| real.starts_with(root)).max_by_key(|(_, root)| root.components().count())
}

fn project_file(path: &Path, roots: &[(String, PathBuf)]) -> Option<ChatFileHit> {
    let real = dunce::canonicalize(path).ok().filter(|p| p.is_file())?;
    let (id, root) = root_of(&real, roots)?;
    let rel = real.strip_prefix(root).ok()?.to_str()?;
    Some(ChatFileHit { project_id: id.clone(), path: rel.replace('\\', "/") })
}

/// `agent_chat.rs` 처럼 이름(이나 경로의 뒷부분)만 적은 것 — 꼭 하나일 때만.
fn only_match<'a>(files: &'a [String], raw: &str) -> Option<&'a str> {
    let want = raw.replace('\\', "/");
    let want = want.trim_start_matches("./");
    let tail = format!("/{want}");
    let mut hits = files.iter().filter(|f| *f == want || f.ends_with(&tail));
    let one = hits.next()?;
    hits.next().is_none().then_some(one.as_str())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatCommand {
    /// 앞의 `/` 없이.
    pub name: String,
    pub description: String,
}

/// `/` 목록 가운데 이 PC 에서 더해진 것(스킬 · 사용자 명령 · 플러그인). 프로그램에 든 명령은 프런트가 안다(`agent-chat-commands.ts`).
/// Codex 는 그런 목록을 기록에 남기지 않는다 — 빈 답.
#[tauri::command(async)]
pub fn agent_chat_commands(state: State<'_, AppState>, term_id: String) -> Result<Vec<ChatCommand>, IpcError> {
    let Some(place) = chat_place(state.inner(), &term_id) else { return Ok(Vec::new()) };
    let Some(root) = crate::claude_usage::claude_config_dir().filter(|_| place.agent == SessionAgent::Claude) else {
        return Ok(Vec::new());
    };
    Ok(claude_skills(&root.join("projects"), &place.session_id, &place.cwd))
}

/// Claude 가 대화 기록에 적는 스킬 목록 — 화면의 `/` 목록과 같은 출처다(실측 2.1.358). 설정 폴더 · 플러그인 폴더를 따로 훑지 않는다.
/// 첫 말을 하기 전에는 기록이 없어 같은 폴더의 지난 대화에서 읽는다.
fn claude_skills(projects: &Path, session_id: &str, cwd: &Path) -> Vec<ChatCommand> {
    if let Some(path) = crate::claude_term_model::transcript_path(projects, session_id) {
        let found = skills_in_transcript(&path);
        if !found.is_empty() {
            return found;
        }
    }
    let folder: String = cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let Ok(entries) = std::fs::read_dir(projects.join(folder)) else { return Vec::new() };
    let mut past: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    past.sort_by_key(|p| std::cmp::Reverse(p.0));
    past.iter().take(5).map(|(_, p)| skills_in_transcript(p)).find(|s| !s.is_empty()).unwrap_or_default()
}

/// 마지막 전체 목록 + 그 뒤에 더해진 것. 끝에서 못 찾으면(목록 뒤로 대화가 길다) 머리의 첫 목록.
fn skills_in_transcript(path: &Path) -> Vec<ChatCommand> {
    let mut found: Vec<ChatCommand> = Vec::new();
    let full = crate::claude_usage::scan_lines_from_end_capped(path, SKILLS_TAIL_BYTES, |line| {
        let (initial, list) = skill_listing(line.as_bytes())?;
        found.extend(list);
        initial.then_some(())
    });
    if full.is_none() {
        use std::io::Read;
        // 못 여는 기록은 목록이 없는 것과 같다 — 입력은 그대로 할 수 있다.
        let Ok(file) = std::fs::File::open(path) else { return Vec::new() };
        let read = for_each_line_capped_at(file.take(SKILLS_HEAD_BYTES), SKILLS_HEAD_BYTES as usize, |_, line, _| {
            let Some((_, list)) = line.and_then(skill_listing) else { return true };
            found.extend(list);
            false
        });
        if let Err(e) = read {
            log::debug!("[agent-chat] {} 스킬 목록 읽기 실패: {e}", path.display());
        }
    }
    let mut seen = HashSet::new();
    found.retain(|c| seen.insert(c.name.clone()));
    found
}

/// 기록 한 줄이 스킬 목록이면 (전체 목록인가, 목록).
fn skill_listing(line: &[u8]) -> Option<(bool, Vec<ChatCommand>)> {
    memmem::find(line, br#""type":"skill_listing""#)?;
    let v: Value = serde_json::from_slice(line).ok()?;
    let a = &v["attachment"];
    if a["type"] != "skill_listing" {
        return None;
    }
    let names: HashSet<&str> = a["names"].as_array()?.iter().filter_map(Value::as_str).collect();
    let list = a["content"]
        .as_str()?
        .lines()
        .filter_map(|l| {
            // 이름에도 `:` 가 든다(`sc:analyze: 설명`) — 콜론 뒤 빈칸에서 자르고, 이름 목록에 있는 것만.
            let row = l.strip_prefix("- ")?;
            let (name, description) = row.split_once(": ").unwrap_or((row, ""));
            names.contains(name).then(|| ChatCommand {
                // 앱에 든 묶음은 화면에 앞 이름 없이 나온다(`/pdf`).
                name: name.strip_prefix("anthropic-skills:").unwrap_or(name).to_string(),
                description: truncate_chars(description, DESCRIPTION_CHARS),
            })
        })
        .collect();
    Some((a["isInitial"] == true, list))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("gpv-chat-assist-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&p).unwrap();
            Self(dunce::canonicalize(p).unwrap())
        }
        fn file(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0); // 임시 폴더라 못 지워도 검사에는 영향이 없다
        }
    }

    fn listing(initial: bool, rows: &[(&str, &str)]) -> String {
        let content = rows.iter().map(|(n, d)| format!("- {n}: {d}")).collect::<Vec<_>>().join("\n");
        let names: Vec<_> = rows.iter().map(|r| r.0).collect();
        json!({"type":"attachment","attachment":{"type":"skill_listing","isInitial":initial,"names":names,"content":content}}).to_string()
    }
    fn names(list: &[ChatCommand]) -> Vec<&str> {
        list.iter().map(|c| c.name.as_str()).collect()
    }

    #[test]
    fn chat_skills_are_the_last_full_list_plus_later_additions() {
        let d = TempDir::new("skills");
        let said = json!({"type":"user","message":{"content":"목록 이야기: \"type\":\"skill_listing\""}}).to_string();
        let lines = [
            listing(true, &[("옛것", "지금은 없다")]),
            listing(true, &[("sc:analyze", "살핀다: 넓게"), ("anthropic-skills:pdf", "PDF")]),
            listing(false, &[("새것", "막 더했다")]),
            said,
        ];
        let f = d.file("projects/F--repo/11111111-0000-0000-0000-000000000001.jsonl", &(lines.join("\n") + "\n"));
        let got = skills_in_transcript(&f);
        assert_eq!(names(&got), ["새것", "sc:analyze", "pdf"]);
        assert_eq!(got[1].description, "살핀다: 넓게");
        // 첫 말 전 — 기록이 없는 세션은 같은 폴더의 지난 대화에서.
        let fresh = claude_skills(&d.0.join("projects"), "11111111-0000-0000-0000-0000000000ff", Path::new("F:\\repo"));
        assert_eq!(names(&fresh), ["새것", "sc:analyze", "pdf"]);
        assert!(claude_skills(&d.0.join("projects"), "x", Path::new("F:\\none")).is_empty());
    }

    #[test]
    fn chat_file_links_stay_inside_registered_projects() {
        let d = TempDir::new("links");
        d.file("outer/src/a.ts", "");
        d.file("outer/inner/src/b.ts", "");
        d.file("밖/c.ts", "");
        let roots = vec![("바깥".to_string(), d.0.join("outer")), ("안쪽".to_string(), d.0.join("outer/inner"))];
        let hit = |p: &str| project_file(&d.0.join("outer").join(p), &roots).map(|h| (h.project_id, h.path));
        assert_eq!(hit("src/a.ts"), Some(("바깥".into(), "src/a.ts".into())));
        assert_eq!(hit("inner/src/b.ts"), Some(("안쪽".into(), "src/b.ts".into())), "가장 안쪽 프로젝트");
        assert_eq!(hit("../밖/c.ts"), None, "등록되지 않은 폴더");
        assert_eq!(hit("src"), None, "폴더");
        assert_eq!(hit("src/none.ts"), None);

        let files: Vec<String> = ["src/a.ts", "lib/a.ts", "src-tauri/src/agent_chat.rs", "b.ts"].map(String::from).to_vec();
        assert_eq!(only_match(&files, "agent_chat.rs"), Some("src-tauri/src/agent_chat.rs"));
        assert_eq!(only_match(&files, ".\\src\\agent_chat.rs"), Some("src-tauri/src/agent_chat.rs"));
        assert_eq!(only_match(&files, "a.ts"), None, "둘이면 고르지 않는다");
        assert_eq!(only_match(&files, "chat.rs"), None, "이름의 뒷부분만 같은 것");
    }

    #[test]
    fn chat_file_list_walks_plain_folders() {
        let d = TempDir::new("walk");
        for f in ["가.txt", "깊은/나.txt", "node_modules/x/index.js", ".git/HEAD"] {
            d.file(f, "");
        }
        let mut got = walk_files(&d.0);
        got.files.sort();
        assert_eq!(got.files, ["가.txt", "깊은/나.txt"]);
        assert!(!got.truncated);
    }
}
