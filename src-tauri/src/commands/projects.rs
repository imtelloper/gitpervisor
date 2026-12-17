use std::path::{Component, Path, PathBuf};

use tauri::{AppHandle, State};

use crate::error::{ErrorCode, IpcError};
use crate::git::runner;
use crate::git::types::Project;
use crate::i18n::text_files;
use crate::state::{self, AppState};

/// 즐겨찾기 폴더를 가상 프로젝트로 쓰는 id 접두 — TS `favProjectId`(lib/floating.ts)와 같은 값.
pub(crate) const FAV_PROJECT_PREFIX: &str = "fav:";

/// 프로젝트 id → 저장소 경로.
///
/// 임베디드(중첩) 저장소는 `<outer_id>::<rel>` 형태의 합성 id를 쓴다(status.rs 참조).
/// `::`가 있으면 outer 프로젝트 경로에 상대경로를 이어 붙여 중첩 저장소 경로를 돌려준다 —
/// 이 덕분에 stage/unstage/discard/commit/diff/log 등 모든 git 커맨드가 별도 코드 없이
/// 중첩 저장소를 대상으로 동작한다. 프로젝트 id(uuid)는 `::`를 포함하지 않으므로 첫 `::`로 가른다.
pub(crate) fn project_path(
    state: &State<'_, AppState>,
    project_id: &str,
) -> Result<PathBuf, IpcError> {
    // 폴더 창(즐겨찾기 폴더)에서 연 파일을 앱 뷰어(동영상·PDF·코드·이미지)로 보려면 프로젝트 id 가 필요하다 —
    // `fav:<폴더 절대경로>` 를 가상 프로젝트로 받는다. 울타리는 폴더 창의 목록·읽기와 **같은** 판정
    // (favorites::allowed — 등록한 즐겨찾기 폴더 또는 등록된 프로젝트의 하위, .git 제외)이라 새로 열리는 범위는 없다.
    if let Some(dir) = project_id.strip_prefix(FAV_PROJECT_PREFIX) {
        let root = super::favorites::allowed(state, dir)?;
        if !root.is_dir() {
            return Err(IpcError::new(ErrorCode::NotFound, crate::i18n::text_git_net::project_path_not_found()));
        }
        return Ok(root);
    }
    if let Some((outer_id, rel)) = project_id.split_once("::") {
        let base = lookup_path(state, outer_id)?;
        return resolve_nested(&base, rel);
    }
    lookup_path(state, project_id)
}

fn lookup_path(state: &State<'_, AppState>, project_id: &str) -> Result<PathBuf, IpcError> {
    let projects = state.projects.read().unwrap_or_else(|e| e.into_inner());
    projects
        .iter()
        .find(|p| p.id == project_id)
        .map(|p| PathBuf::from(&p.path))
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, crate::i18n::text_git_net::project_not_found()))
}

/// 중첩 저장소 경로 해석 + 컨테인먼트 가드. rel은 우리 자신의 git status 출력에서 오지만,
/// 방어적으로 절대경로·`..` 이탈을 막고 정규화 후 base 안에 있는지 확인한다.
fn resolve_nested(base: &Path, rel: &str) -> Result<PathBuf, IpcError> {
    let relp = Path::new(rel);
    // RootDir까지 막는다 — Windows에서 "/x"는 is_absolute()가 false지만 join 시 드라이브 루트로
    // 튀어 컨테인먼트를 우회할 수 있다(Component::RootDir로 확실히 차단).
    if rel.is_empty()
        || relp.is_absolute()
        || relp.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return Err(IpcError::new(
            ErrorCode::NotFound,
            text_files::nested_repo_path_invalid(),
        ));
    }
    let joined = base.join(relp);
    // 존재하면 정규화해 base 컨테인먼트를 확인한다. 정규화 실패(경로 없음 등)면 렉시컬 결과를
    // 그대로 쓴다 — 위에서 `..`/절대경로를 이미 배제해 base 밖으로 나갈 수 없다.
    match (dunce::canonicalize(&joined), dunce::canonicalize(base)) {
        (Ok(j), Ok(b)) => {
            if j.starts_with(&b) {
                Ok(j)
            } else {
                Err(IpcError::new(
                    ErrorCode::NotFound,
                    text_files::nested_repo_path_escapes(),
                ))
            }
        }
        _ => Ok(joined),
    }
}

