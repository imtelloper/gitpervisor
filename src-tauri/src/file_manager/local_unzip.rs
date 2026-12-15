//! 이 PC 에서 zip 풀기(`fm_local_unzip`) — zip 옆에 **새로 만든** 폴더 안에만 푼다. 원격의 zip 은 풀지 않는다: SFTP 에는 명령
//! 실행이 없고, 원격 데스크톱 호스트에는 그런 RPC 가 없다.
//!
//! 항목 이름은 믿지 않는다(zip slip) — 폴더 밖을 가리키거나 이 PC 에 만들 수 없는 이름이 하나라도 있으면 전체를 실패시키고 만든
//! 폴더를 치운다. 일부만 풀린 결과를 조용히 남기지 않는다.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use gpv_remote_core::file_paths::local_child_name_is_safe;

use super::local_files::{fm_io_code, fm_local_absolute};
use super::transfer_plan::fm_keep_both_name;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_file_manager, text_files};

/// 만든 폴더의 절대 경로를 돌려준다.
pub async fn fm_local_unzip(path: &str) -> Result<String, IpcError> {
    let zip_path = fm_local_absolute(path)?.to_path_buf();
    let shown = path.to_string();
    tokio::task::spawn_blocking(move || fm_unzip_beside(&zip_path))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_file_manager::fm_unzip_failed(&shown, &e)))?
        .map(|dest| dest.to_string_lossy().into_owned())
}

/// 폴더 창 [여기에 풀기] — 확장자로 zip · 7z 를 가른다. 둘 다 옆에 **새로 만든** 폴더에만 풀고, 실패하면 그 폴더를 치운다.
pub(crate) fn fm_extract_beside(archive: &Path) -> Result<PathBuf, IpcError> {
    let is_7z = archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    if is_7z { fm_un7z_beside(archive) } else { fm_unzip_beside(archive) }
}

/// 7z 항목 이름은 라이브러리의 `safe_join` 이 거른다(폴더 밖 · 절대 경로 · 링크를 거치는 경로를 거절 — zip 쪽과 같은 zip slip 방어).
/// 암호 · bzip2 · PPMd 로 묶인 7z 는 기능을 꺼 두어(Cargo.toml) 풀기 실패로 알린다.
fn fm_un7z_beside(archive: &Path) -> Result<PathBuf, IpcError> {
    let shown = archive.to_string_lossy();
    let failed = |code, reason: &dyn std::fmt::Display| IpcError::new(code, text_file_manager::fm_unzip_failed(&shown, reason));
    let (Some(parent), Some(stem)) = (archive.parent(), archive.file_stem()) else {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
    };
    // 폴더를 만들기 전에 머리말을 읽어 본다 — 7z 가 아니거나 못 여는 파일이면 아무것도 남기지 않는다.
    sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty()).map_err(|e| failed(ErrorCode::Io, &e))?;
    let dest = fm_unzip_new_folder(parent, &stem.to_string_lossy()).map_err(|e| failed(fm_io_code(&e), &e))?;
    match sevenz_rust2::decompress_file(archive, &dest) {
        Ok(()) => Ok(dest),
        Err(reason) => {
            // 방금 create_dir 로 새로 만든 폴더라 통째로 지워도 남의 것이 없다.
            if let Err(e) = std::fs::remove_dir_all(&dest) {
                log::warn!("[file-manager] could not remove the half-extracted folder {}: {e}", dest.display());
            }
            Err(failed(ErrorCode::Io, &reason))
        }
    }
}

pub(crate) fn fm_unzip_beside(zip_path: &Path) -> Result<PathBuf, IpcError> {
    let shown = zip_path.to_string_lossy();
    let failed = |code, reason: &dyn std::fmt::Display| IpcError::new(code, text_file_manager::fm_unzip_failed(&shown, reason));
    let (Some(parent), Some(stem)) = (zip_path.parent(), zip_path.file_stem()) else {
        return Err(IpcError::new(ErrorCode::Io, text_files::invalid_path()));
    };
    // 폴더를 만들기 전에 연다 — zip 이 아니거나 못 여는 파일이면 아무것도 남기지 않는다. 파일 핸들에서 스트리밍으로 읽는다(5GB 대
    // zip 도 메모리에 올리지 않는다).
    let file = File::open(zip_path).map_err(|e| failed(fm_io_code(&e), &e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| failed(ErrorCode::Io, &e))?;
    let dest = fm_unzip_new_folder(parent, &stem.to_string_lossy()).map_err(|e| failed(fm_io_code(&e), &e))?;
    match fm_unzip_entries(&mut archive, &dest) {
        Ok(()) => Ok(dest),
        Err(reason) => {
            // 방금 create_dir 로 새로 만든 폴더라 통째로 지워도 남의 것이 없다.
            if let Err(e) = std::fs::remove_dir_all(&dest) {
                log::warn!("[file-manager] could not remove the half-extracted folder {}: {e}", dest.display());
            }
            Err(failed(ErrorCode::Io, &reason))
        }
    }
}

/// `parent` 에 새 폴더를 만든다 — `stem` 이 있으면 `stem (1)` …. `create_dir`(create_dir_all 아님)라 이미 있던 폴더에는 풀지 않는다.
fn fm_unzip_new_folder(parent: &Path, stem: &str) -> std::io::Result<PathBuf> {
    let first = parent.join(stem);
    match std::fs::create_dir(&first) {
        Ok(()) => return Ok(first),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    // 깨진 링크도 이름을 차지한다 — exists() 는 그것을 없다고 본다.
    let name = fm_keep_both_name(stem, |c| parent.join(c).symlink_metadata().is_ok())
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::AlreadyExists))?;
    let dest = parent.join(name);
    std::fs::create_dir(&dest)?;
    Ok(dest)
}

