//! 코드 지도 조회(DOCS/code-map-design.md §4 · §5). 바탕은 늘 인덱스(추적 파일 전부)라 원천을 바꿔도 같은 폴더가 같은 자리에 있다.
//! 캐시하지 않는다 — 바탕 + 작업트리 겹침이 이 저장소에서 120ms 안쪽이다(§2).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::State;

use super::projects::project_path;
use crate::claude_resume::SessionAgent;
use crate::code_map::numstat::{numstat_changes, parse_log_name_only_z, parse_ls_files_debug, TreeEntry};
use crate::code_map::session_edits::{claude_session_edits, codex_session_edits, map_session_edits};
use crate::code_map::{build_code_map_tree, CodeMapMetric, CodeMapNode, FileChange};
use crate::error::{ErrorCode, IpcError};
use crate::git::runner;
use crate::i18n::{text_code_map, text_git_net, text_tools};
use crate::state::AppState;

/// HEAD 가 없는 저장소(커밋 0개)의 비교 대상 — git 의 빈 트리.
const EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// 지도의 git 조회 시간 제한. 앱의 기본 10초(`READ_TIMEOUT_SECS`)는 큰 저장소에 모자란다 — 추적 파일 9만 3천 개(5.3GB)인 저장소
/// (germ)는 `git status` 가 12초, `git diff --numstat HEAD` 가 17~22초다(2026-12-14). 프런트의 IPC 제한(`codeMapScan`)은 이보다 길다.
const CODE_MAP_GIT_TIMEOUT_SECS: u64 = 60;
const CHURN_MAX_COMMITS: u32 = 3000;
const UNTRACKED_COUNT_MAX_FILES: usize = 2000;
const UNTRACKED_COUNT_MAX_BYTES: u64 = 1024 * 1024;
const OFF_MAP_LIST_MAX: usize = 50;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CodeMapSource {
    Worktree,
    Commit { sha: String },
    #[serde(rename_all = "camelCase")]
    Session { agent: SessionAgent, project_dir: String, id: String },
    Churn { days: u32 },
}

/// TS 가 모든 필드를 필수로 읽는다 — `skip_serializing_if` 를 달지 마라.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeMapScan {
    pub head: Option<String>,
    pub metric: CodeMapMetric,
    pub root: CodeMapNode,
    pub off_map_paths: Vec<String>,
    pub off_map_count: u32,
    pub commit_count: u32,
    pub truncated: bool,
}

#[tauri::command(async)]
pub async fn code_map_scan(
    state: State<'_, AppState>,
    project_id: String,
    source: CodeMapSource,
) -> Result<CodeMapScan, IpcError> {
    let repo = project_path(&state, &project_id)?;
    // 옮기거나 지운 프로젝트 폴더 — 그대로 두면 git 을 띄우다 "디렉터리 이름이 올바르지 않습니다(os error 267)"로 끝난다.
    if !repo.is_dir() {
        return Err(IpcError::new(ErrorCode::NotFound, text_code_map::code_map_project_folder_missing(repo.display())));
    }
    ensure_git_work_tree(&repo).await?;
    let head = head_short_sha(&repo).await?;
    let base = parse_ls_files_debug(&git_read(&repo, &["ls-files", "-s", "--debug", "-z"], CODE_MAP_GIT_TIMEOUT_SECS).await?);

    let mut off_map = Vec::new();
    let (mut commit_count, mut truncated) = (0u32, false);
    let (metric, changes) = match source {
        CodeMapSource::Worktree => (CodeMapMetric::Lines, worktree_changes(&repo, head.is_some()).await?),
        CodeMapSource::Commit { sha } => {
            if !runner::is_valid_sha(&sha) {
                return Err(IpcError::new(ErrorCode::GitError, text_git_net::invalid_commit_hash()));
            }
            // `--first-parent` — 병합 커밋도 첫 부모와의 차이로 나온다(`diff-tree` 는 병합에서 0줄, §2 관찰 3).
            let out = runner::run_git(
                Some(&repo),
                &["show", "--numstat", "-z", "--format=", "--first-parent", "-M", &sha],
                CODE_MAP_GIT_TIMEOUT_SECS,
            )
            .await?;
            if out.code != 0 {
                return Err(IpcError::git(text_git_net::commit_not_found(), out.stderr));
            }
            (CodeMapMetric::Lines, numstat_changes(&out.stdout))
        }
        CodeMapSource::Churn { days } => {
            let changes = if head.is_some() {
                let since = format!("--since={}.days.ago", days.clamp(1, 365));
                let max = format!("--max-count={CHURN_MAX_COMMITS}");
                let out = git_read(&repo, &["log", &since, "--name-only", "-z", "--format=%x01%H", &max], CODE_MAP_GIT_TIMEOUT_SECS).await?;
                let log = parse_log_name_only_z(&out);
                commit_count = log.commit_count;
                truncated = log.commit_count >= CHURN_MAX_COMMITS;
                log.changes
            } else {
                BTreeMap::new()
            };
            // 색은 "몇 커밋이 건드렸나" — 자주 손대는 곳을 보는 원천이다.
            (CodeMapMetric::Touches, changes)
        }
        CodeMapSource::Session { agent, project_dir, id } => {
            let roots = repo_roots(&repo).await?;
            let edits = tokio::task::spawn_blocking(move || session_edits_of(agent, &project_dir, &id))
                .await
                .map_err(|e| IpcError::new(ErrorCode::Io, text_code_map::code_map_task_failed(e)))??;
            let mapped = map_session_edits(&edits, &roots);
            off_map = mapped.off_map;
            let changes = mapped
                .on_map
                .into_iter()
                .map(|(path, touches)| (path, FileChange { touches, ..Default::default() }))
                .collect();
            (CodeMapMetric::Touches, changes)
        }
    };

    let off_map_count = off_map.len() as u32;
    off_map.truncate(OFF_MAP_LIST_MAX);
    // 50k 파일 트리 조립 · 바뀐 파일 stat 은 async 일꾼 밖에서.
    let root = tokio::task::spawn_blocking(move || {
        let (mut base, mut changes) = (base, changes);
        fill_unknown_sizes(&repo, &mut base);
        mark_missing_files(&repo, &mut changes);
        build_code_map_tree(&base, &changes, metric)
    })
    .await
    .map_err(|e| IpcError::new(ErrorCode::Io, text_code_map::code_map_task_failed(e)))?;

    Ok(CodeMapScan { head, metric, root, off_map_paths: off_map, off_map_count, commit_count, truncated })
}

