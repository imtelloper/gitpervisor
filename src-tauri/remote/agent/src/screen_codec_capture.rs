//! `--capture --encoder stc` 의 당김 루프(계약 §1 · 설계서 §5.2): 뷰어가 달라고 한 만큼만 장을 낸다. 시계로 밀어내지 않는다.
//!
//! stdout 은 H.264 경로와 같은 FLV 틀이다(파일 머리 → 스트림 머리 태그 `ScreenConfig` → 커서 모양 · 장 태그 …) — 감독 루프 · net 의 실행
//! 가르기가 그대로 산다. stdin 은 13바이트 고정 메시지 `[u8 종류][u32 LE drawn][u32 LE up_to][u32 LE viewer_ms]` 의 열이다(종류 1 = 요청, 2 = 초기화).
//! stdin 이 닫히면(EOF) 정상 끝, 모르는 종류는 `CAPTURE_EXIT_BAD_ARGS` 다. 이 파이프는 SYSTEM 캡쳐 자식에도 닿는 권한 경계라 해석할
//! 문자열 · 길이가 없게 고정 길이로 못 박았다(설계서 §6.3).

use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use gpv_remote_core::flv::FlvCursorShape;
use gpv_remote_core::wire::{SCREEN_FIRST_SCREEN_STRIPS, SCREEN_FRAMES_IN_FLIGHT_MAX, SCREEN_FRAMES_WITHOUT_REQUEST, VIDEO_FRAME_MAX_BYTES};
use gpv_screen_codec::{screen_codec_columns, EncodedScreenFrame, ScreenCodecError, ScreenEncoder, SCREEN_QUALITY_COARSEST};

use crate::host_cpus::HostCpus;
use crate::native_capture::{next_capture_due, CaptureBgraSource, CaptureFrameLog, CaptureLoopStats, NativeCaptureArgs, CAPTURE_EXIT_BAD_ARGS, CAPTURE_EXIT_ENCODER_OPEN_FAILED, CAPTURE_EXIT_ENCODE_FAILED, CAPTURE_EXIT_OK};
use crate::screen_rate_control::ScreenRateControl;

pub(crate) const SCREEN_PULL_MESSAGE_BYTES: usize = 13;
const SCREEN_PULL_KIND_REQUEST: u8 = 1;
const SCREEN_PULL_KIND_RESET: u8 = 2;
/// 부호화 스레드 상한 [가정] — 캡쳐 자식이 호스트 사용자의 일을 밀어내지 않게 코어의 절반, 많아야 이만큼.
const SCREEN_CODEC_THREADS_MAX: usize = 8;
/// 세로 기둥이 여럿인 큰 화면(1920x1200 넘게)의 상한 — 코어의 2/3, 많아야 이만큼. 기둥들이 동시에 돌아 스레드를 더 쓸 수 있다: 4K 사진 · 영상
/// 섞인 장면 인코드가 기둥 넷에 스레드 8 · 12 · 16 이면 162 · 119 · 108ms, 기둥 하나 · 스레드 8 은 172ms(24코어, 2026-12-17 실측).
/// 2/3 를 넘기지 않는다 — 사용자가 그 PC 를 쓰고 있다.
const SCREEN_CODEC_COLUMN_THREADS_MAX: usize = 16;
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

/// 띠 경계의 배수 — 크레이트의 64x64 "통째로 그대로" 격자와 맞아, 다음 띠에서 이미 보낸 위쪽이 한 비트로 끝난다.
const SCREEN_STRIP_ALIGN: u32 = 64;

/// 실행의 첫 화면을 나눌 띠마다 채울 위쪽 줄 수(늘어 가고, 마지막은 화면 높이). 채운 높이를 고르게 나눠 64 배수로 맞추고, 띠가 64 줄보다
/// 얇아지면 그만큼 덜 나눈다 — 작은 화면은 띠 하나(나누지 않음)다. 장 하나에 화면 전체를 훑는 몫이 있어 얇은 띠는 인코드 시간만 늘린다.
pub(crate) fn first_screen_strip_rows(height: u32) -> Vec<u32> {
    let mut rows = Vec::new();
    for strip in 1..SCREEN_FIRST_SCREEN_STRIPS {
        let even = (height * strip / SCREEN_FIRST_SCREEN_STRIPS + SCREEN_STRIP_ALIGN / 2) / SCREEN_STRIP_ALIGN * SCREEN_STRIP_ALIGN;
        let row = even.max(rows.last().copied().unwrap_or(0) + SCREEN_STRIP_ALIGN);
        if row + SCREEN_STRIP_ALIGN > height {
            break;
        }
        rows.push(row);
    }
    rows.push(height);
    rows
}

/// 실행의 첫 화면을 띠로 내는 중. 띠는 모두 첫 띠를 낼 때 잡은 그림 한 장으로 채운다 — 띠마다 그때의 최신 화면으로 다시 채우면 움직이는
/// 화면에서 위쪽을 띠마다 다시 보내, 빠른 길에서 다 보이는 시각이 띠 하나보다 늦었다(링크 모의, 설계서 §10.3). 그 사이 바뀐 것은 마지막 띠
/// 뒤의 보통 장이 낸다.
struct FirstScreenStrips {
    picture: Vec<u8>,
    rows: Vec<u32>,
    /// 다음에 낼 띠
    next: usize,
}

/// 이번에 부호화할 위쪽 줄 수. 실행의 첫 화면이면 그림을 들고 띠를 시작해 첫 띠의 줄 수를 준다.
fn first_strip_or_whole(bgra: &[u8], height: u32, split: bool, strips: &mut Option<FirstScreenStrips>) -> u32 {
    let rows = first_screen_strip_rows(height);
    if !split || rows.len() < 2 {
        return height;
    }
    let first = rows[0];
    *strips = Some(FirstScreenStrips { picture: bgra.to_vec(), rows, next: 1 });
    first
}

/// `bgra` 의 위쪽 `rows` 줄(행 간격 = 폭 × 4).
fn top_rows(bgra: &[u8], width: u32, rows: u32) -> &[u8] {
    &bgra[..rows as usize * width as usize * 4]
}

