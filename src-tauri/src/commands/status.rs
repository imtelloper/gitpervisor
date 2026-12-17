use std::path::{Path, PathBuf};

use tauri::State;

use crate::error::{ErrorCode, IpcError};
use crate::git::parse_status::parse_porcelain_v2;
use crate::git::runner;
use crate::git::types::{RepoOpState, RepoStatus};
use crate::i18n::text_git_net;
use crate::state::AppState;

/// 전 프로젝트 상태를 단일 invoke로 일괄 조회한다.
///
/// 페이지 로드 직후 다수의 동시 invoke 응답이 유실되는 WebView2 이슈를 피하면서
/// (요청 1개 = 응답 1개), 레포별 git 실행은 백엔드에서 병렬로 유지한다 (NF1).
#[tauri::command]
pub async fn get_statuses(
    state: State<'_, AppState>,
    project_ids: Vec<String>,
) -> Result<Vec<RepoStatus>, IpcError> {
    let targets: Vec<(String, Option<PathBuf>)> = {
        let projects = state.projects.read().unwrap_or_else(|e| e.into_inner());
        project_ids
            .into_iter()
            .map(|id| {
                let path = projects
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| PathBuf::from(&p.path));
                (id, path)
            })
            .collect()
    };

    let futures = targets.into_iter().map(|(id, path)| async move {
        match path {
            None => vec![RepoStatus::with_error(&id, ErrorCode::NotFound, text_git_net::project_not_found())],
            Some(path) => statuses_for_project(&id, &path).await,
        }
    });

    // 동시 실행 제한(`buffer_unordered(4)`)을 넣어 봤다가 **효과가 없어서** 되돌렸다.
    //
    // 실측(2026-08-04, 이 머신, 프로젝트 21개, watcher 인덱싱이 끝나 정착한 뒤 5회 중앙값):
    //   - 무제한(현재): 22.5초 (4.5~31.4초)
    //   - 동시 4개 제한: 27.1초 (22~53초)
    // 편차가 중앙값 차이보다 훨씬 커서 둘을 구분할 수 없다. 처음엔 무제한이 3.1초로 나와
    // "제한이 9배 느리다"고 판단했는데, 그 3.1초는 캐시가 유난히 따뜻할 때 잡힌 값이었다
    // — 이 워크로드에서 A/B를 할 때는 캐시 상태를 반드시 통제해야 한다.
    //
    // **진짜 문제는 동시성이 아니라 절대 시간이다**: 21개 프로젝트 status에 20~30초가 걸린다.
    // 지배 요인은 거대 트리(수천 디렉토리)에 대한 `git status --untracked-files=all`의 IO와,
    // 레포마다 추가로 도는 `rev-parse --git-dir`(detect_op_state)다. 고치려면 동시성 조절이
    // 아니라 그쪽(호출 횟수·범위)을 손봐야 한다.
    //
    // 각 프로젝트는 자기 status + (있으면) 임베디드 저장소 status들을 반환한다 — 평탄화해 한 배열로.
    let mut statuses: Vec<RepoStatus> = futures::future::join_all(futures)
        .await
        .into_iter()
        .flatten()
        .collect();

    // 배경 fetch freshness 조인(태스크 04 §3.5) — 별도 조회 invoke 없이 배치에 실어 보낸다.
    // 스케줄 대상은 최상위뿐이라 중첩(합성 id) status는 자연히 None으로 남는다.
    {
        let freshness = state.freshness.read().unwrap_or_else(|e| e.into_inner());
        for s in statuses.iter_mut() {
            if let Some(f) = freshness.get(&s.project_id) {
                s.last_fetch_at = f.last_checked_at.clone();
                s.fetch_error = f.error.clone();
            }
        }
    }
    Ok(statuses)
}

