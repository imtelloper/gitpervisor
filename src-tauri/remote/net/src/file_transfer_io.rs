//! 파일 스트림의 양쪽(호스트 `host_file_streams` · 뷰어 `viewer_files`)이 같이 쓰는 것: `.gpv-part` 쓰기와 마무리, 정확히 N 바이트
//! 옮기기, 끝내지 못한 송신 스트림의 reset, io 오류 → 와이어 오류 코드(DOCS/remote-file-transfer-design.md §5 · FT9).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use gpv_remote_core::file_wire::{FileWireError, FileWireErrorCode, FILE_PART_SUFFIX, FILE_TRANSFER_IDLE_TIMEOUT_MS};
use iroh::endpoint::{ReadError, SendStream, VarInt};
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

/// 조각의 표식과 원본 수정 시각의 허용 차 — FAT 계열은 수정 시각을 2초 단위로 적고, GUI 의 걷기는 초 단위로 내림한 값을 준다.
pub(crate) const FILE_PART_MARK_TOLERANCE_MS: i64 = 2_000;

/// 디스크에 있던 `.gpv-part` 의 모습(`symlink_metadata` — 링크를 따라가지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FilePartSeen {
    pub regular_file: bool,
    pub len: u64,
    pub mtime_ms: Option<i64>,
}

/// 두 수정 시각이 표식으로 같은가 — 둘 다 알 때만.
pub(crate) fn file_part_marks_match(a: Option<i64>, b: Option<i64>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.abs_diff(b) <= FILE_PART_MARK_TOLERANCE_MS as u64)
}

/// 남아 있던 조각에서 이어 받을 길이(§12) — 링크가 아닌 일반 파일 ∧ 0 < 길이 ≤ 원본 크기 ∧ 조각의 수정 시각(표식)이 원본의 것과 2초
/// 안일 때만 그 길이, 아니면 0(처음부터). 내용은 견주지 않는다 — 표식이 "이 조각은 그 원본의 앞부분"이라는 유일한 근거다.
pub(crate) fn file_part_resume_offset(part: Option<FilePartSeen>, size: u64, source_mtime_ms: Option<i64>) -> u64 {
    match part {
        Some(part) if part.regular_file && part.len > 0 && part.len <= size && file_part_marks_match(part.mtime_ms, source_mtime_ms) => part.len,
        _ => 0,
    }
}

fn file_part_path_of(final_path: &Path) -> io::Result<PathBuf> {
    let mut part_name = final_path.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?.to_os_string();
    part_name.push(FILE_PART_SUFFIX);
    Ok(final_path.with_file_name(part_name))
}

/// 조각에 표식(원본 수정 시각)을 찍는다. 빈 조각이면 `false`(남길 것이 없다).
fn file_part_mark(file: Option<std::fs::File>, part_path: &Path, mark_ms: i64) -> io::Result<bool> {
    let modified = u64::try_from(mark_ms).map(|ms| UNIX_EPOCH + Duration::from_millis(ms)).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let file = match file {
        Some(file) => file,
        // 쓰기가 진행 중이라 핸들을 못 넘겨받았다 — 경로로 다시 연다. 그 쓰기가 찍은 뒤에 끝나면 시각이 바뀌어 다음에 처음부터 받는다(안전한 쪽)
        None => std::fs::OpenOptions::new().write(true).open(part_path)?,
    };
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    file.set_modified(modified)?;
    Ok(true)
}

/// 놓이는 조각의 마무리: 표식이 있으면 찍어 남기고, 없거나 · 비었거나 · 못 찍으면 지운다(표식 없는 조각을 남기면 다음에 믿을 근거가 없다).
fn file_part_keep_or_remove(file: Option<std::fs::File>, part_path: &Path, mark_ms: Option<i64>) {
    match mark_ms {
        Some(mark_ms) => match file_part_mark(file, part_path, mark_ms) {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => eprintln!("remote-net: a partial {FILE_PART_SUFFIX} file could not be marked for resuming, it is removed: {e}"),
        },
        None => drop(file),
    }
    match std::fs::remove_file(part_path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        // 경로는 일반 로그에 적지 않는다(§6) — 감사 파일에 그 전송의 줄이 있다
        Err(e) => eprintln!("remote-net: a partial {FILE_PART_SUFFIX} file could not be removed: {e}"),
    }
}

