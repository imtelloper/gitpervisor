//! 호스트가 뷰어 대신 만지는 파일(DOCS/remote-file-transfer-design.md §6) — 경로 검사와 RPC 하나하나의 입출력.
//!
//! 자식 모드의 net 은 로그인한 사용자 그대로다(R-K5) — 여기서 하는 일은 그 세션의 제어 권한이 마우스 · 키보드로 이미 할 수 있는
//! 것이다(FT2). 그래도 경로는 전부 `host_file_path_is_acceptable` 을 지나야 한다: UNC 를 열게 하면 호스트의 자격 증명이 밖으로
//! 나간다(FT4). 이름 한 조각(`rename` 의 새 이름 · `upload` 의 이름)은 뷰어 쪽과 같은 `local_child_name_is_safe` 로 본다.
//! 함수는 전부 동기다 — 부르는 쪽(`host_file_streams`)이 블로킹 스레드에서 돌린다.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpv_remote_core::file_paths::{host_file_path_is_acceptable, local_child_name_is_safe};
use gpv_remote_core::file_wire::{
    FilePathStyle, FileRpcOk, FileRpcOp, FileRpcReply, FileWireEntry, FileWireEntryKind, FileWireError, FileWireErrorCode, FILE_LIST_PAGE_MAX_ENTRIES, FILE_RPC_FRAME_MAX_BYTES,
};

use crate::file_transfer_io::{file_mtime_ms, file_unix_mode, file_wire_error_of_io};
use crate::host_file_audit::{HostFileAuditLog, HostFileAuditOp};

/// 이 호스트의 경로 규칙. 테스트도 실제 디스크를 만지므로 이 PC 의 규칙을 쓴다.
pub(crate) const HOST_FILE_WINDOWS_RULES: bool = cfg!(windows);
/// `list` 한 페이지의 JSON 몫 — 응답 프레임 상한에서 머리(`id` · `next` 커서 — 이름 하나가 이스케이프로 수 KiB 까지 는다)를 뺀 것.
const HOST_FILE_LIST_PAGE_BUDGET_BYTES: usize = FILE_RPC_FRAME_MAX_BYTES - 16 * 1024;

/// 휴지통으로 보내기. 통합 테스트는 가짜를 넣는다 — 실제 휴지통을 건드리지 않게. `Err` = 휴지통이 없거나 넣지 못했다(문구).
pub type HostFileTrash = Arc<dyn Fn(&[PathBuf]) -> Result<(), String> + Send + Sync>;

/// 실제 휴지통. 실패하면 영구 삭제로 넘어가지 않는다(R-K8) — 원격에서 지운 것을 호스트 앞의 사람이 되살릴 수 있어야 한다.
pub fn host_file_system_trash() -> HostFileTrash {
    Arc::new(|paths: &[PathBuf]| trash::delete_all(paths).map_err(|e| e.to_string()))
}

/// 뷰어가 준 경로를 이 호스트에서 열어도 되면 그 경로. 거절 코드: UNC · 장치 경로는 `unsupportedPath`, 그 밖은 `invalidPath`.
pub(crate) fn host_file_checked_path(path: &str) -> Result<PathBuf, FileWireError> {
    if host_file_path_is_acceptable(path, HOST_FILE_WINDOWS_RULES) {
        return Ok(PathBuf::from(path));
    }
    if HOST_FILE_WINDOWS_RULES && (path.starts_with("\\\\") || path.starts_with("//") || path.starts_with("\\??\\")) {
        return Err(FileWireError::new(FileWireErrorCode::UnsupportedPath, "network and device paths are not opened on this computer"));
    }
    Err(FileWireError::new(FileWireErrorCode::InvalidPath, "the path must be absolute, without '..' or control characters"))
}

pub(crate) fn host_file_checked_name(name: &str) -> Result<(), FileWireError> {
    if local_child_name_is_safe(name, HOST_FILE_WINDOWS_RULES) {
        Ok(())
    } else {
        Err(FileWireError::new(FileWireErrorCode::InvalidPath, "this name cannot be used on this computer"))
    }
}

fn host_file_entry_kind(file_type: std::fs::FileType) -> FileWireEntryKind {
    if file_type.is_symlink() {
        FileWireEntryKind::Symlink
    } else if file_type.is_dir() {
        FileWireEntryKind::Dir
    } else if file_type.is_file() {
        FileWireEntryKind::File
    } else {
        FileWireEntryKind::Other
    }
}

