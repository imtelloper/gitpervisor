//! Wayland 화면의 캡쳐 원본 — `--capture --source pipewire:<node> --source-fd <n>` 이 쓴다. 포털이 준 PipeWire 연결로
//! `gst-launch-1.0 pipewiresrc` 를 띄워 내보낼 크기의 BGRx 프레임을 stdout 으로 받는다(크기 조정은 gst 의 videoscale 이 한다).
//!
//! libpipewire 를 링크하지 않는 것은 그 C 라이브러리 · 바인딩 크레이트를 도우미에 들이지 않으려는 것이다 — gst 는 Ubuntu 데스크톱에
//! 기본으로 깔려 있다(시험 VM 실측). 화면이 바뀔 때만 프레임이 온다(가만히 4초 = 1장) — 안 바뀐 화면은 인코더에 넣지 않는다.
//!
//! ponytail: HiDPI(배율 200%)에서는 스트림 `size` 가 논리 좌표라 실제 화소가 더 크다 — 논리 크기로 줄여 보낸다. 화소 크기를
//! 스트림에서 읽으려면 libpipewire 를 직접 써야 한다.

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Instant;

use crate::native_capture::{CaptureBgraSource, NativeCaptureArgs, CAPTURE_EXIT_SOURCE_CHANGED, CAPTURE_EXIT_SOURCE_OPEN_FAILED};

/// 한 장이 찬 뒤 곧바로 읽을 것이 더 있으면 이어 읽어 가장 새 장을 내는 상한 — 끝없이 읽지 않게.
const PIPEWIRE_EXTRA_FRAMES_MAX: usize = 2;
/// gst 의 stderr 에서 로그에 남기는 앞부분(gst 메시지에는 화면 내용이 없다).
const GST_STDERR_KEPT_BYTES: usize = 300;
/// gst → 이 프로세스 파이프의 크기. 기본 64KiB 면 1080p 한 장(8MB)에 깨어나기가 130번 남짓이다.
const GST_PIPE_BYTES: libc::c_int = 1 << 20;

/// stdout 조각에서 W×H×4 프레임을 맞춘다. 읽기는 언제나 지금 채우는 장의 남은 칸까지만 하므로(`unfilled`) 조각 경계가 프레임
/// 중간에 걸려도 복사 없이 이어 붙는다.
pub(crate) struct PipeWireFrameAssembler {
    filling: Vec<u8>,
    filled: usize,
    complete: Vec<u8>,
    /// `complete` 에 아직 내지 않은 장이 있다.
    fresh: bool,
}

impl PipeWireFrameAssembler {
    pub(crate) fn new(frame_bytes: usize) -> Self {
        Self { filling: vec![0; frame_bytes], filled: 0, complete: vec![0; frame_bytes], fresh: false }
    }

    pub(crate) fn unfilled(&mut self) -> &mut [u8] {
        &mut self.filling[self.filled..]
    }

    /// `unfilled` 에 `count` 바이트를 받았다. true = 이번에 한 장이 찼다.
    pub(crate) fn advance(&mut self, count: usize) -> bool {
        self.filled += count;
        if self.filled < self.filling.len() {
            return false;
        }
        std::mem::swap(&mut self.filling, &mut self.complete);
        self.filled = 0;
        self.fresh = true;
        true
    }

    /// 조각을 통째로 먹인다(테스트 · 복사가 괜찮은 곳). 돌려주는 것은 이번에 찬 장 수.
    #[cfg(test)]
    pub(crate) fn feed(&mut self, mut bytes: &[u8]) -> usize {
        let mut completed = 0;
        while !bytes.is_empty() {
            let take = bytes.len().min(self.unfilled().len());
            self.unfilled()[..take].copy_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            completed += usize::from(self.advance(take));
        }
        completed
    }

    pub(crate) fn has_fresh(&self) -> bool {
        self.fresh
    }

    /// 아직 내지 않은 가장 새 완성 장.
    pub(crate) fn take_fresh(&mut self) -> Option<&[u8]> {
        std::mem::take(&mut self.fresh).then_some(&self.complete[..])
    }
}

/// gst 의 인자. 크기 · 화소 비율을 caps 로 못박아 프레임 크기가 언제나 `--size` 와 같다(videoscale 이 맞춘다 — 검은 띠는 넣지 않는다).
fn gst_pipewire_args(pipewire_fd: i32, node_id: u32, width: u32, height: u32) -> Vec<String> {
    let line = format!(
        "-q pipewiresrc fd={pipewire_fd} path={node_id} do-timestamp=true ! videoconvert ! videoscale add-borders=false ! video/x-raw,format=BGRx,width={width},height={height},pixel-aspect-ratio=1/1 ! queue max-size-buffers=1 leaky=downstream ! fdsink fd=1 sync=false"
    );
    line.split(' ').map(str::to_string).collect()
}

