//! 프레임을 비동기 스트림 위에서 읽고 쓴다 — 로컬 IPC(`core::local_frame`)와 QUIC 제어 스트림(`core::wire`).
//!
//! 길이 검사는 core 의 순수 함수가 한다. 여기는 순서만 지킨다: 머리를 읽고 → 상한을 검사하고 → 그 뒤에 본문 버퍼를 잡는다
//! (상대가 적은 길이만큼 먼저 할당하지 않는다 — 설계서 §2.3 원칙 6).

use std::io;
use std::time::Duration;

use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, parse_local_frame_prefix, LocalFrameError, LocalFrameKind,
    LOCAL_FRAME_PREFIX_BYTES,
};
use gpv_remote_core::wire::{decode_control_frame_body, encode_wire_frame_within, wire_frame_body_len_within, CONTROL_MESSAGE_MAX_BYTES, WIRE_LEN_PREFIX_BYTES};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// 제어 메시지 하나(QUIC 제어 스트림) · 로컬 메시지 하나(도우미 링크)를 쓰는 기한. 상대가 읽지 않으면 쓰기는 끝나지 않는다 —
/// 세션 루프가 거기 묶이면 [끊기]도 기기 삭제도 먹지 않는다. 기한을 넘긴 스트림은 프레임 중간에서 끊긴 것이라 다시 쓰지 않는다.
pub const MESSAGE_WRITE_TIMEOUT_MS: u64 = 5_000;

pub fn invalid_frame_data(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

/// 프레임 경계에서 스트림이 끝나면 `Ok(None)`, 머리 중간에서 끝나면 오류.
pub async fn read_frame_prefix<R: AsyncRead + Unpin, const N: usize>(reader: &mut R) -> io::Result<Option<[u8; N]>> {
    let mut prefix = [0u8; N];
    let mut filled = 0;
    while filled < N {
        let read = reader.read(&mut prefix[filled..]).await?;
        if read == 0 {
            return if filled == 0 { Ok(None) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        filled += read;
    }
    Ok(Some(prefix))
}

pub async fn write_frame_bytes<W: AsyncWrite + Unpin>(writer: &mut W, frame: &[u8]) -> io::Result<()> {
    writer.write_all(frame).await?;
    writer.flush().await
}

/// `write_frame_bytes` 에 기한을 건 것 — 작은 메시지용이다. 영상 프레임은 막히는 것이 곧 역압이라 이것을 쓰지 않는다.
pub async fn write_message_frame<W: AsyncWrite + Unpin>(writer: &mut W, frame: &[u8]) -> io::Result<()> {
    match tokio::time::timeout(Duration::from_millis(MESSAGE_WRITE_TIMEOUT_MS), write_frame_bytes(writer, frame)).await {
        Ok(written) => written,
        Err(_) => Err(io::ErrorKind::TimedOut.into()),
    }
}

pub async fn read_local_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<(LocalFrameKind, Vec<u8>)>> {
    let Some(prefix) = read_frame_prefix::<_, LOCAL_FRAME_PREFIX_BYTES>(reader).await? else { return Ok(None) };
    let (kind, body_len) = parse_local_frame_prefix(prefix).map_err(invalid_frame_data)?;
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body).await?;
    Ok(Some((kind, body)))
}

pub fn decode_local_json_message<T: DeserializeOwned>(body: &[u8]) -> io::Result<T> {
    decode_local_json_body(body).map_err(invalid_frame_data)
}

pub fn local_json_frame<T: Serialize>(message: &T) -> io::Result<Vec<u8>> {
    encode_local_json_frame(message).map_err(invalid_frame_data)
}

#[derive(Debug)]
pub enum LocalLinkOpenError {
    Io(io::Error),
    ClosedBeforeVersion,
    /// 상대의 첫 프레임이 `Version` 이 아니거나 앱 버전이 다르다 — 이 링크는 쓰지 않는다(§8.5).
    Version(LocalFrameError),
}

impl std::fmt::Display for LocalLinkOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "local link failed before the version exchange: {e}"),
            Self::ClosedBeforeVersion => f.write_str("local peer closed the link before sending its version"),
            Self::Version(e) => e.fmt(f),
        }
    }
}

/// 모든 로컬 연결의 첫 프레임을 주고받는다. 양쪽 다 먼저 쓰고 나서 읽는다 — 프레임이 파이프 버퍼보다 작아 서로 막지 않는다.
pub async fn open_local_link<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(reader: &mut R, writer: &mut W, app_version: &str) -> Result<(), LocalLinkOpenError> {
    let ours = encode_local_version_frame(app_version).map_err(LocalLinkOpenError::Version)?;
    write_frame_bytes(writer, &ours).await.map_err(LocalLinkOpenError::Io)?;
    match read_local_frame(reader).await.map_err(LocalLinkOpenError::Io)? {
        None => Err(LocalLinkOpenError::ClosedBeforeVersion),
        Some((LocalFrameKind::Json, body)) => check_local_version(&body, app_version).map_err(LocalLinkOpenError::Version),
        Some((kind @ (LocalFrameKind::Video | LocalFrameKind::ViewVideo), _)) => Err(LocalLinkOpenError::Version(LocalFrameError::UnknownKind(kind as u8))),
    }
}

/// QUIC 제어 스트림의 `[u32 LE 길이][JSON]` 하나. 스트림이 프레임 경계에서 끝나면 `Ok(None)`.
pub async fn read_control_message<R: AsyncRead + Unpin, T: DeserializeOwned>(reader: &mut R) -> io::Result<Option<T>> {
    read_wire_message_within(reader, CONTROL_MESSAGE_MAX_BYTES).await
}

