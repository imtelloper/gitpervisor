//! git 워크트리 만들기 · 부모 관계 계산 · 지우기 (DOCS/agent-worktree-orchestration-design.md §3).
//!
//! 워크트리는 평범한 `Project` 로 등록한다. 부모 관계는 저장하지 않고 워크트리의 `.git` 파일에서
//! 그때그때 계산한다 — 저장하지 않으니 어긋날 수 없고, 터미널에서 직접 만든 워크트리도 추가하면 묶인다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tauri::{AppHandle, State};

use crate::error::{ErrorCode, IpcError};
use crate::git::runner;
use crate::git::types::Project;
use crate::i18n::text_git_net;
use crate::state::AppState;

/// 워크트리의 `.git` 파일 내용 → 부모 작업 폴더. `gitdir:` 가 `…/.git/worktrees/<이름>` 꼴일 때만 답한다 —
/// 서브모듈(`.git/modules/…`)·bare 레포의 워크트리(`x.git/worktrees/…`)·빈 값은 None.
pub fn worktree_parent_dir(dot_git_text: &str, repo: &Path) -> Option<PathBuf> {
    let gitdir = super::status::gitdir_from_dot_git_text(dot_git_text, repo)?;
    let worktrees = gitdir.parent()?;
    let dot_git = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees" || dot_git.file_name()? != ".git" {
        return None;
    }
    Some(dot_git.parent()?.to_path_buf())
}

/// 등록 경로 비교 — 저장된 경로는 `normalize_project_dir`(dunce::canonicalize)를 거친 값이라, 상대도 같은
/// 정규화를 거치면 `/`·`\`·`\\?\` 차이는 사라지고 Windows 의 대소문자만 남는다.
fn same_project_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// 자식 projectId → 부모 projectId. 부모가 등록돼 있지 않은 워크트리는 관계 없음(독립 프로젝트로 보인다).
/// git 을 띄우지 않는다 — 프로젝트마다 `.git` 한 줄을 읽을 뿐이다(`resolve_git_dir` 와 같은 이유).
pub fn worktree_parent_map(projects: &[Project]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for p in projects {
        let repo = Path::new(&p.path);
        // `.git` 이 폴더(보통 레포)거나 없으면(레포 아님·경로 소실) 읽기가 실패한다 — 워크트리가 아니라는 답이다.
        let Ok(text) = std::fs::read_to_string(repo.join(".git")) else {
            continue;
        };
        let Some(dir) = worktree_parent_dir(&text, repo) else {
            continue;
        };
        // 부모 폴더가 사라졌으면 정규화가 실패한다 — 등록된 부모도 있을 수 없으니 관계 없음.
        let Ok(dir) = dunce::canonicalize(&dir) else {
            continue;
        };
        let dir = dir.display().to_string();
        if let Some(parent) = projects
            .iter()
            .find(|q| q.id != p.id && same_project_path(&q.path, &dir))
        {
            out.insert(p.id.clone(), parent.id.clone());
        }
    }
    out
}

fn projects_snapshot(state: &AppState) -> Vec<Project> {
    state.projects.read().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command(async)]
pub fn worktree_parents(state: State<'_, AppState>) -> Result<BTreeMap<String, String>, IpcError> {
    Ok(worktree_parent_map(&projects_snapshot(state.inner())))
}

/// 워크트리 이름 = 폴더 이름 = 브랜치 이름. 폴더 검사(`create_project_folder` 와 같은 것) + 앞뒤 공백·점 +
/// `-` 시작(브랜치 이름이 git 인자 자리에 그대로 들어간다). git 고유 규칙은 `check-ref-format` 이 본다.
fn worktree_name_shape_ok(name: &str) -> bool {
    super::projects::is_plain_folder_name(name)
        && name == name.trim()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.starts_with('-')
}

/// `<레포 폴더의 부모>/<레포 이름>.worktrees/<이름>` — 레포 **안**에 두면 부모의 워처·검색·파일 트리·
/// 임베디드 저장소 탐지가 워크트리를 통째로 다시 훑는다(설계 §3.2).
fn worktree_dir_for(repo: &Path, name: &str) -> Option<PathBuf> {
    let mut bundle = repo.file_name()?.to_os_string();
    bundle.push(".worktrees");
    Some(repo.parent()?.join(bundle).join(name))
}

