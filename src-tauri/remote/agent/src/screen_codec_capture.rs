//! `--capture --encoder gsc` 의 당김 루프(계약 §1 · 설계서 §5.2): 뷰어가 달라고 한 만큼만 장을 낸다. 시계로 밀어내지 않는다.
//!
//! stdout 은 H.264 경로와 같은 FLV 틀이다(파일 머리 → 스트림 머리 태그 `ScreenConfig` → 커서 모양 · 장 태그 …) — 감독 루프 · net 의 실행
//! 가르기가 그대로 산다. stdin 은 13바이트 고정 메시지 `[u8 종류][u32 LE drawn][u32 LE up_to][u32 LE viewer_ms]` 의 열이다(종류 1 = 요청, 2 = 초기화).
//! stdin 이 닫히면(EOF) 정상 끝, 모르는 종류는 `CAPTURE_EXIT_BAD_ARGS` 다. 이 파이프는 SYSTEM 캡쳐 자식에도 닿는 권한 경계라 해석할
//! 문자열 · 길이가 없게 고정 길이로 못 박았다(설계서 §6.3).

use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use gpv_remote_core::flv::FlvCursorShape;
use gpv_remote_core::wire::{SCREEN_FRAMES_IN_FLIGHT_MAX, SCREEN_FRAMES_WITHOUT_REQUEST, VIDEO_FRAME_MAX_BYTES};
use gpv_screen_codec::{EncodedScreenFrame, ScreenCodecError, ScreenEncoder, SCREEN_QUALITY_COARSEST};

use crate::native_capture::{next_capture_due, CaptureBgraSource, CaptureLoopStats, NativeCaptureArgs, CAPTURE_EXIT_BAD_ARGS, CAPTURE_EXIT_ENCODER_OPEN_FAILED, CAPTURE_EXIT_ENCODE_FAILED, CAPTURE_EXIT_OK};
use crate::screen_rate_control::ScreenRateControl;

pub(crate) const SCREEN_PULL_MESSAGE_BYTES: usize = 13;
const SCREEN_PULL_KIND_REQUEST: u8 = 1;
const SCREEN_PULL_KIND_RESET: u8 = 2;
/// 부호화 스레드 상한 [가정] — 캡쳐 자식이 호스트 사용자의 일을 밀어내지 않게 코어의 절반, 많아야 이만큼.
const SCREEN_CODEC_THREADS_MAX: usize = 8;
/// 몫이 있을 때 원본이 새 그림을 기다리는 상한. 그 사이에 온 초기화 · stdin 끝은 이만큼 늦게 보인다.
const SCREEN_GRAB_WAIT: Duration = Duration::from_millis(100);
/// 몫이 없는 동안 원본을 보는 간격 [가정]. 장은 내지 않고 커서 모양만 낸다 — 화면이 멈춘 채 커서만 바뀌어도 뷰어 포인터가 따라가야 하고,
/// net 이 모양을 100ms 에 한 번만 넘기므로(`HOST_CURSOR_SHAPE_MIN_INTERVAL_MS`) 더 자주 볼 까닭이 없다. 그때 잡힌 그림은 들고 있다가
/// 몫이 오면 낸다(PipeWire 의 gst 파이프가 그동안 차지 않게 비우는 일도 겸한다).
const SCREEN_STALLED_GRAB_INTERVAL: Duration = Duration::from_millis(100);
/// 한 장이 `VIDEO_FRAME_MAX_BYTES` 를 넘으면 눈금을 이만큼씩 올려 초기화 장으로 다시 부호화한다 [가정].
const SCREEN_OVERSIZE_QUALITY_STEP: u8 = 8;

pub(crate) fn screen_pull_request_message(drawn: u32, up_to: u32, viewer_ms: u32) -> [u8; SCREEN_PULL_MESSAGE_BYTES] {
    let mut message = [0u8; SCREEN_PULL_MESSAGE_BYTES];
    message[0] = SCREEN_PULL_KIND_REQUEST;
    message[1..5].copy_from_slice(&drawn.to_le_bytes());
    message[5..9].copy_from_slice(&up_to.to_le_bytes());
    message[9..13].copy_from_slice(&viewer_ms.to_le_bytes());
    message
}

