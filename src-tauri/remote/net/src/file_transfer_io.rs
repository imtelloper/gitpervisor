//! 파일 스트림의 양쪽(호스트 `host_file_streams` · 뷰어 `viewer_files`)이 같이 쓰는 것: `.gpv-part` 쓰기와 마무리, 정확히 N 바이트
//! 옮기기, 끝내지 못한 송신 스트림의 reset, io 오류 → 와이어 오류 코드(DOCS/remote-file-transfer-design.md §5 · FT9).

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use gpv_remote_core::file_wire::{FileWireError, FileWireErrorCode, FILE_PART_SUFFIX, FILE_TRANSFER_IDLE_TIMEOUT_MS};
use iroh::endpoint::{SendStream, VarInt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const FILE_COPY_CHUNK_BYTES: usize = 64 * 1024;

/// io 오류의 종류로 코드를 고른다. 문구는 OS 의 것 그대로다 — std 의 파일 오류는 경로를 싣지 않는다.
pub(crate) fn file_wire_error_of_io(e: &io::Error) -> FileWireError {
    let code = match e.kind() {
        io::ErrorKind::NotFound => FileWireErrorCode::NotFound,
        io::ErrorKind::PermissionDenied => FileWireErrorCode::PermissionDenied,
        io::ErrorKind::AlreadyExists => FileWireErrorCode::Exists,
        io::ErrorKind::NotADirectory => FileWireErrorCode::NotADirectory,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => FileWireErrorCode::DiskFull,
        io::ErrorKind::InvalidFilename => FileWireErrorCode::InvalidPath,
        _ => FileWireErrorCode::Io,
    };
    FileWireError::new(code, e.to_string())
}

pub(crate) fn file_mtime_ms(meta: &std::fs::Metadata) -> Option<i64> {
    // 수정 시각을 못 주는 파일시스템 · 1970 이전 시각은 "모름"이다
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// 유닉스 권한 비트(`mode & 0o777`). Windows 에는 없다.
pub(crate) fn file_unix_mode(meta: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        Some(std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// 끝내지 못하고 버려지는 송신 스트림은 reset 한다 — 이 QUIC 구현은 drop 을 finish 로 처리해서, 중간에 멈춘 받기가 짧은 완성본처럼
/// 끝난다(받는 쪽이 크기를 보고 잡더라도 실패 사유가 흐려진다). 세션이 끝나 태스크가 중단될 때도 이 drop 이 reset 을 보낸다.
pub(crate) struct FileSendStreamGuard {
    stream: SendStream,
    finished: bool,
}

impl FileSendStreamGuard {
    pub(crate) fn new(stream: SendStream) -> Self {
        Self { stream, finished: false }
    }

    pub(crate) fn stream(&mut self) -> &mut SendStream {
        &mut self.stream
    }

    pub(crate) fn finish(&mut self) {
        // 이미 reset 됐거나 상대가 멈춘 스트림이다 — 보낼 끝이 없다
        let _already_closed = self.stream.finish();
        self.finished = true;
    }
}

impl Drop for FileSendStreamGuard {
    fn drop(&mut self) {
        if !self.finished {
            // 이미 닫힌 스트림이면 할 일이 없다
            let _already_closed = self.stream.reset(VarInt::from_u32(0));
        }
    }
}

/// 받는 중인 `<이름>.gpv-part`. 완성되지 못하고 놓이면(오류 · 취소 · 세션 끝 · 태스크 중단) 지운다(FT9).
pub(crate) struct FilePartWriter {
    // 필드 순서가 drop 순서다 — 파일 핸들을 먼저 닫아야 Windows 에서 지우기가 곧바로 끝난다
    file: Option<tokio::fs::File>,
    part_path: PathBuf,
    final_path: PathBuf,
    removed_or_renamed: bool,
}

impl FilePartWriter {
    /// `create_new` 로 만든다 — 그 이름의 링크를 따라 엉뚱한 파일에 쓰지 않는다. 남아 있던 `.gpv-part`(앞 세션이 죽으며 남긴 것)는 지우고
    /// 한 번 더 만든다.
    pub(crate) async fn create(final_path: &Path) -> io::Result<Self> {
        let mut part_name = final_path.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?.to_os_string();
        part_name.push(FILE_PART_SUFFIX);
        let part_path = final_path.with_file_name(part_name);
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        let file = match options.open(&part_path).await {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                tokio::fs::remove_file(&part_path).await?;
                options.open(&part_path).await?
            }
            opened => opened?,
        };
        Ok(Self { file: Some(file), part_path, final_path: final_path.to_path_buf(), removed_or_renamed: false })
    }

    pub(crate) fn file(&mut self) -> &mut tokio::fs::File {
        self.file.as_mut().expect("the part file stays open until commit")
    }

    /// 다 받은 뒤: 디스크에 내리고 → 수정 시각 · 권한 비트를 맞추고 → 이름을 바꾼다. `overwrite` 가 아니면 그 사이 생긴 같은 이름을
    /// 덮지 않는다. 실패하면 `.gpv-part` 는 drop 이 지운다.
    pub(crate) async fn commit(mut self, mtime_ms: Option<i64>, mode: Option<u32>, overwrite: bool) -> Result<(), FileWireError> {
        let file = self.file.take().expect("the part file stays open until commit");
        let std_file = file.into_std().await;
        let part_path = self.part_path.clone();
        let synced = tokio::task::spawn_blocking(move || -> io::Result<()> {
            std_file.sync_all()?;
            if let Some(modified) = mtime_ms.and_then(|ms| u64::try_from(ms).ok()).map(|ms| UNIX_EPOCH + Duration::from_millis(ms)) {
                std_file.set_modified(modified)?;
            }
            drop(std_file);
            #[cfg(unix)]
            if let Some(mode) = mode {
                std::fs::set_permissions(&part_path, std::os::unix::fs::PermissionsExt::from_mode(mode & 0o777))?;
            }
            #[cfg(not(unix))]
            let _ = (mode, &part_path);
            Ok(())
        })
        .await;
        match synced {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(file_wire_error_of_io(&e)),
            Err(e) => return Err(FileWireError::new(FileWireErrorCode::Io, format!("finishing the file failed: {e}"))),
        }
        if !overwrite && tokio::fs::symlink_metadata(&self.final_path).await.is_ok() {
            return Err(FileWireError::new(FileWireErrorCode::Exists, "a file with that name appeared while it was being received"));
        }
        tokio::fs::rename(&self.part_path, &self.final_path).await.map_err(|e| file_wire_error_of_io(&e))?;
        self.removed_or_renamed = true;
        Ok(())
    }
}

impl Drop for FilePartWriter {
    fn drop(&mut self) {
        drop(self.file.take());
        if self.removed_or_renamed {
            return;
        }
        match std::fs::remove_file(&self.part_path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            // 경로는 일반 로그에 적지 않는다(§6) — 감사 파일에 그 전송의 줄이 있다
            Err(e) => eprintln!("remote-net: a partial {FILE_PART_SUFFIX} file could not be removed: {e}"),
        }
    }
}

#[derive(Debug)]
pub(crate) enum FileCopyFailure {
    /// 원본이 `size` 바이트를 내기 전에 끝났다.
    SourceEndedEarly { done: u64 },
    /// 원본이 `size` 바이트 뒤에도 더 냈다(받는 쪽만 본다).
    SourceTooLong,
    Read(io::Error),
    Write(io::Error),
    /// `FILE_TRANSFER_IDLE_TIMEOUT_MS` 동안 한 바이트도 오가지 않았다.
    Idle,
}

impl FileCopyFailure {
    pub(crate) fn wire_error(&self) -> FileWireError {
        match self {
            Self::SourceEndedEarly { done } => FileWireError::new(FileWireErrorCode::Io, format!("the data ended after {done} bytes, before the announced size")),
            Self::SourceTooLong => FileWireError::new(FileWireErrorCode::Io, "more data arrived than the announced size"),
            Self::Read(e) | Self::Write(e) => file_wire_error_of_io(e),
            Self::Idle => FileWireError::new(FileWireErrorCode::Io, format!("no data moved for {}s", FILE_TRANSFER_IDLE_TIMEOUT_MS / 1000)),
        }
    }
}

/// 정확히 `size` 바이트를 옮긴다. `expect_end` = 그 뒤에 원본이 끝나야 한다(받는 쪽: 크기보다 긴 것을 거절한다 — 상대가 적은 크기를
/// 넘는 바이트로 디스크를 채우지 못한다). `progress` 는 옮긴 누계로 불린다.
pub(crate) async fn copy_exact_file_bytes<R, W>(reader: &mut R, writer: &mut W, size: u64, expect_end: bool, mut progress: impl FnMut(u64)) -> Result<(), FileCopyFailure>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let idle = Duration::from_millis(FILE_TRANSFER_IDLE_TIMEOUT_MS);
    let mut buf = vec![0u8; FILE_COPY_CHUNK_BYTES];
    let mut done = 0u64;
    while done < size {
        let want = (size - done).min(FILE_COPY_CHUNK_BYTES as u64) as usize;
        let read = match tokio::time::timeout(idle, reader.read(&mut buf[..want])).await {
            Err(_) => return Err(FileCopyFailure::Idle),
            Ok(Err(e)) => return Err(FileCopyFailure::Read(e)),
            Ok(Ok(0)) => return Err(FileCopyFailure::SourceEndedEarly { done }),
            Ok(Ok(read)) => read,
        };
        match tokio::time::timeout(idle, writer.write_all(&buf[..read])).await {
            Err(_) => return Err(FileCopyFailure::Idle),
            Ok(Err(e)) => return Err(FileCopyFailure::Write(e)),
            Ok(Ok(())) => {}
        }
        done += read as u64;
        progress(done);
    }
    match tokio::time::timeout(idle, writer.flush()).await {
        Err(_) => return Err(FileCopyFailure::Idle),
        Ok(Err(e)) => return Err(FileCopyFailure::Write(e)),
        Ok(Ok(())) => {}
    }
    if expect_end {
        let mut probe = [0u8; 1];
        match tokio::time::timeout(idle, reader.read(&mut probe)).await {
            Err(_) => return Err(FileCopyFailure::Idle),
            Ok(Err(e)) => return Err(FileCopyFailure::Read(e)),
            Ok(Ok(0)) => {}
            Ok(Ok(_)) => return Err(FileCopyFailure::SourceTooLong),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exactly_the_announced_size_is_copied_and_longer_or_shorter_sources_fail() {
        let mut sink = Vec::new();
        let mut seen = Vec::new();
        copy_exact_file_bytes(&mut &b"hello world"[..], &mut sink, 11, true, |done| seen.push(done)).await.unwrap();
        assert_eq!((sink.as_slice(), seen.as_slice()), (&b"hello world"[..], &[11u64][..]));
        // 보내는 쪽: 원본이 더 길어도 size 까지만
        let mut sink = Vec::new();
        copy_exact_file_bytes(&mut &b"hello world"[..], &mut sink, 5, false, |_| {}).await.unwrap();
        assert_eq!(sink, b"hello");
        // 받는 쪽: size 뒤에 더 오면 거절
        assert!(matches!(copy_exact_file_bytes(&mut &b"hello world"[..], &mut Vec::new(), 5, true, |_| {}).await, Err(FileCopyFailure::SourceTooLong)));
        assert!(matches!(copy_exact_file_bytes(&mut &b"hey"[..], &mut Vec::new(), 5, false, |_| {}).await, Err(FileCopyFailure::SourceEndedEarly { done: 3 })));
        copy_exact_file_bytes(&mut &b""[..], &mut Vec::new(), 0, true, |_| panic!("빈 파일에는 진행이 없다")).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_source_fails_at_the_idle_deadline() {
        let (_writer_that_never_writes, mut reader) = tokio::io::duplex(16);
        let started = tokio::time::Instant::now();
        assert!(matches!(copy_exact_file_bytes(&mut reader, &mut Vec::new(), 5, false, |_| {}).await, Err(FileCopyFailure::Idle)));
        assert_eq!(started.elapsed(), Duration::from_millis(FILE_TRANSFER_IDLE_TIMEOUT_MS));
    }

    #[tokio::test]
    async fn a_part_file_is_removed_unless_committed_and_commit_restores_the_mtime() {
        let dir = crate::host_peers::scratch_state_dir("file-part");
        let target = dir.join("a.txt");
        let part = dir.join("a.txt.gpv-part");
        {
            let mut writer = FilePartWriter::create(&target).await.unwrap();
            writer.file().write_all(b"half").await.unwrap();
            assert!(part.exists());
        }
        assert!(!part.exists() && !target.exists(), "놓인 .gpv-part 는 지워진다");

        // 남아 있던 .gpv-part 는 지우고 새로 만든다
        std::fs::write(&part, b"stale").unwrap();
        let mut writer = FilePartWriter::create(&target).await.unwrap();
        writer.file().write_all(b"whole").await.unwrap();
        writer.commit(Some(1_600_000_000_000), Some(0o750), false).await.unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"whole");
        assert!(!part.exists());
        assert_eq!(file_mtime_ms(&std::fs::metadata(&target).unwrap()), Some(1_600_000_000_000));
        #[cfg(unix)]
        assert_eq!(file_unix_mode(&std::fs::metadata(&target).unwrap()), Some(0o750));

        // 덮어쓰기가 아니면 그 사이 생긴 같은 이름을 덮지 않는다
        let mut writer = FilePartWriter::create(&target).await.unwrap();
        writer.file().write_all(b"other").await.unwrap();
        assert_eq!(writer.commit(None, None, false).await.unwrap_err().code, FileWireErrorCode::Exists);
        assert_eq!(std::fs::read(&target).unwrap(), b"whole");
        assert!(!part.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