#[tauri::command(async)]
pub fn list_projects(state: State<'_, AppState>) -> Vec<Project> {
    let mut projects = state.projects.read().unwrap_or_else(|e| e.into_inner()).clone();
    projects.sort_by_key(|p| p.order);
    projects
}

/// 프로젝트 폴더 경로 정규화 — git 레포면 서브디렉토리를 골라도 레포 루트로,
/// 이어서 canonicalize. 비-git 폴더는 초안 단계로 그대로 허용(사용자가 나중에 `git init`하면
/// watcher가 .git 생성을 감지해 상태가 자동 갱신된다). (정규화된 경로, 폴더 이름)을 돌려준다.
/// add_project / update_project_path 공용.
async fn normalize_project_dir(path: &str) -> Result<(String, String), IpcError> {
    let dir = PathBuf::from(path);
    if !dir.is_dir() {
        return Err(IpcError::new(
            ErrorCode::NotFound,
            text_files::project_folder_not_found(path),
        ));
    }
    let mut toplevel = runner::run_git(
        Some(&dir),
        &["rev-parse", "--show-toplevel"],
        runner::READ_TIMEOUT_SECS,
    )
    .await;
    // 소유자를 기록하지 않는 드라이브(exFAT·FAT32)나 다른 계정 소유 폴더는 git 이 "dubious ownership"으로
    // 모든 명령을 거부한다 — 사이드바가 "git status 실패"로 굳는다. 사용자가 이 폴더를 직접 골랐으니
    // 그 선택을 신뢰 표시로 보고 git 이 제안하는 그 경로를 safe.directory 에 한 번 등록한다.
    if let Ok(out) = &toplevel {
        if out.code != 0 {
            if let Some(repo) = dubious_ownership_repo_path(&out.stderr) {
                match runner::run_git(
                    None,
                    &["config", "--global", "--add", "safe.directory", &repo],
                    runner::READ_TIMEOUT_SECS,
                )
                .await
                {
                    Ok(added) if added.code == 0 => {
                        log::info!("safe.directory 등록: {repo}");
                        toplevel = runner::run_git(
                            Some(&dir),
                            &["rev-parse", "--show-toplevel"],
                            runner::READ_TIMEOUT_SECS,
                        )
                        .await;
                    }
                    // 등록 실패는 등록 자체를 막지 않는다 — status 가 신뢰 거부 안내를 그대로 보여 준다.
                    Ok(added) => log::warn!("safe.directory 등록 실패({repo}): {}", added.stderr.trim()),
                    Err(e) => log::warn!("safe.directory 등록 실패({repo}): {}", e.message),
                }
            }
        }
    }
    let target = match toplevel {
        Ok(out) if out.code == 0 => PathBuf::from(out.stdout_str().trim()),
        _ => dir.clone(),
    };
    let canonical = dunce::canonicalize(&target)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::path_normalize_failed(e)))?;
    let canonical_str = canonical.display().to_string();
    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| canonical_str.clone());
    Ok((canonical_str, name))
}

/// git 의 "detected dubious ownership in repository at '<경로>'" 에서 경로를 꺼낸다 — git 이 safe.directory 와
/// 비교하는 바로 그 문자열이라 직접 만든 경로(역슬래시 등)보다 확실하다. run_git 은 LC_ALL=C 라 문구가 번역되지 않는다.
pub(crate) fn dubious_ownership_repo_path(stderr: &str) -> Option<String> {
    let rest = stderr.split("dubious ownership in repository at '").nth(1)?;
    let path = &rest[..rest.find('\'')?];
    (!path.is_empty()).then(|| path.to_string())
}

