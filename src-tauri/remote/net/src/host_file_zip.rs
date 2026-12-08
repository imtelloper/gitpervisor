//! 원격 PC 에서 선택 항목을 zip 으로 묶는다(`FileStreamOpen::Zip` — DOCS/remote-file-transfer-design.md §5 · §6).
//!
//! 호스트가 자기 디스크에서 `dir/<zip_name>.gpv-part` 에 쓰고, 다 되면 완성본 이름으로 바꾼다. 묶기는 블로킹 스레드에서 돈다 —
//! 비동기 쪽은 진행을 프레임으로 내보내고 취소를 전할 뿐이다. 블로킹 스레드는 세션이 끝나 태스크가 중단돼도 혼자 계속 돌기 때문에
//! (`JoinSet::shutdown` 은 비동기 태스크만 멈춘다) 비동기 쪽이 놓일 때 지킴이가 취소 플래그를 세운다. `.gpv-part` 는 블로킹 스레드가
//! 취소 · 실패를 보고 스스로 지운다.

use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpv_remote_core::file_wire::{
    FileWireError, FileWireErrorCode, FileZipFrame, FILE_LIST_PAGE_MAX_ENTRIES, FILE_PART_SUFFIX, FILE_STREAM_HEAD_MAX_BYTES, FILE_ZIP_KEEPALIVE_MS, FILE_ZIP_MAX_ENTRIES,
    FILE_ZIP_PROGRESS_INTERVAL_MS,
};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::file_transfer_io::{file_mtime_ms, file_unix_mode, file_wire_error_of_io, FileSendStreamGuard};
use crate::host_file_audit::{HostFileAuditLog, HostFileAuditOp};
use crate::host_files::{host_file_checked_name, host_file_checked_path, HOST_FILE_WINDOWS_RULES};
use crate::remote_frame_io::write_wire_message_within;

/// 원본을 읽어 넣는 조각 — 조각마다 취소 플래그를 본다.
const HOST_FILE_ZIP_CHUNK_BYTES: usize = 256 * 1024;

/// 이미 압축된 형식 — 다시 deflate 해도 줄지 않고 CPU 만 쓴다(영상 20GB 를 deflate 하면 몇 분이 그냥 간다).
const HOST_FILE_ZIP_STORED_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mkv", "mov", "avi", "webm", "wmv", "flv", "ts", "m2ts", "mp3", "m4a", "aac", "flac", "ogg", "oga", "opus", "wma", "jpg", "jpeg", "png", "gif", "webp", "avif",
    "heic", "heif", "jxl", "zip", "7z", "rar", "gz", "tgz", "bz2", "xz", "txz", "zst", "lz4", "lzma", "cab", "jar", "apk", "pdf", "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub",
    "woff", "woff2",
];

/// 블로킹 스레드와 비동기 쪽이 나눠 쥐는 상태.
#[derive(Default)]
struct HostFileZipProgress {
    /// 원본을 다 걸었을 때의 바이트 합.
    total: OnceLock<u64>,
    /// 지금까지 읽어 넣은 원본 바이트.
    done: AtomicU64,
    cancel: AtomicBool,
}

impl HostFileZipProgress {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

/// 비동기 쪽이 어떤 길로 놓이든(끝 · 뷰어의 취소 · 세션 끝의 중단) 블로킹 스레드를 멈춘다.
struct HostFileZipCancelOnDrop(Arc<HostFileZipProgress>);

impl Drop for HostFileZipCancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel.store(true, Ordering::Release);
    }
}

struct HostFileZipEntry {
    /// zip 안의 이름 — `dir` 기준, 구분자 `/`.
    name: String,
    path: PathBuf,
    is_dir: bool,
    mtime_ms: Option<i64>,
    mode: Option<u32>,
}

fn host_file_zip_cancelled() -> FileWireError {
    FileWireError::new(FileWireErrorCode::Io, "making the zip was cancelled")
}

