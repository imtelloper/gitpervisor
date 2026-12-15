//! 이 PC 에서 고른 항목을 zip · 7z 로 묶기 — 폴더 창의 [압축하기](반디집의 "○○.zip 으로 압축", 사용자 요청 2026-12-15).
//! 묻지 않고 같은 폴더에 `<이름>.zip`·`<이름>.7z` 을 만든다(있으면 `<이름> (1).zip`). 강도는 설정 › 일반의 `archive_level`.
//! 원격 쪽 묶기는 remote/net 의 `host_file_zip` 이 따로 한다 — 메인 exe 는 그 크레이트를 링크할 수 없어(Cargo.toml 주석) 같은
//! 일을 여기서 짧게 다시 한다.
//!
//! 실패 · 중단이면 만들던 파일을 지운다 — 반쯤 된 압축 파일을 조용히 남기지 않는다.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, Timelike};
use sevenz_rust2::encoder_options::Lzma2Options;
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::local_files::fm_io_code;
use super::transfer_plan::fm_keep_both_name;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_file_manager;

/// 압축 형식 — 프런트 `ArchiveFormat`("zip" | "7z").
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub enum FmArchiveFormat {
    #[serde(rename = "zip")]
    Zip,
    #[serde(rename = "7z")]
    SevenZ,
}

impl FmArchiveFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZ => "7z",
        }
    }
}

/// 압축 강도 — 설정 `archive_level`("fast" | "normal" | "max"). 모르는 값은 프런트가 "fast" 로 보낸다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FmArchiveLevel {
    Fast,
    Normal,
    Max,
}

impl FmArchiveLevel {
    /// deflate 단계(zip) — 1 은 6 보다 몇 배 빠르고 조금 크다.
    fn deflate(self) -> i64 {
        match self {
            Self::Fast => 1,
            Self::Normal => 6,
            Self::Max => 9,
        }
    }

    /// LZMA2 프리셋(7z) — 7-Zip 의 "빠르게 · 보통 · 최고"와 같은 자리.
    fn lzma2(self) -> u32 {
        match self {
            Self::Fast => 1,
            Self::Normal => 5,
            Self::Max => 9,
        }
    }
}

/// 다시 압축해도 줄지 않는 형식 — 그대로 담아(zip Stored · 7z COPY) CPU 를 아낀다(원격 쪽 목록과 같은 생각).
const FM_ZIP_STORED_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mkv", "mov", "avi", "webm", "wmv", "mp3", "m4a", "aac", "flac", "ogg", "opus", "jpg", "jpeg", "png", "gif", "webp", "avif", "heic",
    "zip", "7z", "rar", "gz", "tgz", "bz2", "xz", "zst", "jar", "apk", "pdf", "docx", "xlsx", "pptx", "woff", "woff2",
];

struct FmZipEntry {
    /// zip 안 이름 — 고른 항목의 부모 폴더 기준, 구분자 `/`.
    name: String,
    path: PathBuf,
    is_dir: bool,
}

/// 같은 폴더의 항목들(이미 허용 루트 검사를 지난 절대 경로) → 만든 압축 파일의 절대 경로.
pub fn fm_archive_beside(items: &[PathBuf], format: FmArchiveFormat, level: FmArchiveLevel) -> Result<PathBuf, IpcError> {
    let first = items.first().ok_or_else(|| IpcError::new(ErrorCode::Io, text_file_manager::fm_zip_nothing_selected()))?;
    let dir = first.parent().ok_or_else(|| IpcError::new(ErrorCode::Io, text_file_manager::fm_zip_nothing_selected()))?.to_path_buf();
    if items.iter().any(|p| p.parent() != Some(dir.as_path())) {
        return Err(IpcError::new(ErrorCode::Io, text_file_manager::fm_zip_mixed_folders()));
    }
    let names: Vec<String> = items.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
    let stem = fm_zip_stem(&names, first.is_dir(), &dir);
    let wanted = format!("{stem}.{}", format.extension());
    let taken = |c: &str| dir.join(c).symlink_metadata().is_ok();
    let zip_name = if taken(&wanted) { fm_keep_both_name(&wanted, taken) } else { Some(wanted.clone()) }
        .ok_or_else(|| IpcError::new(ErrorCode::AlreadyExists, text_file_manager::fm_name_exists(&dir.join(&wanted).to_string_lossy())))?;
    let target = dir.join(&zip_name);
    let shown = target.to_string_lossy().into_owned();
    let failed = |code, reason: &dyn std::fmt::Display| IpcError::new(code, text_file_manager::fm_zip_failed(&shown, reason));

    let entries = fm_zip_walk(&dir, &names).map_err(|e| failed(fm_io_code(&e), &e))?;
    // create_new — 그사이 같은 이름이 생겼으면 덮지 않는다.
    let file = File::create_new(&target).map_err(|e| failed(fm_io_code(&e), &e))?;
    let written = match format {
        FmArchiveFormat::Zip => fm_zip_write(file, &entries, level),
        FmArchiveFormat::SevenZ => fm_7z_write(file, &entries, level),
    };
    match written {
        Ok(()) => Ok(target),
        Err(reason) => {
            if let Err(e) = std::fs::remove_file(&target) {
                log::warn!("[file-manager] could not remove the partial archive {}: {e}", target.display());
            }
            Err(failed(ErrorCode::Io, &reason))
        }
    }
}

