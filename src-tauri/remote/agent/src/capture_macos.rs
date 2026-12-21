//! macOS 화면의 캡쳐 원본 — `--capture --source macos:<디스플레이 번호>` 가 쓴다. `CGDisplayCreateImage` 로 한 장씩 긁어(픽셀 크기 —
//! Retina 는 포인트의 두 배) 내보낼 크기로 줄인다. 긁은 그림이 지난번과 같으면 내지 않는다(X11 원본과 같은 규칙 — 안 바뀐 화면을
//! 인코더에 넣지 않는다).
//!
//! 이 API 는 커서를 담지 않는다 — 뷰어에서는 자기 포인터가 보인다(커서 섞기는 다음 단계). 화면 기록 권한이 없으면 창이 빠진
//! 바탕화면만 담긴다 — 끝내지 않고 그대로 내고, 도우미가 뷰어에 `permissionNeeded` 를 알린다.
//! 실측(2026-12-02, macOS 27.2 · 3024×1964): 긁기 약 26ms + 행 복사 약 6ms.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::capture_frame_scale::BgraBoxScaler;
use crate::macos_sys::*;
use crate::native_capture::{CaptureBgraSource, NativeCaptureArgs, CAPTURE_EXIT_OK, CAPTURE_EXIT_SOURCE_CHANGED, CAPTURE_EXIT_SOURCE_OPEN_FAILED};

/// 화면이 그대로여도 이 간격마다 한 장 낸다(`next_frame` 의 주석).
const MACOS_UNCHANGED_RESEND_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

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

fn display_is_active(display_id: CGDirectDisplayID) -> bool {
    crate::displays_macos::enumerate_macos_displays().iter().any(|display| display.id == display_id)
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

/// 긁은 그림의 행들을 `frame`(행 간격 = 폭 × 4)에 옮긴다. 돌려주는 것은 바뀐 행이 있었는가 — 같은 행은 쓰지 않는다.
fn copy_changed_rows(frame: &mut [u8], width: usize, height: usize, row_of: impl Fn(usize) -> *const [u8]) -> bool {
    let row_bytes = width * 4;
    let mut changed = false;
    for y in 0..height {
        // SAFETY: 호출하는 쪽이 살아 있는 행을 준다.
        let source = unsafe { &*row_of(y) };
        let target = &mut frame[y * row_bytes..][..row_bytes];
        if target != source {
            target.copy_from_slice(source);
            changed = true;
        }
    }
    changed
}

pub(crate) struct MacCaptureSource {
    display_id: CGDirectDisplayID,
    source_width: usize,
    source_height: usize,
    /// 마지막으로 긁은 그림(원본 크기, BGRA).
    frame: Vec<u32>,
    /// 마지막으로 낸 때. None = 아직 내지 않았다(첫 장은 바뀌지 않았어도 낸다).
    last_sent: Option<Instant>,
    scaler: Option<(BgraBoxScaler, Vec<u32>)>,
}

impl MacCaptureSource {
    /// Err = 종료 코드(사유는 로그에 남겼다).
    pub(crate) fn open(display_id: CGDirectDisplayID, request: &NativeCaptureArgs) -> Result<Self, i32> {
        finish_the_grab_before_stopping();
        // `CGDisplayCreateImage` 는 없는 번호에도 그림을 돌려준다(실측 — 엉뚱한 화면을 낸다). 켜진 디스플레이인지 먼저 본다.
        if !display_is_active(display_id) {
            agent_log!("capture: display {display_id} is not there");
            return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
        }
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
        if !screen_capture_is_allowed() {
            agent_log!("capture: Gitpervisor has no Screen Recording permission, so only the desktop picture is captured (windows are left out)");
        }
        let (source_width, source_height) = (first.width, first.height);
        let (width, height) = (request.width as usize, request.height as usize);
        let scaler = ((source_width, source_height) != (width, height)).then(|| (BgraBoxScaler::new(source_width as u32, source_height as u32, request.width, request.height), vec![0u32; width * height]));
        agent_log!("capture: macOS display {display_id} {source_width}x{source_height} via CGDisplayCreateImage, sent as {width}x{height}, no cursor");
        Ok(Self { display_id, source_width, source_height, frame: vec![0; source_width * source_height], last_sent: None, scaler })
    }

    fn frame_bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: u32 화소를 바이트로 본다 — 길이는 화소 수 × 4, 어느 바이트 값도 유효하다.
        unsafe { std::slice::from_raw_parts_mut(self.frame.as_mut_ptr().cast::<u8>(), self.frame.len() * 4) }
    }
}

impl CaptureBgraSource for MacCaptureSource {
    fn next_frame(&mut self, _wait_until: Instant) -> Result<Option<&[u8]>, i32> {
        if capture_stop_requested() {
            return Err(CAPTURE_EXIT_OK);
        }
        // 뽑힌 모니터에도 그림이 나오므로(위 `open` 의 주석) 사라졌는지는 목록으로 본다.
        if !display_is_active(self.display_id) {
            agent_log!("capture: display {} went away", self.display_id);
            return Err(CAPTURE_EXIT_SOURCE_CHANGED);
        }
        let grabbed = match GrabbedDisplayImage::grab(self.display_id) {
            Ok(Some(grabbed)) => grabbed,
            Ok(None) => {
                agent_log!("capture: display {} went away", self.display_id);
                return Err(CAPTURE_EXIT_SOURCE_CHANGED);
            }
            Err(problem) => {
                agent_log!("capture: display {} cannot be captured: {problem}", self.display_id);
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
        };
        if (grabbed.width, grabbed.height) != (self.source_width, self.source_height) {
            agent_log!("capture: display {} changed from {}x{} to {}x{}", self.display_id, self.source_width, self.source_height, grabbed.width, grabbed.height);
            return Err(CAPTURE_EXIT_SOURCE_CHANGED);
        }
        let (width, height) = (self.source_width, self.source_height);
        let changed = copy_changed_rows(self.frame_bytes_mut(), width, height, |y| grabbed.row(y) as *const [u8]);
        drop(grabbed);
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
        assert!(copy_changed_rows(&mut frame, 2, 2, |y| rows[y].as_slice() as *const [u8]));
        assert_eq!(frame, [[1u8; 8], [2u8; 8]].concat());
        assert!(!copy_changed_rows(&mut frame, 2, 2, |y| rows[y].as_slice() as *const [u8]), "the same picture is not a change");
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
}