/// 받는 중인 `<이름>.gpv-part`. 완성되지 못하고 놓이면(오류 · 취소 · 세션 끝 · 태스크 중단) 지운다(FT9). 남기기 모드(`keep_on_drop`)면
/// 완성 · 버림(`discard`) 없이 놓일 때 지우지 않고 원본 수정 시각을 표식으로 찍는다(§12) — 다음 전송이 그 뒤부터 잇는다.
pub(crate) struct FilePartWriter {
    // 필드 순서가 drop 순서다 — 파일 핸들을 먼저 닫아야 Windows 에서 지우기가 곧바로 끝난다
    file: Option<tokio::fs::File>,
    part_path: PathBuf,
    final_path: PathBuf,
    /// 이름을 바꿨거나 · 지웠거나 · 표식을 찍었다 — drop 이 더 할 일이 없다.
    settled: bool,
    /// 남기기 모드의 표식(원본 수정 시각).
    keep_mark_ms: Option<i64>,
    /// 세워져 있으면 남기기 모드라도 놓일 때 지운다 — 뷰어 net 의 취소는 이 future 를 놓는 것이라 drop 만으로는 "세션 끝 중단"과
    /// 구별되지 않는다(`run_viewer_file_transfer` 가 놓기 직전에 세운다).
    discard_on_drop: Option<Arc<AtomicBool>>,
}