/// 종료 코드가 0 이 아니면 오류 — 조회 명령이 실패했는데 빈 지도를 내면 "바뀐 게 없다"로 읽힌다.
async fn git_read(repo: &Path, args: &[&str], timeout_secs: u64) -> Result<Vec<u8>, IpcError> {
    let out = runner::run_git(Some(repo), args, timeout_secs).await?;
    if out.code != 0 {
        return Err(IpcError::git(text_git_net::git_command_failed(args.first().copied().unwrap_or_default()), out.stderr));
    }
    Ok(out.stdout)
}

/// git 저장소가 아닌 폴더(다운로드 · 동영상 같은 탐색용 폴더)도 프로젝트로 등록된다. 여기서 안 가르면 `rev-parse HEAD` 실패가
/// "커밋 없는 저장소"로 읽혀 뒤의 `git diff` 가 뜻 모를 "git diff 실패"로 끝난다(2026-12-14 Videos 폴더).
async fn ensure_git_work_tree(repo: &Path) -> Result<(), IpcError> {
    let out = runner::run_git(Some(repo), &["rev-parse", "--is-inside-work-tree"], runner::READ_TIMEOUT_SECS).await?;
    if out.code == 0 && out.stdout_str().trim() == "true" {
        return Ok(());
    }
    // run_git 이 LC_ALL=C 로 띄워 이 문구는 번역되지 않는다. 다른 실패(safe.directory 등)는 stderr 를 그대로 올린다.
    if out.stderr.contains("not a git repository") {
        return Err(IpcError::new(ErrorCode::NotARepo, text_code_map::code_map_not_a_git_repository(repo.display())));
    }
    Err(IpcError::git(text_git_net::git_command_failed("rev-parse"), out.stderr))
}

/// 커밋이 없는 저장소면 None — `rev-parse --verify -q` 는 그때 조용히 1 로 끝난다.
async fn head_short_sha(repo: &Path) -> Result<Option<String>, IpcError> {
    let out = runner::run_git(Some(repo), &["rev-parse", "--verify", "-q", "--short", "HEAD"], runner::READ_TIMEOUT_SECS).await?;
    let sha = out.stdout_str().trim().to_string();
    Ok((out.code == 0 && !sha.is_empty()).then_some(sha))
}