fn host_file_home() -> Result<String, FileWireError> {
    let var = if HOST_FILE_WINDOWS_RULES { "USERPROFILE" } else { "HOME" };
    std::env::var(var).ok().filter(|home| !home.is_empty()).ok_or_else(|| FileWireError::new(FileWireErrorCode::NotFound, format!("{var} is not set on this computer")))
}

fn host_file_roots() -> Vec<String> {
    if HOST_FILE_WINDOWS_RULES {
        (b'A'..=b'Z').map(|drive| format!("{}:\\", drive as char)).filter(|root| Path::new(root).exists()).collect()
    } else {
        vec!["/".to_string()]
    }
}

/// 한 페이지 — 이름순으로 `cursor` 다음부터, 1000개와 바이트 예산 중 먼저 차는 데까지. 심볼릭 링크는 따라가지 않는다.
/// ponytail: 페이지마다 폴더 전체를 다시 읽고 정렬한다(항목 n 개면 n/1000 번) — 수십만 개 폴더가 느리면 세션에 목록을 쥐어 둔다.
fn host_file_list(dir: &Path, cursor: Option<&str>) -> Result<FileRpcOk, FileWireError> {
    let mut names: Vec<(String, std::fs::DirEntry)> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| file_wire_error_of_io(&e))? {
        let entry = entry.map_err(|e| file_wire_error_of_io(&e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if cursor.is_none_or(|cursor| name.as_str() > cursor) {
            names.push((name, entry));
        }
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let mut entries = Vec::new();
    let mut budget = HOST_FILE_LIST_PAGE_BUDGET_BYTES;
    let mut next = None;
    for (index, (name, entry)) in names.iter().enumerate() {
        // 나열하는 사이 지워진 항목 — 목록에서 빠지는 것이 맞다
        let Ok(meta) = entry.metadata() else { continue };
        let kind = host_file_entry_kind(meta.file_type());
        let wire = FileWireEntry { name: name.clone(), kind, size: if kind == FileWireEntryKind::File { meta.len() } else { 0 }, mtime_ms: file_mtime_ms(&meta) };
        let cost = serde_json::to_vec(&wire).map_or(usize::MAX, |json| json.len() + 1);
        if entries.len() == FILE_LIST_PAGE_MAX_ENTRIES || cost > budget {
            // 앞 페이지의 마지막 이름에서 이어받는다
            next = entries.last().map(|last: &FileWireEntry| last.name.clone()).or_else(|| index.checked_sub(1).map(|previous| names[previous].0.clone()));
            break;
        }
        budget -= cost;
        entries.push(wire);
    }
    Ok(FileRpcOk::List { entries, next })
}

fn host_file_stat(path: &Path) -> Result<FileRpcOk, FileWireError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| file_wire_error_of_io(&e))?;
    let kind = host_file_entry_kind(meta.file_type());
    Ok(FileRpcOk::Stat { kind, size: if kind == FileWireEntryKind::File { meta.len() } else { 0 }, mtime_ms: file_mtime_ms(&meta) })
}

fn host_file_mkdir(path: &Path) -> Result<FileRpcOk, FileWireError> {
    let name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| FileWireError::new(FileWireErrorCode::InvalidPath, "the path has no folder name"))?;
    host_file_checked_name(name)?;
    std::fs::create_dir(path).map_err(|e| file_wire_error_of_io(&e))?;
    Ok(FileRpcOk::Done {})
}

fn host_file_rename(path: &Path, new_name: &str) -> Result<FileRpcOk, FileWireError> {
    host_file_checked_name(new_name)?;
    let (Some(parent), Some(old_name)) = (path.parent(), path.file_name()) else {
        return Err(FileWireError::new(FileWireErrorCode::InvalidPath, "a drive or the root cannot be renamed"));
    };
    let to = parent.join(new_name);
    // rename 은 있는 파일을 말없이 덮는다 — 대소문자만 바꾸는 것(Windows 에서는 같은 파일)은 덮기가 아니다
    let same_file_new_case = HOST_FILE_WINDOWS_RULES && old_name.to_str().is_some_and(|old| old.eq_ignore_ascii_case(new_name));
    if !same_file_new_case && std::fs::symlink_metadata(&to).is_ok() {
        return Err(FileWireError::new(FileWireErrorCode::Exists, "an item with the new name already exists"));
    }
    std::fs::rename(path, &to).map_err(|e| file_wire_error_of_io(&e))?;
    Ok(FileRpcOk::Done {})
}