/// 검증 → 자리 확보 → `git worktree add -b`. git 은 `repo` 에서 돌고, 폴더는 `location_root` 옆 묶음 폴더에 둔다.
/// 등록은 하지 않는다(호출부 몫). 만든 폴더 경로를 돌려준다.
async fn git_worktree_add(
    repo: &Path,
    location_root: &Path,
    name: &str,
    base: Option<&str>,
) -> Result<PathBuf, IpcError> {
    if !worktree_name_shape_ok(name) {
        return Err(IpcError::new(ErrorCode::Io, text_git_net::worktree_name_invalid()));
    }
    let check = runner::run_git(
        Some(repo),
        &["check-ref-format", "--branch", name],
        runner::READ_TIMEOUT_SECS,
    )
    .await?;
    if check.code != 0 {
        return Err(IpcError::new(ErrorCode::Io, text_git_net::worktree_branch_name_invalid(name)));
    }
    let base = base.map(str::trim).filter(|b| !b.is_empty());
    if let Some(b) = base {
        // 기준은 git 인자 자리에 그대로 들어간다 — `-` 로 시작하면 옵션으로 읽힌다.
        if b.starts_with('-') {
            return Err(IpcError::new(ErrorCode::Io, text_git_net::worktree_base_invalid(b)));
        }
    }
    let root_str = location_root.display().to_string();
    let dir = worktree_dir_for(location_root, name)
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::worktree_location_unavailable(&root_str)))?;
    let dir_str = dir.display().to_string();
    // 덮어쓰지 않는다 — 남은 폴더가 있으면 사용자가 정리하게 둔다.
    if dir.exists() {
        return Err(IpcError::new(ErrorCode::AlreadyExists, text_git_net::worktree_folder_exists(&dir_str)));
    }
    if let Some(bundle) = dir.parent() {
        tokio::fs::create_dir_all(bundle).await.map_err(|e| {
            IpcError::new(
                ErrorCode::Io,
                text_git_net::worktree_bundle_create_failed(&bundle.display().to_string(), e),
            )
        })?;
    }
    let mut args = vec!["worktree", "add", "-b", name, dir_str.as_str()];
    if let Some(b) = base {
        args.push(b);
    }
    let out = runner::run_git(Some(repo), &args, runner::ACTION_TIMEOUT_SECS).await?;
    if out.code != 0 {
        return Err(IpcError::git(text_git_net::worktree_create_failed(), out.stderr));
    }
    Ok(dir)
}

/// 부모 폴더에서 `git worktree remove [--force]`. 수정·미추적 파일 거절은 `WorktreeDirty` 로 갈라 준다 —
/// 프런트가 그 코드에서만 "변경을 버리고 지우기"를 묻는다. 브랜치는 건드리지 않는다(병합 안 된 작업이 남아 있을 수 있다).
async fn git_worktree_remove(parent: &Path, child: &str, force: bool) -> Result<(), IpcError> {
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(child);
    let out = runner::run_git(Some(parent), &args, runner::ACTION_TIMEOUT_SECS).await?;
    if out.code == 0 {
        return Ok(());
    }
    // 사전 검사(worktree_changes) 뒤에 파일이 바뀐 경우의 안전망. runner 가 LC_ALL=C 로 돌려 문구가 영어로 고정된다.
    if out.stderr.contains("contains modified or untracked files") {
        return Err(worktree_dirty_error(out.stderr));
    }
    Err(IpcError::git(text_git_net::worktree_remove_failed(), out.stderr))
}

/// 비교용 경로 — 있으면 정규화, 없으면 구분자만 OS 것으로 맞춘다(git 은 Windows 에서도 `/` 로 쓴다).
fn comparable_dir(p: &Path) -> String {
    dunce::canonicalize(p)
        .unwrap_or_else(|_| p.components().collect())
        .display()
        .to_string()
}

