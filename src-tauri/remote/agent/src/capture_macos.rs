//! macOS 화면의 캡쳐 원본 — `--capture --source macos:<디스플레이 번호>` 가 쓴다. 픽셀 크기(Retina 는 포인트의 두 배)의 그림을 받아 내보낼
//! 크기로 줄인다. 받은 그림이 지난번과 같으면 내지 않는다(X11 원본과 같은 규칙 — 안 바뀐 화면을 인코더에 넣지 않는다).
//!
//! 그림이 오는 길은 둘이다. 첫 장은 `CGDisplayCreateImage` 로 긁어 곧바로 내고, 그 뒤 ScreenCaptureKit 스트림(`capture_macos_stream.rs`)을
//! 띄워 첫 그림이 오면 갈아탄다 — 긁기는 한 장마다 화면 전체를 읽어 큰 화면의 장 수를 묶는다. 스트림이 없거나(옛 macOS · 권한 없음 · 로그인
//! 창) 끊기면 긁는 길로 돌아온다.
//!
//! 두 길 다 커서를 담지 않는다 — 뷰어에서는 자기 포인터가 보인다(커서 섞기는 다음 단계). 화면 기록 권한이 없으면 창이 빠진
//! 바탕화면만 담긴다 — 끝내지 않고 그대로 내고, 도우미가 뷰어에 `permissionNeeded` 를 알린다.
//! 실측(2026-12-02, macOS 27.2 · 3024×1964): 긁기 약 26ms + 행 복사 약 6ms.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::capture_frame_scale::BgraBoxScaler;
use crate::capture_macos_stream::{ScreenStream, StreamedPicture};
use crate::displays_macos::{enumerate_macos_displays, MacDisplay};
use crate::macos_sys::*;
use crate::native_capture::{CaptureBgraSource, NativeCaptureArgs, CAPTURE_EXIT_OK, CAPTURE_EXIT_SOURCE_CHANGED, CAPTURE_EXIT_SOURCE_OPEN_FAILED};

/// 화면이 그대로여도 이 간격마다 한 장 낸다(`next_frame` 의 주석).
const MACOS_UNCHANGED_RESEND_INTERVAL: Duration = Duration::from_secs(1);
/// 스트림을 기다리는 동안 끝내라는 신호를 보는 간격 — 신호는 조건 변수를 깨우지 않는다.
const STREAM_STOP_CHECK_INTERVAL: Duration = Duration::from_millis(50);
/// 스트림이 조용한 동안 1초마다 긁어 본 그림이 이만큼 바뀌었으면 스트림이 멎은 것이다. 끝났다는 알림 없이 멎으면 가만히 있는 화면과
/// 구별되지 않아, 뷰어에는 멈춘 화면만 남는다. 조용해진 뒤의 첫 장은 견줄 것이 지난번 조용할 때의 그림뿐이라 바뀐 것으로 센다.
const STREAM_MISSED_CHANGES_MAX: u32 = 3;
const STREAM_RETRY_DELAY: Duration = Duration::from_secs(5);
/// 그림을 한 장도 못 받은 채 이만큼 이어서 실패하면 더 띄우지 않는다.
const STREAM_FAILURES_MAX: u32 = 3;

/// 감독이 끝내라고 했다(SIGTERM).
static CAPTURE_STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn note_capture_stop_request(_signal: libc::c_int) {
    CAPTURE_STOP_REQUESTED.store(true, Ordering::Relaxed);
}

/// SIGTERM 을 받으면 긁던 장을 마치고 스스로 끝낸다. **긁는 도중에 죽으면 안 된다**: macOS 의 화면 기록 데몬(replayd)은 한 장마다 부른
/// 프로세스의 실행 파일을 찾아 허용 기록과 견주는데, 그사이 사라졌으면 못 찾고(`Error resolving binary path and audit token`) 처음 보는
/// 앱으로 쳐 "bypass the system private window picker" 창을 띄운다 — 허용을 눌러도 다음에 또 뜬다(2026-12-16 실사례 · 시스템 로그).
fn finish_the_grab_before_stopping() {
    // SAFETY: 처리기는 원자값 하나만 쓴다(async-signal-safe).
    unsafe { libc::signal(libc::SIGTERM, note_capture_stop_request as extern "C" fn(libc::c_int) as libc::sighandler_t) };
}