/// 한 프로젝트에 대해: 자기 status + 그 안에서 발견한 모든 임베디드(중첩) 저장소들의 status를
/// 반환한다. 임베디드 저장소는 자체 `.git`을 가진, 서브모듈로 등록되지 않은 폴더로,
/// `git status -uall`도 내부를 재귀하지 않고 `? dir/` 한 줄로만 보고한다(그래서 예전엔 Changes에
/// 폴더 한 줄만 떴다). 이를 감지해 별도 저장소처럼 상태를 조회하고, 합성 id
/// `<outer_id>::<rel>` 를 부여한다 — project_path 가 이 id를 중첩 경로로 되풀어, 기존의 모든
/// git 커맨드(stage/diff/commit 등)가 그대로 중첩 저장소를 대상으로 동작한다.
async fn statuses_for_project(outer_id: &str, root: &std::path::Path) -> Vec<RepoStatus> {
    /// 한 프로젝트에서 조회할 저장소(자기 + 중첩) 최대 개수 — 병적인 트리에서 폭주 방지.
    const MAX_REPOS: usize = 64;

    let mut out: Vec<RepoStatus> = Vec::new();
    // (합성 id, 절대 경로, outer 기준 상대경로(None=루트), 부모 id(None=루트))
    let mut queue: Vec<(String, PathBuf, Option<String>, Option<String>)> =
        vec![(outer_id.to_string(), root.to_path_buf(), None, None)];

    while let Some((id, abs, rel, parent)) = queue.pop() {
        if out.len() >= MAX_REPOS {
            break;
        }
        let mut status = status_of(&id, &abs).await;
        status.parent_id = parent;
        status.rel_path = rel.clone();

        // untracked 중 임베디드 저장소(`dir/` + 내부 `.git` 존재)를 골라내 outer 목록에서 제거하고
        // 별도 저장소로 큐에 넣는다.
        let mut keep = Vec::with_capacity(status.untracked.len());
        for entry in std::mem::take(&mut status.untracked) {
            let sub = entry.path.strip_suffix('/');
            if let Some(sub) = sub {
                if abs.join(sub).join(".git").exists() {
                    let rel_from_outer = match &rel {
                        Some(r) => format!("{r}/{sub}"),
                        None => sub.to_string(),
                    };
                    let child_id = format!("{outer_id}::{rel_from_outer}");
                    let child_abs = abs.join(sub);
                    queue.push((child_id, child_abs, Some(rel_from_outer), Some(id.clone())));
                    continue;
                }
            }
            keep.push(entry);
        }
        status.untracked = keep;
        out.push(status);
    }

    // 루트(out[0])에 하위 임베디드 저장소들의 변경 총합을 적재한다 — 사이드바 점/뱃지가
    // "이 프로젝트 안 중첩 저장소에 변경 있음"을 반영하도록.
    if !out.is_empty() {
        let nested: u32 = out.iter().skip(1).map(count_changes).sum();
        out[0].nested_changes = nested;
    }
    out
}

/// 한 저장소의 작업트리 변경 개수(staged+unstaged+untracked+conflicted).
fn count_changes(s: &RepoStatus) -> u32 {
    (s.staged.len() + s.unstaged.len() + s.untracked.len() + s.conflicted.len()) as u32
}

/// 한 레포의 상태 조회. 실패는 RepoStatus.error로 표현한다 (사이드바 회색 상태).
async fn status_of(project_id: &str, path: &Path) -> RepoStatus {
    if !path.is_dir() {
        return RepoStatus::with_error(
            project_id,
            ErrorCode::NotFound,
            text_git_net::project_path_not_found(),
        );
    }

    let out = match runner::run_git(
        Some(path),
        // --untracked-files=all: 새 폴더를 한 줄("? src/")로 접지 말고 그 안의 파일을 모두
        // 개별 나열한다(git 기본 normal은 폴더만 보고 → Changes에 폴더가 파일처럼 한 줄로 뜸).
        // .gitignore된 경로는 여전히 제외되므로 node_modules 등은 나열되지 않는다.
        &["status", "--porcelain=v2", "--branch", "--untracked-files=all", "-z"],
        runner::STATUS_TIMEOUT_SECS,
    )
    .await
    {
        Ok(out) => out,
        Err(e) => return RepoStatus::with_error(project_id, e.code, e.message),
    };
    if out.code != 0 {
        let message = match crate::commands::projects::dubious_ownership_repo_path(&out.stderr) {
            Some(repo) => text_git_net::git_status_untrusted_repo(&repo),
            None => text_git_net::git_status_failed(out.stderr.trim()),
        };
        return RepoStatus::with_error(project_id, ErrorCode::GitError, message);
    }

    let mut status = RepoStatus::empty(project_id);
    parse_porcelain_v2(&out.stdout, &mut status);
    status.op_state = detect_op_state(path).await;
    status
}