/// fd 하나가 기한까지 읽을 수 있게 되는가. EINTR 은 다시 기다린다.
fn wait_readable(fd: i32, until: Instant) -> std::io::Result<bool> {
    loop {
        let timeout_ms = until.saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128) as libc::c_int;
        let mut poll_fd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: pollfd 하나를 넘긴다.
        let ready = unsafe { libc::poll(&mut poll_fd, 1, timeout_ms) };
        match ready {
            0 => return Ok(false),
            // 끊긴 파이프(POLLHUP)도 "읽을 수 있음"이다 — read 가 0 으로 EOF 를 알린다.
            n if n > 0 => return Ok(true),
            _ => {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

pub(crate) struct PipeWireCaptureSource {
    gst: Child,
    frames: ChildStdout,
    assembler: PipeWireFrameAssembler,
    /// 한 장이라도 냈는가 — 끊김의 종료 코드를 가른다.
    handed_out_a_frame: bool,
    /// gst 의 stderr 앞부분을 모으는 스레드(끝나면 그 바이트를 돌려준다).
    gst_stderr: Option<std::thread::JoinHandle<Vec<u8>>>,
}

impl PipeWireCaptureSource {
    /// gst 를 이 스레드에서 띄운다 — gst 는 띄운 스레드가 끝나면 죽는다(`PR_SET_PDEATHSIG`). 캡쳐 자식은 주 스레드에서 부른다.
    /// Err = 종료 코드(사유는 로그에 남겼다).
    pub(crate) fn open(node_id: u32, pipewire: OwnedFd, request: &NativeCaptureArgs) -> Result<Self, i32> {
        let raw_pipewire = pipewire.as_raw_fd();
        let mut command = Command::new("gst-launch-1.0");
        command.args(gst_pipewire_args(raw_pipewire, node_id, request.width, request.height)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        {
            use std::os::unix::process::CommandExt;
            // fork 와 exec 사이 — async-signal-safe 한 호출만. gst 가 그 번호를 물려받게 FD_CLOEXEC 를 내린다(D-Bus 가 준 fd 에는
            // 걸려 있다).
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(raw_pipewire, libc::F_SETFD, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        // 화면이 가만히 있으면 gst 는 쓰지 않아 EPIPE 로도 끝나지 않는다 — 이 프로세스가 죽을 때 같이 죽어야 한다.
        crate::capture_supervisor::kill_child_when_spawning_thread_dies(&mut command);
        let mut gst = match command.spawn() {
            Ok(gst) => gst,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                agent_log!("capture: gst-launch-1.0 is not installed (Debian/Ubuntu packages gstreamer1.0-tools and gstreamer1.0-pipewire)");
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
            Err(error) => {
                agent_log!("capture: gst-launch-1.0 did not start: {error}");
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
        };
        // 이제 연결은 gst 의 것이다 — 이쪽 사본을 닫아야 gst 가 끝날 때 소켓이 닫힌다.
        drop(pipewire);
        let (Some(frames), Some(mut stderr)) = (gst.stdout.take(), gst.stderr.take()) else {
            agent_log!("capture: gst-launch-1.0 has no stdout or stderr pipe");
            let _ = gst.kill();
            let _ = gst.wait();
            return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
        };
        // SAFETY: 이 프로세스가 가진 파이프 fd 다.
        if unsafe { libc::fcntl(frames.as_raw_fd(), libc::F_SETPIPE_SZ, GST_PIPE_BYTES) } < 0 {
            // 사용자 한도(/proc/sys/fs/pipe-max-size)에 걸리면 기본 크기로 돈다 — 깨어나는 횟수만 늘 뿐 프레임은 같다.
            agent_log!("capture: the gst pipe stays at its default size: {}", std::io::Error::last_os_error());
        }
        // stderr 를 읽지 않으면 경고가 쌓여 파이프가 차는 순간 gst 가 멈춘다 — 앞부분만 남기고 버리며 끝까지 읽는다.
        let drained = std::thread::Builder::new().name("gpv-gst-stderr".into()).spawn(move || {
            let (mut kept, mut chunk) = (Vec::new(), [0u8; 4096]);
            // 읽기 오류도 끝이다 — 남길 것은 앞부분뿐이다.
            while let Ok(count @ 1..) = stderr.read(&mut chunk) {
                let room = GST_STDERR_KEPT_BYTES.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..count.min(room)]);
            }
            kept
        });
        let gst_stderr = match drained {
            Ok(drained) => drained,
            Err(error) => {
                agent_log!("capture: the gst stderr reader did not start: {error}");
                let _ = gst.kill();
                let _ = gst.wait();
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
        };
        agent_log!("capture: PipeWire node {node_id} via gst-launch-1.0, sent as {}x{}", request.width, request.height);
        let frame_bytes = request.width as usize * request.height as usize * 4;
        Ok(Self { gst, frames, assembler: PipeWireFrameAssembler::new(frame_bytes), handed_out_a_frame: false, gst_stderr: Some(gst_stderr) })
    }

    /// gst 의 출력이 끊겼다 — 그 종료 코드.
    fn output_ended(&mut self, why: &str) -> i32 {
        let _ = self.gst.kill();
        let status = self.gst.wait().map(|status| status.to_string()).unwrap_or_else(|error| format!("not reaped: {error}"));
        // gst 가 끝나 stderr 의 쓰는 쪽이 닫혔으니 읽기 스레드는 곧 끝난다.
        let stderr = match self.gst_stderr.take().map(|reader| reader.join()) {
            Some(Ok(kept)) => String::from_utf8_lossy(&kept).trim().to_string(),
            Some(Err(_)) => "(the stderr reader panicked)".to_string(),
            None => String::new(),
        };
        agent_log!("capture: the gst output {why} (gst {status}); gst said: {}", if stderr.is_empty() { "nothing" } else { &stderr });
        if self.handed_out_a_frame {
            CAPTURE_EXIT_SOURCE_CHANGED
        } else {
            CAPTURE_EXIT_SOURCE_OPEN_FAILED
        }
    }

    /// 한 번 읽는다. Ok(true) = 한 장이 찼다.
    fn read_once(&mut self) -> Result<bool, i32> {
        loop {
            match self.frames.read(self.assembler.unfilled()) {
                Ok(0) => return Err(self.output_ended("ended")),
                Ok(count) => return Ok(self.assembler.advance(count)),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(self.output_ended(&format!("could not be read: {error}"))),
            }
        }
    }
}

impl CaptureBgraSource for PipeWireCaptureSource {
    fn next_frame(&mut self, wait_until: Instant) -> Result<Option<&[u8]>, i32> {
        let fd = self.frames.as_raw_fd();
        let mut extra_frames = 0;
        loop {
            let deadline = if self.assembler.has_fresh() {
                if extra_frames >= PIPEWIRE_EXTRA_FRAMES_MAX {
                    break;
                }
                // 한 장이 있으면 기다리지 않고 지금 있는 것만 더 읽는다.
                Instant::now()
            } else {
                wait_until
            };
            match wait_readable(fd, deadline) {
                Ok(true) => {}
                Ok(false) if self.assembler.has_fresh() => break,
                // 모은 조각은 남긴다 — 다음 호출이 이어 채운다.
                Ok(false) => return Ok(None),
                Err(error) => return Err(self.output_ended(&format!("could not be polled: {error}"))),
            }
            let had_fresh = self.assembler.has_fresh();
            if self.read_once()? && had_fresh {
                extra_frames += 1;
            }
        }
        self.handed_out_a_frame = true;
        Ok(self.assembler.take_fresh())
    }
}

impl Drop for PipeWireCaptureSource {
    fn drop(&mut self) {
        // 이미 끝난 gst 에는 둘 다 아무 일도 하지 않는다.
        let _ = self.gst.kill();
        let _ = self.gst.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 장마다 한 값으로 칠한 `frames` 장(2×1 화소 = 8바이트).
    fn painted(values: &[u8]) -> Vec<u8> {
        values.iter().flat_map(|&value| [value; 8]).collect()
    }

    #[test]
    fn pieces_that_split_a_frame_are_joined_into_one() {
        let mut frames = PipeWireFrameAssembler::new(8);
        let bytes = painted(&[7]);
        assert_eq!(frames.feed(&bytes[..3]), 0);
        assert!(frames.take_fresh().is_none(), "a partial frame is not handed out");
        assert_eq!(frames.feed(&bytes[3..]), 1);
        assert_eq!(frames.take_fresh(), Some(&bytes[..]));
        assert!(frames.take_fresh().is_none(), "a frame is handed out once");
    }

    #[test]
    fn of_frames_that_arrive_together_the_newest_complete_one_is_handed_out() {
        let mut frames = PipeWireFrameAssembler::new(8);
        // 두 장 반이 한 번에 — 셋째 장의 앞 절반은 남는다
        let bytes = painted(&[1, 2, 3]);
        assert_eq!(frames.feed(&bytes[..20]), 2);
        assert_eq!(frames.take_fresh(), Some(&painted(&[2])[..]));
        // 남은 절반이 오면 셋째 장이 찬다 — 앞 장의 바이트와 섞이지 않는다
        assert_eq!(frames.feed(&bytes[20..]), 1);
        assert_eq!(frames.take_fresh(), Some(&painted(&[3])[..]));
    }

    #[test]
    fn the_gst_line_fixes_the_size_and_drops_stale_frames() {
        let line = gst_pipewire_args(7, 63, 1280, 720).join(" ");
        assert!(line.starts_with("-q pipewiresrc fd=7 path=63 "), "{line}");
        assert!(line.contains("video/x-raw,format=BGRx,width=1280,height=720,pixel-aspect-ratio=1/1"), "{line}");
        assert!(line.contains("videoscale add-borders=false") && line.contains("queue max-size-buffers=1 leaky=downstream") && line.ends_with("fdsink fd=1 sync=false"), "{line}");
    }
}