fn capture_stop_requested() -> bool {
    CAPTURE_STOP_REQUESTED.load(Ordering::Relaxed)
}

fn active_display(display_id: CGDirectDisplayID) -> Option<MacDisplay> {
    enumerate_macos_displays().into_iter().find(|display| display.id == display_id)
}

/// 긁은 한 장 — 놓을 때 데이터와 그림을 놓는다.
struct GrabbedDisplayImage {
    image: CGImageRef,
    data: CFDataRef,
    width: usize,
    height: usize,
    bytes_per_row: usize,
}

impl GrabbedDisplayImage {
    /// Ok(None) = 그 디스플레이가 사라졌다. Err = 받지 않는 그림 형식(사유).
    fn grab(display_id: CGDirectDisplayID) -> Result<Option<Self>, String> {
        // SAFETY: Create 규칙의 그림과 Copy 규칙의 데이터를 받는다 — NULL 이면 쓰지 않고, 나머지는 Drop 이 놓는다.
        unsafe {
            let image = CGDisplayCreateImage(display_id);
            if image.is_null() {
                return Ok(None);
            }
            let (width, height, bytes_per_row) = (CGImageGetWidth(image), CGImageGetHeight(image), CGImageGetBytesPerRow(image));
            let (bits_per_pixel, bitmap_info) = (CGImageGetBitsPerPixel(image), CGImageGetBitmapInfo(image));
            if let Some(problem) = macos_bgra_format_problem(bits_per_pixel, bitmap_info) {
                CGImageRelease(image);
                return Err(problem);
            }
            let data = CGDataProviderCopyData(CGImageGetDataProvider(image));
            if data.is_null() {
                CGImageRelease(image);
                return Err("the display image has no pixel data".to_string());
            }
            let grabbed = Self { image, data, width, height, bytes_per_row };
            let needed = bytes_per_row.checked_mul(height.saturating_sub(1)).and_then(|bytes| bytes.checked_add(width * 4));
            if bytes_per_row < width * 4 || needed.is_none_or(|needed| CFDataGetLength(data) < needed as isize) {
                return Err(format!("the display image ({width}x{height}, {bytes_per_row} bytes per row) is shorter than its rows"));
            }
            Ok(Some(grabbed))
        }
    }

    fn row(&self, y: usize) -> &[u8] {
        // SAFETY: `grab` 이 데이터 길이가 모든 행을 담는 것을 확인했다. 데이터는 self 가 살아 있는 동안 산다.
        unsafe { std::slice::from_raw_parts(CFDataGetBytePtr(self.data).add(y * self.bytes_per_row), self.width * 4) }
    }
}

impl Drop for GrabbedDisplayImage {
    fn drop(&mut self) {
        // SAFETY: `grab` 이 받은 둘을 한 번씩 놓는다.
        unsafe {
            CFRelease(self.data);
            CGImageRelease(self.image);
        }
    }
}

/// 32비트 BGRA(리틀 엔디언 · 알파 또는 빈 칸이 앞)인가. None = 받는다, Some = 받지 않는 이유. 다른 배치를 BGRA 로 읽으면 색이 틀린다.
fn macos_bgra_format_problem(bits_per_pixel: usize, bitmap_info: u32) -> Option<String> {
    if bits_per_pixel != 32 {
        return Some(format!("the display image has {bits_per_pixel} bits per pixel, not 32"));
    }
    let byte_order = bitmap_info & kCGBitmapByteOrderMask;
    let alpha = bitmap_info & kCGBitmapAlphaInfoMask;
    if byte_order != kCGBitmapByteOrder32Little || ![kCGImageAlphaPremultipliedFirst, kCGImageAlphaFirst, kCGImageAlphaNoneSkipFirst].contains(&alpha) {
        return Some(format!("the display image is not little-endian BGRA (bitmap info {bitmap_info:#x})"));
    }
    None
}