/// 한 화면의 부호화 스레드. `columns` = 그 실행의 세로 기둥 수(`gpv_screen_codec::screen_codec_columns`), `screens` = 이 세션에서 동시에
/// 도는 화면 수(주 + 보조). 스레드 수는 비트열을 바꾸지 않는다(`encoder_threads.rs`).
/// SMT 가 있는 PC 는 물리 코어 수(기둥 하나) · 논리의 2/3(기둥 여럿) — 형제 논리 코어가 사용자 몫으로 남는다. SMT 가 없는 PC 는 물리 코어 하나를
/// 사용자 몫으로 남긴다: 코어 절반만 쓰면 4코어 · 8코어 노트북과 Apple Silicon 이 코어를 놀리고, 다 쓰면 호스트가 영상을 트는 동안 진다
/// (4코어 재생 부하에서 4스레드 56.8ms · 3스레드 47.2ms). 세션 몫을 화면 수로 나눈다 — 화면마다 다 가져가면 합이 코어를 넘어 파면이 서로를
/// 기다린다(이 PC 의 4K 주 + 보조가 화면마다 16스레드일 때 인코드 +80%, 2026-12-20).
pub(crate) fn screen_codec_threads(cpus: HostCpus, columns: usize, screens: usize) -> usize {
    let smt = cpus.logical > cpus.physical;
    let (cap, session) = match (columns <= 1, smt) {
        (true, true) => (SCREEN_CODEC_THREADS_MAX, cpus.physical),
        (false, true) => (SCREEN_CODEC_COLUMN_THREADS_MAX, cpus.logical * 2 / 3),
        (true, false) => (SCREEN_CODEC_THREADS_MAX, cpus.physical.saturating_sub(1)),
        (false, false) => (SCREEN_CODEC_COLUMN_THREADS_MAX, cpus.physical.saturating_sub(1)),
    };
    (session.clamp(1, cap) / screens.max(1)).max(1)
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
    /// 낼 수 있는 장의 끝 — 뷰어가 청한 `upTo` 에 `window_extra` 를 더한 값이다.
    up_to: u32,
    /// [화면] 단계의 요청 창 보정(`--window-extra`) — 이 자식 혼자 더하고 뺀다. 뷰어가 더하게 하면 단계를 뷰어 · 호스트가 따로 정해
    /// 어긋날 때(단계를 바꾸는 사이 도우미가 다시 띄움 · 안전망) 화질 제어가 왕복을 틀리게 읽어 눈금이 거친 쪽에 묶였다.
    window_extra: u32,
    reset: bool,
    input: ScreenPullInput,
}

impl ScreenPullState {
    fn new(window_extra: u32) -> Self {
        Self { sent: 0, drawn: 0, drawn_at: None, in_viewer: Duration::ZERO, up_to: SCREEN_FRAMES_WITHOUT_REQUEST, window_extra, reset: false, input: ScreenPullInput::Open }
    }