/// 원본 하나를 못 읽었다 — 어느 것인지 알아야 사람이 고칠 수 있다(OS 문구는 경로를 싣지 않는다).
fn host_file_zip_entry_error(name: &str, e: &io::Error) -> FileWireError {
    let base = file_wire_error_of_io(e);
    FileWireError::new(base.code, format!("{name}: {}", base.message))
}

fn host_file_zip_error(e: ZipError) -> FileWireError {
    match e {
        ZipError::Io(e) => file_wire_error_of_io(&e),
        other => FileWireError::new(FileWireErrorCode::Io, format!("the zip could not be written: {other}")),
    }
}

/// 이미 압축된 형식이면 그대로 담는다(`Stored`), 그 밖은 `Deflated`.
fn host_file_zip_is_precompressed(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && HOST_FILE_ZIP_STORED_EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(ext)))
}

/// 유닉스 시각(ms) → zip 의 날짜. zip 이 담을 수 있는 1980~2107 밖이면 없다(라이브러리 기본값 1980-01-01 이 들어간다).
/// ponytail: UTC 로 적는다 — zip(DOS) 시각은 관례상 지역 시각이라 풀면 시간대만큼 어긋난다. 시간대 라이브러리 없이 지역 시각을 못
/// 구한다 · 맞춰야 하면 확장 타임스탬프(0x5455, UTC) extra 필드를 더한다.
fn host_file_zip_date_time(mtime_ms: i64) -> Option<DateTime> {
    let secs = mtime_ms.div_euclid(1000);
    let (days, in_day) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // 날수 → 그레고리력(Howard Hinnant 의 civil_from_days)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let year = u16::try_from(year).ok()?;
    DateTime::from_date_and_time(year, month as u8, day as u8, (in_day / 3600) as u8, (in_day / 60 % 60) as u8, (in_day % 60) as u8).ok()
}

/// 검사를 지난 (폴더, 완성본 경로). 전부 뷰어가 준 값이다 — 신뢰 경계.
fn host_file_zip_target(dir: &str, names: &[String], zip_name: &str) -> Result<(PathBuf, PathBuf), FileWireError> {
    let dir = host_file_checked_path(dir)?;
    if names.is_empty() {
        return Err(FileWireError::new(FileWireErrorCode::InvalidPath, "nothing was selected to compress"));
    }
    if names.len() > FILE_LIST_PAGE_MAX_ENTRIES {
        return Err(FileWireError::new(FileWireErrorCode::TooManyEntries, format!("at most {FILE_LIST_PAGE_MAX_ENTRIES} items can be compressed at once")));
    }
    for name in names {
        host_file_checked_name(name)?;
    }
    host_file_checked_name(zip_name)?;
    let lower = zip_name.to_ascii_lowercase();
    if lower.len() <= ".zip".len() || !lower.ends_with(".zip") {
        return Err(FileWireError::new(FileWireErrorCode::InvalidPath, "the zip name must end with .zip"));
    }
    // 쓰는 중인 `.gpv-part` 를 원본으로 고르면 자기 출력을 끝없이 읽는다
    let part_name = format!("{zip_name}{FILE_PART_SUFFIX}");
    if names.iter().any(|name| if HOST_FILE_WINDOWS_RULES { name.eq_ignore_ascii_case(&part_name) } else { *name == part_name }) {
        return Err(FileWireError::new(FileWireErrorCode::InvalidPath, "a partial file cannot be compressed into itself"));
    }
    let meta = std::fs::metadata(&dir).map_err(|e| file_wire_error_of_io(&e))?;
    if !meta.is_dir() {
        return Err(FileWireError::new(FileWireErrorCode::NotADirectory, "the folder to compress in is not a folder"));
    }
    let target = dir.join(zip_name);
    // 덮어쓰지 않는다 — 빈 이름은 GUI 가 골라 보낸다
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(FileWireError::new(FileWireErrorCode::Exists, "an item with the zip's name already exists"));
    }
    Ok((dir, target))
}

