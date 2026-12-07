//! 디스크 탭 우클릭 삭제(휴지통 / 영구). 데이터 유실 경계라 거절 규칙(`check_delete_target`)과
//! 스캔 트리 갱신(`detach_from_scan`)을 순수 함수로 떼어 테스트로 막는다.
//!
//! 휴지통을 기본으로 두되 영구 삭제도 둔다 — 휴지통은 같은 드라이브 안에서 옮길 뿐이라 비우기 전에는
//! 공간이 늘지 않고, 이 화면을 여는 사람은 대개 용량을 비우려는 사람이다.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use super::{file_alloc, DirNode, ScanPhase, ScanResult, ScanStatus};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_files;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskDeleteMode {
    Trash,
    Permanent,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskDeleteResult {
    /// 지운(휴지통이면 옮긴) 크기 — 폴더는 스캔이 알던 합계, 파일은 지우기 직전 크기.
    pub bytes: u64,
    /// 트리를 고친 뒤의 스캔 요약 — 프런트가 합계 표시를 바로 바꾼다.
    pub status: ScanStatus,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DeleteReject {
    InvalidPath,
    OutsideScan,
    FilesystemRoot,
    Protected(PathBuf),
}

/// 보호 위치. `os_dirs` 는 하위 전체까지, `keep` 은 그 자신과 그것을 품는 상위 폴더만 막는다
/// (홈 아래의 일반 폴더는 지울 수 있어야 한다).
struct DeleteGuard {
    os_dirs: Vec<PathBuf>,
    keep: Vec<PathBuf>,
}

impl DeleteGuard {
    /// 상대·빈 경로는 버린다 — 빈 키는 모든 경로의 접두사라 "전부 보호"가 되어 버린다.
    fn new(os_dirs: Vec<PathBuf>, keep: Vec<PathBuf>) -> Self {
        let abs = |v: Vec<PathBuf>| v.into_iter().filter(|p| p.is_absolute()).collect();
        Self { os_dirs: abs(os_dirs), keep: abs(keep) }
    }
}

/// 비교용 경로 키 — 컴포넌트 단위, Windows 는 대소문자 무시(`\\?\` 접두사는 dunce 가 벗긴다).
fn path_key(p: &Path) -> Vec<String> {
    dunce::simplified(p)
        .components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy();
            if cfg!(windows) {
                s.to_lowercase()
            } else {
                s.into_owned()
            }
        })
        .collect()
}

fn key_under(child: &[String], parent: &[String]) -> bool {
    !parent.is_empty() && child.len() >= parent.len() && child[..parent.len()] == *parent
}

fn check_delete_target(target: &Path, scan_root: &Path, guard: &DeleteGuard) -> Result<(), DeleteReject> {
    check_inside_scan(target, scan_root)?;
    let t = path_key(target);
    for os in &guard.os_dirs {
        let k = path_key(os);
        if key_under(&t, &k) || key_under(&k, &t) {
            return Err(DeleteReject::Protected(os.clone()));
        }
    }
    for p in &guard.keep {
        if key_under(&path_key(p), &t) {
            return Err(DeleteReject::Protected(p.clone()));
        }
    }
    Ok(())
}

/// 스캔 루트 **안쪽**(루트 자신 제외)의 절대 경로인가 — 삭제와 디스크 "열기"(`open_grant.rs`)가 같이 쓴다.
/// 보호 위치 검사는 삭제에만 붙는다(열기는 읽기다).
pub(super) fn check_inside_scan(target: &Path, scan_root: &Path) -> Result<(), DeleteReject> {
    if !target.is_absolute()
        || target
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(DeleteReject::InvalidPath);
    }
    if target.parent().is_none() {
        return Err(DeleteReject::FilesystemRoot);
    }
    let t = path_key(target);
    let root = path_key(scan_root);
    if t.len() <= root.len() || !key_under(&t, &root) {
        return Err(DeleteReject::OutsideScan);
    }
    Ok(())
}

fn reject_message(r: &DeleteReject, path: &str) -> String {
    match r {
        DeleteReject::InvalidPath => text_files::disk_delete_invalid_path(path),
        DeleteReject::OutsideScan => text_files::disk_delete_outside_scan(path),
        DeleteReject::FilesystemRoot => text_files::disk_delete_fs_root(path),
        DeleteReject::Protected(p) => text_files::disk_delete_protected(path, p.display()),
    }
}