    /// 뷰어가 왕복으로 정한 창 — 화질 눈금 제어는 이것으로 왕복의 범위를 읽는다(`lag_floor_bounds`).
    fn viewer_window(&self) -> u32 {
        self.up_to.saturating_sub(self.drawn).saturating_sub(self.window_extra)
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
                self.up_to = self.up_to.max(up_to.saturating_add(self.window_extra).min(self.sent.saturating_add(SCREEN_FRAMES_IN_FLIGHT_MAX)));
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

/// 인코더에 마지막으로 넘긴 그림 뒤로 받은 그림들에서 바뀌었을 수 있는 8x8 블록 — 원본이 그림마다 주는 "직전 그림 대비" 지도를 OR 로 모은다
/// (넘기지 않고 덮어쓴 그림의 변화도 빠지지 않게). 지도 모양은 블록 줄마다 ceil(블록 열 / 32) 개의 u32, 블록 열 bx = 단어 bx / 32 의 비트 bx % 32.
/// 받은 그림마다 넘기기 전에 더하고, 인코더 그림이 가장 최근에 받은 그림으로 바뀌는 순간(화면 전체 · 첫 띠)에 비운다 — 둘째 띠부터와
/// `encode_last_picture_as_reset` 은 비우지 않는다.
#[derive(Debug, Default)]
pub(crate) struct ScreenChangesSinceHanded {
    /// None = 모름(아직 아무것도 넘기지 않았거나 지도를 모르는 그림을 받았다). 빈 Vec = 넘긴 뒤로 바뀐 블록이 없다(길이를 아직 모른다).
    words: Option<Vec<u32>>,
}

impl ScreenChangesSinceHanded {
    /// 그림을 하나 받았다 — `changed` = 직전에 받은 그림 대비 바뀌었을 수 있는 블록, None 이면 모른다.
    pub(crate) fn note(&mut self, changed: Option<&[u32]>) {
        self.words = match (self.words.take(), changed) {
            (Some(mut words), Some(changed)) if words.is_empty() || words.len() == changed.len() => {
                words.resize(changed.len(), 0);
                words.iter_mut().zip(changed).for_each(|(word, changed)| *word |= changed);
                Some(words)
            }
            _ => None,
        };
    }

    /// 가장 최근에 받은 그림을 인코더에 넘겼다.
    fn handed(&mut self) {
        let mut words = self.words.take().unwrap_or_default();
        words.clear();
        self.words = Some(words);
    }

    /// 넘긴 뒤로 받은 그림이 rgb 로 한 블록도 바뀌지 않았다고 안다.
    fn nothing_changed(&self) -> bool {
        self.words.as_ref().is_some_and(|words| words.iter().all(|&word| word == 0))
    }

    /// 넘긴 뒤로 바뀌었을 수 있는 블록 — `ScreenEncoder::encode_bgra_changed` 의 지도 모양이다. 모르거나 받은 그림이 없으면 None.
    fn changed_blocks(&self) -> Option<&[u32]> {
        self.words.as_deref().filter(|words| !words.is_empty())
    }
}

/// 원본에서 받은 가장 새 그림 `bgra`(화면 전체)의 위쪽 `rows` 줄을 인코더에 넘긴다. 마지막으로 넘긴 그림 뒤로 바뀐 블록을 원본이 알려
/// 주었으면(GPU 변화 지도) — 하나도 없으면 인코더를 부르지 않고 "바뀌지 않음"으로 친다. 인코더도 바뀐 블록이 없는 장은 그림 · 표 · 장 번호를
/// 그대로 두고 `Unchanged` 를 돌려줄 뿐이라 뒤의 비트열 · 루프의 일(통계 · 화질 제어 · 몫)이 같다. 있으면 그 지도를 인코더에 넘겨 지도 밖
/// 블록 줄을 옮기지도 견주지도 않게 한다(비트열은 같다 — `encode_bgra_changed`). 초기화 장 · 첫 화면 띠는 늘 지도 없이 부른다.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_latest_picture(
    encoder: &mut ScreenEncoder,
    rate: &mut ScreenRateControl,
    out: &mut Vec<u8>,
    quality: u8,
    now: Instant,
    bgra: &[u8],
    (width, height): (u32, u32),
    rows: u32,
    reset: bool,
    changes: &mut ScreenChangesSinceHanded,
) -> Result<(EncodedScreenFrame, u8), i32> {
    let unchanged = !reset && rows == height && changes.nothing_changed();
    let encoded = encode_screen_frame_within_limit(encoder, rate, out, quality, now, |encoder, out| {
        if unchanged {
            out.clear();
            return Ok(EncodedScreenFrame::Unchanged);
        }
        if reset {
            encoder.request_reset();
        }
        match changes.changed_blocks().filter(|_| !reset && rows == height) {
            Some(changed) => encoder.encode_bgra_changed(bgra, changed, out),
            None => encoder.encode_bgra_rows(top_rows(bgra, width, rows), rows, out),
        }
    });
    changes.handed();
    encoded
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

/// BGRA 원본을 stc 로 부호화해 FLV 로 낸다. `requests` 는 감독 루프가 쓰는 stdin 이다. 돌려주는 값이 종료 코드다.
pub(crate) fn run_screen_codec_capture(source: &mut dyn CaptureBgraSource, request: &NativeCaptureArgs, requests: impl Read + Send + 'static, output: impl Write) -> i32 {
    #[cfg(feature = "remote-fault-injection")]
    let mut faults = crate::capture_fault_injection::ScreenCaptureFaults::new(crate::capture_fault_injection::capture_fault_from_env());
    #[cfg(feature = "remote-fault-injection")]
    if faults.open_fails() {
        agent_log!("capture: fault injection fails the screen codec open");
        return CAPTURE_EXIT_ENCODER_OPEN_FAILED;
    }
    let sized_columns = screen_codec_columns(request.width, request.height);
    let mut columns = request.columns.unwrap_or(sized_columns);
    // 도우미는 세션의 화면 수를 알아 `--threads` 를 싣는다. 없으면(측정 도구 · 옛 시험) 이 화면 혼자로 본다
    let threads = request.threads.unwrap_or_else(|| screen_codec_threads(HostCpus::of_this_host(), columns, 1));
    // 크기로 고른 수면 `ScreenEncoder::new` 와 같은 인코더다. 단계가 늘린 기둥이 그 폭에 안 들어가면(채운 폭 < 128) 크기로 고른 수로 연다 —
    // 화면을 잃느니 기둥 하나로 보낸다
    let profile = request.codec_profile;
    let opened = match ScreenEncoder::new_with_profile(request.width, request.height, threads, columns, profile) {
        Err(problem) if columns != sized_columns => {
            agent_log!("capture: {problem}; opening the screen codec with {sized_columns} columns instead");
            columns = sized_columns;
            ScreenEncoder::new_with_profile(request.width, request.height, threads, columns, profile)
        }
        opened => opened,
    };
    agent_log!("capture: screen codec {}x{}, at most {} fps, {columns} columns, {threads} threads, {profile:?} profile", request.width, request.height, request.fps);
    let mut encoder = match opened {
        Ok(encoder) => encoder,
        Err(problem) => {
            agent_log!("capture: {problem}");
            return CAPTURE_EXIT_ENCODER_OPEN_FAILED;
        }
    };
    let mut head = gpv_remote_core::flv::flv_file_header();
    head.extend(gpv_remote_core::flv::flv_screen_config_tag(&encoder.stream_header()));
    let mut writer = ScreenFlvWriter { output, head: Some(head) };

    let shared = Arc::new(ScreenPullShared { state: Mutex::new(ScreenPullState::new(request.window_extra)), changed: Condvar::new() });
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
    let mut rate = ScreenRateControl::new(started, profile);
    let mut stats = CaptureLoopStats::new(started);
    let mut frame_log = CaptureFrameLog::from_env(request, started, Some(threads));
    // 몫이 없을 때 잡힌 그림 — 몫이 오면 그때까지 새 그림이 없으면 이것을 낸다.
    let mut held = Vec::new();
    let mut has_held = false;
    let mut out = Vec::new();
    let (width, height) = (request.width, request.height);
    // 실행의 첫 장을 아직 안 냈다 — 그 장만 띠로 나눈다. 뷰어의 [새로 고침] · 디코드 실패로 온 초기화는 나누지 않는다(보던 그림이 검어진다).
    let mut first_screen = true;
    let mut strips: Option<FirstScreenStrips> = None;
    let mut changes = ScreenChangesSinceHanded::default();
    loop {
        let (reset, has_quota, drawn, drawn_at, in_viewer, viewer_window, request_window) = {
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
                // 띠는 장 간격을 기다리지 않고 잇달아 낸다 — 몫은 지킨다(요청 없이 낼 수 있는 장 = 띠 수)
                let wake_at = if has_quota && strips.is_some() {
                    started
                } else if has_quota {
                    next_capture
                } else {
                    last_grab.map_or(started, |at| at + SCREEN_STALLED_GRAB_INTERVAL)
                };
                let now = Instant::now();
                if state.reset || now >= wake_at {
                    break (std::mem::take(&mut state.reset), has_quota, state.drawn, state.drawn_at, state.in_viewer, state.viewer_window(), state.up_to.saturating_sub(state.drawn));
                }
                state = shared.changed.wait_timeout(state, wake_at - now).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        let now = Instant::now();
        rate.on_drawn(drawn, viewer_window, in_viewer, drawn_at.unwrap_or(now));
        rate.on_idle_tick(now);
        if let Some(line) = stats.report_if_due(now) {
            agent_log!("capture: {line}, quality {}", rate.quality());
        }
        if reset {
            first_screen = false;
            source.read_whole_next();
            // 띠를 내던 중의 초기화는 나누기를 그만두고 화면 전체로 낸다. 부호기의 그림은 아래가 빈 채라 그것을 다시 내면 안 된다 —
            // 새 그림이 없으면 띠의 그림(그보다 새로 잡아 든 것이 있으면 그것)으로 낸다.
            if let Some(strip) = strips.take() {
                if !has_held {
                    held = strip.picture;
                    has_held = true;
                }
            }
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
        let split = first_screen && !reset;
        let mut is_strip = strips.is_some();
        let encoded = if let Some(strip) = strips.as_mut().filter(|_| has_quota) {
            // 띠 사이에도 원본을 비운다 — 원본마다 꺼내지 않는 동안의 계약이 달라(PipeWire 파이프가 차는 등) 보통 흐름과 똑같이 꺼내 두고,
            // 새 그림은 들고만 있다가 마지막 띠 뒤에 낸다.
            match source.next_frame_noting_changes(grab_started, &mut changes) {
                Err(code) => return code,
                Ok(Some(bgra)) => {
                    held.clear();
                    held.extend_from_slice(bgra);
                    has_held = true;
                }
                Ok(None) => {}
            }
            let rows = strip.rows[strip.next];
            strip.next += 1;
            let encode_started = Instant::now();
            let encoded = encode_screen_frame_within_limit(&mut encoder, &mut rate, &mut out, quality, now, |encoder, out| encoder.encode_bgra_rows(top_rows(&strip.picture, width, rows), rows, out));
            Some((encoded, Duration::ZERO, encode_started.elapsed()))
        } else {
            match source.next_frame_noting_changes(wait_until, &mut changes) {
                Err(code) => return code,
                Ok(Some(bgra)) if may_send => {
                    has_held = false;
                    let capture_took = grab_started.elapsed();
                    let encode_started = Instant::now();
                    let rows = first_strip_or_whole(bgra, height, split, &mut strips);
                    let encoded = encode_latest_picture(&mut encoder, &mut rate, &mut out, quality, now, bgra, (width, height), rows, reset, &mut changes);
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
                        let rows = first_strip_or_whole(&held, height, split, &mut strips);
                        encode_latest_picture(&mut encoder, &mut rate, &mut out, quality, now, &held, (width, height), rows, reset, &mut changes)
                    } else {
                        encode_screen_frame_within_limit(&mut encoder, &mut rate, &mut out, quality, now, |encoder, out| Ok(encoder.encode_last_picture_as_reset(out)))
                    };
                    Some((encoded, Duration::ZERO, encode_started.elapsed()))
                }
                Ok(None) => None,
            }
        };
        if encoded.is_some() {
            first_screen = false;
            is_strip |= strips.is_some();
        }
        if strips.as_ref().is_some_and(|strip| strip.next == strip.rows.len()) {
            strips = None;
        }
        let frame = match encoded {
            Some((Err(code), _, _)) => return code,
            Some((Ok((EncodedScreenFrame::Unchanged, _)), _, _)) | None => {
                if may_send {
                    stats.on_unchanged();
                }
                None
            }
            Some((Ok((kind, quality)), capture_took, encode_took)) => {
                stats.on_frame(capture_took, encode_took, out.len());
                // 띠는 첫 장의 그림을 나눠 내는 동안 원본이 더 바뀌었을 수 있다 — 바뀐 때를 싣지 않는다
                let changed = if is_strip { None } else { source.shown_picture_changed_at() };
                frame_log.on_frame(ts_ms, capture_took, encode_took, out.len(), Some(quality), kind == EncodedScreenFrame::Reset, changed, Some(request_window));
                Some((kind == EncodedScreenFrame::Reset, quality))
            }
        };
        // 모양은 장이 없어도 낸다 — 화면이 멈춘 채 커서만 바뀌면 H.264 경로는 같은 그림의 장을 하나 더 내 그 앞에 모양을 실었다
        let cursor = source.take_cursor_shape();
        #[cfg(feature = "remote-fault-injection")]
        let after_frame = frame.and_then(|_| faults.on_frame(&mut out));
        if let Err(code) = writer.write(cursor.as_ref(), frame.map(|(reset, _)| (reset, out.as_slice())), ts_ms) {
            return code;
        }
        #[cfg(feature = "remote-fault-injection")]
        if let Some(after) = after_frame {
            return crate::capture_fault_injection::finish_after_screen_frame(after);
        }
        if let Some((is_reset, quality)) = frame {
            shared.state.lock().unwrap_or_else(|e| e.into_inner()).sent += 1;
            // 띠도 초기화 장처럼 화면 전체를 나르는 장이다 — 눈금 판단에서 뺀다. 첫 띠가 그려졌다는 소식이 뒤 띠를 내기 전에 닿을 수 있어
            // "초기화 장 뒤에 줄 선 장"이라는 규칙만으로는 다 걸리지 않는다
            rate.on_frame_sent(quality, is_reset || is_strip, Instant::now());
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
        NativeCaptureArgs { source: NativeCaptureSource::TestPattern, encoder: NativeCaptureEncoder::ScreenCodec, width, height, fps: 60, max_kbps: 8_000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen }
    }

    /// 가장 나쁜 그림(4K 무작위 잡음)도 가장 거친 눈금에서는 장 상한 안이다 — 넘으면 자식이 `ENCODE_FAILED` 로 끝나고, 같은 화면이면
    /// 다시 띄워도 또 넘쳐 세션이 `captureFailed` 로 끝난다(H.264 안전망 없이는 그 화면을 보낼 길이 없다).
    #[test]
    fn a_4k_noise_picture_fits_the_frame_limit_at_the_coarsest_quality() {
        let (width, height) = (3840u32, 2160u32);
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let noise: Vec<u8> = (0..width * height)
            .flat_map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let [b, g, r, ..] = state.to_le_bytes();
                [b, g, r, 0xff]
            })
            .collect();
        let mut encoder = ScreenEncoder::new(width, height, 8).unwrap();
        encoder.set_quality(SCREEN_QUALITY_COARSEST);
        let mut out = Vec::new();
        assert_eq!(encoder.encode_bgra_rows(&noise, height, &mut out).unwrap(), EncodedScreenFrame::Reset);
        println!("4K noise at quality {SCREEN_QUALITY_COARSEST}: {} bytes (limit {VIDEO_FRAME_MAX_BYTES})", out.len());
        assert!(out.len() <= VIDEO_FRAME_MAX_BYTES, "4K noise at quality {SCREEN_QUALITY_COARSEST} is {} bytes, over the {VIDEO_FRAME_MAX_BYTES} byte limit", out.len());
    }

    /// [화면] 단계의 기둥 수(`--columns`)로 연다 — 스트림 머리 9번째 바이트가 기둥 수다. 단계가 늘린 기둥이 그 폭에 안 들어가면 크기로 고른
    /// 수로 열어 화면은 이어진다.
    #[test]
    fn the_columns_argument_opens_that_many_columns_or_falls_back_to_the_sized_count() {
        let header_columns = |width: u32, height: u32, columns: Option<usize>| {
            let (to_child, incoming) = mpsc::channel::<Vec<u8>>();
            let output = SharedOutput::default();
            let mut source = RecordingPattern::new(width as usize, height as usize);
            let request = NativeCaptureArgs { threads: Some(2), columns, ..request(width, height) };
            let looped = {
                let output = output.clone();
                std::thread::spawn(move || run_screen_codec_capture(&mut source, &request, ChannelReader { incoming, pending: Vec::new() }, output))
            };
            let items = wait_for_frames(&output, 1);
            drop(to_child);
            assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_OK);
            match items.first() {
                Some(FlvVideoItem::ScreenConfig(header)) => header[8],
                other => panic!("the run did not start with its stream header: {other:?}"),
            }
        };
        assert_eq!(header_columns(320, 240, None), 1);
        assert_eq!(header_columns(320, 240, Some(2)), 2);
        // 채운 폭 104 는 기둥 둘(64 이상씩)에 모자란다
        assert_eq!(header_columns(100, 60, Some(2)), 1);
    }

    #[test]
    fn the_pull_loop_stops_after_the_free_frames_follows_requests_resets_and_ends_at_eof() {
        // 홀수 크기 — stc 는 4:2:0 이 아니다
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
        // 요청 없이 몇 장 — 그 뒤로는 멈춘다. 이 화면은 띠로 나누기엔 낮아 장마다 새 그림이다
        let free = SCREEN_FRAMES_WITHOUT_REQUEST as usize;
        assert_eq!(first_screen_strip_rows(height as u32), [height as u32]);
        let items = wait_for_frames(&output, free);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(frames(&super::tests::items(&output)).len(), free, "frames went out without a request");
        let FlvVideoItem::ScreenConfig(stream_header) = &items[0] else { panic!("the first tag is not the stream header: {items:?}") };
        assert!(matches!(items[1], FlvVideoItem::CursorShape(_)), "the cursor shape goes before the first frame: {items:?}");
        let mut decoder = ScreenDecoder::new(stream_header).unwrap();
        assert_eq!((decoder.size().width, decoder.size().height), (width as u32, height as u32));

        // 요청하면 이어진다 — 그린 장 + 창 두 장
        to_child.send(screen_pull_request_message(free as u32, free as u32 + 2, 0).to_vec()).unwrap();
        wait_for_frames(&output, free + 2);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(frames(&super::tests::items(&output)).len(), free + 2);
        // 이 자식이 낸 것보다 큰 숫자는 잘린다: 낸 장 + 8 장까지
        let clamped = free + 2 + SCREEN_FRAMES_IN_FLIGHT_MAX as usize;
        to_child.send(screen_pull_request_message(1_000, 1_000_000, 0).to_vec()).unwrap();
        wait_for_frames(&output, clamped);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(frames(&super::tests::items(&output)).len(), clamped);
        // 초기화는 몫과 상관없이 한 장
        to_child.send(screen_pull_reset_message().to_vec()).unwrap();
        wait_for_frames(&output, clamped + 1);
        drop(to_child);
        let (code, source) = looped.join().unwrap();
        assert_eq!(code, CAPTURE_EXIT_OK);

        let frames = frames(&super::tests::items(&output));
        assert_eq!(frames.len(), clamped + 1);
        assert!(frames[0].0 && frames[1..clamped].iter().all(|frame| !frame.0) && frames[clamped].0, "only the first and the requested frames are resets");
        let mut shown = Vec::new();
        for (keyframe, data) in &frames {
            decoder.decode(data).unwrap_or_else(|problem| panic!("keyframe={keyframe}: {problem}"));
            let (index, error) = nearest_picture(&decoder.picture(), width, width, height);
            // 이웃한 그림과는 G 만으로도 37² / 3 = 456 이 벌어진다 — 이보다 훨씬 가까워야 그 그림을 제대로 푼 것이다
            assert!(error < 100.0, "picture {index}: {error}");
            shown.push(index);
        }
        // 장마다 그때의 최신 그림이다 — 앞으로만 간다. 기다리는 동안 본 그림(들고 있던 것)은 다음 장에 합쳐졌다
        assert!(shown.windows(2).all(|pair| pair[0] < pair[1]), "{shown:?}");
        assert!(source.index >= shown[clamped], "{shown:?}");
    }

    /// [화면] 단계의 요청 창 보정은 자식 혼자 더한다 — 청한 창보다 그만큼 더 내고(낸 장 + 8 상한은 그대로), 화질 제어에는 뷰어가 청한 창을 그대로 준다.
    #[test]
    fn the_window_extra_widens_what_this_child_sends_but_not_the_window_the_rate_control_reads() {
        let at = Instant::now();
        let mut state = ScreenPullState::new(1);
        state.sent = 5;
        state.apply(screen_pull_request_message(3, 5, 0), at).unwrap();
        assert_eq!((state.up_to, state.viewer_window()), (6, 2));
        state.apply(screen_pull_request_message(5, 10, 0), at).unwrap();
        assert_eq!((state.up_to, state.viewer_window()), (11, 5));
        state.apply(screen_pull_request_message(5, 1_000, 0), at).unwrap();
        assert_eq!(state.up_to, 5 + SCREEN_FRAMES_IN_FLIGHT_MAX);
        // 보정 없는 자식은 청한 그대로다
        let mut plain = ScreenPullState::new(0);
        plain.sent = 5;
        plain.apply(screen_pull_request_message(3, 5, 0), at).unwrap();
        assert_eq!((plain.up_to, plain.viewer_window()), (5, 2));

        // 실제 당김 루프도 그 몫만큼 낸다
        let (to_child, incoming) = mpsc::channel();
        let output = SharedOutput::default();
        let mut source = RecordingPattern::new(37, 21);
        let looped = {
            let output = output.clone();
            std::thread::spawn(move || run_screen_codec_capture(&mut source, &NativeCaptureArgs { window_extra: 1, ..request(37, 21) }, ChannelReader { incoming, pending: Vec::new() }, output))
        };
        let free = SCREEN_FRAMES_WITHOUT_REQUEST as usize;
        wait_for_frames(&output, free);
        to_child.send(screen_pull_request_message(free as u32, free as u32 + 2, 0).to_vec()).unwrap();
        wait_for_frames(&output, free + 3);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(frames(&super::tests::items(&output)).len(), free + 3);
        drop(to_child);
        assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_OK);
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
        // 요청 없이 내는 장을 다 쓰면 몫이 없다
        let free = SCREEN_FRAMES_WITHOUT_REQUEST;
        for index in 1..=free {
            *change.lock().unwrap_or_else(|e| e.into_inner()) = Some(index as u8);
            wait_for_frames(&output, index as usize);
        }
        // 몫이 없는 동안 바뀐 화면 — 100ms 마다 들여다볼 때 잡혀 들고 있다
        *change.lock().unwrap_or_else(|e| e.into_inner()) = Some(free as u8 + 1);
        let give_up_at = Instant::now() + Duration::from_secs(5);
        while change.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            assert!(Instant::now() < give_up_at, "the stalled loop never looked at the source");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        let requested_at = Instant::now();
        to_child.send(screen_pull_request_message(free, free + 1, 0).to_vec()).unwrap();
        wait_for_frames(&output, free as usize + 1);
        let took = requested_at.elapsed();
        drop(to_child);
        assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_OK);
        // 원본을 더 기다리면(SCREEN_GRAB_WAIT) 100ms 를 넘는다
        assert!(took < Duration::from_millis(60), "the held picture went out {took:?} after the request");
    }

    /// 띠 시험용 원본: 호출마다 `pictures` 의 다음 것(그림 번호)을 내고, 다 쓰면 화면이 멈춘 것처럼 `None`. `gate` 가 있으면 두 번째 호출이
    /// 들어섰다고 알리고 신호를 기다린다(띠 사이에서 루프를 세워 둔다).
    struct ScriptedScreen {
        width: usize,
        height: usize,
        pictures: Vec<u8>,
        calls: usize,
        gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
        current: Vec<u8>,
    }

    impl CaptureBgraSource for ScriptedScreen {
        fn next_frame(&mut self, _wait_until: Instant) -> Result<Option<&[u8]>, i32> {
            self.calls += 1;
            if self.calls == 2 {
                if let Some((parked, gate)) = &self.gate {
                    parked.send(()).unwrap();
                    gate.recv().unwrap();
                }
            }
            let Some(index) = self.pictures.get(self.calls - 1) else { return Ok(None) };
            self.current = pattern_picture(self.width, self.height, *index);
            Ok(Some(&self.current))
        }

        fn take_cursor_shape(&mut self) -> Option<FlvCursorShape> {
            None
        }
    }

    /// 바뀐 곳만 읽는 원본 흉내: 그림 1 을 한 번 낸 뒤로는 갱신이 없다. 그사이 화면은 그림 2 가 됐지만 거울은 모른다 — `read_whole_next` 를
    /// 받은 뒤의 첫 호출만 통째로 읽어 그림 2 를 낸다.
    struct MirrorThatMissedAChange {
        whole_next: bool,
        sent_first: bool,
        current: Vec<u8>,
    }

    impl CaptureBgraSource for MirrorThatMissedAChange {
        fn next_frame(&mut self, _wait_until: Instant) -> Result<Option<&[u8]>, i32> {
            if !std::mem::replace(&mut self.sent_first, true) {
                self.current = pattern_picture(64, 64, 1);
            } else if std::mem::take(&mut self.whole_next) {
                self.current = pattern_picture(64, 64, 2);
            } else {
                return Ok(None);
            }
            Ok(Some(&self.current))
        }

        fn read_whole_next(&mut self) {
            self.whole_next = true;
        }
    }

    /// 초기화 요청이 원본에 "다음은 통째로"를 알린다 — 새 갱신 없이 온 초기화가 마지막으로 넣은 그림(틀어진 거울)을 다시 내지 않는다.
    #[test]
    fn a_reset_asks_the_source_to_read_the_whole_screen_again() {
        let (to_child, incoming) = mpsc::channel();
        let output = SharedOutput::default();
        let mut source = MirrorThatMissedAChange { whole_next: false, sent_first: false, current: Vec::new() };
        let looped = {
            let output = output.clone();
            std::thread::spawn(move || run_screen_codec_capture(&mut source, &request(64, 64), ChannelReader { incoming, pending: Vec::new() }, output))
        };
        wait_for_frames(&output, 1);
        to_child.send(screen_pull_reset_message().to_vec()).unwrap();
        wait_for_frames(&output, 2);
        drop(to_child);
        assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_OK);
        let items = items(&output);
        let frames = frames(&items);
        assert!(frames[1].0, "the second frame is the reset");
        let FlvVideoItem::ScreenConfig(stream_header) = &items[0] else { panic!("the first tag is not the stream header: {items:?}") };
        let mut decoder = ScreenDecoder::new(stream_header).unwrap();
        decoder.decode(&frames[1].1).unwrap();
        let (index, error) = nearest_picture(&decoder.picture(), 64, 64, 64);
        assert!(index == 2 && error < 100.0, "the reset showed picture {index} ({error})");
    }

    #[test]
    fn changes_since_handed_add_up_until_the_latest_picture_is_handed_and_unknown_wins() {
        let mut changes = ScreenChangesSinceHanded::default();
        assert!(!changes.nothing_changed(), "nothing handed yet is unknown");
        changes.note(Some(&[0, 0]));
        assert!(!changes.nothing_changed(), "a map after an unknown start stays unknown");
        changes.handed();
        assert!(changes.nothing_changed(), "just handed: nothing since");
        changes.note(Some(&[0, 0]));
        assert!(changes.nothing_changed());
        changes.note(Some(&[0, 4]));
        changes.note(Some(&[1, 0]));
        assert_eq!(changes.words.as_deref(), Some(&[1, 4][..]), "a picture skipped in between still counts");
        changes.note(Some(&[0, 0]));
        assert!(!changes.nothing_changed(), "a block that changed and came back is kept");
        changes.handed();
        changes.note(None);
        assert!(!changes.nothing_changed(), "a picture without a map makes it unknown");
        changes.note(Some(&[0, 0]));
        assert!(!changes.nothing_changed());
        changes.handed();
        changes.note(Some(&[0, 0]));
        changes.note(Some(&[0, 0, 0]));
        assert!(!changes.nothing_changed(), "a map of another size makes it unknown");
    }

    /// 바뀐 블록이 없다고 알면 인코더를 부르지 않는다 — 계약을 어긴 그림(실제로는 다른 그림)을 줘도 "바뀌지 않음"이 나오는 것으로 확인한다.
    /// 초기화 장 · 첫 화면 띠 · 모름은 늘 인코더를 부른다.
    #[test]
    fn a_picture_known_to_be_unchanged_never_reaches_the_encoder_but_resets_strips_and_unknowns_do() {
        let (width, height) = (64u32, 64u32);
        let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
        let mut rate = ScreenRateControl::new(Instant::now(), gpv_screen_codec::ScreenCodecProfile::Screen);
        let mut out = Vec::new();
        let mut changes = ScreenChangesSinceHanded::default();
        let first = pattern_picture(64, 64, 1);
        let other = pattern_picture(64, 64, 2);
        let mut hand = |bgra: &[u8], rows: u32, reset: bool, changes: &mut ScreenChangesSinceHanded, out: &mut Vec<u8>| {
            encode_latest_picture(&mut encoder, &mut rate, out, 0, Instant::now(), bgra, (width, height), rows, reset, changes).unwrap().0
        };
        assert_eq!(hand(&first, height, false, &mut changes, &mut out), EncodedScreenFrame::Reset, "unknown: encoded");
        changes.note(Some(&[0; 8]));
        assert_eq!(hand(&other, height, false, &mut changes, &mut out), EncodedScreenFrame::Unchanged);
        assert!(out.is_empty());
        changes.note(Some(&[0; 8]));
        assert_eq!(hand(&other, height, true, &mut changes, &mut out), EncodedScreenFrame::Reset, "a reset is always encoded");
        changes.note(Some(&[0; 8]));
        assert_eq!(hand(&first, 32, false, &mut changes, &mut out), EncodedScreenFrame::Difference, "a strip is always encoded");
        changes.note(None);
        assert_eq!(hand(&other, height, false, &mut changes, &mut out), EncodedScreenFrame::Difference, "unknown: encoded");
    }

    /// 바뀐 블록이 있다고 알면 그 지도가 인코더에 간다 — 실제 변화(블록 줄 5)를 빠뜨린 지도(블록 줄 0 만)를 주면 디버그 빌드의 인코더가 잡는다.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "changed outside the changed-block map")]
    fn a_known_map_reaches_the_encoder() {
        let (width, height) = (64u32, 64u32);
        let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
        let mut rate = ScreenRateControl::new(Instant::now(), gpv_screen_codec::ScreenCodecProfile::Screen);
        let mut out = Vec::new();
        let mut changes = ScreenChangesSinceHanded::default();
        let mut picture = pattern_picture(64, 64, 1);
        encode_latest_picture(&mut encoder, &mut rate, &mut out, 0, Instant::now(), &picture, (width, height), height, false, &mut changes).unwrap();
        picture[(44 * 64 + 10) * 4] ^= 0x40;
        changes.note(Some(&[1, 0, 0, 0, 0, 0, 0, 0]));
        let _ = encode_latest_picture(&mut encoder, &mut rate, &mut out, 0, Instant::now(), &picture, (width, height), height, false, &mut changes);
    }

    /// 대본대로 그림을 내는 원본. `maps` 면 그림마다 직전 그림 대비 지도를 준다 — 대본이 "바뀜"이면 전부 1(같은 그림이어도 — 바뀌었다
    /// 되돌아온 블록), 아니면 0.
    struct NotingScreen {
        script: Vec<(u8, bool)>,
        calls: usize,
        maps: bool,
        current: Vec<u8>,
    }

    impl CaptureBgraSource for NotingScreen {
        fn next_frame(&mut self, _wait_until: Instant) -> Result<Option<&[u8]>, i32> {
            let Some(&(index, _)) = self.script.get(self.calls) else { return Ok(None) };
            self.calls += 1;
            self.current = pattern_picture(64, 64, index);
            Ok(Some(&self.current))
        }

        fn next_frame_noting_changes(&mut self, wait_until: Instant, changes: &mut ScreenChangesSinceHanded) -> Result<Option<&[u8]>, i32> {
            if !self.maps {
                let frame = self.next_frame(wait_until)?;
                if frame.is_some() {
                    changes.note(None);
                }
                return Ok(frame);
            }
            let Some(&(_, changed)) = self.script.get(self.calls) else { return Ok(None) };
            // 64x64 = 블록 8x8, 블록 줄마다 단어 하나
            changes.note(Some(&[if changed { 0xFF } else { 0 }; 8]));
            self.next_frame(wait_until)
        }
    }

    /// 문 G1 의 루프 쪽: 지도를 주는 원본(바뀐 것 없는 장은 인코더를 건너뛰고, 바뀐 장은 지도를 인코더에 넘김)과 지도를 모르는 원본(늘 전부
    /// 견줌)이 같은 장 열을 낸다.
    /// 바뀐 장이 요청 없이 낼 수 있는 장 수 안이라 몫 · 시각에 흔들리지 않는다.
    #[test]
    fn skipping_the_encoder_for_unchanged_pictures_sends_the_same_frames() {
        let script = vec![(1, true), (1, false), (1, false), (2, true), (2, false), (2, true), (3, true), (3, false), (1, true), (1, false)];
        let run = |maps: bool| {
            let (to_child, incoming) = mpsc::channel::<Vec<u8>>();
            let output = SharedOutput::default();
            let mut source = NotingScreen { script: script.clone(), calls: 0, maps, current: Vec::new() };
            let looped = {
                let output = output.clone();
                std::thread::spawn(move || {
                    let code = run_screen_codec_capture(&mut source, &request(64, 64), ChannelReader { incoming, pending: Vec::new() }, output);
                    (code, source.calls)
                })
            };
            wait_for_frames(&output, 4);
            std::thread::sleep(Duration::from_millis(300));
            drop(to_child);
            let (code, calls) = looped.join().unwrap();
            assert_eq!(code, CAPTURE_EXIT_OK);
            assert_eq!(calls, script.len(), "maps={maps}: the whole script was read");
            frames(&items(&output))
        };
        let with_maps = run(true);
        assert_eq!(with_maps.len(), 4, "pictures 1, 2, 3, 1");
        assert_eq!(with_maps, run(false));
    }

    fn decode_all(decoder: &mut ScreenDecoder, frames: &[(bool, Vec<u8>)]) {
        for (keyframe, data) in frames {
            decoder.decode(data).unwrap_or_else(|problem| panic!("keyframe={keyframe}: {problem}"));
        }
    }

    #[test]
    fn first_screen_strips_are_even_multiples_of_64_and_small_screens_are_not_split() {
        assert_eq!(first_screen_strip_rows(1080), [256, 512, 832, 1080]);
        assert_eq!(first_screen_strip_rows(2160), [512, 1088, 1600, 2160]);
        assert_eq!(first_screen_strip_rows(720), [192, 384, 512, 720]);
        assert_eq!(first_screen_strip_rows(200), [64, 128, 200]);
        assert_eq!(first_screen_strip_rows(512), [128, 256, 384, 512]);
        assert_eq!(first_screen_strip_rows(100), [100]);
        assert_eq!(first_screen_strip_rows(1), [1]);
        assert_eq!(first_screen_strip_rows(1080).len(), SCREEN_FIRST_SCREEN_STRIPS as usize);
        assert!(SCREEN_FRAMES_WITHOUT_REQUEST >= SCREEN_FIRST_SCREEN_STRIPS, "the strips would wait a round trip");
    }

    #[test]
    fn the_first_screen_goes_out_in_strips_of_one_picture_even_when_the_screen_stops_and_keeps_the_quota() {
        let (width, height) = (64usize, 512usize);
        let (to_child, incoming) = mpsc::channel();
        let output = SharedOutput::default();
        // 그림 1 을 잡은 뒤 띠 사이에 그림 2 로 바뀌고, 그 뒤로 화면이 멈춘다
        let mut source = ScriptedScreen { width, height, pictures: vec![1, 2], calls: 0, gate: None, current: Vec::new() };
        let looped = {
            let output = output.clone();
            std::thread::spawn(move || run_screen_codec_capture(&mut source, &request(width as u32, height as u32), ChannelReader { incoming, pending: Vec::new() }, output))
        };
        let strips = first_screen_strip_rows(height as u32).len();
        assert_eq!(strips, SCREEN_FIRST_SCREEN_STRIPS as usize);
        let items = wait_for_frames(&output, strips);
        // 몫(요청 없이 낼 수 있는 장)을 다 썼다 — 들고 있는 그림 2 는 요청이 올 때까지 나가지 않는다
        std::thread::sleep(Duration::from_millis(300));
        let first = frames(&super::tests::items(&output));
        assert_eq!(first.len(), strips, "frames went out past the quota");
        assert!(first[0].0 && first[1..].iter().all(|frame| !frame.0), "only the first strip is a reset");
        let FlvVideoItem::ScreenConfig(stream_header) = &items[0] else { panic!("the first tag is not the stream header: {items:?}") };
        let mut decoder = ScreenDecoder::new(stream_header).unwrap();
        decoder.decode(&first[0].1).unwrap();
        // 첫 띠 아래는 아직 검정이다
        let rows = first_screen_strip_rows(height as u32);
        assert!(decoder.picture()[rows[0] as usize * width..].iter().all(|&pixel| pixel == 0), "the first strip filled more than its rows");
        decode_all(&mut decoder, &first[1..]);
        // 띠는 모두 그림 1 로 채웠다 — 사이에 바뀐 그림 2 가 섞이지 않았다
        assert_eq!(nearest_picture(&decoder.picture(), width, width, height).0, 1);
        let (_, error) = nearest_picture(&decoder.picture(), width, width, height);
        assert!(error < 100.0, "{error}");

        to_child.send(screen_pull_request_message(strips as u32, strips as u32 + 2, 0).to_vec()).unwrap();
        wait_for_frames(&output, strips + 1);
        std::thread::sleep(Duration::from_millis(300));
        drop(to_child);
        assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_OK);
        let all = frames(&super::tests::items(&output));
        // 멈춘 화면에서는 들고 있던 그림 2 한 장만 더 나간다
        assert_eq!(all.len(), strips + 1);
        assert!(!all[strips].0);
        decode_all(&mut decoder, &all[strips..]);
        assert_eq!(nearest_picture(&decoder.picture(), width, width, height).0, 2);
    }

    #[test]
    fn a_reset_in_the_middle_of_the_strips_stops_splitting_and_sends_the_whole_screen() {
        let (width, height) = (64usize, 512usize);
        let (to_child, incoming) = mpsc::channel();
        let (open_gate, gate) = mpsc::channel();
        let (parked, is_parked) = mpsc::channel();
        let output = SharedOutput::default();
        let mut source = ScriptedScreen { width, height, pictures: vec![1], calls: 0, gate: Some((parked, gate)), current: Vec::new() };
        let looped = {
            let output = output.clone();
            std::thread::spawn(move || run_screen_codec_capture(&mut source, &request(width as u32, height as u32), ChannelReader { incoming, pending: Vec::new() }, output))
        };
        // 첫 띠가 나가고 루프는 두 번째 띠의 원본 꺼내기에 서 있다. 그 사이 초기화가 닿는다 — 이미 꺼내기 시작한 그 띠는 나간다
        is_parked.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(frames(&items(&output)).len(), 1);
        to_child.send(screen_pull_reset_message().to_vec()).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        open_gate.send(()).unwrap();
        wait_for_frames(&output, 3);
        std::thread::sleep(Duration::from_millis(300));
        drop(to_child);
        assert_eq!(looped.join().unwrap(), CAPTURE_EXIT_OK);
        let items = items(&output);
        let frames = frames(&items);
        assert_eq!(frames.iter().map(|frame| frame.0).collect::<Vec<_>>(), [true, false, true], "the strips did not stop at the reset");
        let FlvVideoItem::ScreenConfig(stream_header) = &items[0] else { panic!("the first tag is not the stream header: {items:?}") };
        // 초기화 장 혼자 화면 전체다 — 아래가 빈 부호기 그림이 아니라 첫 화면의 그림이다
        let mut decoder = ScreenDecoder::new(stream_header).unwrap();
        decoder.decode(&frames[2].1).unwrap();
        let (index, error) = nearest_picture(&decoder.picture(), width, width, height);
        assert!(index == 1 && error < 100.0, "picture {index}: {error}");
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
        let mut state = ScreenPullState::new(0);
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

    /// 혼자 도는 화면은 어느 PC 에서도 옛 식(논리의 절반 · 기둥 여럿이면 2/3)보다 적게 쓰지 않고, SMT 가 없는 PC 에서는 물리 코어 하나를 남기며,
    /// 화면이 여럿이면 합이 세션 몫을 넘지 않는다(몫의 바닥 1 때문에 화면 수 − 1 까지).
    #[test]
    fn thread_policy_never_takes_fewer_than_before_alone_and_never_more_than_the_cores() {
        let old = |logical: usize, columns: usize| if columns <= 1 { (logical / 2).clamp(1, SCREEN_CODEC_THREADS_MAX) } else { (logical * 2 / 3).clamp(1, SCREEN_CODEC_COLUMN_THREADS_MAX) };
        let mut checked = 0;
        for physical in 1..=64 {
            for logical in [physical, physical * 2] {
                let cpus = HostCpus { logical, physical };
                for columns in 1..=4 {
                    let alone = screen_codec_threads(cpus, columns, 1);
                    assert!(alone >= old(logical, columns), "{cpus:?} {columns} columns: {alone} < {}", old(logical, columns));
                    assert!(alone <= logical, "{cpus:?} {columns} columns: {alone}");
                    if logical == physical {
                        assert!(alone <= physical.saturating_sub(1).max(1), "{cpus:?} {columns} columns: {alone} leaves no core to the user");
                    }
                    for screens in 2..=4 {
                        let each = screen_codec_threads(cpus, columns, screens);
                        assert!(each >= 1 && each * screens <= alone + screens - 1, "{cpus:?} {columns} columns × {screens} screens: {each} each of {alone}");
                    }
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 64 * 2 * 4);
        // 0 화면(부르는 쪽 실수)도 혼자로 본다
        assert_eq!(screen_codec_threads(HostCpus { logical: 8, physical: 8 }, 1, 0), 7);
    }

    #[test]
    fn thread_policy_table() {
        let cpus = |logical, physical| HostCpus { logical, physical };
        // (PC, 기둥 하나 화면 1 · 2 · 3, 기둥 여럿 화면 1 · 2 · 3)
        let table = [
            (cpus(8, 4), [4, 2, 1], [5, 2, 1]),
            (cpus(4, 4), [3, 1, 1], [3, 1, 1]),
            (cpus(16, 8), [8, 4, 2], [10, 5, 3]),
            (cpus(8, 8), [7, 3, 2], [7, 3, 2]),
            (cpus(12, 10), [8, 4, 2], [8, 4, 2]),
            (cpus(24, 24), [8, 4, 2], [16, 8, 5]),
            (cpus(4, 2), [2, 1, 1], [2, 1, 1]),
            (cpus(2, 2), [1, 1, 1], [1, 1, 1]),
            (cpus(1, 1), [1, 1, 1], [1, 1, 1]),
        ];
        for (host, one_column, columns) in table {
            assert_eq!([1, 2, 3].map(|screens| screen_codec_threads(host, 1, screens)), one_column, "{host:?} one column");
            assert_eq!([1, 2, 3].map(|screens| screen_codec_threads(host, 4, screens)), columns, "{host:?} columns");
        }
    }
}