/// 고른 항목을 걷는다: 파일은 담고 폴더는 내려간다(빈 폴더도 항목으로). 심볼릭 링크(Windows 의 정션 포함) · 그 밖의 종류는 건너뛴다 —
/// 따라가면 순환할 수 있다. 돌려주는 것은 (항목들, 파일 바이트 합).
fn host_file_zip_walk(dir: &Path, names: &[String], progress: &HostFileZipProgress) -> Result<(Vec<HostFileZipEntry>, u64), FileWireError> {
    let mut entries = Vec::new();
    let mut total = 0u64;
    // 폴더 항목이 그 안의 것보다 먼저 들어간다(깊이 우선)
    let mut pending: Vec<(PathBuf, String)> = names.iter().rev().map(|name| (dir.join(name), name.clone())).collect();
    while let Some((path, name)) = pending.pop() {
        if progress.cancelled() {
            return Err(host_file_zip_cancelled());
        }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| host_file_zip_entry_error(&name, &e))?;
        let file_type = meta.file_type();
        let is_dir = if file_type.is_dir() {
            true
        } else if file_type.is_file() {
            false
        } else {
            continue;
        };
        if is_dir {
            let mut children = Vec::new();
            for child in std::fs::read_dir(&path).map_err(|e| host_file_zip_entry_error(&name, &e))? {
                let child = child.map_err(|e| host_file_zip_entry_error(&name, &e))?;
                children.push((child.path(), format!("{name}/{}", child.file_name().to_string_lossy())));
            }
            pending.extend(children.into_iter().rev());
        }
        if !is_dir {
            total = total.saturating_add(meta.len());
        }
        entries.push(HostFileZipEntry { name, path, is_dir, mtime_ms: file_mtime_ms(&meta), mode: file_unix_mode(&meta) });
        if entries.len() > FILE_ZIP_MAX_ENTRIES {
            return Err(FileWireError::new(FileWireErrorCode::TooManyEntries, format!("a zip holds at most {FILE_ZIP_MAX_ENTRIES} files and folders")));
        }
    }
    Ok((entries, total))
}

/// 쓰는 중인 `<zip>.gpv-part`. 완성본으로 바뀌지 못하고 놓이면(실패 · 취소) 지운다 — 파일 핸들(ZipWriter)이 먼저 놓이도록 이것을
/// 먼저 만든다(지역 변수는 거꾸로 놓인다).
struct HostFileZipPart {
    path: PathBuf,
    renamed: bool,
}

impl HostFileZipPart {
    /// `create_new` — 그 이름의 링크를 따라 엉뚱한 파일에 쓰지 않는다. 앞 세션이 죽으며 남긴 것은 지우고 한 번 더.
    fn create(final_path: &Path) -> io::Result<(Self, File)> {
        let mut part_name = final_path.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?.to_os_string();
        part_name.push(FILE_PART_SUFFIX);
        let path = final_path.with_file_name(part_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        let file = match options.open(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                std::fs::remove_file(&path)?;
                options.open(&path)?
            }
            opened => opened?,
        };
        Ok((Self { path, renamed: false }, file))
    }
}

impl Drop for HostFileZipPart {
    fn drop(&mut self) {
        if self.renamed {
            return;
        }
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            // 경로는 일반 로그에 적지 않는다(§6) — 감사 파일에 그 zip 의 줄이 있다
            Err(e) => eprintln!("remote-net: a partial zip {FILE_PART_SUFFIX} file could not be removed: {e}"),
        }
    }
}

fn host_file_zip_options(entry: &HostFileZipEntry) -> SimpleFileOptions {
    let method = if entry.is_dir || host_file_zip_is_precompressed(&entry.name) { CompressionMethod::Stored } else { CompressionMethod::Deflated };
    // 4GiB 를 넘는 파일(영상)이 흔하다 — 크기는 걷은 뒤에도 자랄 수 있어 파일은 늘 zip64 로 연다
    let mut options = SimpleFileOptions::default().compression_method(method).large_file(!entry.is_dir);
    if let Some(modified) = entry.mtime_ms.and_then(host_file_zip_date_time) {
        options = options.last_modified_time(modified);
    }
    if let Some(mode) = entry.mode {
        options = options.unix_permissions(mode);
    }
    options
}