/// zip 이름(확장자 빼고): 하나면 그 이름(파일은 확장자를 뗀다), 여럿이면 들어 있는 폴더 이름.
fn fm_zip_stem(names: &[String], first_is_dir: bool, dir: &Path) -> String {
    let stem = match names {
        [one] if first_is_dir => one.clone(),
        [one] => Path::new(one).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| one.clone()),
        _ => dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
    };
    // 드라이브 루트(`C:\`)처럼 이름이 없는 폴더 — 빈 이름이면 ".zip" 이 된다
    if stem.is_empty() { "archive".to_string() } else { stem }
}

/// 고른 항목을 깊이 우선으로 걷는다. 심볼릭 링크 · 정션은 건너뛴다 — 따라가면 순환할 수 있다.
fn fm_zip_walk(dir: &Path, names: &[String]) -> std::io::Result<Vec<FmZipEntry>> {
    let mut out = Vec::new();
    let mut pending: Vec<(PathBuf, String)> = names.iter().rev().map(|n| (dir.join(n), n.clone())).collect();
    while let Some((path, name)) = pending.pop() {
        let ft = std::fs::symlink_metadata(&path)?.file_type();
        if ft.is_dir() {
            let mut children: Vec<(PathBuf, String)> = std::fs::read_dir(&path)?
                .map(|c| c.map(|c| (c.path(), format!("{name}/{}", c.file_name().to_string_lossy()))))
                .collect::<std::io::Result<_>>()?;
            children.sort_by(|a, b| a.1.cmp(&b.1));
            pending.extend(children.into_iter().rev());
            out.push(FmZipEntry { name, path, is_dir: true });
        } else if ft.is_file() {
            out.push(FmZipEntry { name, path, is_dir: false });
        }
    }
    Ok(out)
}

fn fm_archive_precompressed(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(s, ext)| !s.is_empty() && FM_ZIP_STORED_EXTENSIONS.iter().any(|k| k.eq_ignore_ascii_case(ext)))
}

fn fm_zip_options(entry: &FmZipEntry, level: FmArchiveLevel) -> SimpleFileOptions {
    let mut options = if entry.is_dir || fm_archive_precompressed(&entry.name) {
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
    } else {
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(level.deflate()))
    };
    // 4GiB 를 넘는 영상이 흔하다 — 파일은 늘 zip64 로.
    options = options.large_file(!entry.is_dir);
    if let Some(t) = std::fs::metadata(&entry.path).and_then(|m| m.modified()).ok().and_then(fm_zip_local_time) {
        options = options.last_modified_time(t);
    }
    options
}

/// zip(DOS) 시각은 관례상 지역 시각이다. 1980~2107 밖이면 None(라이브러리 기본값).
fn fm_zip_local_time(t: std::time::SystemTime) -> Option<DateTime> {
    let l: chrono::DateTime<Local> = t.into();
    let year = u16::try_from(l.year()).ok()?;
    DateTime::from_date_and_time(year, l.month() as u8, l.day() as u8, l.hour() as u8, l.minute() as u8, l.second() as u8).ok()
}

