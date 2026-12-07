//! 디스크 탭 우클릭 "열기" — 스캔 결과 안의 파일을 앱 뷰어·기본 앱으로 연다.
//!
//! 뷰어와 `fav_*` 커맨드는 `favorites::allowed` 울타리(즐겨찾기·프로젝트) 안만 읽는데, 디스크 탭이 보여 주는 파일은
//! 대개 그 밖이다. 그래서 사용자가 "열기" 한 파일의 **부모 폴더만큼만** 울타리를 넓힌다. 검증은 `disk_delete_entry`
//! 와 같은 줄기(스캔 루트 안쪽 · 부모가 스캔 트리에 있음 · 부모 실경로 재검사)이고, 삭제용 보호 위치 검사는 읽기라 걸지 않는다.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::Serialize;
use tauri::{State, Window};

use super::delete::{check_inside_scan, node_at, rel_names, DeleteReject};
use super::ScanPhase;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_files;
use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskOpenGrant {
    /// 실제 경로로 푼 부모 폴더 — 프런트가 `fav:<dir>` 가상 프로젝트로 뷰어를 연다.
    pub dir: String,
    pub name: String,
}

// ponytail: 앱이 꺼질 때까지 남는다 — 창이 닫힐 때 거두려면 창별 장부.
static DISK_OPEN_GRANTS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