/// 걷은 항목을 `.gpv-part` 에 쓰고 완성본 이름으로 바꾼다 → 그 zip 의 크기.
/// ponytail: 읽지 못하는 원본(권한 · 잠금)이 하나라도 있으면 전체를 실패시킨다 — 건너뛰고 만든 zip 은 빠진 것을 알리지 못한다.
/// 건너뛰기가 필요해지면 건너뛴 목록을 `done` 프레임에 싣는다.
fn host_file_zip_write(entries: &[HostFileZipEntry], final_path: &Path, progress: &HostFileZipProgress) -> Result<u64, FileWireError> {
    let (mut part, file) = HostFileZipPart::create(final_path).map_err(|e| file_wire_error_of_io(&e))?;
    let mut zip = ZipWriter::new(BufWriter::with_capacity(HOST_FILE_ZIP_CHUNK_BYTES, file));
    let mut buf = vec![0u8; HOST_FILE_ZIP_CHUNK_BYTES];
    for entry in entries {
        if progress.cancelled() {
            return Err(host_file_zip_cancelled());
        }
        let options = host_file_zip_options(entry);
        if entry.is_dir {
            zip.add_directory(entry.name.as_str(), options).map_err(host_file_zip_error)?;
            continue;
        }
        let mut source = File::open(&entry.path).map_err(|e| host_file_zip_entry_error(&entry.name, &e))?;
        zip.start_file(entry.name.as_str(), options).map_err(host_file_zip_error)?;
        loop {
            if progress.cancelled() {
                return Err(host_file_zip_cancelled());
            }
            let read = source.read(&mut buf).map_err(|e| host_file_zip_entry_error(&entry.name, &e))?;
            if read == 0 {
                break;
            }
            zip.write_all(&buf[..read]).map_err(|e| file_wire_error_of_io(&e))?;
            progress.done.fetch_add(read as u64, Ordering::Relaxed);
        }
    }
    let file = zip.finish().map_err(host_file_zip_error)?.into_inner().map_err(|e| file_wire_error_of_io(e.error()))?;
    file.sync_all().map_err(|e| file_wire_error_of_io(&e))?;
    drop(file);
    if progress.cancelled() {
        return Err(host_file_zip_cancelled());
    }
    // 그 사이 같은 이름이 생겼으면 덮지 않는다
    if std::fs::symlink_metadata(final_path).is_ok() {
        return Err(FileWireError::new(FileWireErrorCode::Exists, "an item with the zip's name appeared while it was being made"));
    }
    std::fs::rename(&part.path, final_path).map_err(|e| file_wire_error_of_io(&e))?;
    part.renamed = true;
    std::fs::metadata(final_path).map(|meta| meta.len()).map_err(|e| file_wire_error_of_io(&e))
}

/// 블로킹 스레드의 일 전체: 검사 → 걷기(끝나면 `total`) → 쓰기.
fn host_file_zip_run(dir: &str, names: &[String], zip_name: &str, progress: &HostFileZipProgress) -> Result<u64, FileWireError> {
    let (dir, final_path) = host_file_zip_target(dir, names, zip_name)?;
    let (entries, total) = host_file_zip_walk(&dir, names, progress)?;
    // 한 번만 놓인다 — 이 함수는 한 번 돈다
    let _first = progress.total.set(total);
    host_file_zip_write(&entries, &final_path, progress)
}

/// 프레임 하나. 실패 = 뷰어가 듣지 않는다(스트림을 놓았다 · 연결이 끊겼다 · 기한 안에 읽지 않았다).
async fn host_file_zip_send(send: &mut FileSendStreamGuard, frame: &FileZipFrame) -> bool {
    write_wire_message_within(send.stream(), frame, FILE_STREAM_HEAD_MAX_BYTES).await.is_ok()
}