async fn worktree_changes(repo: &Path, has_head: bool) -> Result<BTreeMap<String, FileChange>, IpcError> {
    let against = if has_head { "HEAD" } else { EMPTY_TREE_SHA };
    let diff = git_read(repo, &["diff", "--numstat", "-z", "-M", against], CODE_MAP_GIT_TIMEOUT_SECS).await?;
    let mut changes = numstat_changes(&diff);
    let untracked = git_read(repo, &["ls-files", "-o", "--exclude-standard", "-z"], CODE_MAP_GIT_TIMEOUT_SECS).await?;
    let paths: Vec<String> = untracked
        .split(|&b| b == 0)
        // `dir/` 꼴은 안에 든 다른 저장소다 — 그 저장소는 자기 projectId 로 따로 본다(§8).
        .filter(|p| !p.is_empty() && !p.ends_with(b"/"))
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    let repo = repo.to_path_buf();
    // 새 파일을 하나씩 읽으면 그게 조회 시간의 대부분이다 — 471개에 3초, 2,000개에 5초였다(crumble · nqvm-ais, 2026-12-14). 여러 스레드로 읽는다.
    let counted = tokio::task::spawn_blocking(move || {
        let (counted, uncounted) = paths.split_at(paths.len().min(UNTRACKED_COUNT_MAX_FILES));
        let todo: Vec<&String> = counted.iter().collect();
        let mut out: Vec<(String, FileChange)> = crate::claude_sessions::read_parallel(&todo, |path| count_untracked(&repo.join(path)))
            .into_iter()
            .map(|(path, change)| (path.clone(), change))
            .collect();
        out.extend(uncounted.iter().map(|path| (path.clone(), untracked_uncounted())));
        out
    })
    .await
    .map_err(|e| IpcError::new(ErrorCode::Io, text_code_map::code_map_task_failed(e)))?;
    for (path, change) in counted {
        changes.entry(path).or_default().merge(&change);
    }
    Ok(changes)
}

/// 줄 수를 세지 않은 새 파일 — "바뀜"만 표시한다(줄 수 0, 단계 1, §4.2).
fn untracked_uncounted() -> FileChange {
    FileChange { touches: 1, ..Default::default() }
}

fn count_untracked(path: &Path) -> FileChange {
    let bytes = match std::fs::metadata(path) {
        Ok(m) if m.len() > UNTRACKED_COUNT_MAX_BYTES => return untracked_uncounted(),
        Ok(_) => std::fs::read(path),
        Err(e) => Err(e),
    };
    match bytes {
        Ok(bytes) if super::diff::looks_binary(&bytes) => FileChange { touches: 1, binary: Some(true), ..Default::default() },
        Ok(bytes) => {
            let newlines = memchr::memchr_iter(b'\n', &bytes).count();
            let lines = newlines + usize::from(bytes.last().is_some_and(|&b| b != b'\n'));
            FileChange { added: u32::try_from(lines).unwrap_or(u32::MAX), touches: 1, binary: Some(false), ..Default::default() }
        }
        Err(e) => {
            // 목록을 뽑은 뒤 지워졌거나 잠긴 파일 — 지도에서 빼지 않고 "바뀜"으로만 둔다.
            log::warn!("[code-map] 새 파일 줄 수 세기 실패 {}: {e}", path.display());
            untracked_uncounted()
        }
    }
}

/// 저장소 루트 + `git worktree list --porcelain` 의 살아 있는 워크트리 루트(첫 항목이 저장소 자신이다).
async fn repo_roots(repo: &Path) -> Result<Vec<String>, IpcError> {
    let out = git_read(repo, &["worktree", "list", "--porcelain"], runner::READ_TIMEOUT_SECS).await?;
    let mut roots = vec![repo.display().to_string()];
    roots.extend(
        String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| l.strip_prefix("worktree "))
            .map(|p| p.trim().to_string()),
    );
    Ok(roots)
}

/// 세션 파일 위치는 세션 기록(`agent_session_detail`)과 같은 검증으로 찾는다 — 받은 값으로 경로를 새로 조립하지 않는다.
fn session_edits_of(agent: SessionAgent, project_dir: &str, id: &str) -> Result<BTreeMap<String, u32>, IpcError> {
    let (path, edits) = match agent {
        SessionAgent::Claude => {
            let path = crate::claude_sessions::session_path(&crate::claude_sessions::projects_root()?, project_dir, id)?;
            let edits = claude_session_edits(&path);
            (path, edits)
        }
        SessionAgent::Codex => {
            let rollout = crate::codex_sessions::history_rollout(&crate::claude_sessions::codex_root()?, id)?;
            let cwd = crate::codex_sessions::meta_cached(&rollout.path).map(|m| m.cwd).filter(|c| !c.is_empty());
            let edits = codex_session_edits(&rollout.path, cwd.as_deref());
            (rollout.path, edits)
        }
    };
    edits.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => IpcError::new(ErrorCode::NotFound, text_tools::claude_session_not_found(id)),
        _ => IpcError::new(ErrorCode::Io, text_tools::claude_session_read_failed(&path.display().to_string(), &e)),
    })
}

/// 인덱스에 크기가 0 으로 적힌 항목은 빈 파일이거나 git 이 크기를 지워 둔 것(레이시 항목 · `--debug` 모양 변경)이다 — 그것만 stat 한다.
/// 못 읽으면(지운 파일 등) 0 그대로 둔다. 넓이 계산이 0 을 1 로 올린다.
fn fill_unknown_sizes(repo: &Path, base: &mut [TreeEntry]) {
    for entry in base.iter_mut().filter(|e| e.size == Some(0)) {
        if let Ok(meta) = std::fs::metadata(repo.join(&entry.path)) {
            entry.size = Some(meta.len());
        }
    }
}