/// 받은 그림의 행들을 `frame`(행 간격 = 폭 × 4)에 옮긴다. 돌려주는 것은 바뀐 행의 수 — 같은 행은 쓰지 않는다.
fn copy_changed_rows(frame: &mut [u8], width: usize, height: usize, row_of: impl Fn(usize) -> *const [u8]) -> usize {
    let row_bytes = width * 4;
    let mut changed = 0;
    for y in 0..height {
        // SAFETY: 호출하는 쪽이 살아 있는 행을 준다.
        let source = unsafe { &*row_of(y) };
        let target = &mut frame[y * row_bytes..][..row_bytes];
        if target != source {
            target.copy_from_slice(source);
            changed += 1;
        }
    }
    changed
}

pub(crate) struct MacCaptureSource {
    /// 열 때의 디스플레이 — 크기가 바뀌었는지 이것과 견준다.
    display: MacDisplay,
    fps: u32,
    source_width: usize,
    source_height: usize,
    /// 마지막으로 받은 그림(원본 크기, BGRA).
    frame: Vec<u32>,
    /// 마지막으로 낸 때. None = 아직 내지 않았다(첫 장은 바뀌지 않았어도 낸다).
    last_sent: Option<Instant>,
    scaler: Option<(BgraBoxScaler, Vec<u32>)>,
    stream: Option<ScreenStream>,
    /// 지금 스트림이 그림을 냈는가 — 그때까지는 긁는다.
    stream_delivers: bool,
    /// 이때부터 스트림을 띄운다. None = 띄우지 않는다.
    start_stream_after: Option<Instant>,
    /// 그림 없이 이어진 실패.
    stream_failures: u32,
    /// 스트림이 조용한 동안 긁어서 찾은 변화(`STREAM_MISSED_CHANGES_MAX`)와 그때 긁은 그림. `frame` 에 섞지 않는다 — 두 길은 메뉴 막대의
    /// 색이 달라(macOS 26 실측: 채널 차이 최대 34) 번갈아 내면 뷰어에서 깜박일 수 있다.
    changes_missed_by_stream: u32,
    grabbed_while_quiet: Vec<u32>,
}

/// u32 화소를 바이트로 본다.
fn pixel_bytes_mut(pixels: &mut [u32]) -> &mut [u8] {
    // SAFETY: 길이는 화소 수 × 4, 어느 바이트 값도 유효하다.
    unsafe { std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), pixels.len() * 4) }
}