pub(crate) async fn serve_host_file_zip(send: &mut FileSendStreamGuard, dir: String, names: Vec<String>, zip_name: String, audit: &HostFileAuditLog) {
    let audit_path = Path::new(&dir).join(&zip_name).to_string_lossy().into_owned();
    let item_count = names.len();
    let progress = Arc::new(HostFileZipProgress::default());
    let _cancel_on_drop = HostFileZipCancelOnDrop(progress.clone());
    let worker = progress.clone();
    let mut work = tokio::task::spawn_blocking(move || host_file_zip_run(&dir, &names, &zip_name, &worker));
    // 뷰어가 받는 쪽을 놓으면(취소) 이것이 끝난다 — 프레임 쓰기가 실패하기를 기다리지 않는다
    let stopped = send.stream().stopped();
    tokio::pin!(stopped);
    let mut tick = tokio::time::interval(Duration::from_millis(FILE_ZIP_PROGRESS_INTERVAL_MS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let keepalive = Duration::from_millis(FILE_ZIP_KEEPALIVE_MS);
    let mut last_sent_at = tokio::time::Instant::now();
    let mut last_done = 0u64;
    let mut started = false;
    let mut viewer_gone = false;
    let result = loop {
        tokio::select! {
            joined = &mut work => break joined.unwrap_or_else(|e| Err(FileWireError::new(FileWireErrorCode::Io, format!("making the zip stopped: {e}")))),
            _ = &mut stopped, if !viewer_gone => {
                progress.cancel.store(true, Ordering::Release);
                viewer_gone = true;
            }
            _ = tick.tick(), if !viewer_gone => {
                let done = progress.done.load(Ordering::Relaxed);
                let frame = match progress.total.get() {
                    Some(&total_bytes) if !started => Some(FileZipFrame::Started { total_bytes }),
                    _ if started && done != last_done => Some(FileZipFrame::Progress { bytes_done: done }),
                    // 진행이 멎어도(걷는 중이면 0 으로) — 뷰어 net 의 무소식 기한을 넘기지 않게
                    _ if last_sent_at.elapsed() >= keepalive => Some(FileZipFrame::Progress { bytes_done: if started { done } else { 0 } }),
                    _ => None,
                };
                if let Some(frame) = frame {
                    if host_file_zip_send(send, &frame).await {
                        started |= matches!(frame, FileZipFrame::Started { .. });
                        if started {
                            last_done = done;
                        }
                        last_sent_at = tokio::time::Instant::now();
                    } else {
                        progress.cancel.store(true, Ordering::Release);
                        viewer_gone = true;
                    }
                }
            }
        }
    };
    if viewer_gone {
        audit.record(HostFileAuditOp::Zip, &audit_path, None, false);
        eprintln!("remote-net: a zip of {item_count} item(s) was cancelled by the viewer");
        return;
    }
    audit.record(HostFileAuditOp::Zip, &audit_path, result.as_ref().ok().copied(), result.is_ok());
    let last = match result {
        Ok(size) => {
            // 묶기가 첫 틱보다 빨리 끝났다 — 규약대로 started 를 먼저
            if !started {
                let total_bytes = progress.total.get().copied().unwrap_or(0);
                if !host_file_zip_send(send, &FileZipFrame::Started { total_bytes }).await {
                    return;
                }
            }
            FileZipFrame::Done { size }
        }
        Err(e) => {
            // 문구에는 원본의 상대 경로가 들어 있을 수 있다 — 일반 로그에는 코드만
            eprintln!("remote-net: a zip of {item_count} item(s) was not made: {:?}", e.code);
            FileZipFrame::Err(e)
        }
    };
    if host_file_zip_send(send, &last).await {
        send.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_peers::scratch_state_dir;

    fn run(dir: &Path, names: &[&str], zip_name: &str) -> Result<u64, FileWireError> {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        host_file_zip_run(&dir.to_string_lossy(), &names, zip_name, &HostFileZipProgress::default())
    }

    fn part_files_in(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.ends_with(FILE_PART_SUFFIX)).collect()
    }

    #[test]
    fn files_nested_folders_empty_folders_and_korean_names_come_back_out_of_the_zip() {
        let dir = scratch_state_dir("zip-roundtrip");
        let (memo, jpg, deep) = ("안녕 zip".repeat(100).into_bytes(), b"\xff\xd8not really a jpeg".to_vec(), vec![7u8; 300_000]);
        std::fs::write(dir.join("메모.txt"), &memo).unwrap();
        std::fs::create_dir_all(dir.join("사진").join("깊은")).unwrap();
        std::fs::write(dir.join("사진").join("a.jpg"), &jpg).unwrap();
        std::fs::write(dir.join("사진").join("깊은").join("b.bin"), &deep).unwrap();
        std::fs::create_dir(dir.join("빈 폴더")).unwrap();
        std::fs::write(dir.join("not-selected.txt"), b"x").unwrap();

        let progress = HostFileZipProgress::default();
        let names = ["메모.txt", "사진", "빈 폴더"].map(String::from);
        let size = host_file_zip_run(&dir.to_string_lossy(), &names, "묶음.zip", &progress).unwrap();
        let zip_path = dir.join("묶음.zip");
        assert_eq!(std::fs::metadata(&zip_path).unwrap().len(), size);
        assert!(part_files_in(&dir).is_empty());
        let source_bytes = (memo.len() + jpg.len() + deep.len()) as u64;
        assert_eq!((progress.total.get().copied(), progress.done.load(Ordering::Relaxed)), (Some(source_bytes), source_bytes));

        let mut archive = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = archive.file_names().map(String::from).collect();
        names.sort();
        assert_eq!(names, ["메모.txt", "빈 폴더/", "사진/", "사진/a.jpg", "사진/깊은/", "사진/깊은/b.bin"]);
        let mut read = |name: &str| {
            let mut entry = archive.by_name(name).unwrap();
            let method = entry.compression();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            (bytes, method)
        };
        assert_eq!(read("메모.txt"), (memo, CompressionMethod::Deflated));
        assert_eq!(read("사진/a.jpg"), (jpg, CompressionMethod::Stored));
        assert!(read("사진/깊은/b.bin").0 == deep);
        assert!(archive.by_name("빈 폴더/").unwrap().is_dir());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_existing_zip_name_is_refused_and_left_as_it_was() {
        let dir = scratch_state_dir("zip-exists");
        std::fs::write(dir.join("a.txt"), b"a").unwrap();
        std::fs::write(dir.join("taken.ZIP"), b"keep me").unwrap();
        let taken_name = if HOST_FILE_WINDOWS_RULES { "Taken.zip" } else { "taken.ZIP" };
        assert_eq!(run(&dir, &["a.txt"], taken_name).unwrap_err().code, FileWireErrorCode::Exists);
        assert_eq!(std::fs::read(dir.join("taken.ZIP")).unwrap(), b"keep me");
        assert!(part_files_in(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bad_names_and_selections_are_refused_before_anything_is_written() {
        let dir = scratch_state_dir("zip-names");
        std::fs::write(dir.join("a.txt"), b"a").unwrap();
        let code = |names: &[&str], zip_name: &str| run(&dir, names, zip_name).unwrap_err().code;
        assert_eq!(code(&["a.txt"], "../x.zip"), FileWireErrorCode::InvalidPath);
        assert_eq!(code(&["a/b"], "x.zip"), FileWireErrorCode::InvalidPath);
        assert_eq!(code(&[".."], "x.zip"), FileWireErrorCode::InvalidPath);
        assert_eq!(code(&["a.txt"], "x.tar"), FileWireErrorCode::InvalidPath);
        assert_eq!(code(&["a.txt"], ".zip"), FileWireErrorCode::InvalidPath);
        assert_eq!(code(&[], "x.zip"), FileWireErrorCode::InvalidPath);
        assert_eq!(code(&["x.zip.gpv-part"], "x.zip"), FileWireErrorCode::InvalidPath);
        assert_eq!(code(&["a.txt"; FILE_LIST_PAGE_MAX_ENTRIES + 1], "x.zip"), FileWireErrorCode::TooManyEntries);
        assert_eq!(code(&["missing"], "x.zip"), FileWireErrorCode::NotFound);
        let names = vec!["a.txt".to_string()];
        let progress = HostFileZipProgress::default();
        assert_eq!(host_file_zip_run("relative", &names, "x.zip", &progress).unwrap_err().code, FileWireErrorCode::InvalidPath);
        assert_eq!(host_file_zip_run(&dir.join("a.txt").to_string_lossy(), &names, "x.zip", &progress).unwrap_err().code, FileWireErrorCode::NotADirectory);
        assert!(!dir.join("x.zip").exists() && part_files_in(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cancelled_zip_leaves_neither_the_part_file_nor_the_zip() {
        let dir = scratch_state_dir("zip-cancel");
        std::fs::write(dir.join("a.bin"), vec![1u8; 1024]).unwrap();
        let names = vec!["a.bin".to_string()];
        let (dir_path, final_path) = host_file_zip_target(&dir.to_string_lossy(), &names, "a.zip").unwrap();
        let progress = HostFileZipProgress::default();
        let (entries, _) = host_file_zip_walk(&dir_path, &names, &progress).unwrap();
        // 걷기 뒤 · 쓰기 전에 취소가 섰다 — part 를 만든 뒤 첫 항목에서 멈춘다
        progress.cancel.store(true, Ordering::Release);
        assert_eq!(host_file_zip_write(&entries, &final_path, &progress).unwrap_err().message, host_file_zip_cancelled().message);
        assert!(!final_path.exists() && part_files_in(&dir).is_empty());
        // 걷는 중에 서 있어도
        assert_eq!(run_cancelled(&dir, &names).unwrap_err().message, host_file_zip_cancelled().message);
        assert!(!final_path.exists() && part_files_in(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn run_cancelled(dir: &Path, names: &[String]) -> Result<u64, FileWireError> {
        let progress = HostFileZipProgress::default();
        progress.cancel.store(true, Ordering::Release);
        host_file_zip_run(&dir.to_string_lossy(), names, "a.zip", &progress)
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_skipped_not_followed() {
        let dir = scratch_state_dir("zip-links");
        std::fs::create_dir(dir.join("d")).unwrap();
        std::fs::write(dir.join("d").join("f"), b"f").unwrap();
        // 자기 부모를 가리키는 링크 — 따라가면 끝나지 않는다
        std::os::unix::fs::symlink(dir.join("d"), dir.join("d").join("loop")).unwrap();
        run(&dir, &["d"], "d.zip").unwrap();
        let archive = zip::ZipArchive::new(File::open(dir.join("d.zip")).unwrap()).unwrap();
        let mut names: Vec<&str> = archive.file_names().collect();
        names.sort();
        assert_eq!(names, ["d/", "d/f"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn already_compressed_formats_are_stored_and_the_rest_deflated() {
        for name in ["movie.MP4", "a.mkv", "photo.jpeg", "x.png", "y.avif", "archive.7z", "b.tar.gz", "doc.pdf", "sheet.xlsx", "song.flac"] {
            assert!(host_file_zip_is_precompressed(name), "{name}");
        }
        for name in ["notes.txt", "main.rs", "data.csv", "image.bmp", "disk.vhdx", "no_extension", ".mp4", "mp4", "a.mp4.txt"] {
            assert!(!host_file_zip_is_precompressed(name), "{name}");
        }
    }

    #[test]
    fn modification_times_become_zip_dates_inside_the_zip_range() {
        // 2024-02-29T13:45:30Z
        let leap = host_file_zip_date_time(1_709_214_330_000).unwrap();
        assert_eq!((leap.year(), leap.month(), leap.day(), leap.hour(), leap.minute(), leap.second()), (2024, 2, 29, 13, 45, 30));
        // 1999-12-31T23:59:59Z — zip 은 초를 2초 단위로 담는다
        let eve = host_file_zip_date_time(946_684_799_000).unwrap();
        assert_eq!((eve.year(), eve.month(), eve.day(), eve.hour(), eve.minute(), eve.second()), (1999, 12, 31, 23, 59, 58));
        assert!(host_file_zip_date_time(0).is_none(), "1980 이전은 담지 못한다");
        assert!(host_file_zip_date_time(-1).is_none());
    }
}