/// 지금 작업트리에 없는 파일은 빗금 칸이다(지운 파일 · 옛 커밋의 사라진 경로, §3). 바뀐 파일만 stat 한다.
fn mark_missing_files(repo: &Path, changes: &mut BTreeMap<String, FileChange>) {
    for (path, change) in changes.iter_mut() {
        change.missing = match repo.join(path).try_exists() {
            Ok(exists) => !exists,
            Err(e) => {
                // 권한 등으로 확인 못 한 파일은 있는 것으로 둔다 — 빗금은 "없다"고 단정하는 표시다.
                log::warn!("[code-map] 파일 존재 확인 실패 {path}: {e}");
                false
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_map_source_deserializes_ipc_shape() {
        let s: CodeMapSource = serde_json::from_str(r#"{"kind":"worktree"}"#).unwrap();
        assert!(matches!(s, CodeMapSource::Worktree));
        let s: CodeMapSource = serde_json::from_str(r#"{"kind":"commit","sha":"abc123"}"#).unwrap();
        assert!(matches!(s, CodeMapSource::Commit { sha } if sha == "abc123"));
        let s: CodeMapSource = serde_json::from_str(r#"{"kind":"churn","days":30}"#).unwrap();
        assert!(matches!(s, CodeMapSource::Churn { days: 30 }));
        let s: CodeMapSource =
            serde_json::from_str(r#"{"kind":"session","agent":"codex","projectDir":"F--repo","id":"0b27c88e-e2d8-4570-9ea4-8a119e0f5005"}"#)
                .unwrap();
        assert!(matches!(s, CodeMapSource::Session { agent: SessionAgent::Codex, ref project_dir, .. } if project_dir == "F--repo"));
    }

    #[test]
    fn code_map_scan_serializes_every_field_camel_case() {
        let root = build_code_map_tree(&[TreeEntry { path: "a.rs".into(), size: Some(1) }], &BTreeMap::new(), CodeMapMetric::Lines);
        let scan = CodeMapScan { head: None, metric: CodeMapMetric::Lines, root, off_map_paths: vec![], off_map_count: 0, commit_count: 0, truncated: false };
        let v = serde_json::to_value(&scan).unwrap();
        for key in ["head", "metric", "root", "offMapPaths", "offMapCount", "commitCount", "truncated"] {
            assert!(v.get(key).is_some(), "{key} 없음: {v}");
        }
        assert!(v["head"].is_null());
    }

    #[tokio::test]
    async fn code_map_plain_folder_is_not_a_repo_error() {
        // 임시 폴더 위쪽에 저장소가 있으면 git 이 그걸 찾는다 — 그 환경에서는 잴 수 없으니 건너뛴다.
        let dir = tempfile::tempdir().unwrap();
        let inside = runner::run_git(Some(dir.path()), &["rev-parse", "--is-inside-work-tree"], runner::READ_TIMEOUT_SECS).await.unwrap();
        if inside.code == 0 {
            return;
        }
        let err = ensure_git_work_tree(dir.path()).await.unwrap_err();
        assert!(matches!(err.code, ErrorCode::NotARepo), "{:?}", err.code);

        runner::run_git(Some(dir.path()), &["init", "-q"], runner::READ_TIMEOUT_SECS).await.unwrap();
        ensure_git_work_tree(dir.path()).await.unwrap();
        assert_eq!(head_short_sha(dir.path()).await.unwrap(), None);
    }

    #[test]
    fn code_map_zero_index_size_is_filled_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("racy.rs"), "12345").unwrap();
        std::fs::write(dir.path().join("empty.rs"), "").unwrap();
        let entry = |path: &str, size| TreeEntry { path: path.into(), size };
        let mut base = [entry("racy.rs", Some(0)), entry("empty.rs", Some(0)), entry("gone.rs", Some(0)), entry("known.rs", Some(9)), entry("sub", None)];
        fill_unknown_sizes(dir.path(), &mut base);
        assert_eq!(base.map(|e| e.size), [Some(5), Some(0), Some(0), Some(9), None]);
    }

    #[test]
    fn code_map_untracked_line_count_and_binary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x\ny\nz").unwrap();
        std::fs::write(dir.path().join("b.bin"), [1u8, 0, 2]).unwrap();
        let a = count_untracked(&dir.path().join("a.txt"));
        assert_eq!((a.added, a.binary, a.touches), (3, Some(false), 1));
        assert_eq!(count_untracked(&dir.path().join("b.bin")).binary, Some(true));
        let gone = count_untracked(&dir.path().join("nope"));
        assert_eq!((gone.added, gone.touches), (0, 1));
    }
}