/// `.git` 의 실제 위치 — **git 프로세스를 띄우지 않고** 규약으로만 푼다.
///
/// 규약(git 문서 gitrepository-layout): `<repo>/.git` 이 디렉터리면 그게 git dir 이고,
/// 파일이면 첫 줄이 `gitdir: <경로>`(워크트리·서브모듈)다. 경로는 절대일 수도, repo 기준
/// 상대일 수도 있다. 둘 다 아니면(레포가 아니거나 읽기 실패) None.
async fn resolve_git_dir(repo: &Path) -> Option<PathBuf> {
    let dot = repo.join(".git");
    let meta = tokio::fs::metadata(&dot).await.ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    let text = tokio::fs::read_to_string(&dot).await.ok()?;
    gitdir_from_dot_git_text(&text, repo)
}

/// `.git` **파일** 내용(`gitdir: <경로>`)의 해석 — `resolve_git_dir` 와 워크트리 부모 계산(worktree.rs)이 같이 쓴다.
pub(super) fn gitdir_from_dot_git_text(text: &str, repo: &Path) -> Option<PathBuf> {
    let rest = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    if rest.is_empty() {
        return None;
    }
    let p = PathBuf::from(rest);
    Some(if p.is_relative() { repo.join(p) } else { p })
}

/// merge/rebase/cherry-pick/bisect 진행 중인지 .git 디렉토리 마커 파일로 감지.
///
/// **git 을 띄우지 않는다.** 예전엔 `rev-parse --git-dir` 로 물었는데, 레포마다 도는 바람에
/// status 배치의 프로세스 수가 두 배였다(위 주석의 21개 22.5초 실측에서 지목된 그 절반).
/// 어차피 그 답으로 하는 일은 마커 **파일 존재 확인**뿐이라 `.git` 위치만 알면 된다.
async fn detect_op_state(repo: &Path) -> RepoOpState {
    let Some(git_dir) = resolve_git_dir(repo).await else {
        return RepoOpState::Normal;
    };

    if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        RepoOpState::Rebasing
    } else if git_dir.join("MERGE_HEAD").exists() {
        RepoOpState::Merging
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        RepoOpState::CherryPicking
    } else if git_dir.join("BISECT_LOG").exists() {
        RepoOpState::Bisecting
    } else {
        RepoOpState::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn sh(dir: &Path, args: &[&str]) {
        let out = runner::run_git(Some(dir), args, 30).await.unwrap();
        assert_eq!(out.code, 0, "git {args:?} 실패: {}", out.stderr);
    }

    async fn init(dir: &Path) {
        sh(dir, &["init", "-b", "main"]).await;
        sh(dir, &["config", "user.email", "t@t"]).await;
        sh(dir, &["config", "user.name", "t"]).await;
    }

    /// 자체 `.git`을 가진(서브모듈 아님) 폴더는 outer의 untracked 한 줄에서 빠지고,
    /// 합성 id `<outer>::<rel>` 를 가진 별도 status로 나온다.
    #[tokio::test]
    async fn embedded_repo_becomes_nested_status() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        init(root).await;
        std::fs::write(root.join("top.txt"), "a").unwrap();
        sh(root, &["add", "top.txt"]).await;
        sh(root, &["commit", "-m", "init"]).await;
        std::fs::write(root.join("top.txt"), "b").unwrap(); // outer 워크트리 변경

        // 하위 폴더 안 임베디드 저장소 (자체 .git)
        let sub = root.join("vendor").join("lib");
        std::fs::create_dir_all(&sub).unwrap();
        init(&sub).await;
        std::fs::write(sub.join("inner.txt"), "x").unwrap();

        let out = statuses_for_project("proj1", root).await;
        assert_eq!(out.len(), 2, "최상위 + 임베디드 저장소 = 2개 status");

        let top = out.iter().find(|s| s.project_id == "proj1").unwrap();
        assert!(top.parent_id.is_none());
        assert_eq!(top.unstaged.len(), 1, "top.txt 워크트리 변경");
        assert!(
            top.untracked.iter().all(|c| !c.path.contains("vendor")),
            "임베디드 폴더는 outer untracked에서 빠져야 한다"
        );
        assert!(top.nested_changes >= 1, "중첩 변경 총합 반영");

        let nested = out.iter().find(|s| s.parent_id.is_some()).unwrap();
        assert_eq!(nested.project_id, "proj1::vendor/lib");
        assert_eq!(nested.parent_id.as_deref(), Some("proj1"));
        assert_eq!(nested.rel_path.as_deref(), Some("vendor/lib"));
        assert_eq!(nested.branch.as_deref(), Some("main"));
        assert!(
            nested.untracked.iter().any(|c| c.path == "inner.txt"),
            "임베디드 저장소의 새 파일은 그 저장소 untracked로 잡힌다"
        );
    }

    /// `rev-parse --git-dir` 을 없앤 자리 — 세 모양(디렉터리·상대 gitdir·절대 gitdir)과
    /// "레포가 아님"을 규약만으로 가려야 한다. 틀리면 병합/리베이스 배지가 조용히 안 뜬다.
    #[tokio::test]
    async fn resolve_git_dir_handles_dir_file_and_absent() {
        let tmp = tempfile::tempdir().unwrap();

        // ① 보통 레포 — .git 이 디렉터리
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(plain.join(".git")).unwrap();
        assert_eq!(resolve_git_dir(&plain).await, Some(plain.join(".git")));

        // ② 워크트리·서브모듈 — .git 이 `gitdir: <상대경로>` 파일
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../real/.git/worktrees/wt\n").unwrap();
        assert_eq!(
            resolve_git_dir(&wt).await,
            Some(wt.join("../real/.git/worktrees/wt")),
            "상대 gitdir 은 repo 기준으로 붙인다"
        );

        // ③ 절대 경로 gitdir
        let abs_target = tmp.path().join("elsewhere");
        let abs = tmp.path().join("abs");
        std::fs::create_dir_all(&abs).unwrap();
        std::fs::write(abs.join(".git"), format!("gitdir: {}\n", abs_target.display())).unwrap();
        assert_eq!(resolve_git_dir(&abs).await, Some(abs_target));

        // ④ 레포가 아니다 / 내용이 이상하다 → None(호출부는 Normal 로 떨어진다)
        let bare = tmp.path().join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(resolve_git_dir(&bare).await, None);
        std::fs::write(bare.join(".git"), "쓰레기\n").unwrap();
        assert_eq!(resolve_git_dir(&bare).await, None);
        std::fs::write(bare.join(".git"), "gitdir:   \n").unwrap();
        assert_eq!(resolve_git_dir(&bare).await, None, "빈 gitdir 은 거절");
    }

    /// 실제 레포에서 rebase 마커를 직접 만들어, git 없이도 op_state 가 잡히는지 본다.
    #[tokio::test]
    async fn detect_op_state_reads_markers_without_git() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        init(root).await;
        assert_eq!(detect_op_state(root).await, RepoOpState::Normal);

        std::fs::create_dir_all(root.join(".git").join("rebase-merge")).unwrap();
        assert_eq!(detect_op_state(root).await, RepoOpState::Rebasing);
        std::fs::remove_dir_all(root.join(".git").join("rebase-merge")).unwrap();

        std::fs::write(root.join(".git").join("MERGE_HEAD"), "x").unwrap();
        assert_eq!(detect_op_state(root).await, RepoOpState::Merging);
    }
}