fn host_file_trash(paths: &[String], trash: &HostFileTrash, audit: &HostFileAuditLog) -> Result<FileRpcOk, FileWireError> {
    if paths.len() > FILE_LIST_PAGE_MAX_ENTRIES {
        return Err(FileWireError::new(FileWireErrorCode::TooManyEntries, format!("at most {FILE_LIST_PAGE_MAX_ENTRIES} items can be deleted at once")));
    }
    let checked = paths.iter().map(|path| host_file_checked_path(path)).collect::<Result<Vec<_>, _>>()?;
    if checked.is_empty() {
        return Ok(FileRpcOk::Done {});
    }
    let result = trash(&checked).map_err(|why| FileWireError::new(FileWireErrorCode::TrashUnavailable, why));
    for path in paths {
        audit.record(HostFileAuditOp::Trash, path, None, result.is_ok());
    }
    result.map(|()| FileRpcOk::Done {})
}

/// RPC 하나의 답. 바꾸는 것(`mkdir` · `rename` · `trash`)만 감사 파일에 적는다.
pub(crate) fn host_file_rpc_answer(op: FileRpcOp, trash: &HostFileTrash, audit: &HostFileAuditLog) -> FileRpcReply {
    let answered = match op {
        FileRpcOp::Info => host_file_home().map(|home| FileRpcOk::Info { path_style: if HOST_FILE_WINDOWS_RULES { FilePathStyle::Windows } else { FilePathStyle::Unix }, home }),
        FileRpcOp::Roots => Ok(FileRpcOk::Roots { roots: host_file_roots() }),
        FileRpcOp::List { path, cursor } => {
            let cursor_too_long = cursor.as_ref().is_some_and(|cursor| cursor.len() > gpv_remote_core::file_paths::HOST_FILE_PATH_MAX_BYTES);
            if cursor_too_long {
                Err(FileWireError::new(FileWireErrorCode::InvalidPath, "the list cursor is too long"))
            } else {
                host_file_checked_path(&path).and_then(|dir| host_file_list(&dir, cursor.as_deref()))
            }
        }
        FileRpcOp::Stat { path } => host_file_checked_path(&path).and_then(|path| host_file_stat(&path)),
        FileRpcOp::Mkdir { path } => {
            let made = host_file_checked_path(&path).and_then(|checked| host_file_mkdir(&checked));
            audit.record(HostFileAuditOp::Mkdir, &path, None, made.is_ok());
            made
        }
        FileRpcOp::Rename { path, new_name } => {
            let renamed = host_file_checked_path(&path).and_then(|checked| host_file_rename(&checked, &new_name));
            audit.record(HostFileAuditOp::Rename, &path, None, renamed.is_ok());
            renamed
        }
        FileRpcOp::Trash { paths } => host_file_trash(&paths, trash, audit),
        FileRpcOp::Unknown => Err(FileWireError::new(FileWireErrorCode::Io, "this computer's app does not know that file operation")),
    };
    match answered {
        Ok(ok) => FileRpcReply::Ok(ok),
        Err(e) => FileRpcReply::Err(e),
    }
}

/// `download` 의 원본. 읽기는 심볼릭 링크를 따라간다 — 사용자가 읽을 수 있는 것이면 읽힌다.
pub(crate) fn host_file_open_for_download(path: &str) -> Result<(std::fs::File, u64, Option<i64>, Option<u32>), FileWireError> {
    let path = host_file_checked_path(path)?;
    let file = std::fs::File::open(&path).map_err(|e| file_wire_error_of_io(&e))?;
    let meta = file.metadata().map_err(|e| file_wire_error_of_io(&e))?;
    if !meta.is_file() {
        return Err(FileWireError::new(FileWireErrorCode::Io, "only files can be received — folders are walked by the file window"));
    }
    Ok((file, meta.len(), file_mtime_ms(&meta), file_unix_mode(&meta)))
}