#[tauri::command]
pub async fn add_project(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<Project, IpcError> {
    add_project_in(&app, state.inner(), &path).await
}

/// `add_project` 본문 — 워크트리 만들기(worktree.rs)도 같은 등록(중복 검사·저장·워처)을 탄다.
pub(crate) async fn add_project_in(
    app: &AppHandle,
    state: &AppState,
    path: &str,
) -> Result<Project, IpcError> {
    let (canonical_str, name) = normalize_project_dir(path).await?;

    let project = {
        let mut projects = state.projects.write().unwrap_or_else(|e| e.into_inner());
        if projects
            .iter()
            .any(|p| p.path.eq_ignore_ascii_case(&canonical_str))
        {
            return Err(IpcError::new(
                ErrorCode::DuplicateProject,
                text_files::project_already_registered(&canonical_str),
            ));
        }
        let order = projects.iter().map(|p| p.order + 1).max().unwrap_or(0);
        let project = Project {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            path: canonical_str,
            order,
            added_at: chrono::Utc::now().to_rfc3339(),
            logo: None,
            tags: Vec::new(),
        };
        projects.push(project.clone());
        project
    };

    state::save_projects(app, &state.projects.read().unwrap_or_else(|e| e.into_inner()))?;
    // 파일 감시 등록을 백그라운드로 — 거대 레포는 재귀 감시 + 캐시 인덱싱이 수 초 걸려
    // 추가 응답이 그만큼 늦어진다. 등록은 미루고 프로젝트를 즉시 반환한다.
    let watch_app = app.clone();
    let watch_project = project.clone();
    std::thread::spawn(move || {
        crate::watcher::register(&watch_app, &watch_project);
    });
    Ok(project)
}

/// 새로 만들 폴더 이름 하나로 쓸 수 있는가 — 빈 이름·경로 구분자·`.`·`..` 거부. 워크트리 이름(worktree.rs)도 같은 검사를 탄다.
pub(crate) fn is_plain_folder_name(name: &str) -> bool {
    !(name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name == "."
        || name == ".."
        || name.contains(".."))
}

/// 임의의 부모 디렉토리 아래에 새 프로젝트 폴더를 만든다(옵션으로 git init). 절대경로를 돌려주며,
/// 프론트가 이어서 add_project로 등록한다(등록·중복·watcher는 add_project가 처리 — DRY).
#[tauri::command]
pub async fn create_project_folder(
    parent_dir: String,
    name: String,
    git_init: bool,
) -> Result<String, IpcError> {
    // 1) 이름 검증 — 빈 이름·경로 구분자·. / .. 거부(프론트 validateName와 동형).
    let trimmed = name.trim();
    if !is_plain_folder_name(trimmed) {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_folder_name()));
    }
    // 2) 부모 디렉토리 존재 확인.
    let parent = PathBuf::from(&parent_dir);
    if !parent.is_dir() {
        return Err(IpcError::new(ErrorCode::NotFound, text_files::parent_folder_not_found()));
    }
    let dir = parent.join(trimmed);
    // 3) 폴더 생성(create_new 시맨틱 — 이미 있으면 AlreadyExists).
    match tokio::fs::create_dir(&dir).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(IpcError::new(
                ErrorCode::AlreadyExists,
                text_files::folder_same_name_exists(),
            ));
        }
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_files::folder_create_failed(e))),
    }
    // 4) 선택적 git init.
    if git_init {
        let out = runner::run_git(Some(&dir), &["init"], runner::ACTION_TIMEOUT_SECS).await?;
        if out.code != 0 {
            return Err(IpcError::git(text_files::git_init_failed(), out.stderr));
        }
    }
    // 5) 절대경로 반환(프론트가 add_project로 넘김).
    let canonical = dunce::canonicalize(&dir)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::path_normalize_failed(e)))?;
    Ok(canonical.display().to_string())
}

/// 프로젝트 폴더를 옮긴 뒤 등록 경로를 새 위치로 바꾼다 — id·순서·등록일·메모는 유지되고
/// 이름은 새 폴더명으로 갱신, watcher는 새 경로로 재등록한다.
#[tauri::command]
pub async fn update_project_path(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    path: String,
) -> Result<Project, IpcError> {
    let (canonical_str, name) = normalize_project_dir(&path).await?;

    let project = {
        let mut projects = state.projects.write().unwrap_or_else(|e| e.into_inner());
        if projects
            .iter()
            .any(|p| p.id != id && p.path.eq_ignore_ascii_case(&canonical_str))
        {
            return Err(IpcError::new(
                ErrorCode::DuplicateProject,
                text_files::project_already_registered(&canonical_str),
            ));
        }
        let Some(p) = projects.iter_mut().find(|p| p.id == id) else {
            return Err(IpcError::new(
                ErrorCode::NotFound,
                crate::i18n::text_git_net::project_not_found(),
            ));
        };
        p.path = canonical_str;
        p.name = name;
        p.clone()
    };

    state::save_projects(&app, &state.projects.read().unwrap_or_else(|e| e.into_inner()))?;
    // 옛 경로 감시 해제 후 새 경로로 재등록(add_project와 동일하게 백그라운드로).
    crate::watcher::unregister(&app, &id);
    let watch_app = app.clone();
    let watch_project = project.clone();
    std::thread::spawn(move || {
        crate::watcher::register(&watch_app, &watch_project);
    });
    Ok(project)
}