impl MacCaptureSource {
    /// Err = 종료 코드(사유는 로그에 남겼다).
    pub(crate) fn open(display_id: CGDirectDisplayID, request: &NativeCaptureArgs) -> Result<Self, i32> {
        finish_the_grab_before_stopping();
        // `CGDisplayCreateImage` 는 없는 번호에도 그림을 돌려준다(실측 — 엉뚱한 화면을 낸다). 켜진 디스플레이인지 먼저 본다.
        let Some(display) = active_display(display_id) else {
            agent_log!("capture: display {display_id} is not there");
            return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
        };
        let first = match GrabbedDisplayImage::grab(display_id) {
            Ok(Some(first)) => first,
            Ok(None) => {
                agent_log!("capture: display {display_id} is not there");
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
            Err(problem) => {
                agent_log!("capture: display {display_id} cannot be captured: {problem}");
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
        };
        let allowed = screen_capture_is_allowed();
        if !allowed {
            agent_log!("capture: Gitpervisor has no Screen Recording permission, so only the desktop picture is captured (windows are left out)");
        }
        let (source_width, source_height) = (first.width, first.height);
        let (width, height) = (request.width as usize, request.height as usize);
        let scaler = ((source_width, source_height) != (width, height)).then(|| (BgraBoxScaler::new(source_width as u32, source_height as u32, request.width, request.height), vec![0u32; width * height]));
        agent_log!("capture: macOS display {display_id} {source_width}x{source_height} via CGDisplayCreateImage, sent as {width}x{height}, no cursor");
        Ok(Self {
            display,
            fps: request.fps,
            source_width,
            source_height,
            frame: vec![0; source_width * source_height],
            last_sent: None,
            scaler,
            stream: None,
            stream_delivers: false,
            // 권한이 없으면 스트림은 열리지 않고 허용 창만 다시 뜬다. 로그인 창의 도우미(root)도 띄우지 않는다 — 거기서 ScreenCaptureKit 이 되는지
            // 확인하지 못했다(DOCS/remote-logon-screen-design.md 「로그인 창에서의 화면 캡쳐」).
            // SAFETY: 인자 없는 질의다.
            start_stream_after: (allowed && unsafe { libc::geteuid() } != 0).then(Instant::now),
            stream_failures: 0,
            changes_missed_by_stream: 0,
            grabbed_while_quiet: Vec::new(),
        })
    }

    fn resend_due_at(&self) -> Option<Instant> {
        self.last_sent.map(|sent| sent + MACOS_UNCHANGED_RESEND_INTERVAL)
    }

    /// 뽑힌 모니터에도 그림이 나오고(위 `open` 의 주석) 스트림은 크기가 바뀐 화면을 처음 청한 크기에 맞춰 내므로, 둘 다 목록으로 본다.
    fn check_display(&self) -> Result<(), i32> {
        let Some(now) = active_display(self.display.id) else {
            agent_log!("capture: display {} went away", self.display.id);
            return Err(CAPTURE_EXIT_SOURCE_CHANGED);
        };
        let (was, is) = ((self.display.pixel_width, self.display.pixel_height), (now.pixel_width, now.pixel_height));
        if was != is {
            agent_log!("capture: display {} changed from {}x{} to {}x{}", self.display.id, was.0, was.1, is.0, is.1);
            return Err(CAPTURE_EXIT_SOURCE_CHANGED);
        }
        Ok(())
    }

    /// 화면을 한 장 긁는다. 크기는 열 때와 같다.
    fn grab(&self) -> Result<GrabbedDisplayImage, i32> {
        let grabbed = match GrabbedDisplayImage::grab(self.display.id) {
            Ok(Some(grabbed)) => grabbed,
            Ok(None) => {
                agent_log!("capture: display {} went away", self.display.id);
                return Err(CAPTURE_EXIT_SOURCE_CHANGED);
            }
            Err(problem) => {
                agent_log!("capture: display {} cannot be captured: {problem}", self.display.id);
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
        };
        if (grabbed.width, grabbed.height) != (self.source_width, self.source_height) {
            agent_log!("capture: display {} changed from {}x{} to {}x{}", self.display.id, self.source_width, self.source_height, grabbed.width, grabbed.height);
            return Err(CAPTURE_EXIT_SOURCE_CHANGED);
        }
        Ok(grabbed)
    }

    /// 화면을 한 장 긁어 `frame` 에 옮긴다. 돌려주는 것은 바뀌었는가.
    fn grab_into_frame(&mut self) -> Result<bool, i32> {
        let grabbed = self.grab()?;
        Ok(copy_changed_rows(pixel_bytes_mut(&mut self.frame), grabbed.width, grabbed.height, |y| grabbed.row(y) as *const [u8]) > 0)
    }

    /// 조용한 스트림이 멎은 것은 아닌지 한 장 긁어 본다.
    fn check_quiet_stream(&mut self) -> Result<(), i32> {
        let grabbed = self.grab()?;
        self.grabbed_while_quiet.resize(self.frame.len(), 0);
        if copy_changed_rows(pixel_bytes_mut(&mut self.grabbed_while_quiet), grabbed.width, grabbed.height, |y| grabbed.row(y) as *const [u8]) > 0 {
            self.changes_missed_by_stream += 1;
        }
        if self.changes_missed_by_stream >= STREAM_MISSED_CHANGES_MAX {
            self.lose_stream("it sent nothing while the screen kept changing");
        }
        Ok(())
    }

    /// 첫 장을 낸 뒤에야 띄운다 — 축소 화면(`capture_snapshot`)은 한 장만 받고 끝나고, 첫 장은 스트림이 뜨기를 기다리지 않는다.
    fn start_stream_if_due(&mut self) {
        let due = self.stream.is_none() && self.last_sent.is_some() && self.start_stream_after.is_some_and(|at| Instant::now() >= at);
        if !due {
            return;
        }
        match ScreenStream::start(self.display.id, self.source_width, self.source_height, self.fps) {
            Ok(stream) => self.stream = Some(stream),
            Err(problem) => self.lose_stream(&problem),
        }
    }

    fn lose_stream(&mut self, reason: &str) {
        self.stream = None;
        self.stream_delivers = false;
        self.changes_missed_by_stream = 0;
        self.stream_failures += 1;
        self.start_stream_after = (self.stream_failures < STREAM_FAILURES_MAX).then(|| Instant::now() + STREAM_RETRY_DELAY);
        let next = if self.start_stream_after.is_some() { "trying it again shortly" } else { "not trying it again" };
        agent_log!("capture: no ScreenCaptureKit stream of display {}: {reason}; back to CGDisplayCreateImage, {next}", self.display.id);
    }

    /// 스트림의 새 그림을 `wait_until` 까지(다시 낼 때가 먼저면 그때까지) 기다린다. Ok(None) = 오지 않았거나 스트림이 없다.
    fn wait_for_streamed_picture(&mut self, wait_until: Instant) -> Result<Option<StreamedPicture>, i32> {
        self.start_stream_if_due();
        loop {
            if capture_stop_requested() {
                return Err(CAPTURE_EXIT_OK);
            }
            let Some(stream) = &self.stream else { return Ok(None) };
            let now = Instant::now();
            // 아직 첫 그림을 못 낸 스트림은 기다리지 않는다 — 그동안은 긁는다
            let give_up_at = if self.stream_delivers { self.resend_due_at().map_or(wait_until, |due| due.min(wait_until)) } else { now };
            match stream.next_picture(give_up_at.min(now + STREAM_STOP_CHECK_INTERVAL)) {
                Ok(Some(picture)) => return Ok(Some(picture)),
                Ok(None) if Instant::now() < give_up_at => {}
                Ok(None) => return Ok(None),
                Err(reason) => {
                    self.lose_stream(&reason);
                    return Ok(None);
                }
            }
        }
    }

    /// 스트림의 그림을 `frame` 에 옮긴다. 돌려주는 것은 바뀌었는가.
    fn copy_streamed_picture(&mut self, picture: &StreamedPicture) -> bool {
        let (width, height) = (self.source_width, self.source_height);
        match picture.with_rows(width, height, |row_of| copy_changed_rows(pixel_bytes_mut(&mut self.frame), width, height, row_of)) {
            Ok(changed_rows) => {
                if !self.stream_delivers {
                    // 가만히 있는 화면에서 이 수가 전체에 가까우면 두 길의 색이 다른 것이다
                    agent_log!("capture: macOS display {} now comes from a ScreenCaptureKit stream; its first picture differs from the last grab in {changed_rows} of {height} rows", self.display.id);
                }
                self.stream_delivers = true;
                self.stream_failures = 0;
                self.changes_missed_by_stream = 0;
                changed_rows > 0
            }
            Err(problem) => {
                self.lose_stream(&problem);
                false
            }
        }
    }
}

impl CaptureBgraSource for MacCaptureSource {
    fn next_frame(&mut self, wait_until: Instant) -> Result<Option<&[u8]>, i32> {
        if capture_stop_requested() {
            return Err(CAPTURE_EXIT_OK);
        }
        self.check_display()?;
        let changed = match self.wait_for_streamed_picture(wait_until)? {
            Some(picture) => self.copy_streamed_picture(&picture),
            // 스트림이 조용하면 화면이 그대로인 것이다 — 다시 낼 때가 되면 정말 그대로인지 보고 가진 그림을 낸다
            None if self.stream_delivers => {
                if self.resend_due_at().is_some_and(|due| Instant::now() < due) {
                    return Ok(None);
                }
                self.check_quiet_stream()?;
                false
            }
            None => self.grab_into_frame()?,
        };
        // 안 바뀐 화면도 `MACOS_UNCHANGED_RESEND_INTERVAL` 마다 한 장 낸다 — 첫 장 하나만 보내고 멈추면 뷰어에 아무것도 그려지지 않았다
        // (2026-12-02 실기: 권한이 없어 바탕화면만 잡히는 정지 화면 → 맥 뷰어가 빈 화면. 디코더가 다음 장이 와야 앞 장을 내놓는다).
        let now = Instant::now();
        let resend_due = self.last_sent.is_none_or(|sent| now.saturating_duration_since(sent) >= MACOS_UNCHANGED_RESEND_INTERVAL);
        if !changed && !resend_due {
            return Ok(None);
        }
        self.last_sent = Some(now);
        Ok(Some(match &mut self.scaler {
            Some((scaler, scaled)) => {
                scaler.scale(&self.frame, scaled);
                // SAFETY: u32 화소를 바이트로 읽기만 한다 — 길이는 화소 수 × 4.
                unsafe { std::slice::from_raw_parts(scaled.as_ptr().cast::<u8>(), scaled.len() * 4) }
            }
            // SAFETY: 위와 같다.
            None => unsafe { std::slice::from_raw_parts(self.frame.as_ptr().cast::<u8>(), self.frame.len() * 4) },
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_little_endian_bgra_in_32_bits_is_accepted() {
        assert_eq!(macos_bgra_format_problem(32, kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst), None);
        assert_eq!(macos_bgra_format_problem(32, kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst), None);
        assert!(macos_bgra_format_problem(64, kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst).is_some());
        // 빅 엔디언(ARGB) · 알파가 뒤(RGBA)는 색이 틀린다
        assert!(macos_bgra_format_problem(32, kCGImageAlphaPremultipliedFirst).is_some());
        assert!(macos_bgra_format_problem(32, kCGBitmapByteOrder32Little | 1).is_some());
    }

    #[test]
    fn only_changed_rows_are_written_and_reported() {
        let rows: Vec<Vec<u8>> = vec![vec![1; 8], vec![2; 8]];
        let mut frame = vec![0u8; 16];
        assert_eq!(copy_changed_rows(&mut frame, 2, 2, |y| rows[y].as_slice() as *const [u8]), 2);
        assert_eq!(frame, [[1u8; 8], [2u8; 8]].concat());
        assert_eq!(copy_changed_rows(&mut frame, 2, 2, |y| rows[y].as_slice() as *const [u8]), 0, "the same picture is not a change");
    }

    /// 이 Mac 의 주 화면을 실제로 긁는다(읽기만 한다) — 화면 기록 권한이 없어도 바탕화면 그림은 나온다.
    #[test]
    fn the_main_display_is_grabbed_as_bgra_and_scaled_to_the_request() {
        use crate::native_capture::{NativeCaptureEncoder, NativeCaptureSource};
        let main = unsafe { CGMainDisplayID() };
        let request = NativeCaptureArgs { source: NativeCaptureSource::MacDisplay { display_id: main }, encoder: NativeCaptureEncoder::ScreenCodec, width: 640, height: 400, fps: 15, max_kbps: 1500, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
        let mut source = MacCaptureSource::open(main, &request).expect("the main display did not open");
        let started = Instant::now();
        let frame = source.next_frame(Instant::now()).unwrap().expect("the first frame is always sent").len();
        println!("  first frame in {:?}", started.elapsed());
        assert_eq!(frame, 640 * 400 * 4);
    }

    /// 주 화면을 제 크기로 연다. None = 이 프로세스에 화면 기록 권한이 없어 스트림을 볼 수 없다.
    fn open_the_main_display() -> Option<MacCaptureSource> {
        use crate::native_capture::{NativeCaptureEncoder, NativeCaptureSource};
        if !screen_capture_is_allowed() {
            println!("  SKIPPED: this process has no Screen Recording permission");
            return None;
        }
        let main = active_display(unsafe { CGMainDisplayID() }).expect("no main display");
        let request = NativeCaptureArgs { source: NativeCaptureSource::MacDisplay { display_id: main.id }, encoder: NativeCaptureEncoder::ScreenCodec, width: main.pixel_width, height: main.pixel_height, fps: 60, max_kbps: 20000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
        Some(MacCaptureSource::open(main.id, &request).expect("the main display did not open"))
    }

    fn run_until_the_stream_delivers(source: &mut MacCaptureSource) -> Duration {
        let started = Instant::now();
        while !source.stream_delivers {
            assert!(started.elapsed() < Duration::from_secs(10), "the stream did not take over in 10 seconds ({} failures)", source.stream_failures);
            source.next_frame(Instant::now()).unwrap();
        }
        started.elapsed()
    }

    /// 두 길의 색이 다르면 스트림이 조용해질 때마다(1초) 화면 전체가 바뀐 것이 되어 회선을 채운다.
    #[test]
    fn the_stream_takes_over_with_the_same_colors_and_stops_in_time() {
        let Some(mut source) = open_the_main_display() else { return };
        println!("  the stream took over after {:?}", run_until_the_stream_delivers(&mut source));
        // 메뉴 막대의 시계가 넘어가는 때와 겹칠 수 있어 화면이 멎은 것을 보고 견준다
        let quiet_by = Instant::now() + Duration::from_secs(20);
        while let Some(picture) = source.wait_for_streamed_picture(Instant::now() + Duration::from_millis(500)).unwrap() {
            source.copy_streamed_picture(&picture);
            assert!(Instant::now() < quiet_by, "the screen never stood still");
        }
        assert!(source.stream_delivers, "the stream ended");
        let streamed = source.frame.clone();
        source.check_quiet_stream().unwrap();
        assert!(source.frame == streamed, "the grab that checks the stream got into the picture that is sent");
        let grabbed = source.grabbed_while_quiet.clone();
        let pairs = || streamed.iter().zip(&grabbed);
        let different = pairs().filter(|(streamed, grabbed)| *streamed & 0xff_ffff != *grabbed & 0xff_ffff).count();
        let largest = pairs().flat_map(|(a, b)| a.to_le_bytes().into_iter().zip(b.to_le_bytes()).take(3)).map(|(a, b)| a.abs_diff(b)).max();
        let alpha_differs = pairs().filter(|(streamed, grabbed)| *streamed >> 24 != *grabbed >> 24).count();
        println!("  {different} of {} pixels differ (largest channel difference {largest:?}), alpha differs in {alpha_differs}", streamed.len());
        // 화면이 가만히 있어도 1초마다 다시 내고, 멎은 스트림으로 오해하지 않는다(러너의 화면에는 깜박이는 것이 있어 더 낼 수는 있다)
        let (quiet, mut sent) = (Instant::now(), 0);
        while quiet.elapsed() < Duration::from_secs(4) {
            sent += u32::from(source.next_frame(Instant::now() + Duration::from_millis(100)).unwrap().is_some());
        }
        println!("  sent {sent} times in 4 seconds");
        assert!(sent >= 3, "the screen is sent at least once a second, not {sent} times in 4 seconds");
        assert!(source.stream_delivers, "a quiet stream was taken for a stuck one");
        let stopping = Instant::now();
        drop(source);
        println!("  stopped in {:?}", stopping.elapsed());
        assert!(stopping.elapsed() < Duration::from_millis(600), "the capture child would be killed before the stream stopped");
        assert!(different * 20 < streamed.len(), "the stream and the grab show different colors");
        assert_eq!(alpha_differs, 0, "rows are compared with their alpha byte");
    }

    /// 두 길의 장 수. 화면이 계속 바뀌고 있어야 뜻이 있다(CI 는 색이 바뀌는 창을 띄워 둔다).
    /// `cargo test -p gpv-remote-agent --lib --release screen_source_pace_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn screen_source_pace_probe() {
        for streamed in [false, true] {
            let Some(mut source) = open_the_main_display() else { return };
            if streamed {
                run_until_the_stream_delivers(&mut source);
            } else {
                source.start_stream_after = None;
            }
            let (started, mut pictures) = (Instant::now(), 0);
            while started.elapsed() < Duration::from_secs(5) {
                pictures += u32::from(source.next_frame(Instant::now() + Duration::from_millis(100)).unwrap().is_some());
            }
            let way = if streamed { "ScreenCaptureKit stream" } else { "CGDisplayCreateImage" };
            println!("  {}x{} {way}: {:.1} pictures per second", source.source_width, source.source_height, f64::from(pictures) / started.elapsed().as_secs_f64());
            assert_eq!(source.stream_delivers, streamed, "the way changed during the probe");
            if streamed {
                recover_from_a_silent_stream(&mut source);
            }
        }
    }

    /// 화면은 바뀌는데 아무 말 없이 멎은 스트림 — 긁기로 돌아왔다가 새 스트림으로 갈아타야 한다.
    fn recover_from_a_silent_stream(source: &mut MacCaptureSource) {
        source.stream = Some(ScreenStream::silent());
        let started = Instant::now();
        while source.stream_delivers {
            assert!(started.elapsed() < Duration::from_secs(6), "a silent stream was not noticed");
            source.next_frame(Instant::now() + Duration::from_millis(100)).unwrap();
        }
        println!("  a silent stream was given up after {:?}", started.elapsed());
        assert!(source.next_frame(Instant::now()).unwrap().is_some(), "the screen is grabbed again");
        println!("  a new stream took over after another {:?}", run_until_the_stream_delivers(source));
    }
}