impl FilePartWriter {
    /// `create_new` 로 만든다 — 그 이름의 링크를 따라 엉뚱한 파일에 쓰지 않는다. 남아 있던 `.gpv-part`(앞 세션이 죽으며 남긴 것)는 지우고
    /// 한 번 더 만든다.
    pub(crate) async fn create(final_path: &Path) -> io::Result<Self> {
        let part_path = file_part_path_of(final_path)?;
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        let file = match options.open(&part_path).await {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                tokio::fs::remove_file(&part_path).await?;
                options.open(&part_path).await?
            }
            opened => opened?,
        };
        Ok(Self { file: Some(file), part_path, final_path: final_path.to_path_buf(), settled: false, keep_mark_ms: None, discard_on_drop: None })
    }

    /// 남은 조각의 이어 받을 길이(`file_part_resume_offset`) — 열지 않고 본다.
    pub(crate) async fn resumable_len(final_path: &Path, size: u64, source_mtime_ms: Option<i64>) -> io::Result<u64> {
        let part_path = file_part_path_of(final_path)?;
        let seen = match tokio::fs::symlink_metadata(&part_path).await {
            Ok(meta) => Some(FilePartSeen { regular_file: meta.file_type().is_file(), len: meta.len(), mtime_ms: file_mtime_ms(&meta) }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(file_part_resume_offset(seen, size, source_mtime_ms))
    }

    /// 표식이 맞는 조각이 있으면 자르지 않고 열어 끝에 이어 쓰고 그 길이를 돌려준다. 아니면 `create` 와 같이 새로(0).
    pub(crate) async fn resume_or_create(final_path: &Path, size: u64, source_mtime_ms: Option<i64>) -> io::Result<(Self, u64)> {
        let offset = Self::resumable_len(final_path, size, source_mtime_ms).await?;
        if offset > 0 {
            let part_path = file_part_path_of(final_path)?;
            let file = tokio::fs::OpenOptions::new().append(true).open(&part_path).await?;
            // 본 뒤 여는 사이에 바뀌었으면(링크로 바꿔치기 · 누가 덧씀) 믿지 않는다 — 처음부터
            let meta = file.metadata().await?;
            if meta.is_file() && meta.len() == offset {
                let writer = Self { file: Some(file), part_path, final_path: final_path.to_path_buf(), settled: false, keep_mark_ms: None, discard_on_drop: None };
                return Ok((writer, offset));
            }
            drop(file);
        }
        Ok((Self::create(final_path).await?, 0))
    }

    /// 남기기 모드로 바꾼다. `discard_on_drop` 이 세워진 채 놓이면 그래도 지운다.
    pub(crate) fn keep_on_drop(&mut self, mark_ms: i64, discard_on_drop: Option<Arc<AtomicBool>>) {
        self.keep_mark_ms = Some(mark_ms);
        self.discard_on_drop = discard_on_drop;
    }

    pub(crate) fn file(&mut self) -> &mut tokio::fs::File {
        self.file.as_mut().expect("the part file stays open until commit")
    }

    /// 남기기 모드라도 지운다(취소 · 크기가 어긋남 · 쓰기 오류).
    pub(crate) fn discard(mut self) {
        self.keep_mark_ms = None;
    }

    /// 실패를 받아 처리하는 곳에서 확실히 남긴다: 디스크에 내리고 표식을 찍는다(drop 의 최선과 달리 진행 중인 쓰기가 없다). 남기기 모드가
    /// 아니거나 내리기에 실패하면 지운다.
    pub(crate) async fn leave_marked(mut self) {
        let (Some(mark_ms), Some(mut file)) = (self.keep_mark_ms, self.file.take()) else { return };
        if let Err(e) = file.flush().await {
            eprintln!("remote-net: a partial {FILE_PART_SUFFIX} file could not be flushed, it is removed: {e}");
            self.keep_mark_ms = None;
            return;
        }
        let std_file = file.into_std().await;
        let part_path = self.part_path.clone();
        self.settled = true;
        // 이 future 가 놓여도 찍기는 끝까지 간다
        if let Err(e) = tokio::task::spawn_blocking(move || file_part_keep_or_remove(Some(std_file), &part_path, Some(mark_ms))).await {
            eprintln!("remote-net: marking a partial {FILE_PART_SUFFIX} file stopped: {e}");
        }
    }

    /// 다 받은 뒤: 디스크에 내리고 → 수정 시각 · 권한 비트를 맞추고 → 이름을 바꾼다. `overwrite` 가 아니면 그 사이 생긴 같은 이름을
    /// 덮지 않는다. 실패하면 `.gpv-part` 는 drop 이 지운다(남기기 모드여도 — 다 받은 조각이 완성본 이름을 못 얻은 것이다).
    pub(crate) async fn commit(mut self, mtime_ms: Option<i64>, mode: Option<u32>, overwrite: bool) -> Result<(), FileWireError> {
        self.keep_mark_ms = None;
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
        self.settled = true;
        Ok(())
    }
}

impl Drop for FilePartWriter {
    fn drop(&mut self) {
        let file = self.file.take();
        if self.settled {
            return;
        }
        let discard = self.discard_on_drop.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire));
        let mark_ms = self.keep_mark_ms.filter(|_| !discard);
        // drop 은 기다릴 수 없다 — 쓰기가 진행 중이면 핸들을 못 넘겨받고(`Err` 는 그 tokio 파일이라 놓는다) 경로로 다시 열어 찍는다
        let std_file = match (mark_ms, file) {
            (Some(_), Some(file)) => file.try_into_std().ok(),
            (_, file) => {
                drop(file);
                None
            }
        };
        file_part_keep_or_remove(std_file, &self.part_path, mark_ms);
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

/// 받는 스트림의 읽기 오류가 상대의 reset 인가 — 연결 끊김(`ConnectionLost`)과 가른다. iroh(noq)의 `RecvStream` 은 `ReadError` 를 io 오류
/// 안에 그대로 싣는다(`From<ReadError> for io::Error`, kind 는 reset 이면 `ConnectionReset` · 끊김이면 `NotConnected`) — kind 보다 좁은
/// 원래 값으로 본다.
pub(crate) fn file_read_error_is_peer_reset(e: &io::Error) -> bool {
    e.get_ref().and_then(|inner| inner.downcast_ref::<ReadError>()).is_some_and(|inner| matches!(inner, ReadError::Reset(_)))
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

    #[test]
    fn a_part_is_resumed_only_when_it_is_a_regular_file_no_longer_than_the_source_and_carries_its_mark() {
        let part = |regular_file, len, mtime_ms| Some(FilePartSeen { regular_file, len, mtime_ms });
        let mark = Some(1_700_000_000_000);
        assert_eq!(file_part_resume_offset(part(true, 40, mark), 100, mark), 40);
        assert_eq!(file_part_resume_offset(part(true, 100, mark), 100, mark), 100, "다 받은 조각도 잇는다(끝에서 끊겼다)");
        // 초 단위로 내림한 기대값 · FAT 의 2초 단위
        assert_eq!(file_part_resume_offset(part(true, 40, Some(1_700_000_001_999)), 100, mark), 40);
        assert_eq!(file_part_resume_offset(part(true, 40, Some(1_700_000_002_001)), 100, mark), 0, "표식이 2초 넘게 다르다");
        assert_eq!(file_part_resume_offset(part(true, 101, mark), 100, mark), 0, "원본보다 길다");
        assert_eq!(file_part_resume_offset(part(true, 0, mark), 100, mark), 0, "빈 조각");
        assert_eq!(file_part_resume_offset(part(false, 40, mark), 100, mark), 0, "링크 · 폴더");
        assert_eq!(file_part_resume_offset(part(true, 40, None), 100, mark), 0, "조각의 시각을 모른다");
        assert_eq!(file_part_resume_offset(part(true, 40, mark), 100, None), 0, "원본의 시각을 모른다");
        assert_eq!(file_part_resume_offset(None, 100, mark), 0);
    }

    #[test]
    fn only_a_peer_reset_reads_as_a_reset_and_a_lost_connection_does_not() {
        let reset = io::Error::from(ReadError::Reset(VarInt::from_u32(0)));
        assert_eq!(reset.kind(), io::ErrorKind::ConnectionReset);
        assert!(file_read_error_is_peer_reset(&reset));
        let lost = io::Error::from(ReadError::ConnectionLost(iroh::endpoint::ConnectionError::TimedOut));
        assert!(!file_read_error_is_peer_reset(&lost));
        assert!(!file_read_error_is_peer_reset(&io::Error::from(io::ErrorKind::ConnectionReset)), "kind 만 같은 다른 오류");
    }

    #[tokio::test]
    async fn a_kept_part_is_marked_on_drop_and_resumed_while_a_discarded_or_empty_one_is_removed() {
        let dir = crate::host_peers::scratch_state_dir("file-part-keep");
        let target = dir.join("a.bin");
        let part = dir.join("a.bin.gpv-part");
        let mark = 1_650_000_000_000i64;
        let part_mtime = || file_mtime_ms(&std::fs::metadata(&part).unwrap());

        // 남기기 모드로 놓이면(태스크 중단) 지우지 않고 표식을 찍는다
        {
            let (mut writer, offset) = FilePartWriter::resume_or_create(&target, 10, Some(mark)).await.unwrap();
            assert_eq!(offset, 0);
            writer.keep_on_drop(mark, None);
            writer.file().write_all(b"abcd").await.unwrap();
            writer.file().flush().await.unwrap();
        }
        assert_eq!((std::fs::read(&part).unwrap(), part_mtime()), (b"abcd".to_vec(), Some(mark)));
        // 표식이 맞으니 그 뒤에 잇는다
        let (mut writer, offset) = FilePartWriter::resume_or_create(&target, 10, Some(mark)).await.unwrap();
        assert_eq!(offset, 4);
        writer.keep_on_drop(mark, None);
        writer.file().write_all(b"ef").await.unwrap();
        writer.leave_marked().await;
        assert_eq!((std::fs::read(&part).unwrap(), part_mtime()), (b"abcdef".to_vec(), Some(mark)));
        // 다른 원본(수정 시각이 다르다)이면 처음부터
        let (writer, offset) = FilePartWriter::resume_or_create(&target, 10, Some(mark + 60_000)).await.unwrap();
        assert_eq!(offset, 0);
        assert_eq!(std::fs::read(&part).unwrap(), b"", "남은 조각은 지우고 새로 만든다");
        drop(writer);
        assert!(!part.exists(), "남기기 모드가 아니면 지운다");

        // 버림 · 취소 깃발 · 빈 조각은 남기기 모드여도 지운다
        let (mut writer, _) = FilePartWriter::resume_or_create(&target, 10, Some(mark)).await.unwrap();
        writer.keep_on_drop(mark, None);
        writer.file().write_all(b"x").await.unwrap();
        writer.discard();
        assert!(!part.exists());
        let cancelled = Arc::new(AtomicBool::new(false));
        let (mut writer, _) = FilePartWriter::resume_or_create(&target, 10, Some(mark)).await.unwrap();
        writer.keep_on_drop(mark, Some(cancelled.clone()));
        writer.file().write_all(b"x").await.unwrap();
        writer.file().flush().await.unwrap();
        cancelled.store(true, Ordering::Release);
        drop(writer);
        assert!(!part.exists());
        let (mut writer, _) = FilePartWriter::resume_or_create(&target, 10, Some(mark)).await.unwrap();
        writer.keep_on_drop(mark, None);
        drop(writer);
        assert!(!part.exists(), "빈 조각은 남기지 않는다");

        // 남기기 모드여도 완성하지 못한 commit 은 지운다
        std::fs::write(&target, b"there").unwrap();
        let (mut writer, _) = FilePartWriter::resume_or_create(&target, 10, Some(mark)).await.unwrap();
        writer.keep_on_drop(mark, None);
        writer.file().write_all(b"0123456789").await.unwrap();
        assert_eq!(writer.commit(Some(mark), None, false).await.unwrap_err().code, FileWireErrorCode::Exists);
        assert!(!part.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_part_that_is_a_link_is_not_followed_but_replaced() {
        let dir = crate::host_peers::scratch_state_dir("file-part-link");
        let target = dir.join("a.bin");
        let elsewhere = dir.join("elsewhere");
        std::fs::write(&elsewhere, b"keep me").unwrap();
        let mark = 1_650_000_000_000i64;
        std::fs::File::options().write(true).open(&elsewhere).unwrap().set_modified(UNIX_EPOCH + Duration::from_millis(mark as u64)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("a.bin.gpv-part")).unwrap();
        let (_writer, offset) = FilePartWriter::resume_or_create(&target, 100, Some(mark)).await.unwrap();
        assert_eq!(offset, 0);
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"keep me");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