/// git 이 이 워크트리를 아직 등록해 두고 있는가(`git worktree list --porcelain` 의 `worktree <경로>` 줄).
async fn git_worktree_registered(parent: &Path, child: &Path) -> Result<bool, IpcError> {
    let out = runner::run_git(Some(parent), &["worktree", "list", "--porcelain"], runner::READ_TIMEOUT_SECS).await?;
    if out.code != 0 {
        return Err(IpcError::git(text_git_net::worktree_remove_failed(), out.stderr));
    }
    let child = comparable_dir(child);
    Ok(out
        .stdout_str()
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .any(|p| same_project_path(&comparable_dir(Path::new(p.trim())), &child)))
}

/// 정리(세션·LSP·워처) 뒤의 디스크 지우기. 늦게 뜬 셸처럼 정리 뒤에 폴더를 쥔 프로세스가 있으면 git 은
/// 파일을 다 지우고 등록도 뺀 채 폴더 하나만 못 지우고 실패한다(`failed to delete … Permission denied`).
/// 그때 Err 로 돌아가면 빈 폴더를 가리키는 프로젝트가 남고, 등록이 없어 다시 지우기도 영영 거절된다 — 그래서
/// 한 번 더 닫고(`reclose`) git 이 아직 아는지 보고, 모르면 git 쪽은 끝난 것으로 치고 남은 빈 폴더만 치운다.
async fn worktree_remove_from_disk(
    parent: &Path,
    child: &Path,
    force: bool,
    reclose: impl Fn(),
) -> Result<(), IpcError> {
    let child_str = child.display().to_string();
    match git_worktree_remove(parent, &child_str, force).await {
        Ok(()) => return Ok(()),
        Err(e) if e.code == ErrorCode::WorktreeDirty => return Err(e),
        Err(_) => {}
    }
    reclose();
    tokio::time::sleep(Duration::from_millis(700)).await;
    if git_worktree_registered(parent, child).await? {
        return git_worktree_remove(parent, &child_str, force).await.map_err(folder_in_use_message);
    }
    // 빈 폴더만 지운다(remove_dir) — 무엇이 남았든 재귀로 지우지 않는다.
    for attempt in 0..3 {
        match std::fs::remove_dir(child) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) if attempt == 2 => {
                log::warn!("[worktree] git 은 워크트리를 지웠지만 폴더가 남았다 {}: {e}", child.display());
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(300)).await,
        }
    }
    Ok(())
}

/// 다른 프로세스가 폴더를 쥐어 지우지 못한 경우는 git 문구 대신 그 사실을 말한다(stderr 는 그대로 싣는다).
fn folder_in_use_message(mut e: IpcError) -> IpcError {
    if e.stderr.as_deref().is_some_and(|s| s.contains("Permission denied")) {
        e.message = text_git_net::worktree_folder_in_use().to_string();
    }
    e
}

fn worktree_dirty_error(detail: String) -> IpcError {
    IpcError {
        code: ErrorCode::WorktreeDirty,
        message: text_git_net::worktree_has_changes().to_string(),
        stderr: Some(detail),
    }
}

/// 워크트리의 수정·미추적 파일 목록(`git status --porcelain`, 비면 깨끗함). `git worktree remove` 가 거절 판정에
/// 쓰는 것과 같은 검사다 — 지우기가 터미널·LSP 를 닫기 **전에** 물어, 거절될 지우기가 에이전트 세션을 죽이지 않게 한다.
async fn worktree_changes(dir: &Path) -> Result<String, IpcError> {
    let out = runner::run_git(
        Some(dir),
        &["status", "--porcelain", "--ignore-submodules=none"],
        runner::STATUS_TIMEOUT_SECS,
    )
    .await?;
    if out.code != 0 {
        return Err(IpcError::git(text_git_net::worktree_remove_failed(), out.stderr));
    }
    Ok(out.stdout_str())
}

/// 지울 수 있는 워크트리인가 — `worktree_parents` 에 있는 자식만. 부모·일반 레포를 지우는 사고를 구조로 막는다.
/// (자식, 부모) 프로젝트를 돌려준다.
fn removable_worktree(projects: &[Project], project_id: &str) -> Result<(Project, Project), IpcError> {
    let parents = worktree_parent_map(projects);
    let not_worktree = || IpcError::new(ErrorCode::Io, text_git_net::worktree_remove_not_worktree());
    let parent_id = parents.get(project_id).ok_or_else(not_worktree)?;
    let find = |id: &str| projects.iter().find(|p| p.id == id).cloned();
    match (find(project_id), find(parent_id)) {
        (Some(child), Some(parent)) => Ok((child, parent)),
        _ => Err(not_worktree()),
    }
}