/// 실패하면 사유 문장.
fn fm_unzip_entries(archive: &mut zip::ZipArchive<File>, dest: &Path) -> Result<(), String> {
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = fm_zip_entry_name(entry.name_raw(), entry.name());
        let rel = fm_zip_entry_rel_path(&name, cfg!(windows)).ok_or_else(|| text_file_manager::fm_unzip_entry_unsafe(&name))?;
        // 링크를 만들면 뒤 항목이 그 링크를 거쳐 폴더 밖에 쓰일 수 있다 — 만들지 않고, 말없이 빠뜨리지도 않는다.
        if entry.is_symlink() {
            return Err(text_file_manager::fm_unzip_entry_symlink(&name));
        }
        let target = dest.join(&rel);
        let written = if entry.is_dir() { std::fs::create_dir_all(&target) } else { fm_unzip_file(&mut entry, &target) };
        written.map_err(|e| text_file_manager::fm_unzip_entry_failed(&name, &e))?;
    }
    Ok(())
}

fn fm_unzip_file(entry: &mut impl Read, target: &Path) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // create_new — 같은 이름이 두 번 든 zip(Windows 에선 대소문자만 다른 이름 포함)이 앞 파일을 말없이 덮지 않게.
    let mut out = File::create_new(target)?;
    std::io::copy(entry, &mut out)?;
    Ok(())
}

/// 항목 이름. 한국에서 만든 zip 은 UTF-8 플래그 없이 CP949 로 이름을 쓴 것이 많은데 zip 크레이트는 그것을 CP437 로 풀어 깨뜨린다 —
/// 원래 바이트가 UTF-8 이면 그대로, 아니면 CP949(`EUC_KR` = 확장 완성형), 그것도 깨지면 크레이트의 이름. (Info-ZIP 유니코드 경로
/// 확장이 있으면 크레이트가 원래 바이트 자리에 UTF-8 을 넣어 준다.) `text::encoding::decode` 는 쓰지 않는다 — 짧은 이름에는
/// chardetng 추측이 windows-1252 로 빠지기 쉽다.
pub(crate) fn fm_zip_entry_name(raw: &[u8], crate_name: &str) -> String {
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    match encoding_rs::EUC_KR.decode_without_bom_handling_and_without_replacement(raw) {
        Some(text) => text.into_owned(),
        None => crate_name.to_string(),
    }
}