pub(crate) fn screen_pull_reset_message() -> [u8; SCREEN_PULL_MESSAGE_BYTES] {
    let mut message = [0u8; SCREEN_PULL_MESSAGE_BYTES];
    message[0] = SCREEN_PULL_KIND_RESET;
    message
}

pub(crate) fn screen_codec_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    (cores / 2).clamp(1, SCREEN_CODEC_THREADS_MAX)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ScreenPullInput {
    Open,
    Closed,
    UnknownKind(u8),
    Failed(String),
}

/// 읽기 스레드와 당김 루프가 나눠 쥐는 것. 숫자는 이 실행의 누계다.
#[derive(Debug)]
struct ScreenPullState {
    /// 낸 장 수(초기화 장 포함).
    sent: u32,
    drawn: u32,
    /// `drawn` 이 마지막으로 오른 시각 — 화질 제어의 밀림은 요청이 닿은 때로 잰다. 당김 루프가 원본을 기다리다(최대 100ms) 풀려난 때로
    /// 재면 외딴 변화(타자 한 글자)의 밀림이 왕복과 상관없이 100ms 넘게 잡혀 눈금이 내려가지 않았다.
    drawn_at: Option<Instant>,
    /// `drawn` 을 마지막으로 올린 요청의 `viewer_ms` — 그 장이 뷰어에 닿아 그려지기까지.
    in_viewer: Duration,
    up_to: u32,
    reset: bool,
    input: ScreenPullInput,
}

impl ScreenPullState {
    fn new() -> Self {
        Self { sent: 0, drawn: 0, drawn_at: None, in_viewer: Duration::ZERO, up_to: SCREEN_FRAMES_WITHOUT_REQUEST, reset: false, input: ScreenPullInput::Open }
    }

    /// Err = 모르는 종류. 숫자는 이 자식이 낸 장으로 한 번 더 자른다 — 감독 루프의 자동 재시작으로 새 자식에 옛 실행의 숫자가 닿아도
    /// 몰아 내지 않는다. 누계라 줄어든 값 · 늦게 온 값은 무시한다.
    fn apply(&mut self, message: [u8; SCREEN_PULL_MESSAGE_BYTES], now: Instant) -> Result<(), u8> {
        let drawn = u32::from_le_bytes([message[1], message[2], message[3], message[4]]);
        let up_to = u32::from_le_bytes([message[5], message[6], message[7], message[8]]);
        let viewer_ms = u32::from_le_bytes([message[9], message[10], message[11], message[12]]);
        match message[0] {
            SCREEN_PULL_KIND_REQUEST => {
                let drawn = self.drawn.max(drawn.min(self.sent));
                if drawn > self.drawn {
                    self.drawn = drawn;
                    self.drawn_at = Some(now);
                    self.in_viewer = Duration::from_millis(u64::from(viewer_ms));
                }
                self.up_to = self.up_to.max(up_to.min(self.sent.saturating_add(SCREEN_FRAMES_IN_FLIGHT_MAX)));
                Ok(())
            }
            SCREEN_PULL_KIND_RESET => {
                self.reset = true;
                Ok(())
            }
            other => Err(other),
        }
    }
}

struct ScreenPullShared {
    state: Mutex<ScreenPullState>,
    changed: Condvar,
}

fn read_screen_pull_messages(mut requests: impl Read, shared: &ScreenPullShared) {
    let mut message = [0u8; SCREEN_PULL_MESSAGE_BYTES];
    let end = loop {
        match requests.read_exact(&mut message) {
            Ok(()) => {}
            // 메시지 중간에서 끊겨도 끝이다 — 반쪽 메시지는 쓰지 않는다
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break ScreenPullInput::Closed,
            Err(error) => break ScreenPullInput::Failed(error.to_string()),
        }
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(kind) = state.apply(message, Instant::now()) {
            break ScreenPullInput::UnknownKind(kind);
        }
        drop(state);
        shared.changed.notify_all();
    };
    shared.state.lock().unwrap_or_else(|e| e.into_inner()).input = end;
    shared.changed.notify_all();
}