/// `worktree_create` 본문 — MCP 도구(설계 §4.2)도 이 함수를 부른다.
pub async fn worktree_create_in(
    app: &AppHandle,
    state: &AppState,
    project_id: &str,
    name: &str,
    base: Option<&str>,
) -> Result<Project, IpcError> {
    let repo = projects_snapshot(state)
        .into_iter()
        .find(|p| p.id == project_id)
        .map(|p| PathBuf::from(p.path))
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_git_net::project_not_found()))?;
    // 워크트리에서 또 만들면 자리는 원래 레포 옆 묶음 폴더로 — `<워크트리>.worktrees` 가 꼬리를 물지 않게.
    // git 은 어느 워크트리에서 불러도 같은 저장소에 붙이므로 cwd 는 그대로 둔다(기준 생략 = 이 워크트리의 HEAD).
    let location_root = std::fs::read_to_string(repo.join(".git"))
        .ok()
        .and_then(|text| worktree_parent_dir(&text, &repo))
        .and_then(|dir| dunce::canonicalize(dir).ok())
        .unwrap_or_else(|| repo.clone());
    let dir = git_worktree_add(&repo, &location_root, name, base).await?;
    super::projects::add_project_in(app, state, &dir.display().to_string()).await
}

#[tauri::command(async)]
pub async fn worktree_create(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    name: String,
    base: Option<String>,
) -> Result<Project, IpcError> {
    worktree_create_in(&app, state.inner(), &project_id, &name, base.as_deref()).await
}

