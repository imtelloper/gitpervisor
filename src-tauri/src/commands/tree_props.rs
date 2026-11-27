//! 파일 트리 "속성" — 우클릭 메뉴의 파일 크기와 속성 대화상자(사용자 요청 2026-11-27).
//! 경로는 다른 트리 커맨드와 같은 `resolve_in_repo` 를 지난다 — 프로젝트 밖 경로의 존재·크기를 떠보는 통로가 되지 않게.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::State;

use super::projects::project_path;
use super::tree::resolve_in_repo;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_files;
use crate::state::AppState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathProperties {
    abs_path: String,
    is_dir: bool,
    is_symlink: bool,
    /// 파일 바이트(폴더는 0 — 합계는 `path_dir_stats`).
    size: u64,
    /// 못 주는 파일 시스템이면 null(Linux 일부 FS 는 만든 날짜가 없다).
    created_ms: Option<u64>,
    modified_ms: Option<u64>,
    accessed_ms: Option<u64>,
    readonly: bool,
    hidden: bool,
}

/// 링크는 따라가지 않는다 — 링크 자체의 속성을 보인다(대상이 레포 밖일 수 있다).
#[tauri::command(async)]
pub async fn path_properties(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
) -> Result<PathProperties, IpcError> {
    let repo = project_path(&state, &project_id)?;
    let target = resolve_in_repo(&repo, &rel_path)?;
    let meta = tokio::fs::symlink_metadata(&target)
        .await
        .map_err(|_| IpcError::new(ErrorCode::NotFound, text_files::target_not_found()))?;
    Ok(properties_of(&target, &meta))
}

fn properties_of(path: &Path, meta: &std::fs::Metadata) -> PathProperties {
    PathProperties {
        abs_path: path.display().to_string(),
        is_dir: meta.is_dir(),
        is_symlink: meta.file_type().is_symlink(),
        size: if meta.is_file() { meta.len() } else { 0 },
        created_ms: epoch_ms(meta.created()),
        modified_ms: epoch_ms(meta.modified()),
        accessed_ms: epoch_ms(meta.accessed()),
        readonly: meta.permissions().readonly(),
        hidden: is_hidden(path, meta),
    }
}

// 시각을 못 주는 것은 오류가 아니라 "그 FS 에 없는 칸"이다 — 대화상자가 그 줄을 비운다.
fn epoch_ms(t: std::io::Result<SystemTime>) -> Option<u64> {
    Some(t.ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64)
}

#[cfg(windows)]
fn is_hidden(_path: &Path, meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

// macOS 의 UF_HIDDEN 플래그는 보지 않는다 — Finder 도 점 파일을 숨김의 기본 규칙으로 쓴다.
#[cfg(not(windows))]
fn is_hidden(path: &Path, _meta: &std::fs::Metadata) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))
}

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirStats {
    files: u64,
    dirs: u64,
    bytes: u64,
    /// 열지 못한 하위 폴더 수(권한 등) — 0 이 아니면 합계가 모자란다고 대화상자가 알린다.
    unreadable: u64,
}

/// 지금 돌고 있어야 할 폴더 합계 계산의 작업 id(프런트가 정한 난수). 다른 id 로 바뀌면 옛 계산은 다음 항목에서 멈춘다.
/// 취소는 **자기 id 일 때만** 지운다 — 닫자마자 다른 폴더를 열면 취소 요청이 새 계산보다 늦게 도착할 수 있다(커맨드는 동시에 돈다).
/// ponytail: 앱 전체에 하나 — 두 창이 동시에 속성 대화상자를 열면 먼저 연 쪽이 멈춘다. 그런 일이 잦으면 id 집합으로.
static DIR_STATS_JOB: AtomicU64 = AtomicU64::new(0);

/// 폴더의 하위 파일·폴더 개수와 합계 크기 — 대화상자가 열린 뒤 뒤에서 부른다. 큰 폴더는 수 초~수십 초라 닫으면 멈춘다.
#[tauri::command(async)]
pub async fn path_dir_stats(
    state: State<'_, AppState>,
    project_id: String,
    rel_path: String,
    job: u64,
) -> Result<DirStats, IpcError> {
    let repo = project_path(&state, &project_id)?;
    let root = resolve_in_repo(&repo, &rel_path)?;
    DIR_STATS_JOB.store(job, Ordering::SeqCst);
    tokio::task::spawn_blocking(move || walk_dir_stats(&root, || DIR_STATS_JOB.load(Ordering::SeqCst) != job))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::size_calc_failed(e)))?
        .ok_or_else(|| IpcError::new(ErrorCode::Cancelled, text_files::size_calc_cancelled()))
}

#[tauri::command(async)]
pub async fn path_dir_stats_cancel(job: u64) -> Result<(), IpcError> {
    // 이미 다른 작업으로 바뀌었으면 그대로 둔다(위 주석) — 실패가 아니다.
    let _ = DIR_STATS_JOB.compare_exchange(job, 0, Ordering::SeqCst, Ordering::SeqCst);
    Ok(())
}

/// 링크는 따라가지 않는다(정션 순환·레포 밖 합산 방지) — `disk.rs` 의 `dir_size` 와 같은 규칙에 개수와 중단을 더했다.
/// 멈추면 None.
fn walk_dir_stats(root: &Path, cancelled: impl Fn() -> bool) -> Option<DirStats> {
    let mut s = DirStats::default();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            s.unreadable += 1;
            continue;
        };
        for entry in rd.flatten() {
            if cancelled() {
                return None;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                s.dirs += 1;
                stack.push(entry.path());
            } else {
                s.files += 1;
                if ft.is_file() {
                    s.bytes += entry.metadata().map(|m| m.len()).unwrap_or(0); // 그새 지워진 파일 — 셀 수만 남긴다
                }
            }
        }
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_dir_stats_counts_and_stops_when_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("x.bin"), [0u8; 10]).unwrap();
        std::fs::write(root.join("a/y.bin"), [0u8; 5]).unwrap();
        std::fs::write(root.join("a/b/z.bin"), [0u8; 1]).unwrap();
        assert_eq!(
            walk_dir_stats(root, || false),
            Some(DirStats { files: 3, dirs: 2, bytes: 16, unreadable: 0 })
        );
        assert_eq!(walk_dir_stats(root, || true), None);
    }

    #[test]
    fn properties_of_reports_file_size_and_times() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("f.txt");
        std::fs::write(&f, b"hello").unwrap();
        let p = properties_of(&f, &std::fs::symlink_metadata(&f).unwrap());
        assert!(!p.is_dir && !p.is_symlink && !p.readonly);
        assert_eq!(p.size, 5);
        assert!(p.modified_ms.is_some_and(|ms| ms > 0));
        let d = properties_of(tmp.path(), &std::fs::symlink_metadata(tmp.path()).unwrap());
        assert!(d.is_dir);
        assert_eq!(d.size, 0);
    }
}