/// 사이드바 드래그로 정한 새 순서를 영속화한다 — 주어진 순서대로 order를 0..n 재할당.
/// 목록에 없는 id는 무시하고, ordered_ids에 빠진 프로젝트는 뒤로 보낸다(기존 상대순서 유지).
#[tauri::command]
pub fn reorder_projects(
    app: AppHandle,
    state: State<'_, AppState>,
    ordered_ids: Vec<String>,
) -> Result<(), IpcError> {
    {
        let mut projects = state.projects.write().unwrap_or_else(|e| e.into_inner());
        let rank: std::collections::HashMap<&str, u32> = ordered_ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i as u32))
            .collect();
        let tail = ordered_ids.len() as u32;
        for p in projects.iter_mut() {
            p.order = rank.get(p.id.as_str()).copied().unwrap_or(tail);
        }
    }
    state::save_projects(&app, &state.projects.read().unwrap_or_else(|e| e.into_inner()))
}

/// 태그 정규화 — 앞뒤 공백 제거, 빈 것 제거, 대소문자 무시 중복 제거(먼저 나온 표기를 남긴다).
/// "Work"와 "work"가 따로 남으면 사이드바에 같은 묶음이 두 번 생긴다.
fn normalize_project_tags(tags: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim();
        if t.is_empty() || out.iter().any(|o| o.to_lowercase() == t.to_lowercase()) {
            continue;
        }
        out.push(t.to_string());
    }
    out
}

/// 프로젝트 하나의 태그 집합을 통째로 바꾼다(사이드바 우클릭 › 태그 지정).
#[tauri::command(async)]
pub fn set_project_tags(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    tags: Vec<String>,
) -> Result<Project, IpcError> {
    let project = {
        let mut projects = state.projects.write().unwrap_or_else(|e| e.into_inner());
        let Some(p) = projects.iter_mut().find(|p| p.id == id) else {
            return Err(IpcError::new(
                ErrorCode::NotFound,
                crate::i18n::text_git_net::project_not_found(),
            ));
        };
        p.tags = normalize_project_tags(tags);
        p.clone()
    };
    state::save_projects(&app, &state.projects.read().unwrap_or_else(|e| e.into_inner()))?;
    Ok(project)
}

#[tauri::command]
pub fn remove_project(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), IpcError> {
    remove_project_in(&app, state.inner(), &id)
}