pub async fn write_control_message<W: AsyncWrite + Unpin, T: Serialize>(writer: &mut W, message: &T) -> io::Result<()> {
    write_wire_message_within(writer, message, CONTROL_MESSAGE_MAX_BYTES).await
}

/// 제어 메시지와 같은 모양에 상한만 다른 것 — 파일 스트림의 머리(64KiB) · RPC(256KiB).
pub async fn read_wire_message_within<R: AsyncRead + Unpin, T: DeserializeOwned>(reader: &mut R, max_bytes: usize) -> io::Result<Option<T>> {
    let Some(prefix) = read_frame_prefix::<_, WIRE_LEN_PREFIX_BYTES>(reader).await? else { return Ok(None) };
    let body_len = wire_frame_body_len_within(prefix, max_bytes).map_err(invalid_frame_data)?;
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body).await?;
    decode_control_frame_body(&body).map(Some).map_err(invalid_frame_data)
}

pub async fn write_wire_message_within<W: AsyncWrite + Unpin, T: Serialize>(writer: &mut W, message: &T, max_bytes: usize) -> io::Result<()> {
    let frame = encode_wire_frame_within(message, max_bytes).map_err(invalid_frame_data)?;
    write_message_frame(writer, &frame).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_message_nobody_reads_fails_at_the_deadline_instead_of_blocking_forever() {
        let (mut near, _far_that_never_reads) = tokio::io::duplex(16);
        let started = tokio::time::Instant::now();
        let stuck = write_control_message(&mut near, &HostToViewerMessage::Denied { reason: RemoteDeniedReason::Busy }).await;
        assert_eq!(stuck.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.elapsed(), Duration::from_millis(MESSAGE_WRITE_TIMEOUT_MS));
    }
    use gpv_remote_core::local_frame::{encode_local_video_frame, AgentToNetMessage, LOCAL_FRAME_BODY_MAX_BYTES};
    use gpv_remote_core::wire::{HostToViewerMessage, RemoteDeniedReason, CONTROL_MESSAGE_MAX_BYTES};

    #[tokio::test]
    async fn local_links_open_only_between_equal_app_versions() {
        let (mut near, mut far) = tokio::io::duplex(4096);
        let (mut near_read, mut near_write) = tokio::io::split(&mut near);
        let (mut far_read, mut far_write) = tokio::io::split(&mut far);
        let (ours, theirs) = tokio::join!(open_local_link(&mut near_read, &mut near_write, "1.2.3"), open_local_link(&mut far_read, &mut far_write, "1.2.3"));
        assert!(ours.is_ok() && theirs.is_ok());

        let (ours, theirs) = tokio::join!(open_local_link(&mut near_read, &mut near_write, "1.2.3"), open_local_link(&mut far_read, &mut far_write, "1.2.4"));
        assert!(matches!(ours, Err(LocalLinkOpenError::Version(LocalFrameError::VersionMismatch { .. }))));
        assert!(matches!(theirs, Err(LocalLinkOpenError::Version(LocalFrameError::VersionMismatch { .. }))));

        // 첫 프레임이 Version 이 아닌 상대 · 버전을 보내기 전에 닫은 상대
        write_frame_bytes(&mut far_write, &local_json_frame(&AgentToNetMessage::CaptureExited { code: Some(1) }).unwrap()).await.unwrap();
        assert!(matches!(open_local_link(&mut near_read, &mut near_write, "1.2.3").await, Err(LocalLinkOpenError::Version(LocalFrameError::InvalidJson { .. }))));
        drop((far_read, far_write));
        drop(far);
        // 닫힘이 쓰기에서 드러나든 읽기에서 드러나든 링크는 열리지 않는다
        assert!(matches!(open_local_link(&mut near_read, &mut near_write, "1.2.3").await, Err(LocalLinkOpenError::ClosedBeforeVersion | LocalLinkOpenError::Io(_))));
    }

    #[tokio::test]
    async fn frames_round_trip_and_oversized_lengths_fail_before_the_body_is_read() {
        let (mut near, mut far) = tokio::io::duplex(1024);
        write_frame_bytes(&mut near, &encode_local_video_frame(&[7, 8, 9]).unwrap()).await.unwrap();
        write_control_message(&mut near, &HostToViewerMessage::Denied { reason: RemoteDeniedReason::Busy }).await.unwrap();
        assert_eq!(read_local_frame(&mut far).await.unwrap(), Some((LocalFrameKind::Video, vec![7, 8, 9])));
        assert_eq!(read_control_message::<_, HostToViewerMessage>(&mut far).await.unwrap(), Some(HostToViewerMessage::Denied { reason: RemoteDeniedReason::Busy }));

        // 길이만 크게 적고 본문은 보내지 않는다 — 본문을 기다리지 않고 곧바로 거절해야 한다
        let mut over = (LOCAL_FRAME_BODY_MAX_BYTES as u32 + 2).to_le_bytes().to_vec();
        over.push(LocalFrameKind::Video as u8);
        near.write_all(&over).await.unwrap();
        assert_eq!(read_local_frame(&mut far).await.unwrap_err().kind(), io::ErrorKind::InvalidData);
        near.write_all(&(CONTROL_MESSAGE_MAX_BYTES as u32 + 1).to_le_bytes()).await.unwrap();
        assert_eq!(read_control_message::<_, HostToViewerMessage>(&mut far).await.unwrap_err().kind(), io::ErrorKind::InvalidData);

        // 프레임 경계의 EOF 는 정상 종료, 머리 중간의 EOF 는 오류
        near.write_all(&[1, 0]).await.unwrap();
        drop(near);
        assert_eq!(read_control_message::<_, HostToViewerMessage>(&mut far).await.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(read_local_frame(&mut far).await.unwrap(), None);
    }
}