/// `favorites::allowed` 가 프로젝트 목록 옆에 얹는 허용 폴더들.
pub(crate) fn disk_open_granted_dirs() -> Vec<String> {
    DISK_OPEN_GRANTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum OpenReject {
    InvalidPath,
    OutsideScan,
}

/// 스캔 루트 안쪽(루트 자신 제외)이고 `.git` 조각이 없는가 — `.git` 은 뷰어·`fav_*` 의 통로로 열지 않는다
/// (favorites.rs `allowed_in` 의 프로젝트 규칙과 같은 이유).
fn check_open_target(target: &Path, scan_root: &Path) -> Result<(), OpenReject> {
    check_inside_scan(target, scan_root).map_err(|r| match r {
        DeleteReject::OutsideScan => OpenReject::OutsideScan,
        _ => OpenReject::InvalidPath,
    })?;
    if target
        .components()
        .any(|c| matches!(c, Component::Normal(os) if crate::commands::is_dotgit_component(os)))
    {
        return Err(OpenReject::InvalidPath);
    }
    Ok(())
}

fn open_reject_message(r: OpenReject, path: &str) -> String {
    match r {
        OpenReject::InvalidPath => text_files::invalid_path().to_string(),
        OpenReject::OutsideScan => text_files::disk_open_outside_scan(path),
    }
}

/// 다른 창의 웹뷰가 임의 경로로 울타리를 넓히지 못하게 리소스 모니터 창(라벨 `sysmon`, lib.rs `open_sysmon_window`)만 받는다.
fn disk_open_window_guard(window: &Window) -> Result<(), IpcError> {
    if window.label() == "sysmon" {
        Ok(())
    } else {
        log::warn!("[disk_scan] disk_open_grant refused for window {}", window.label());
        Err(IpcError::new(ErrorCode::PermissionDenied, text_files::disk_open_window_not_allowed()))
    }
}

/// 스캔 결과 안의 파일 하나를 열 수 있게 그 부모 폴더를 허용 목록에 넣고, 실제 폴더·이름을 돌려준다.
#[tauri::command(async)]
pub fn disk_open_grant(window: Window, state: State<'_, AppState>, path: String) -> Result<DiskOpenGrant, IpcError> {
    disk_open_window_guard(&window)?;
    let target = PathBuf::from(&path);
    let reject = |r: OpenReject| IpcError::new(ErrorCode::Io, open_reject_message(r, &path));

    let root = {
        let s = state.disk_scan.lock().unwrap_or_else(|e| e.into_inner());
        if s.phase == ScanPhase::Scanning {
            return Err(IpcError::new(ErrorCode::OpInProgress, text_files::disk_scan_already_running()));
        }
        let result = match (&s.phase, &s.result) {
            (ScanPhase::Done, Some(r)) => r,
            _ => return Err(IpcError::new(ErrorCode::Io, text_files::disk_scan_no_completed_scan())),
        };
        check_open_target(&target, &result.root).map_err(reject)?;
        let rel = rel_names(&target, &result.root);
        // 부모가 스캔 트리에 있어야 한다 — 스캔은 링크 안으로 들어가지 않으므로 링크 너머를 여는 길이 막힌다.
        if rel.is_empty() || node_at(&result.nodes, &rel[..rel.len() - 1]).is_none() {
            return Err(IpcError::new(ErrorCode::Io, text_files::disk_scan_folder_not_in_result()));
        }
        result.root.clone()
    };

    // 스캔 뒤에 중간 폴더가 링크로 바뀌었을 수 있다 — 부모를 실제 경로로 풀어 한 번 더 검사한다.
    let not_found = |e: std::io::Error| IpcError::new(ErrorCode::NotFound, text_files::fav_path_not_found(e));
    let name = target.file_name().ok_or_else(|| reject(OpenReject::InvalidPath))?;
    let parent = target.parent().ok_or_else(|| reject(OpenReject::InvalidPath))?;
    let real_dir = dunce::canonicalize(parent).map_err(not_found)?;
    let real_root = dunce::canonicalize(&root).map_err(not_found)?;
    let real = real_dir.join(name);
    check_open_target(&real, &real_root).map_err(reject)?;

    let meta = std::fs::symlink_metadata(&real).map_err(not_found)?;
    if !meta.file_type().is_file() {
        return Err(IpcError::new(ErrorCode::Io, text_files::disk_open_not_a_file(&path)));
    }
    // 프런트가 이 문자열로 경로를 다시 만든다 — 손실 변환(U+FFFD)된 이름이면 다른 파일을 가리키게 된다.
    let (Some(dir), Some(name)) = (real_dir.to_str(), name.to_str()) else {
        return Err(reject(OpenReject::InvalidPath));
    };
    let grant = DiskOpenGrant { dir: dir.to_string(), name: name.to_string() };
    DISK_OPEN_GRANTS.lock().unwrap_or_else(|e| e.into_inner()).insert(real_dir);
    Ok(grant)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(s: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!(r"C:\{}", s.replace('/', "\\")))
        } else {
            PathBuf::from(format!("/{s}"))
        }
    }

    #[test]
    fn disk_open_target_must_be_inside_scan_root_and_not_dotgit() {
        let root = abs("data");
        assert_eq!(check_open_target(&abs("data/x.mp4"), &root), Ok(()));
        assert_eq!(check_open_target(&abs("data/sub/x.mp4"), &root), Ok(()));
        // 이름에 .git 이 들어간 것은 .git 조각이 아니다.
        assert_eq!(check_open_target(&abs("data/my.github/x.md"), &root), Ok(()));
        assert_eq!(check_open_target(&root, &root), Err(OpenReject::OutsideScan), "루트 자신");
        assert_eq!(check_open_target(&abs("other/x"), &root), Err(OpenReject::OutsideScan));
        assert_eq!(check_open_target(&abs("data2/x"), &root), Err(OpenReject::OutsideScan), "문자열 접두만 같은 형제");
        assert_eq!(check_open_target(&abs("data/x/../../etc"), &root), Err(OpenReject::InvalidPath));
        assert_eq!(check_open_target(&abs("data/./x"), &root), Ok(()), "`.` 조각은 Path 가 이미 버린다");
        assert_eq!(check_open_target(Path::new("data/x"), &root), Err(OpenReject::InvalidPath), "상대 경로");
        assert_eq!(check_open_target(&abs("data/proj/.git/config"), &root), Err(OpenReject::InvalidPath));
        assert_eq!(check_open_target(&abs("data/proj/.GIT/hooks/x"), &root), Err(OpenReject::InvalidPath));
    }

    #[test]
    fn disk_open_grants_feed_the_favorites_fence() {
        let dir = tempfile::tempdir().unwrap();
        let real = dunce::canonicalize(dir.path()).unwrap();
        DISK_OPEN_GRANTS.lock().unwrap_or_else(|e| e.into_inner()).insert(real.clone());
        assert!(disk_open_granted_dirs().contains(&real.to_string_lossy().into_owned()));
    }

    #[test]
    fn disk_open_grant_calls_the_window_guard() {
        let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/disk_scan/open_grant.rs"))
            .expect("open_grant.rs");
        // 검사 문자열을 조각내 이어 붙인다 — 리터럴로 쓰면 이 테스트가 자기 자신을 잡는다.
        let decl = concat!("pub fn ", "disk_open_grant(");
        let at = src.find(decl).expect("disk_open_grant 선언");
        let body_end = at + src[at..].find("\n}\n").expect("end of fn");
        let body = &src[at..body_end];
        let first = body.lines().nth(1).unwrap_or_default().trim();
        assert_eq!(first, concat!("disk_open_window_guard", "(&window)?;"), "창 가드가 본문 첫 줄이어야 한다");
        assert!(src[..at].trim_end().ends_with("#[tauri::command(async)]"));
    }
}