/// stdout 쓰기. 파일 머리와 스트림 머리는 처음 쓰는 것(커서 모양이든 장이든) 앞에 한 번 — 새 실행의 첫 조각이 파일 머리로 시작한다는
/// 계약(net 이 실행을 그것으로 가른다)을 지킨다.
struct ScreenFlvWriter<W: Write> {
    output: W,
    head: Option<Vec<u8>>,
}

impl<W: Write> ScreenFlvWriter<W> {
    /// 둘 다 없으면 아무것도 쓰지 않는다. Err(code) = 그 종료 코드로 끝낸다 — 파이프가 닫힌 것은 `CAPTURE_EXIT_OK`.
    fn write(&mut self, cursor: Option<&FlvCursorShape>, frame: Option<(bool, &[u8])>, ts_ms: u32) -> Result<(), i32> {
        let mut chunk = Vec::new();
        if let Some(shape) = cursor {
            match gpv_remote_core::flv::flv_cursor_shape_tag(shape, ts_ms) {
                Some(tag) => chunk.extend(tag),
                None => agent_log!("capture: a cursor shape {shape:?} does not fit the tag limits; not sent"),
            }
        }
        if let Some((reset, frame)) = frame {
            chunk.extend(gpv_remote_core::flv::flv_screen_frame_tag(reset, ts_ms, frame));
        }
        if chunk.is_empty() {
            return Ok(());
        }
        if let Some(mut head) = self.head.take() {
            head.extend(chunk);
            chunk = head;
        }
        // 장마다 밀어낸다 — Rust 의 stdout 은 파이프여도 줄 단위로 모은다. 쓰기 실패(부모가 파이프를 닫음)는 조용한 정상 끝이다.
        self.output.write_all(&chunk).and_then(|()| self.output.flush()).map_err(|_| CAPTURE_EXIT_OK)
    }
}

/// 한 장을 부호화한다. 상한을 넘으면 눈금을 올려 초기화 장으로 다시(마지막으로 넣은 그림) — 넘친 장은 나가지 않았으므로 초기화 장이어야
/// 뷰어와 어긋나지 않는다. 돌려주는 눈금은 나간 장을 만든 눈금이다. 가장 거친 눈금에서도 넘으면 이 실행을 끝낸다(net 의 FLV 파서가 그 태그에서 스트림을 끊는다).
fn encode_screen_frame_within_limit(
    encoder: &mut ScreenEncoder,
    rate: &mut ScreenRateControl,
    out: &mut Vec<u8>,
    mut quality: u8,
    now: Instant,
    encode: impl FnOnce(&mut ScreenEncoder, &mut Vec<u8>) -> Result<EncodedScreenFrame, ScreenCodecError>,
) -> Result<(EncodedScreenFrame, u8), i32> {
    encoder.set_quality(quality);
    let mut kind = encode(encoder, out).map_err(|problem| {
        agent_log!("capture: {problem}");
        CAPTURE_EXIT_ENCODE_FAILED
    })?;
    while out.len() > VIDEO_FRAME_MAX_BYTES {
        if quality >= SCREEN_QUALITY_COARSEST {
            agent_log!("capture: a screen frame of {} bytes exceeds the {VIDEO_FRAME_MAX_BYTES} byte limit even at the coarsest quality", out.len());
            return Err(CAPTURE_EXIT_ENCODE_FAILED);
        }
        quality = quality.saturating_add(SCREEN_OVERSIZE_QUALITY_STEP).min(SCREEN_QUALITY_COARSEST);
        agent_log!("capture: a screen frame of {} bytes exceeds the {VIDEO_FRAME_MAX_BYTES} byte limit; encoding it again as a reset at quality {quality}", out.len());
        encoder.set_quality(quality);
        kind = encoder.encode_last_picture_as_reset(out);
        rate.raise_to(quality, now);
    }
    Ok((kind, quality))
}