fn fm_zip_write(file: File, entries: &[FmZipEntry], level: FmArchiveLevel) -> Result<(), String> {
    let mut zip = ZipWriter::new(BufWriter::with_capacity(256 * 1024, file));
    for entry in entries {
        let options = fm_zip_options(entry, level);
        if entry.is_dir {
            zip.add_directory(entry.name.as_str(), options).map_err(|e| e.to_string())?;
            continue;
        }
        let mut source = File::open(&entry.path).map_err(|e| format!("{}: {e}", entry.name))?;
        zip.start_file(entry.name.as_str(), options).map_err(|e| e.to_string())?;
        std::io::copy(&mut source, &mut zip).map_err(|e| format!("{}: {e}", entry.name))?;
    }
    let mut out = zip.finish().map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
}

/// 7z 는 파일마다 따로 압축한다(non-solid) — 한 덩어리(solid)보다 조금 크지만 영상처럼 큰 파일을 담을 때 메모리를 쓰지 않는다.
fn fm_7z_write(file: File, entries: &[FmZipEntry], level: FmArchiveLevel) -> Result<(), String> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8) as u32);
    // chunk 0 = 사전 크기 — 그보다 큰 파일만 조각으로 나눠 여러 스레드가 나눠 누른다.
    let lzma2 = || vec![Lzma2Options::from_level_mt(level.lzma2(), threads, 0).into()];
    let mut sz = ArchiveWriter::new(BufWriter::with_capacity(256 * 1024, file)).map_err(|e| e.to_string())?;
    for entry in entries {
        let item = ArchiveEntry::from_path(&entry.path, entry.name.clone());
        if entry.is_dir {
            sz.push_archive_entry::<File>(item, None).map_err(|e| format!("{}: {e}", entry.name))?;
            continue;
        }
        let methods = if fm_archive_precompressed(&entry.name) { vec![EncoderMethod::COPY.into()] } else { lzma2() };
        sz.set_content_methods(methods);
        let source = File::open(&entry.path).map_err(|e| format!("{}: {e}", entry.name))?;
        sz.push_archive_entry(item, Some(source)).map_err(|e| format!("{}: {e}", entry.name))?;
    }
    let mut out = sz.finish().map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn fm_archive_beside_names_by_selection_and_round_trips() {
        let base = std::env::temp_dir().join(format!("gpv-fm-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("사진");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello hello hello").unwrap();
        std::fs::write(dir.join("sub").join("b.png"), b"png").unwrap();

        // 파일 하나 → 확장자 뗀 이름
        let z1 = fm_archive_beside(&[dir.join("a.txt")], FmArchiveFormat::Zip, FmArchiveLevel::Fast).unwrap();
        assert_eq!(z1.file_name().unwrap(), "a.zip");
        // 같은 이름이 있으면 번호
        let z2 = fm_archive_beside(&[dir.join("a.txt")], FmArchiveFormat::Zip, FmArchiveLevel::Fast).unwrap();
        assert_eq!(z2.file_name().unwrap(), "a (1).zip");
        // 여럿 → 폴더 이름, 하위 폴더까지 담긴다
        let z3 = fm_archive_beside(&[dir.join("a.txt"), dir.join("sub")], FmArchiveFormat::Zip, FmArchiveLevel::Fast).unwrap();
        assert_eq!(z3.file_name().unwrap(), "사진.zip");
        let mut ar = zip::ZipArchive::new(File::open(&z3).unwrap()).unwrap();
        let mut names: Vec<String> = (0..ar.len()).map(|i| ar.by_index(i).unwrap().name().to_string()).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "sub/", "sub/b.png"]);
        let mut text = String::new();
        ar.by_name("a.txt").unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello hello hello");

        // 다른 폴더의 항목을 섞으면 거절
        assert!(fm_archive_beside(&[dir.join("a.txt"), dir.join("sub").join("b.png")], FmArchiveFormat::Zip, FmArchiveLevel::Fast).is_err());
        assert!(fm_archive_beside(&[], FmArchiveFormat::Zip, FmArchiveLevel::Fast).is_err());

        // 7z(최고 강도) — 같은 이름 규칙, 풀면 내용이 그대로다
        let z4 = fm_archive_beside(&[dir.join("a.txt"), dir.join("sub")], FmArchiveFormat::SevenZ, FmArchiveLevel::Max).unwrap();
        assert_eq!(z4.file_name().unwrap(), "사진.7z");
        let out = super::super::local_unzip::fm_extract_beside(&z4).unwrap();
        assert_eq!(out.file_name().unwrap(), "사진");
        assert_eq!(std::fs::read(out.join("a.txt")).unwrap(), b"hello hello hello");
        assert_eq!(std::fs::read(out.join("sub").join("b.png")).unwrap(), b"png");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