/// `upload` 의 대상 경로 — 폴더 · 이름 검사와 덮어쓰기 판정을 지난 것.
pub(crate) fn host_file_upload_target(dir: &str, name: &str, overwrite: bool) -> Result<PathBuf, FileWireError> {
    let dir = host_file_checked_path(dir)?;
    host_file_checked_name(name)?;
    let meta = std::fs::metadata(&dir).map_err(|e| file_wire_error_of_io(&e))?;
    if !meta.is_dir() {
        return Err(FileWireError::new(FileWireErrorCode::NotADirectory, "the destination is not a folder"));
    }
    let target = dir.join(name);
    if !overwrite && std::fs::symlink_metadata(&target).is_ok() {
        return Err(FileWireError::new(FileWireErrorCode::Exists, "an item with that name already exists"));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_file_audit::HOST_FILE_AUDIT_FILE_NAME;
    use crate::host_peers::scratch_state_dir;

    fn list_page(dir: &Path, cursor: Option<&str>) -> (Vec<String>, Option<String>) {
        match host_file_list(dir, cursor).unwrap() {
            FileRpcOk::List { entries, next } => (entries.into_iter().map(|entry| entry.name).collect(), next),
            other => panic!("list 가 아닌 답: {other:?}"),
        }
    }

    #[test]
    fn listing_pages_through_a_large_folder_by_name_without_losing_or_repeating_entries() {
        let dir = scratch_state_dir("host-files-list");
        let total = FILE_LIST_PAGE_MAX_ENTRIES * 2 + 5;
        for index in 0..total {
            std::fs::write(dir.join(format!("f{index:05}")), b"x").unwrap();
        }
        std::fs::create_dir(dir.join("sub")).unwrap();
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let (names, next) = list_page(&dir, cursor.as_deref());
            assert!(names.len() <= FILE_LIST_PAGE_MAX_ENTRIES);
            seen.extend(names);
            match next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        let mut expected: Vec<String> = (0..total).map(|index| format!("f{index:05}")).chain(["sub".to_string()]).collect();
        expected.sort();
        assert_eq!(seen, expected);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_page_of_long_names_stays_inside_the_reply_frame() {
        let dir = scratch_state_dir("host-files-budget");
        // 255바이트 이름(3바이트 문자 85개) 1200개 — 1000개면 프레임 상한을 넘는다
        for index in 0..1200 {
            std::fs::write(dir.join(format!("{index:04}{}", "가".repeat(83))), b"").unwrap();
        }
        let page = host_file_list(&dir, None).unwrap();
        let json = serde_json::to_vec(&gpv_remote_core::file_wire::FileRpcResponse { id: u32::MAX, reply: FileRpcReply::Ok(page.clone()) }).unwrap();
        assert!(json.len() <= FILE_RPC_FRAME_MAX_BYTES, "{}", json.len());
        let FileRpcOk::List { entries, next } = page else { unreachable!() };
        assert!(entries.len() < FILE_LIST_PAGE_MAX_ENTRIES && next.as_deref() == entries.last().map(|entry| entry.name.as_str()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rpc_answers_reject_bad_paths_and_names_and_audit_only_changes() {
        let dir = scratch_state_dir("host-files-rpc");
        let audit = HostFileAuditLog::new(dir.join(HOST_FILE_AUDIT_FILE_NAME), "gpv-rv1:AA".into());
        let trashed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = trashed.clone();
        let fake_trash: HostFileTrash = Arc::new(move |paths: &[PathBuf]| {
            recorder.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(paths);
            Ok(())
        });
        let answer = |op| host_file_rpc_answer(op, &fake_trash, &audit);
        let code = |reply: FileRpcReply| match reply {
            FileRpcReply::Err(e) => e.code,
            FileRpcReply::Ok(ok) => panic!("거절돼야 하는데 {ok:?}"),
        };
        let root = dir.to_string_lossy().into_owned();
        let sub = dir.join("sub").to_string_lossy().into_owned();

        assert_eq!(answer(FileRpcOp::Mkdir { path: sub.clone() }), FileRpcReply::Ok(FileRpcOk::Done {}));
        assert_eq!(code(answer(FileRpcOp::Mkdir { path: sub.clone() })), FileWireErrorCode::Exists);
        assert_eq!(code(answer(FileRpcOp::Mkdir { path: "relative".into() })), FileWireErrorCode::InvalidPath);
        assert_eq!(code(answer(FileRpcOp::List { path: format!("{root}/sub/../sub"), cursor: None })), FileWireErrorCode::InvalidPath);
        if HOST_FILE_WINDOWS_RULES {
            assert_eq!(code(answer(FileRpcOp::Stat { path: r"\\server\share\x".into() })), FileWireErrorCode::UnsupportedPath);
            assert_eq!(code(answer(FileRpcOp::Mkdir { path: format!(r"{root}\CON") })), FileWireErrorCode::InvalidPath);
        }
        assert_eq!(code(answer(FileRpcOp::Rename { path: sub.clone(), new_name: "../escape".into() })), FileWireErrorCode::InvalidPath);
        std::fs::write(dir.join("taken"), b"").unwrap();
        assert_eq!(code(answer(FileRpcOp::Rename { path: sub.clone(), new_name: "taken".into() })), FileWireErrorCode::Exists);
        assert_eq!(answer(FileRpcOp::Rename { path: sub.clone(), new_name: "renamed".into() }), FileRpcReply::Ok(FileRpcOk::Done {}));
        assert!(dir.join("renamed").is_dir());
        assert!(matches!(answer(FileRpcOp::Stat { path: dir.join("taken").to_string_lossy().into_owned() }), FileRpcReply::Ok(FileRpcOk::Stat { kind: FileWireEntryKind::File, size: 0, .. })));
        assert_eq!(code(answer(FileRpcOp::Stat { path: dir.join("missing").to_string_lossy().into_owned() })), FileWireErrorCode::NotFound);
        assert_eq!(code(answer(FileRpcOp::List { path: dir.join("taken").to_string_lossy().into_owned(), cursor: None })), FileWireErrorCode::NotADirectory);
        assert!(matches!(answer(FileRpcOp::Info), FileRpcReply::Ok(FileRpcOk::Info { .. })));
        assert!(matches!(answer(FileRpcOp::Roots), FileRpcReply::Ok(FileRpcOk::Roots { roots }) if !roots.is_empty()));
        assert_eq!(code(answer(FileRpcOp::Unknown)), FileWireErrorCode::Io);

        let taken = dir.join("taken").to_string_lossy().into_owned();
        assert_eq!(answer(FileRpcOp::Trash { paths: vec![taken.clone()] }), FileRpcReply::Ok(FileRpcOk::Done {}));
        assert_eq!(*trashed.lock().unwrap_or_else(|e| e.into_inner()), vec![PathBuf::from(&taken)]);
        assert_eq!(code(answer(FileRpcOp::Trash { paths: vec![taken.clone(), "relative".into()] })), FileWireErrorCode::InvalidPath);
        assert_eq!(code(answer(FileRpcOp::Trash { paths: vec![taken.clone(); FILE_LIST_PAGE_MAX_ENTRIES + 1] })), FileWireErrorCode::TooManyEntries);
        let no_trash: HostFileTrash = Arc::new(|_: &[PathBuf]| Err("no trash on this desktop".into()));
        assert_eq!(code(host_file_rpc_answer(FileRpcOp::Trash { paths: vec![taken.clone()] }, &no_trash, &audit)), FileWireErrorCode::TrashUnavailable);
        assert!(dir.join("taken").exists(), "휴지통이 없으면 영구 삭제로 넘어가지 않는다");

        let ops: Vec<(String, bool)> = std::fs::read_to_string(dir.join(HOST_FILE_AUDIT_FILE_NAME))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .map(|line| (line["op"].as_str().unwrap().to_string(), line["ok"].as_bool().unwrap()))
            .collect();
        let expected_mkdir_fails = if HOST_FILE_WINDOWS_RULES { 3 } else { 2 };
        assert_eq!(ops.iter().filter(|(op, _)| op == "mkdir").count(), 1 + expected_mkdir_fails);
        assert_eq!(ops.iter().filter(|(op, ok)| op == "rename" && *ok).count(), 1);
        assert_eq!(ops.iter().filter(|(op, ok)| op == "trash" && *ok).count(), 1);
        assert_eq!(ops.iter().filter(|(op, ok)| op == "trash" && !*ok).count(), 1);
        assert!(ops.iter().all(|(op, _)| ["mkdir", "rename", "trash"].contains(&op.as_str())), "조회는 적지 않는다: {ops:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