/// BGRA 원본을 gsc 로 부호화해 FLV 로 낸다. `requests` 는 감독 루프가 쓰는 stdin 이다. 돌려주는 값이 종료 코드다.
pub(crate) fn run_screen_codec_capture(source: &mut dyn CaptureBgraSource, request: &NativeCaptureArgs, requests: impl Read + Send + 'static, output: impl Write) -> i32 {
    let mut encoder = match ScreenEncoder::new(request.width, request.height, screen_codec_threads()) {
        Ok(encoder) => encoder,
        Err(problem) => {
            agent_log!("capture: {problem}");
            return CAPTURE_EXIT_ENCODER_OPEN_FAILED;
        }
    };
    let mut head = gpv_remote_core::flv::flv_file_header();
    head.extend(gpv_remote_core::flv::flv_screen_config_tag(&encoder.stream_header()));
    let mut writer = ScreenFlvWriter { output, head: Some(head) };

    let shared = Arc::new(ScreenPullShared { state: Mutex::new(ScreenPullState::new()), changed: Condvar::new() });
    let reader_shared = Arc::clone(&shared);
    // 이 스레드는 기다리지 않는다 — stdin 읽기에 막힌 채로 프로세스와 같이 끝난다.
    if let Err(error) = std::thread::Builder::new().name("gpv-screen-pull".into()).spawn(move || read_screen_pull_messages(requests, &reader_shared)) {
        agent_log!("capture: the screen request reader thread did not start: {error}");
        return CAPTURE_EXIT_ENCODE_FAILED;
    }

    let frame_interval = Duration::from_secs(1) / request.fps;
    let started = Instant::now();
    let mut next_capture = started;
    let mut last_grab: Option<Instant> = None;
    let mut rate = ScreenRateControl::new(started);
    let mut stats = CaptureLoopStats::new(started);
    // 몫이 없을 때 잡힌 그림 — 몫이 오면 그때까지 새 그림이 없으면 이것을 낸다.
    let mut held = Vec::new();
    let mut has_held = false;
    let mut out = Vec::new();
    loop {
        let (reset, has_quota, drawn, drawn_at, in_viewer, request_window) = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match &state.input {
                    ScreenPullInput::Open => {}
                    ScreenPullInput::Closed => return CAPTURE_EXIT_OK,
                    ScreenPullInput::UnknownKind(kind) => {
                        agent_log!("capture: an unknown screen request kind {kind} came on stdin");
                        return CAPTURE_EXIT_BAD_ARGS;
                    }
                    ScreenPullInput::Failed(problem) => {
                        agent_log!("capture: reading screen requests from stdin failed: {problem}");
                        return CAPTURE_EXIT_OK;
                    }
                }
                let has_quota = state.up_to > state.sent;
                // 몫이 없으면 요청을 기다리며 가끔 원본을 본다. DXGI 는 AcquireNextFrame 사이의 갱신을 쌓아 두고 다음 호출에서 화면 전체를
                // 복사한다(`take_frame` 의 CopyResource) — 원본을 안 보는 동안의 변화는 잃지 않고 다음 그림에 합쳐진다.
                let wake_at = if has_quota { next_capture } else { last_grab.map_or(started, |at| at + SCREEN_STALLED_GRAB_INTERVAL) };
                let now = Instant::now();
                if state.reset || now >= wake_at {
                    break (std::mem::take(&mut state.reset), has_quota, state.drawn, state.drawn_at, state.in_viewer, state.up_to.saturating_sub(state.drawn));
                }
                state = shared.changed.wait_timeout(state, wake_at - now).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        let now = Instant::now();
        rate.on_drawn(drawn, request_window, in_viewer, drawn_at.unwrap_or(now));
        rate.on_idle_tick(now);
        if let Some(line) = stats.report_if_due(now) {
            agent_log!("capture: {line}, quality {}", rate.quality());
        }
        let may_send = has_quota || reset;
        let quality = if reset { rate.reset_quality() } else { rate.quality() };
        let grab_started = Instant::now();
        last_grab = Some(grab_started);
        if has_quota {
            next_capture = next_capture_due(next_capture, grab_started, frame_interval);
        }
        // 초기화는 기다리지 않는다 — 지금 그림이 없으면 마지막 그림으로 낸다. 들고 있는 그림이 있어도 기다리지 않는다 — DXGI · X11 ·
        // PipeWire 는 더 바뀌지 않으면 기한까지 막혀, 몫이 바닥났을 때 바뀐 마지막 화면이 요청 뒤 100ms 늦게 나갔다
        let wait_until = if has_quota && !reset && !has_held { grab_started + SCREEN_GRAB_WAIT } else { grab_started };
        let ts_ms = started.elapsed().as_millis() as u32;
        let encoded = match source.next_frame(wait_until) {
            Err(code) => return code,
            Ok(Some(bgra)) if may_send => {
                has_held = false;
                let capture_took = grab_started.elapsed();
                let encode_started = Instant::now();
                let encoded = encode_screen_frame_within_limit(&mut encoder, &mut rate, &mut out, quality, now, |encoder, out| {
                    if reset {
                        encoder.request_reset();
                    }
                    encoder.encode_bgra(bgra, out)
                });
                Some((encoded, capture_took, encode_started.elapsed()))
            }
            Ok(Some(bgra)) => {
                held.clear();
                held.extend_from_slice(bgra);
                has_held = true;
                None
            }
            Ok(None) if may_send && (has_held || reset) => {
                let encode_started = Instant::now();
                let encoded = if std::mem::take(&mut has_held) {
                    encode_screen_frame_within_limit(&mut encoder, &mut rate, &mut out, quality, now, |encoder, out| {
                        if reset {
                            encoder.request_reset();
                        }
                        encoder.encode_bgra(&held, out)
                    })
                } else {
                    encode_screen_frame_within_limit(&mut encoder, &mut rate, &mut out, quality, now, |encoder, out| Ok(encoder.encode_last_picture_as_reset(out)))
                };
                Some((encoded, Duration::ZERO, encode_started.elapsed()))
            }
            Ok(None) => None,
        };
        let frame = match encoded {
            Some((Err(code), _, _)) => return code,
            Some((Ok((EncodedScreenFrame::Unchanged, _)), _, _)) | None => {
                if may_send {
                    stats.on_unchanged();
                }
                None
            }
            Some((Ok((kind, quality)), capture_took, encode_took)) => {
                stats.on_frame(capture_took, encode_took, Some(out.len()));
                Some((kind == EncodedScreenFrame::Reset, quality))
            }
        };
        // 모양은 장이 없어도 낸다 — 화면이 멈춘 채 커서만 바뀌면 H.264 경로는 같은 그림의 장을 하나 더 내 그 앞에 모양을 실었다
        let cursor = source.take_cursor_shape();
        if let Err(code) = writer.write(cursor.as_ref(), frame.map(|(reset, _)| (reset, out.as_slice())), ts_ms) {
            return code;
        }
        if let Some((is_reset, quality)) = frame {
            shared.state.lock().unwrap_or_else(|e| e.into_inner()).sent += 1;
            rate.on_frame_sent(quality, is_reset, Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
    use gpv_screen_codec::ScreenDecoder;
    use std::sync::mpsc;

    /// 감독 루프의 stdin 역 — 보낸 바이트를 읽히고, 보내는 쪽을 놓으면 EOF 다.
    struct ChannelReader {
        incoming: mpsc::Receiver<Vec<u8>>,
        pending: Vec<u8>,
    }

    impl Read for ChannelReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.pending.is_empty() {
                match self.incoming.recv() {
                    Ok(bytes) => self.pending = bytes,
                    Err(mpsc::RecvError) => return Ok(0),
                }
            }
            let len = buffer.len().min(self.pending.len());
            buffer[..len].copy_from_slice(&self.pending[..len]);
            self.pending.drain(..len);
            Ok(len)
        }
    }

    /// 감독 루프의 stdout 역 — 쓴 것을 다른 스레드가 본다.
    #[derive(Clone, Default)]
    struct SharedOutput(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedOutput {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn items(output: &SharedOutput) -> Vec<FlvVideoItem> {
        let mut parser = FlvVideoParser::new();
        parser.feed(&output.0.lock().unwrap_or_else(|e| e.into_inner()));
        let mut items = Vec::new();
        while let Some(item) = parser.next_item().unwrap() {
            items.push(item);
        }
        items
    }

    fn frames(items: &[FlvVideoItem]) -> Vec<(bool, Vec<u8>)> {
        items.iter().filter_map(|item| if let FlvVideoItem::Frame { keyframe, data, .. } = item { Some((*keyframe, data.clone())) } else { None }).collect()
    }

    fn wait_for_frames(output: &SharedOutput, count: usize) -> Vec<FlvVideoItem> {
        let give_up_at = Instant::now() + Duration::from_secs(20);
        loop {
            let items = items(output);
            if frames(&items).len() >= count {
                return items;
            }
            assert!(Instant::now() < give_up_at, "{count} frames did not come: {items:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 매 장 새 그림을 내는 무늬 원본(가짜 빌드의 시험 무늬와 같은 성질). 낸 그림을 다 적어 둔다 — 디코더의 화소와 견준다.
    struct RecordingPattern {
        width: usize,
        height: usize,
        index: u8,
        current: Vec<u8>,
        cursor_shapes: Vec<FlvCursorShape>,
    }

    /// 그림 번호가 모든 화소의 G 에 실린다. 37 을 곱해(홀수라 번호마다 다르다) 이웃한 그림이 크게 다르게 — 손실 눈금이 그 차이를 없애지 못한다.
    fn pattern_picture(width: usize, height: usize, index: u8) -> Vec<u8> {
        (0..width * height).flat_map(|at| [(at % 251) as u8, index.wrapping_mul(37), (at / width) as u8 ^ index, 255]).collect()
    }

    /// 디코더가 낸 화면에 가장 가까운 그림의 번호와 그 평균 제곱 오차(채널마다).
    fn nearest_picture(pixels: &[u32], stride: usize, width: usize, height: usize) -> (u8, f64) {
        (0..=255u8)
            .map(|index| {
                let picture = pattern_picture(width, height, index);
                let error: u64 = (0..width * height)
                    .map(|at| {
                        let shown = pixels[at / width * stride + at % width].to_le_bytes();
                        (0..3).map(|channel| u64::from(shown[channel].abs_diff(picture[at * 4 + channel])).pow(2)).sum::<u64>()
                    })
                    .sum();
                (index, error as f64 / (width * height * 3) as f64)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
    }

    impl RecordingPattern {
        fn new(width: usize, height: usize) -> Self {
            Self { width, height, index: 0, current: Vec::new(), cursor_shapes: Vec::new() }
        }
    }

    impl CaptureBgraSource for RecordingPattern {
        fn next_frame(&mut self, _wait_until: Instant) -> Result<Option<&[u8]>, i32> {
            self.index = self.index.wrapping_add(1);
            self.current = pattern_picture(self.width, self.height, self.index);
            Ok(Some(&self.current))
        }

        fn take_cursor_shape(&mut self) -> Option<FlvCursorShape> {
            self.cursor_shapes.pop()
        }
    }

    fn request(width: u32, height: u32) -> NativeCaptureArgs {
        use crate::native_capture::{NativeCaptureEncoder, NativeCaptureSource};
        NativeCaptureArgs { source: NativeCaptureSource::TestPattern, encoder: NativeCaptureEncoder::ScreenCodec, width, height, fps: 60, max_kbps: 8_000, source_fd: None, no_cursor: false }
    }

    #[test]
    fn the_pull_loop_stops_after_the_free_frames_follows_requests_resets_and_ends_at_eof() {
        // 홀수 크기 — gsc 는 4:2:0 이 아니다
        let (width, height) = (37, 21);
        let (to_child, incoming) = mpsc::channel();
        let output = SharedOutput::default();
        let mut source = RecordingPattern::new(width, height);
        source.cursor_shapes.push(FlvCursorShape { width: 2, height: 2, hot_x: 0, hot_y: 0, rgba: vec![255; 16] });
        let looped = {
            let output = output.clone();
            std::thread::spawn(move || {
                let code = run_screen_codec_capture(&mut source, &request(width as u32, height as u32), ChannelReader { incoming, pending: Vec::new() }, output);
                (code, source)
            })
        };
        // 요청 없이 두 장 — 그 뒤로는 멈춘다
        let items = wait_for_frames(&output, 2);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(frames(&super::tests::items(&output)).len(), 2, "frames went out without a request");
        let FlvVideoItem::ScreenConfig(stream_header) = &items[0] else { panic!("the first tag is not the stream header: {items:?}") };
        assert!(matches!(items[1], FlvVideoItem::CursorShape(_)), "the cursor shape goes before the first frame: {items:?}");
        let mut decoder = ScreenDecoder::new(stream_header).unwrap();
        assert_eq!((decoder.size().width, decoder.size().height), (width as u32, height as u32));

        // 요청하면 이어진다 — 그린 두 장 + 창 두 장
        to_child.send(screen_pull_request_message(2, 4, 0).to_vec()).unwrap();
        wait_for_frames(&output, 4);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(frames(&super::tests::items(&output)).len(), 4);
        // 이 자식이 낸 것보다 큰 숫자는 잘린다: 4 + 8 = 12 장까지
        to_child.send(screen_pull_request_message(1_000, 1_000_000, 0).to_vec()).unwrap();
        wait_for_frames(&output, 12);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(frames(&super::tests::items(&output)).len(), 12);
        // 초기화는 몫과 상관없이 한 장
        to_child.send(screen_pull_reset_message().to_vec()).unwrap();
        wait_for_frames(&output, 13);
        drop(to_child);
        let (code, source) = looped.join().unwrap();
        assert_eq!(code, CAPTURE_EXIT_OK);

        let frames = frames(&super::tests::items(&output));
        assert_eq!(frames.len(), 13);
        assert!(frames[0].0 && frames[1..12].iter().all(|frame| !frame.0) && frames[12].0, "only the first and the requested frames are resets");
        let mut shown = Vec::new();
        for (keyframe, data) in &frames {
            decoder.decode(data).unwrap_or_else(|problem| panic!("keyframe={keyframe}: {problem}"));
            let (pixels, stride) = decoder.pixels();
            let (index, error) = nearest_picture(pixels, stride, width, height);
            // 이웃한 그림과는 G 만으로도 37² / 3 = 456 이 벌어진다 — 이보다 훨씬 가까워야 그 그림을 제대로 푼 것이다
            assert!(error < 100.0, "picture {index}: {error}");
            shown.push(index);
        }
        // 장마다 그때의 최신 그림이다 — 앞으로만 간다. 기다리는 동안 본 그림(들고 있던 것)은 다음 장에 합쳐졌다
        assert!(shown.windows(2).all(|pair| pair[0] < pair[1]), "{shown:?}");
        assert!(source.index >= shown[12], "{shown:?}");
    }

    /// DXGI 의 AcquireNextFrame 처럼 새 그림이 없으면 기한까지 막히는 원본. `change` 에 그림 번호를 넣으면 다음 호출이 그것을 낸다.
    struct WaitingScreen {
        change: Arc<Mutex<Option<u8>>>,
        current: Vec<u8>,
    }

    impl CaptureBgraSource for WaitingScreen {
        fn next_frame(&mut self, wait_until: Instant) -> Result<Option<&[u8]>, i32> {
            loop {
                if let Some(index) = self.change.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    self.current = pattern_picture(8, 8, index);
                    return Ok(Some(&self.current));
                }
                if Instant::now() >= wait_until {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        fn take_cursor_shape(&mut self) -> Option<FlvCursorShape> {
            None
        }
    }

    #[test]
    fn a_picture_held_while_out_of_quota_goes_out_as_soon_as_the_request_lands() {
        let (to_child, incoming) = mpsc::channel();
        let output = SharedOutput::default();
        let change = Arc::new(Mutex::new(Some(1)));
        let mut source = WaitingScreen { change: Arc::clone(&change), current: Vec::new() };
        let looped = {
            let output = output.clone();
            std::thread::spawn(move || run_screen_codec_capture(&mut source, &request(8, 8), ChannelReader { incoming, pending: Vec::new() }, output))
        };
        // 무료 두 장 뒤 몫이 없다
        wait_for_frames(&output, 1);
        *change.lock().unwrap_or_else(|e| e.into_inner()) = Some(2);
        wait_for_frames(&output, 2);
        // 몫이 없는 동안 바뀐 화면 — 100ms 마다 들여다볼 때 잡혀 들고 있다
        *change.lock().unwrap_or_else(|e| e.into_inner()) = Some(3);
        let give_up_at = Instant::now() + Duration::from_secs(5);
        while change.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            assert!(Instant::now() < give_up_at, "the stalled loop never looked at the source");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        let requested_at = Instant::now();
        to_child.send(screen_pull_request_message(2, 3, 0).to_vec()).unwrap();
        wait_for_frames(&output, 3);
        let took = requested_at.elapsed();
        drop(to_child);
        assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_OK);
        // 원본을 더 기다리면(SCREEN_GRAB_WAIT) 100ms 를 넘는다
        assert!(took < Duration::from_millis(60), "the held picture went out {took:?} after the request");
    }

    #[test]
    fn an_unknown_message_kind_ends_the_capture_as_bad_arguments() {
        let (to_child, incoming) = mpsc::channel();
        let output = SharedOutput::default();
        let mut source = RecordingPattern::new(8, 8);
        let looped = std::thread::spawn(move || run_screen_codec_capture(&mut source, &request(8, 8), ChannelReader { incoming, pending: Vec::new() }, output));
        let mut message = screen_pull_reset_message();
        message[0] = 3;
        to_child.send(message.to_vec()).unwrap();
        assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_BAD_ARGS);
    }

    #[test]
    fn requests_are_clamped_to_what_this_child_sent_and_never_go_back() {
        let mut state = ScreenPullState::new();
        let at = Instant::now();
        assert_eq!(state.up_to, SCREEN_FRAMES_WITHOUT_REQUEST);
        // 옛 실행의 큰 숫자가 새 자식에 닿았다
        state.apply(screen_pull_request_message(500, 600, 0), at).unwrap();
        assert_eq!((state.drawn, state.up_to), (0, SCREEN_FRAMES_IN_FLIGHT_MAX));
        state.sent = 5;
        state.apply(screen_pull_request_message(3, 7, 12), at + Duration::from_millis(1)).unwrap();
        // 늦게 온 작은 숫자는 되돌리지 않는다 — 그린 시각 · 뷰어가 쓴 시간도 그대로다
        state.apply(screen_pull_request_message(1, 2, 99), at + Duration::from_millis(2)).unwrap();
        assert_eq!((state.drawn, state.up_to, state.drawn_at, state.in_viewer), (3, SCREEN_FRAMES_IN_FLIGHT_MAX, Some(at + Duration::from_millis(1)), Duration::from_millis(12)));
        state.apply(screen_pull_request_message(5, 9, 0), at + Duration::from_millis(3)).unwrap();
        assert_eq!((state.drawn, state.up_to, state.drawn_at), (5, 9, Some(at + Duration::from_millis(3))));
        assert!(!state.reset);
        state.apply(screen_pull_reset_message(), at).unwrap();
        assert!(state.reset);
        assert_eq!(state.apply([0; SCREEN_PULL_MESSAGE_BYTES], at), Err(0));
        assert_eq!(screen_pull_request_message(0x0102_0304, 7, 0x0506), [1, 4, 3, 2, 1, 7, 0, 0, 0, 6, 5, 0, 0]);
    }

    #[test]
    fn the_codec_uses_half_the_cores_within_its_bounds() {
        let threads = screen_codec_threads();
        assert!((1..=SCREEN_CODEC_THREADS_MAX).contains(&threads), "{threads}");
    }
}