/// 항목 이름 → 풀 폴더 아래의 상대 경로. `/` · `\` 를 모두 구분자로 보고 빈 조각 · `.` 은 건너뛴다. None = 이 항목 때문에 **전체를**
/// 풀지 않는다: `..` · 절대 경로(`/` · `\` 시작) · `:` 이 든 조각(드라이브 · Windows ADS) · NUL · 이 PC 에 만들 수 없는 이름
/// (`windows_rules` 면 예약 장치 이름 · 끝의 점/공백 등 — `local_child_name_is_safe`).
pub(crate) fn fm_zip_entry_rel_path(name: &str, windows_rules: bool) -> Option<PathBuf> {
    if name.contains('\0') || name.starts_with(['/', '\\']) {
        return None;
    }
    let mut rel = PathBuf::new();
    for piece in name.split(['/', '\\']) {
        if piece.is_empty() || piece == "." {
            continue;
        }
        if piece == ".." || piece.contains(':') || !local_child_name_is_safe(piece, windows_rules) {
            return None;
        }
        rel.push(piece);
    }
    Some(rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fm_test_zip(path: &Path, entries: &[(&str, Option<&[u8]>)]) {
        let mut w = zip::ZipWriter::new(File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in entries {
            match body {
                Some(body) => {
                    w.start_file(*name, opts).unwrap();
                    w.write_all(body).unwrap();
                }
                None => w.add_directory(*name, opts).unwrap(),
            }
        }
        w.finish().unwrap();
    }

    #[test]
    fn fm_zip_entry_rel_path_refuses_escapes() {
        let ok = |n: &str| fm_zip_entry_rel_path(n, true);
        assert_eq!(ok("a/b.txt"), Some(Path::new("a").join("b.txt")));
        assert_eq!(ok(r"a\b\c.txt"), Some(Path::new("a").join("b").join("c.txt")));
        assert_eq!(ok("./a//b/"), Some(Path::new("a").join("b")));
        assert_eq!(ok("한글/파일.txt"), Some(Path::new("한글").join("파일.txt")));
        for bad in ["../evil.txt", "a/../../evil", r"a\..\..\evil", "/etc/passwd", r"\Windows\x", "C:/x", r"C:\x", "C:x", "a/b:ads", "a\0b", "a/CON", "a/nul.txt", "a/b."] {
            assert_eq!(fm_zip_entry_rel_path(bad, true), None, "{bad:?}");
        }
        // 유닉스 규칙에서도 `:` · `..` · 절대 경로는 거절, 예약 장치 이름은 통과
        assert_eq!(fm_zip_entry_rel_path("a:b", false), None);
        assert_eq!(fm_zip_entry_rel_path("../x", false), None);
        assert_eq!(fm_zip_entry_rel_path("/x", false), None);
        assert_eq!(fm_zip_entry_rel_path("CON", false), Some(PathBuf::from("CON")));
    }

    #[test]
    fn fm_zip_entry_name_reads_cp949_names() {
        let (cp949, _, _) = encoding_rs::EUC_KR.encode("보고서/결과.txt");
        assert!(std::str::from_utf8(&cp949).is_err());
        assert_eq!(fm_zip_entry_name(&cp949, "garbled"), "보고서/결과.txt");
        assert_eq!(fm_zip_entry_name("이미 UTF-8.txt".as_bytes(), "garbled"), "이미 UTF-8.txt");
        // CP949 로도 못 읽으면 크레이트의 이름
        assert_eq!(fm_zip_entry_name(&[0xFF, 0xFF, 0x41], "fallback"), "fallback");
    }

    #[test]
    fn fm_local_unzip_extracts_into_a_new_folder_and_numbers_the_next_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let zip_path = dir.path().join("arch.zip");
        fm_test_zip(&zip_path, &[("docs/", None), ("docs/a.txt", Some(b"hello")), ("b.txt", Some(b"bee")), (r"x\y\c.txt", Some(b"sea"))]);
        let zip_str = zip_path.to_string_lossy().into_owned();
        tauri::async_runtime::block_on(async {
            let first = PathBuf::from(fm_local_unzip(&zip_str).await.unwrap());
            assert_eq!(first, dir.path().join("arch"));
            assert_eq!(std::fs::read(first.join("docs").join("a.txt")).unwrap(), b"hello");
            assert_eq!(std::fs::read(first.join("b.txt")).unwrap(), b"bee");
            assert_eq!(std::fs::read(first.join("x").join("y").join("c.txt")).unwrap(), b"sea");
            let second = PathBuf::from(fm_local_unzip(&zip_str).await.unwrap());
            assert_eq!(second, dir.path().join("arch (1)"));
            assert_eq!(std::fs::read(second.join("b.txt")).unwrap(), b"bee");
            // zip 이 아닌 파일 — 폴더를 만들지 않는다
            std::fs::write(dir.path().join("fake.zip"), b"not a zip").unwrap();
            assert!(fm_local_unzip(&dir.path().join("fake.zip").to_string_lossy()).await.is_err());
            assert!(!dir.path().join("fake").exists());
            assert_eq!(fm_local_unzip("relative.zip").await.unwrap_err().code, ErrorCode::Io);
        });
    }

    #[test]
    fn fm_local_unzip_refuses_zip_slip_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let inner = dir.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        let zip_path = inner.join("evil.zip");
        // 정상 항목이 먼저 풀린 뒤에 걸린다 — 만든 폴더째 치워야 한다
        fm_test_zip(&zip_path, &[("ok.txt", Some(b"fine")), ("../evil.txt", Some(b"x")), ("../../evil2.txt", Some(b"x"))]);
        let err = tauri::async_runtime::block_on(fm_local_unzip(&zip_path.to_string_lossy())).unwrap_err();
        assert!(err.message.contains("../evil.txt"), "{}", err.message);
        assert!(!inner.join("evil").exists(), "the half-extracted folder is removed");
        assert!(!inner.join("evil.txt").exists() && !dir.path().join("evil.txt").exists() && !dir.path().join("evil2.txt").exists());
        let left: Vec<_> = std::fs::read_dir(&inner).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["evil.zip"]);
    }
}