#[tauri::command(async)]
pub async fn worktree_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    force: bool,
) -> Result<(), IpcError> {
    let state = state.inner();
    let (child, parent) = removable_worktree(&projects_snapshot(state), &project_id)?;
    // 거절될 지우기면 아무것도 닫지 않는다 — 확인 창에서 취소하면 워크트리의 에이전트 세션이 그대로 살아 있어야 한다.
    if !force {
        let changes = worktree_changes(Path::new(&child.path)).await?;
        if !changes.trim().is_empty() {
            return Err(worktree_dirty_error(changes));
        }
    }
    // 폴더를 쥔 것을 먼저 놓는다 — PTY 셸·언어 서버의 CWD 와 워처의 디렉터리 핸들이 남으면 Windows 에서
    // 삭제가 EPERM 으로 굳거나 폴더가 삭제 대기로 남는다(e2e 픽스처에서 겪은 그 누수).
    super::terminal::close_project_sessions(state, &project_id);
    super::lsp::stop_project_sessions(state, &project_id);
    crate::watcher::unregister(&app, &project_id);
    // ponytail: 두 정리 함수는 종료를 스레드로 던지고 바로 돌아온다(유예 최대 300ms). 완료 신호가 없어
    // 고정 대기로 기다린다 — 여전히 EPERM 이 나면 terminate 완료를 기다릴 채널을 만든다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let reclose = || {
        super::terminal::close_project_sessions(state, &project_id);
        super::lsp::stop_project_sessions(state, &project_id);
    };
    let removed = worktree_remove_from_disk(Path::new(&parent.path), Path::new(&child.path), force, reclose).await;
    if let Err(e) = removed {
        // 지우지 못했으면 프로젝트는 그대로 남는다 — 감시도 되돌려 놔야 상태가 계속 갱신된다.
        let watch_app = app.clone();
        std::thread::spawn(move || crate::watcher::register(&watch_app, &child));
        return Err(e);
    }
    super::projects::remove_project_in(&app, state, &project_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_parent_dir_reads_worktree_shape_only() {
        let repo = Path::new("/w/feat");
        // ① 워크트리 꼴(절대 경로) → 부모 작업 폴더
        assert_eq!(
            worktree_parent_dir("gitdir: /r/main/.git/worktrees/feat\n", repo),
            Some(PathBuf::from("/r/main"))
        );
        // Windows git 은 슬래시로 쓴다 — Path 는 두 구분자를 다 받는다.
        #[cfg(windows)]
        assert_eq!(
            worktree_parent_dir("gitdir: F:/gitpervisor/.git/worktrees/auth-pr-1", repo),
            Some(PathBuf::from("F:/gitpervisor"))
        );
        // ② 상대 경로 → repo 기준으로 붙인다(정규화는 호출부의 canonicalize 몫)
        assert_eq!(
            worktree_parent_dir("gitdir: ../main/.git/worktrees/feat", repo),
            Some(repo.join("../main"))
        );
        // ③ 서브모듈 꼴 → None
        assert_eq!(worktree_parent_dir("gitdir: ../.git/modules/x", repo), None);
        // ④ bare 레포의 워크트리 → None(부모 작업 폴더가 없다)
        assert_eq!(worktree_parent_dir("gitdir: /r/main.git/worktrees/feat", repo), None);
        // ⑤ 빈 값·쓰레기 → None
        assert_eq!(worktree_parent_dir("gitdir:   \n", repo), None);
        assert_eq!(worktree_parent_dir("", repo), None);
        assert_eq!(worktree_parent_dir("쓰레기", repo), None);
    }

    #[test]
    fn worktree_name_shape_rejects_paths_dots_and_dashes() {
        for ok in ["auth-pr-1", "feat_x", "a.b", "한글"] {
            assert!(worktree_name_shape_ok(ok), "{ok} 는 통과");
        }
        for bad in ["", "a/b", "a\\b", ".", "..", "a..b", " a", "a ", ".a", "a.", "-a"] {
            assert!(!worktree_name_shape_ok(bad), "{bad:?} 는 거절");
        }
    }

    #[test]
    fn worktree_dir_sits_next_to_repo() {
        assert_eq!(
            worktree_dir_for(Path::new("/f/gitpervisor"), "auth-pr-1"),
            Some(PathBuf::from("/f/gitpervisor.worktrees/auth-pr-1"))
        );
        assert_eq!(worktree_dir_for(Path::new("/"), "x"), None, "루트 레포는 자리가 없다");
    }

    async fn git_ok(dir: &Path, args: &[&str]) -> String {
        let out = runner::run_git(Some(dir), args, runner::ACTION_TIMEOUT_SECS)
            .await
            .unwrap_or_else(|e| panic!("git {args:?} 실행 실패: {e}"));
        assert_eq!(out.code, 0, "git {args:?} @{}: {}", dir.display(), out.stderr);
        out.stdout_str()
    }

    fn project(id: &str, path: &Path) -> Project {
        Project {
            id: id.to_string(),
            name: id.to_string(),
            path: dunce::canonicalize(path).unwrap().display().to_string(),
            order: 0,
            added_at: String::new(),
            logo: None,
            tags: Vec::new(),
        }
    }

    /// `<root>/main` 에 커밋 하나짜리 레포. root 는 tempdir — temp_dir() 아래 고유 폴더라 drop 때 그 폴더만 지운다.
    async fn init_repo(root: &Path) -> PathBuf {
        let repo = root.join("main");
        std::fs::create_dir_all(&repo).unwrap();
        git_ok(&repo, &["init", "-b", "main"]).await;
        git_ok(&repo, &["config", "user.email", "t@t"]).await;
        git_ok(&repo, &["config", "user.name", "t"]).await;
        git_ok(&repo, &["config", "commit.gpgsign", "false"]).await;
        std::fs::write(repo.join("a.txt"), "x\n").unwrap();
        git_ok(&repo, &["add", "-A"]).await;
        git_ok(&repo, &["commit", "-m", "init"]).await;
        repo
    }

    /// 정리 뒤에 폴더를 쥔 프로세스(늦게 뜬 셸 등)가 있어도 지우기는 성공으로 끝나야 한다 — git 은 파일과 등록을
    /// 이미 지웠으므로 Err 로 돌아가면 빈 폴더를 가리키는 다시 지울 수도 없는 프로젝트가 남는다.
    #[cfg(windows)]
    #[tokio::test]
    async fn worktree_remove_succeeds_while_folder_is_held() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path()).await;
        let wt = git_worktree_add(&repo, &repo, "held", None).await.unwrap();
        // 폴더를 CWD 로 쥐기만 하는 자식 — Windows 는 프로세스의 현재 폴더를 지우지 못하게 한다.
        let mut holder = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .current_dir(&wt)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let result = worktree_remove_from_disk(&repo, &wt, true, || {}).await;
        let registered = git_worktree_registered(&repo, &wt).await.unwrap();
        let leftover = std::fs::read_dir(&wt).map(|d| d.count()).unwrap_or(0);
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(result.is_ok(), "폴더를 쥔 프로세스가 있어도 성공: {:?}", result.err());
        assert!(!registered, "git worktree list 에 남지 않는다");
        assert_eq!(leftover, 0, "폴더는 비어 있거나 없다");
    }

    /// 실제 git 으로 만들기 → 부모 관계 → 고친 채 지우기 거절 → force 로 지우기(브랜치는 남음) → 부모는 거절.
    #[tokio::test]
    async fn worktree_create_and_remove_on_real_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path()).await;

        // git 이 거절하는 이름(모양 검사는 통과)
        for bad in ["a~b", "a b", "x.lock", "a:b"] {
            let e = git_worktree_add(&repo, &repo, bad, None).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Io, "{bad:?} 는 거절: {}", e.message);
        }
        assert!(git_worktree_add(&repo, &repo, "feat", Some("--force")).await.is_err(), "- 로 시작하는 기준 거절");

        // 만들기 → 폴더와 `.git` 파일
        let dir = git_worktree_add(&repo, &repo, "feat", None).await.unwrap();
        assert_eq!(dir, tmp.path().join("main.worktrees").join("feat"));
        assert!(dir.join(".git").is_file(), "워크트리의 .git 은 파일");
        assert!(dir.join("a.txt").is_file());
        // 같은 이름 다시 → 덮어쓰지 않는다
        let again = git_worktree_add(&repo, &repo, "feat", None).await.unwrap_err();
        assert_eq!(again.code, ErrorCode::AlreadyExists);

        // 부모 관계 — 등록된 프로젝트끼리
        let projects = vec![project("parent", &repo), project("child", &dir)];
        let map = worktree_parent_map(&projects);
        assert_eq!(map.get("child").map(String::as_str), Some("parent"));
        assert_eq!(map.len(), 1, "부모는 자식이 아니다");

        // 부모·없는 id 는 지우기 거절
        assert!(removable_worktree(&projects, "parent").is_err());
        assert!(removable_worktree(&projects, "nope").is_err());
        let (child, parent) = removable_worktree(&projects, "child").unwrap();

        // 정리 전 사전 검사 — 깨끗하면 비고, 미추적 파일·고친 파일은 각각 잡는다.
        assert!(worktree_changes(&dir).await.unwrap().trim().is_empty(), "깨끗한 워크트리");
        std::fs::write(dir.join("new.txt"), "untracked\n").unwrap();
        assert!(!worktree_changes(&dir).await.unwrap().trim().is_empty(), "미추적 파일은 변경");
        std::fs::remove_file(dir.join("new.txt")).unwrap();
        assert!(worktree_changes(&dir).await.unwrap().trim().is_empty(), "되돌리면 다시 깨끗");

        // 고친 채 지우기 → 거절 · 폴더 남음
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        assert!(!worktree_changes(&dir).await.unwrap().trim().is_empty(), "고친 파일은 변경");
        let e = git_worktree_remove(Path::new(&parent.path), &child.path, false).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::WorktreeDirty, "{}", e.message);
        assert!(dir.exists(), "거절이면 폴더가 남는다");

        // force → 폴더 없음 · 브랜치 남음
        git_worktree_remove(Path::new(&parent.path), &child.path, true).await.unwrap();
        assert!(!dir.exists(), "force 면 폴더가 없어진다");
        let branches = git_ok(&repo, &["branch", "--list", "feat"]).await;
        assert!(branches.contains("feat"), "브랜치는 남는다: {branches:?}");
        assert!(worktree_parent_map(&projects).is_empty(), "지운 뒤엔 관계도 없다");
    }
}
