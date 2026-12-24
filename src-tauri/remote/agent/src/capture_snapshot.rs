//! `--snapshot …`: 모니터 고르기 카드의 축소 화면 한 장(`NetToAgentMessage::DisplayThumbnails`). 캡쳐 자식과 같은 원본을 같은 인자 모양으로
//! 열어 첫 장만 받고, stdout 에 RGB(`--size` 크기, 행 간격 = 폭 × 3)를 쓴 뒤 끝난다. 인코더는 열지 않는다(`--encoder` 는 받고 무시한다).
//! 따로 띄우는 까닭은 캡쳐 자식과 같다 — 원본 API 가 멈추거나 죽어도 도우미는 남는다. 화면 내용은 stdout 으로만 간다.

use std::io::Write as _;
use std::time::{Duration, Instant};

use crate::native_capture::{parse_native_capture_args, CaptureBgraSource, NativeCaptureArgs, NativeCaptureSource, CAPTURE_EXIT_BAD_ARGS, CAPTURE_EXIT_NOT_IN_THIS_BUILD, CAPTURE_EXIT_OK};

/// 이 모드를 고르는 첫 인자.
pub(crate) const CAPTURE_SNAPSHOT_ARG: &str = "--snapshot";
/// 바뀐 그림만 주는 원본(DXGI)이 첫 장을 늦게 줄 때까지 기다리는 한도. 넘으면 아무것도 쓰지 않고 끝난다 — 부모는 "못 잡음"으로 본다.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(3);
/// 첫 장을 기다리지 못한 종료 코드.
const SNAPSHOT_EXIT_NO_FRAME: i32 = 30;

/// 축소 화면 자식의 명령줄 — 캡쳐 자식의 인자에서 첫 인자만 바꾼다(같은 파서를 쓴다).
pub(crate) fn snapshot_child_args(request: &NativeCaptureArgs) -> Vec<String> {
    let mut args = request.to_child_args();
    args[0] = CAPTURE_SNAPSHOT_ARG.into();
    args
}

/// 지금 잡지 않는 모니터마다 (마지막으로 알린 목록의 번호, 축소 화면 자식의 요청). 잡는 모니터는 뷰어가 영상에서 줄인다 — 같은 출력을
/// 두 번 복제하지 않는다(DXGI 는 출력마다 복제 수에 한도가 있다). `source_of` = (원본, 원본 픽셀 폭, 높이).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn snapshot_requests<T: PartialEq>(offered: &[T], captured: Option<&T>, source_of: impl Fn(&T) -> (NativeCaptureSource, u32, u32)) -> Vec<(u32, NativeCaptureArgs)> {
    offered
        .iter()
        .enumerate()
        .filter(|(_, output)| captured != Some(*output))
        .filter_map(|(index, output)| {
            let (source, source_width, source_height) = source_of(output);
            let (width, height) = gpv_remote_core::wire::display_thumbnail_size(source_width, source_height)?;
            // 인코더 · fps · 비트레이트는 파서가 요구할 뿐 이 모드는 쓰지 않는다
            let request = NativeCaptureArgs { source, encoder: crate::native_capture::NativeCaptureEncoder::ScreenCodec, width, height, fps: 1, max_kbps: 1, source_fd: None, no_cursor: true, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
            Some((index as u32, request))
        })
        .collect()
}

/// 축소 화면 자식 하나를 띄워 기다린다. None = 못 잡았다(원본이 안 열림 · 첫 장 없음 · 길이 틀림 — 사유는 자식이 로그에 남겼다).
/// ponytail: 기한은 자식 자신의 `SNAPSHOT_WAIT` 뿐이다 — 원본 API 안에서 영영 멈추면 이 스레드도 같이 멈춘다(다음 요청은 진행 중이라 거절된다).
pub(crate) fn take_display_thumbnail(program: &std::path::Path, request: &NativeCaptureArgs) -> Option<gpv_remote_core::wire::RemoteDisplayThumbnail> {
    use std::io::Read as _;
    let expected = request.width as usize * request.height as usize * 3;
    let mut child = match crate::capture_supervisor::capture_child_command(program, &snapshot_child_args(request)).spawn() {
        Ok(child) => child,
        Err(error) => {
            agent_log!("snapshot: the child did not start: {error}");
            return None;
        }
    };
    let mut rgb = Vec::with_capacity(expected);
    let read = child.stdout.take().map(|stdout| stdout.take(expected as u64 + 1).read_to_end(&mut rgb));
    let status = child.wait();
    match (read, status) {
        (Some(Ok(_)), Ok(status)) if status.success() && rgb.len() == expected => gpv_remote_core::wire::RemoteDisplayThumbnail::from_rgb(request.width, request.height, &rgb),
        (_, status) => {
            agent_log!("snapshot: no picture ({} bytes, exit {status:?})", rgb.len());
            None
        }
    }
}

/// BGRA(행 간격 = 폭 × 4) → RGB.
fn bgra_to_rgb(bgra: &[u8]) -> Vec<u8> {
    bgra.chunks_exact(4).flat_map(|pixel| [pixel[2], pixel[1], pixel[0]]).collect()
}