/// `remove_project` 본문 — 워크트리 지우기(worktree.rs)도 폴더를 지운 뒤 같은 정리 경로를 탄다.
pub(crate) fn remove_project_in(app: &AppHandle, state: &AppState, id: &str) -> Result<(), IpcError> {
    let removed_path = {
        let mut projects = state.projects.write().unwrap_or_else(|e| e.into_inner());
        let before = projects.len();
        // 제거 전에 경로를 확보한다 — 아래 프리뷰 서버 폐기가 이 경로를 기준으로 판정한다.
        let path = projects
            .iter()
            .find(|p| p.id == id)
            .map(|p| PathBuf::from(&p.path));
        projects.retain(|p| p.id != id);
        if projects.len() == before {
            return Err(IpcError::new(
                ErrorCode::NotFound,
                crate::i18n::text_git_net::project_not_found(),
            ));
        }
        path
    };
    crate::watcher::unregister(app, id);
    // 이 프로젝트의 PTY와 언어 서버를 거둔다. 프론트 `useRemoveProjectFull`에도 같은 정리가
    // 있지만, 이 커맨드를 직접 부르는 경로(e2e teardown 등)는 그 경로를 안 탄다. PTY 수명의
    // 단일 진실은 Rust이므로 여기가 정본이고 프론트 쪽은 중복 안전망이다(중복 호출은 무해 —
    // 없는 id에 no-op). 빠뜨리면 셸/언어 서버가 레포를 **CWD로 쥔 채** 살아남는다: 프로세스
    // CWD는 FILE_SHARE_DELETE 없이 열린 디렉터리 핸들이라 안의 파일만 지워지고 디렉터리가
    // 남아 그 경로를 영영 못 지운다(e2e 픽스처가 회차마다 쌓여 렌더러를 죽인 실제 원인).
    // 두 함수 모두 자기 맵 락을 놓은 뒤 비동기 종료를 던지므로 여기서 잡히는 락은 없다.
    super::terminal::close_project_sessions(state, id);
    super::lsp::stop_project_sessions(state, id);
    // 이 레포 하위를 서빙하던 로컬 HTML 프리뷰 서버를 폐기한다 — 안 하면 프로젝트를 제거한
    // 뒤에도 루프백으로 파일이 계속 노출된다(preview.rs § 보안). 레지스트리 키는 정규화된
    // 절대경로라 같은 기준으로 맞춰 비교한다.
    if let Some(p) = removed_path {
        let root = dunce::canonicalize(&p).unwrap_or(p);
        state.preview.lock().unwrap_or_else(|e| e.into_inner()).revoke_under(&root);
    }
    // 파일트리 ignore 캐시도 정리 — 거대 레포는 수 MB짜리 집합이라 남기면 앱 수명 내내 든다.
    // (제거 시점에 빌드가 in-flight였던 레이스는 tree.rs의 삽입 가드가 막는다.)
    state
        .ignore_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
    // 메모도 함께 정리 (있을 때만 저장)
    let removed_note = state.notes.write().unwrap_or_else(|e| e.into_inner()).remove(id).is_some();
    if removed_note {
        let snapshot = state.notes.read().unwrap_or_else(|e| e.into_inner()).clone();
        let _ = state::save_notes(app, &snapshot);
    }
    state::save_projects(app, &state.projects.read().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dubious_ownership_repo_path_reads_git_message() {
        let stderr = "fatal: detected dubious ownership in repository at 'G:/DEVELOPMENT/nqvm-homepage'\n\
                      'G:/DEVELOPMENT/nqvm-homepage' is on a file system that does not record ownership\n";
        assert_eq!(dubious_ownership_repo_path(stderr).as_deref(), Some("G:/DEVELOPMENT/nqvm-homepage"));
        assert_eq!(dubious_ownership_repo_path("fatal: not a git repository"), None);
        assert_eq!(dubious_ownership_repo_path("dubious ownership in repository at ''"), None);
    }

    #[test]
    fn resolve_nested_rejects_traversal() {
        let base = Path::new("/repo");
        assert!(resolve_nested(base, "").is_err(), "빈 경로 거부");
        assert!(resolve_nested(base, "../evil").is_err(), ".. 이탈 거부");
        assert!(resolve_nested(base, "a/../../b").is_err(), "중간 .. 거부");
        assert!(resolve_nested(base, "/etc/passwd").is_err(), "루트 경로 거부");
    }

    #[test]
    fn resolve_nested_joins_subpath() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let sub = base.join("a").join("b");
        std::fs::create_dir_all(&sub).unwrap();
        // 슬래시 상대경로가 base 안 하위경로로 해석돼야 한다.
        let got = resolve_nested(base, "a/b").unwrap();
        assert_eq!(got, dunce::canonicalize(&sub).unwrap());
    }

    #[test]
    fn normalize_project_tags_trims_drops_empty_and_dedupes() {
        let got = normalize_project_tags(
            ["  work ", "", "   ", "Work", "개인", "개인 ", "WORK"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
        assert_eq!(got, vec!["work".to_string(), "개인".to_string()]);
    }

    #[test]
    fn project_without_tags_field_still_deserializes() {
        // 태그 도입 전 projects.json 한 항목 — 못 읽으면 사용자의 프로젝트 목록이 통째로 격리된다.
        let old = r#"{"id":"a","name":"n","path":"C:\\r","order":0,"addedAt":"2026-01-01T00:00:00Z"}"#;
        let p: Project = serde_json::from_str(old).unwrap();
        assert!(p.tags.is_empty());
        assert_eq!(p.logo, None);
    }
}