#[cfg(windows)]
fn os_protected_dirs() -> Vec<PathBuf> {
    let env = |k: &str, fallback: &str| {
        std::env::var_os(k).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(fallback))
    };
    vec![
        env("SystemRoot", r"C:\Windows"),
        env("ProgramFiles", r"C:\Program Files"),
        env("ProgramFiles(x86)", r"C:\Program Files (x86)"),
        env("ProgramData", r"C:\ProgramData"),
    ]
}

#[cfg(target_os = "macos")]
fn os_protected_dirs() -> Vec<PathBuf> {
    ["/System", "/Library", "/Applications", "/usr", "/bin", "/sbin"]
        .iter()
        .map(PathBuf::from)
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn os_protected_dirs() -> Vec<PathBuf> {
    [
        "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/boot", "/proc",
        "/sys", "/dev",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn delete_guard(app: &AppHandle) -> DeleteGuard {
    let p = app.path();
    // 이 앱의 데이터·실행 파일 폴더는 OS 폴더처럼 **하위까지** 막는다 — 돌고 있는 앱의 메모·프로젝트 목록·실행 파일을
    // 이 화면에서 지우는 사고를 막는다. 홈 폴더만 "그 자신과 상위"다(홈 아래 일반 폴더는 지울 수 있어야 한다).
    let own: Vec<PathBuf> = [
        crate::state::data_root(app),
        p.app_data_dir().ok(),
        p.app_local_data_dir().ok(),
        p.app_config_dir().ok(),
        p.app_log_dir().ok(),
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut deep = os_protected_dirs();
    deep.extend(own);
    DeleteGuard::new(deep, p.home_dir().ok().into_iter().collect())
}

/// 스캔 루트 아래 상대 이름들 — 검사(`check_delete_target`)를 통과한 경로에만 쓴다.
pub(super) fn rel_names(target: &Path, scan_root: &Path) -> Vec<String> {
    let skip = dunce::simplified(scan_root).components().count();
    dunce::simplified(target)
        .components()
        .skip(skip)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}

pub(super) fn node_at(nodes: &[DirNode], names: &[String]) -> Option<usize> {
    let mut idx = 0usize;
    for name in names {
        idx = nodes[idx]
            .children
            .iter()
            .map(|&c| c as usize)
            .find(|&c| nodes[c].name == *name)?;
    }
    Some(idx)
}

/// 지운 것의 종류 — 링크는 스캔이 세지 않았으므로 트리에서 뺄 것도 없다.
#[derive(Debug, Clone, Copy)]
enum Removed {
    Dir,
    File { bytes: u64, alloc: u64 },
    Link,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Freed {
    bytes: u64,
    alloc: u64,
    files: u64,
    dirs: u64,
}

/// 지운 항목을 스캔 트리에서 떼고 조상들의 합계를 줄인다. 폴더 크기는 **지금** 트리에서 읽는다 —
/// 하위 항목을 먼저 지웠다면 그만큼 이미 빠져 있어 두 번 빼지 않는다.
fn detach_from_scan(result: &mut ScanResult, rel: &[String], removed: Removed) -> Freed {
    let Some((name, parent_names)) = rel.split_last() else {
        return Freed::default();
    };
    let Some(parent) = node_at(&result.nodes, parent_names) else {
        return Freed::default();
    };
    let freed = match removed {
        Removed::Dir => {
            let nodes = &mut result.nodes;
            let Some(pos) = nodes[parent]
                .children
                .iter()
                .position(|&c| nodes[c as usize].name == *name)
            else {
                return Freed::default(); // 스캔 뒤에 생긴 폴더 — 센 적이 없다
            };
            let child = nodes[parent].children.remove(pos) as usize;
            // ponytail: 떼어 낸 노드는 arena 에 고아로 남는다(다음 스캔이 통째로 버린다).
            let n = &nodes[child];
            Freed { bytes: n.bytes, alloc: n.alloc, files: n.files, dirs: n.dirs + 1 }
        }
        Removed::File { bytes, alloc } => Freed { bytes, alloc, files: 1, dirs: 0 },
        Removed::Link => return Freed::default(),
    };
    let mut i = parent;
    loop {
        let n = &mut result.nodes[i];
        n.bytes = n.bytes.saturating_sub(freed.bytes);
        n.alloc = n.alloc.saturating_sub(freed.alloc);
        n.files = n.files.saturating_sub(freed.files);
        n.dirs = n.dirs.saturating_sub(freed.dirs);
        if i == 0 {
            break;
        }
        i = n.parent as usize;
    }
    let mut target = result.root.clone();
    target.extend(rel);
    let tk = path_key(&target);
    result.top_files.retain(|f| !key_under(&path_key(Path::new(&f.path)), &tk));
    freed
}

/// 링크·정션은 따라가지 않고 링크 자체만 지운다(remove_dir_all 도 내부 링크를 따라가지 않는다).
fn remove_permanently(p: &Path, ft: std::fs::FileType) -> std::io::Result<()> {
    if ft.is_symlink() {
        return remove_link(p, ft);
    }
    if ft.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

#[cfg(windows)]
fn remove_link(p: &Path, ft: std::fs::FileType) -> std::io::Result<()> {
    use std::os::windows::fs::FileTypeExt;
    // 디렉터리 심볼릭 링크·정션은 RemoveDirectoryW 로만 지워진다(remove_file 은 거절).
    if ft.is_symlink_dir() {
        std::fs::remove_dir(p)
    } else {
        std::fs::remove_file(p)
    }
}

#[cfg(not(windows))]
fn remove_link(p: &Path, _ft: std::fs::FileType) -> std::io::Result<()> {
    std::fs::remove_file(p)
}

fn sub_counter(c: &AtomicU64, by: u64) {
    c.store(c.load(Ordering::Relaxed).saturating_sub(by), Ordering::Relaxed);
}

/// 스캔 결과의 항목 하나를 지운다. 스캔 루트 안쪽·보호 위치 밖·스캔 트리에 있는 부모 폴더 아래만 허용한다.
#[tauri::command(async)]
pub fn disk_delete_entry(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    mode: DiskDeleteMode,
) -> Result<DiskDeleteResult, IpcError> {
    let target = PathBuf::from(&path);
    let reject = |r: DeleteReject| IpcError::new(ErrorCode::Io, reject_message(&r, &path));
    let guard = delete_guard(&app);

    let (root, epoch, rel) = {
        let s = state.disk_scan.lock().unwrap_or_else(|e| e.into_inner());
        if s.phase == ScanPhase::Scanning {
            return Err(IpcError::new(ErrorCode::OpInProgress, text_files::disk_delete_scan_running()));
        }
        let result = match (&s.phase, &s.result) {
            (ScanPhase::Done, Some(r)) => r,
            _ => return Err(IpcError::new(ErrorCode::Io, text_files::disk_scan_no_completed_scan())),
        };
        check_delete_target(&target, &result.root, &guard).map_err(reject)?;
        let rel = rel_names(&target, &result.root);
        // 부모가 스캔 트리에 있어야 한다 — 스캔은 링크 안으로 들어가지 않으므로 링크 너머를 지우는 길이 막힌다.
        if node_at(&result.nodes, &rel[..rel.len() - 1]).is_none() {
            return Err(IpcError::new(ErrorCode::Io, text_files::disk_scan_folder_not_in_result()));
        }
        (result.root.clone(), s.epoch, rel)
    };

    // 스캔 뒤에 중간 폴더가 링크로 바뀌었을 수 있다 — 부모를 실제 경로로 풀어 한 번 더 검사한다.
    let not_found = |e: std::io::Error| IpcError::new(ErrorCode::NotFound, text_files::disk_delete_not_found(&path, e));
    let name = target.file_name().ok_or_else(|| reject(DeleteReject::InvalidPath))?;
    let parent = target.parent().ok_or_else(|| reject(DeleteReject::FilesystemRoot))?;
    let real = dunce::canonicalize(parent).map_err(not_found)?.join(name);
    let real_root = dunce::canonicalize(&root).map_err(not_found)?;
    check_delete_target(&real, &real_root, &guard).map_err(reject)?;

    let meta = std::fs::symlink_metadata(&real).map_err(not_found)?;
    let ft = meta.file_type();
    let removed = if ft.is_symlink() {
        Removed::Link
    } else if ft.is_dir() {
        Removed::Dir
    } else {
        Removed::File { bytes: meta.len(), alloc: file_alloc(&real, &meta) }
    };

    match mode {
        DiskDeleteMode::Trash => trash::delete(&real)
            .map_err(|e| IpcError::new(ErrorCode::Io, text_files::disk_delete_trash_failed(&path, e)))?,
        DiskDeleteMode::Permanent => {
            if let Err(e) = remove_permanently(&real, ft) {
                // 끝내 사라졌다면(다른 프로세스가 마저 지움 등) 성공으로 친다.
                let gone = std::fs::symlink_metadata(&real).is_err();
                if !gone {
                    let msg = if matches!(removed, Removed::Dir) {
                        text_files::disk_delete_partial(&path, e)
                    } else {
                        text_files::disk_delete_failed(&path, e)
                    };
                    return Err(IpcError::new(ErrorCode::Io, msg));
                }
            }
        }
    }

    let mut s = state.disk_scan.lock().unwrap_or_else(|e| e.into_inner());
    let st = &mut *s;
    let mut bytes = match removed {
        Removed::File { bytes, .. } => bytes,
        _ => 0,
    };
    // 지우는 동안 새 스캔이 시작됐으면 그 스캔이 실제를 반영한다 — 옛 트리는 건드리지 않는다.
    if st.epoch == epoch {
        if let Some(result) = st.result.as_mut() {
            let freed = detach_from_scan(result, &rel, removed);
            sub_counter(&st.counters.bytes, freed.bytes);
            sub_counter(&st.counters.alloc, freed.alloc);
            sub_counter(&st.counters.files, freed.files);
            sub_counter(&st.counters.dirs, freed.dirs);
            if freed.bytes > 0 {
                bytes = freed.bytes;
            }
        }
    }
    Ok(DiskDeleteResult { bytes, status: st.status() })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    use super::super::{run_scan, Counters};
    use super::*;

    /// 플랫폼 절대 경로 — "a/b" → `C:\a\b` / `/a/b`.
    fn abs(s: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!(r"C:\{}", s.replace('/', "\\")))
        } else {
            PathBuf::from(format!("/{s}"))
        }
    }

    fn guard() -> DeleteGuard {
        DeleteGuard::new(
            vec![abs("sys/os"), PathBuf::new(), PathBuf::from("relative/os")],
            vec![abs("data/home/me"), abs("data/app")],
        )
    }

    #[test]
    fn delete_target_must_be_strictly_inside_scan_root() {
        let g = guard();
        let root = abs("data");
        assert_eq!(check_delete_target(&abs("data/x"), &root, &g), Ok(()));
        assert_eq!(check_delete_target(&abs("data/x/y.bin"), &root, &g), Ok(()));
        assert_eq!(check_delete_target(&root, &root, &g), Err(DeleteReject::OutsideScan));
        assert_eq!(check_delete_target(&abs("other/x"), &root, &g), Err(DeleteReject::OutsideScan));
        // "data2" 는 문자열로는 "data" 로 시작하지만 다른 폴더다.
        assert_eq!(check_delete_target(&abs("data2/x"), &root, &g), Err(DeleteReject::OutsideScan));
        assert_eq!(
            check_delete_target(&abs("data/x/../../etc"), &root, &g),
            Err(DeleteReject::InvalidPath)
        );
        assert_eq!(check_delete_target(Path::new("data/x"), &root, &g), Err(DeleteReject::InvalidPath));
        let fs_root = if cfg!(windows) { PathBuf::from(r"C:\") } else { PathBuf::from("/") };
        assert_eq!(check_delete_target(&fs_root, &fs_root, &g), Err(DeleteReject::FilesystemRoot));
    }

    #[test]
    fn delete_target_respects_protected_locations() {
        let g = guard();
        let root = abs("");
        let root = root.as_path();
        // OS 폴더: 자신·하위·그것을 품는 상위 전부 거절.
        assert!(matches!(check_delete_target(&abs("sys/os"), root, &g), Err(DeleteReject::Protected(_))));
        assert!(matches!(check_delete_target(&abs("sys/os/sub/f"), root, &g), Err(DeleteReject::Protected(_))));
        assert!(matches!(check_delete_target(&abs("sys"), root, &g), Err(DeleteReject::Protected(_))));
        // 홈 폴더(keep): 자신과 상위만 거절, 하위 일반 폴더는 허용. 앱 자신의 폴더는 delete_guard 가 os_dirs 쪽에 넣는다.
        assert!(matches!(check_delete_target(&abs("data/home/me"), root, &g), Err(DeleteReject::Protected(_))));
        assert!(matches!(check_delete_target(&abs("data/home"), root, &g), Err(DeleteReject::Protected(_))));
        assert!(matches!(check_delete_target(&abs("data"), root, &g), Err(DeleteReject::Protected(_))));
        assert_eq!(check_delete_target(&abs("data/home/me/Downloads"), root, &g), Ok(()));
        assert_eq!(check_delete_target(&abs("data/home/other"), root, &g), Ok(()));
        // 빈·상대 보호 경로는 버려져야 한다 — 남으면 모든 경로가 "보호"된다.
        assert_eq!(check_delete_target(&abs("misc/x"), root, &g), Ok(()));
    }

    #[cfg(windows)]
    #[test]
    fn delete_target_compare_is_case_insensitive_on_windows() {
        let g = guard();
        let root = PathBuf::from(r"C:\");
        assert!(matches!(
            check_delete_target(Path::new(r"c:\SYS\Os\x"), &root, &g),
            Err(DeleteReject::Protected(_))
        ));
        assert_eq!(check_delete_target(Path::new(r"c:\DATA\x"), Path::new(r"C:\data"), &g), Ok(()));
    }

    fn write(path: &Path, len: usize) {
        std::fs::write(path, vec![0u8; len]).unwrap();
    }

    fn names(rel: &str) -> Vec<String> {
        rel.split('/').map(String::from).collect()
    }

    #[test]
    fn detach_removes_branch_and_shrinks_ancestors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("a.bin"), 100);
        std::fs::create_dir_all(root.join("sub/inner/deep")).unwrap();
        write(&root.join("sub/b.bin"), 200);
        write(&root.join("sub/inner/c.bin"), 300);
        write(&root.join("sub/inner/deep/d.bin"), 50);
        let mut r = run_scan(
            root.to_path_buf(),
            Arc::new(Counters::default()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert_eq!(r.nodes[0].bytes, 650);

        let inner = root.join("sub/inner");
        remove_permanently(&inner, std::fs::symlink_metadata(&inner).unwrap().file_type()).unwrap();
        assert!(!inner.exists());
        let freed = detach_from_scan(&mut r, &names("sub/inner"), Removed::Dir);
        assert_eq!(freed, Freed { bytes: 350, alloc: freed.alloc, files: 2, dirs: 2 });
        assert_eq!((r.nodes[0].bytes, r.nodes[0].files, r.nodes[0].dirs), (300, 2, 1));
        let sub = node_at(&r.nodes, &names("sub")).unwrap();
        assert_eq!((r.nodes[sub].bytes, r.nodes[sub].files, r.nodes[sub].dirs), (200, 1, 0));
        assert!(node_at(&r.nodes, &names("sub/inner")).is_none());
        assert!(
            r.top_files.iter().all(|f| !f.path.ends_with("c.bin") && !f.path.ends_with("d.bin")),
            "지운 폴더의 파일이 Top 에 남았다"
        );
        assert_eq!(r.top_files.len(), 2);

        // 같은 폴더를 다시 떼도 두 번 빼지 않는다.
        assert_eq!(detach_from_scan(&mut r, &names("sub/inner"), Removed::Dir), Freed::default());
        assert_eq!(r.nodes[0].bytes, 300);

        // 파일 — 넘겨준 크기만큼 부모·루트가 준다.
        let freed = detach_from_scan(&mut r, &names("sub/b.bin"), Removed::File { bytes: 200, alloc: 200 });
        assert_eq!(freed.files, 1);
        assert_eq!((r.nodes[0].bytes, r.nodes[0].files), (100, 1));
        assert_eq!(r.nodes[sub].bytes, 0);
        // 링크는 센 적이 없으니 그대로.
        assert_eq!(detach_from_scan(&mut r, &names("a.bin"), Removed::Link), Freed::default());
        assert_eq!(r.nodes[0].bytes, 100);
    }

    #[test]
    fn rel_names_skip_scan_root_components() {
        assert_eq!(rel_names(&abs("data/sub/x.bin"), &abs("data")), names("sub/x.bin"));
    }

    /// 링크 자체만 지우고 링크가 가리키는 폴더 안은 건드리지 않는다.
    #[test]
    fn remove_permanently_does_not_follow_links() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        write(&real.join("keep.bin"), 10);
        let link = dir.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(windows)]
        {
            // 정션은 관리자 권한 없이 만들 수 있다(심볼릭 링크는 개발자 모드가 필요하다).
            let ok = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&real)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "mklink /J failed");
        }
        let ft = std::fs::symlink_metadata(&link).unwrap().file_type();
        assert!(ft.is_symlink());
        remove_permanently(&link, ft).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(real.join("keep.bin").exists(), "링크 너머의 파일이 지워졌다");
    }
}