/// `args` 는 `CAPTURE_SNAPSHOT_ARG` 뒤의 인자. 돌려주는 값이 종료 코드다.
pub(crate) fn run_capture_snapshot(args: &[String]) -> i32 {
    let request = match parse_native_capture_args(args) {
        Ok(request) => request,
        Err(problem) => {
            agent_log!("snapshot: {problem}");
            return CAPTURE_EXIT_BAD_ARGS;
        }
    };
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos", feature = "fake-agent")), allow(unused_variables))]
    let grab = |source: &mut dyn CaptureBgraSource| first_frame_to_stdout(source, &request);
    match request.source {
        #[cfg(feature = "fake-agent")]
        NativeCaptureSource::TestPattern => grab(&mut crate::capture_test_pattern::TestPatternSource::new(request.width, request.height)),
        #[cfg(windows)]
        NativeCaptureSource::Dxgi { adapter_index, output_index } => match crate::capture_dxgi_windows::DxgiBgraSource::open(adapter_index, output_index, &request, false) {
            Ok(mut source) => grab(&mut source),
            Err(code) => code,
        },
        #[cfg(target_os = "linux")]
        NativeCaptureSource::X11 { left, top, width, height } => match crate::native_capture::open_x11_capture_source(left, top, width, height, &request) {
            Ok(mut source) => grab(&mut source),
            Err(code) => code,
        },
        #[cfg(target_os = "macos")]
        NativeCaptureSource::MacDisplay { display_id } => match crate::capture_macos::MacCaptureSource::open(display_id, &request) {
            Ok(mut source) => grab(&mut source),
            Err(code) => code,
        },
        // Wayland 의 PipeWire 스트림은 포털 동의로 고른 모니터 하나뿐이다 — 다른 모니터를 잡을 길이 없다.
        source => {
            agent_log!("snapshot: source {source:?} is not in this build");
            CAPTURE_EXIT_NOT_IN_THIS_BUILD
        }
    }
}

#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos", feature = "fake-agent")), allow(dead_code))]
fn first_frame_to_stdout(source: &mut dyn CaptureBgraSource, request: &NativeCaptureArgs) -> i32 {
    let give_up_at = Instant::now() + SNAPSHOT_WAIT;
    loop {
        let wait_until = (Instant::now() + Duration::from_millis(100)).min(give_up_at);
        match source.next_frame(wait_until) {
            Ok(Some(bgra)) => {
                if bgra.len() != request.width as usize * request.height as usize * 4 {
                    agent_log!("snapshot: the source gave {} bytes for {}x{}", bgra.len(), request.width, request.height);
                    return SNAPSHOT_EXIT_NO_FRAME;
                }
                let rgb = bgra_to_rgb(bgra);
                let mut stdout = std::io::stdout().lock();
                return match stdout.write_all(&rgb).and_then(|()| stdout.flush()) {
                    Ok(()) => CAPTURE_EXIT_OK,
                    // 부모가 먼저 닫았다 — 더 할 일이 없다.
                    Err(_) => CAPTURE_EXIT_OK,
                };
            }
            Ok(None) if Instant::now() < give_up_at => {}
            Ok(None) => {
                agent_log!("snapshot: no frame within {SNAPSHOT_WAIT:?}");
                return SNAPSHOT_EXIT_NO_FRAME;
            }
            Err(code) => return code,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_capture::NativeCaptureEncoder;

    #[test]
    fn the_captured_display_is_left_out_and_ids_are_the_offered_positions() {
        let offered = [(1920, 1080), (5120, 2880), (0, 0)];
        let source = |&(width, height): &(u32, u32)| (NativeCaptureSource::X11 { left: 0, top: 0, width, height }, width, height);
        let requests = snapshot_requests(&offered, Some(&(1920, 1080)), source);
        assert_eq!(requests.len(), 1, "the captured one and the zero-sized one are left out");
        assert_eq!((requests[0].0, requests[0].1.width, requests[0].1.height), (1, 256, 144));
        assert_eq!(snapshot_requests(&offered, None, source).iter().map(|(id, _)| *id).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn bgra_becomes_rgb() {
        assert_eq!(bgra_to_rgb(&[1, 2, 3, 255, 4, 5, 6, 0]), vec![3, 2, 1, 6, 5, 4]);
    }

    #[test]
    fn snapshot_args_are_the_capture_args_under_their_own_mode() {
        let request = NativeCaptureArgs { source: NativeCaptureSource::MacDisplay { display_id: 7 }, encoder: NativeCaptureEncoder::ScreenCodec, width: 256, height: 144, fps: 1, max_kbps: 1, source_fd: None, no_cursor: true, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
        let args = snapshot_child_args(&request);
        assert_eq!(args[0], CAPTURE_SNAPSHOT_ARG);
        assert_eq!(parse_native_capture_args(&args[1..]), Ok(request));
    }
}
