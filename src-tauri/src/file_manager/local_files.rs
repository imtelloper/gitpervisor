//! 이 PC 쪽 — 나열 · 홈 · 루트 · 새 폴더 · 이름 바꾸기 · 휴지통(설계 F5·F7). 절대 경로를 받는다 — 프로젝트·즐겨찾기
//! 밖도 다니는 것이 이 창의 일이라, 대신 커맨드를 파일 매니저 창에만 연다(commands/file_manager.rs 의 창 가드).

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use tokio_util::sync::CancellationToken;

use super::transfer_plan::FM_WALK_MAX_ENTRIES;
use super::{FmEntry, FmEntryKind};
use crate::commands::{rename_in_place, validate_new_name};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_file_manager, text_files};

pub(super) fn fm_local_absolute(path: &str) -> Result<&Path, IpcError> {
    let p = Path::new(path);
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(IpcError::new(ErrorCode::Io, text_file_manager::fm_path_not_absolute(path)))
    }
}

pub(super) fn fm_io_code(e: &std::io::Error) -> ErrorCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => ErrorCode::NotFound,
        std::io::ErrorKind::AlreadyExists => ErrorCode::AlreadyExists,
        std::io::ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
        _ => ErrorCode::Io,
    }
}

pub(crate) fn fm_mtime_ms(meta: &std::fs::Metadata) -> Option<i64> {
    // 수정 시각을 못 주는 파일시스템 · 1970 이전 시각은 "모름"으로 보인다.
    let d = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(d.as_millis()).ok()
}

pub fn fm_local_home() -> Result<String, IpcError> {
    crate::claude_usage::home_dir()
        .map(|h| h.to_string_lossy().into_owned())
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_file_manager::fm_local_home_not_found()))
}

/// Windows = 있는 드라이브(`C:\` …), 그 밖 = `/`.
pub fn fm_local_roots() -> Vec<String> {
    if cfg!(windows) {
        (b'A'..=b'Z')
            .map(|d| format!("{}:\\", d as char))
            .filter(|r| Path::new(r).exists())
            .collect()
    } else {
        vec!["/".to_string()]
    }
}

/// 숨김 파일 포함. 심볼릭 링크는 따라가지 않고 `symlink` 로 보인다.
pub async fn fm_local_list(path: &str) -> Result<Vec<FmEntry>, IpcError> {
    let dir = fm_local_absolute(path)?;
    let failed = |e: std::io::Error| IpcError::new(fm_io_code(&e), text_file_manager::fm_list_failed(path, &e));
    let mut rd = tokio::fs::read_dir(dir).await.map_err(failed)?;
    let mut out = Vec::new();
    while let Some(entry) = rd.next_entry().await.map_err(failed)? {
        // 나열하는 사이 지워진 항목 — 목록에서 빠지는 것이 맞다.
        let Ok(meta) = entry.metadata().await else { continue };
        let ft = meta.file_type();
        let kind = if ft.is_symlink() {
            FmEntryKind::Symlink
        } else if ft.is_dir() {
            FmEntryKind::Dir
        } else if ft.is_file() {
            FmEntryKind::File
        } else {
            FmEntryKind::Other
        };
        out.push(FmEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            kind,
            size: if kind == FmEntryKind::File { meta.len() } else { 0 },
            mtime_ms: fm_mtime_ms(&meta),
        });
    }
    Ok(out)
}

/// `path` = 만들 폴더의 절대 경로. 이름 규칙은 파일 트리의 새 이름 검사와 같다.
pub async fn fm_local_mkdir(path: &str) -> Result<(), IpcError> {
    let p = fm_local_absolute(path)?;
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_files::invalid_path()))?;
    validate_new_name(name)?;
    tokio::fs::create_dir(p).await.map_err(|e| match fm_io_code(&e) {
        ErrorCode::AlreadyExists => IpcError::new(ErrorCode::AlreadyExists, text_file_manager::fm_name_exists(path)),
        code => IpcError::new(code, text_file_manager::fm_mkdir_failed(path, &e)),
    })
}

/// 같은 폴더 안에서 이름만 바꾼다 — 검사·충돌 판정은 파일 트리·폴더 창과 같은 `validate_new_name`·`rename_in_place`.
pub async fn fm_local_rename(path: &str, new_name: &str) -> Result<String, IpcError> {
    let from = fm_local_absolute(path)?;
    let (Some(parent), Some(old_name)) = (from.parent(), from.file_name()) else {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
    };
    let old_name = old_name.to_string_lossy().into_owned();
    let new_name = validate_new_name(new_name)?;
    let to: PathBuf = parent.join(new_name);
    rename_in_place(from, &to, &old_name, new_name).await?;
    Ok(to.to_string_lossy().into_owned())
}

/// 휴지통으로 — 되돌릴 수 있는 쪽이 기본(설계 F7). 여러 개는 한 번에 보낸다(Windows 는 셸 작업 하나).
pub fn fm_local_trash(paths: &[String]) -> Result<(), IpcError> {
    let ps = paths.iter().map(|p| fm_local_absolute(p)).collect::<Result<Vec<_>, _>>()?;
    if ps.is_empty() {
        return Ok(());
    }
    trash::delete_all(&ps).map_err(|e| IpcError::new(ErrorCode::Io, text_files::fav_trash_failed(e)))
}

/// `dir` 안의 폴더 `name` 의 크기(`fm_local_dir_size`) — 막히는 걷기라 블로킹 스레드에서.
pub(crate) async fn fm_local_dir_size_in(dir: &str, name: &str, cancel: &CancellationToken) -> Result<Option<(u64, bool)>, IpcError> {
    let root = fm_local_absolute(dir)?.join(name);
    let shown = root.to_string_lossy().into_owned();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || fm_local_dir_size(&root, &cancel, FM_WALK_MAX_ENTRIES))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_file_manager::fm_list_failed(&shown, &e)))
}

/// 폴더 안 파일 크기의 합 `(바이트, 다 셌나)` — 취소되면 None. 링크는 따라가지 않는다(순환) — Windows 의 정션도 `file_type` 이
/// 링크로 보여 `is_dir` 가 거짓이다. 항목이 `max_entries` 를 넘으면 거기까지의 하한을 돌려준다.
pub(crate) fn fm_local_dir_size(root: &Path, cancel: &CancellationToken, max_entries: usize) -> Option<(u64, bool)> {
    let (mut bytes, mut entries, mut complete) = (0u64, 0usize, true);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.is_cancelled() {
            return None;
        }
        // 권한 없는 폴더 하나 때문에 전체 값을 버리지 않는다 — 건너뛰고 하한(complete=false)으로 보인다.
        let Ok(listing) = std::fs::read_dir(&dir) else {
            complete = false;
            continue;
        };
        for entry in listing {
            entries += 1;
            if entries > max_entries {
                return Some((bytes, false));
            }
            // 나열하는 사이 지워진 항목 · 속성을 못 읽은 항목 — 위와 같은 이유로 하한으로 친다.
            let Ok((entry, ft)) = entry.and_then(|e| e.file_type().map(|ft| (e, ft))) else {
                complete = false;
                continue;
            };
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file() {
                match entry.metadata() {
                    Ok(meta) => bytes = bytes.saturating_add(meta.len()),
                    Err(_) => complete = false,
                }
            }
        }
    }
    Some((bytes, complete))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_local_dir_size_sums_nested_files_and_honours_cancel_and_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("top");
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("one.bin"), [0u8; 10]).unwrap();
        std::fs::write(root.join("a").join("two.bin"), [0u8; 20]).unwrap();
        std::fs::write(root.join("a").join("b").join("three.bin"), [0u8; 30]).unwrap();
        let never = CancellationToken::new();
        assert_eq!(fm_local_dir_size(&root, &never, FM_WALK_MAX_ENTRIES), Some((60, true)));
        // 항목 6개(파일 3 · 폴더 3) — 상한이 그보다 작으면 하한
        let (partial, complete) = fm_local_dir_size(&root, &never, 3).unwrap();
        assert!(!complete && partial <= 60, "{partial}");
        assert_eq!(fm_local_dir_size(&root, &never, 6), Some((60, true)));
        // 읽지 못한 폴더는 건너뛰고 하한
        assert_eq!(fm_local_dir_size(&dir.path().join("missing"), &never, 10), Some((0, false)));
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(fm_local_dir_size(&root, &cancelled, FM_WALK_MAX_ENTRIES), None);
        tauri::async_runtime::block_on(async {
            let parent = dir.path().to_string_lossy().into_owned();
            assert_eq!(fm_local_dir_size_in(&parent, "top", &never).await.unwrap(), Some((60, true)));
            assert_eq!(fm_local_dir_size_in("relative", "top", &never).await.unwrap_err().code, ErrorCode::Io);
        });
    }

    #[test]
    fn fm_local_list_mkdir_rename_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_string_lossy().into_owned();
        std::fs::write(dir.path().join(".hidden"), b"abc").unwrap();
        tauri::async_runtime::block_on(async {
            let sub = dir.path().join("sub").to_string_lossy().into_owned();
            fm_local_mkdir(&sub).await.unwrap();
            assert_eq!(fm_local_mkdir(&sub).await.unwrap_err().code, ErrorCode::AlreadyExists);
            let mut list = fm_local_list(&root).await.unwrap();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            assert_eq!(list.len(), 2);
            assert_eq!((list[0].name.as_str(), list[0].kind, list[0].size), (".hidden", FmEntryKind::File, 3));
            assert_eq!((list[1].name.as_str(), list[1].kind, list[1].size), ("sub", FmEntryKind::Dir, 0));
            assert!(list[0].mtime_ms.is_some());
            let renamed = fm_local_rename(&sub, "sub2").await.unwrap();
            assert_eq!(Path::new(&renamed), dir.path().join("sub2"));
            assert!(dir.path().join("sub2").is_dir());
            assert!(fm_local_rename(&renamed, "../x").await.is_err());
            assert_eq!(fm_local_list("relative/path").await.unwrap_err().code, ErrorCode::Io);
        });
    }
}
