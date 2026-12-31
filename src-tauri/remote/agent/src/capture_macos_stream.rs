//! ScreenCaptureKit 의 화면 스트림(macOS 12.3 이상) — `capture_macos.rs` 가 첫 장을 긁어 낸 뒤 이리로 갈아탄다. 화면이 바뀔 때만 OS 가 그림을
//! 밀어 주므로 한 장마다 화면 전체를 긁는 값(3024×1964 에서 약 26ms)이 들지 않는다.
//!
//! 프레임워크는 링크하지 않고 실행 중에 연다 — 링크하면 12.3 보다 낮은 macOS 에서 도우미가 아예 뜨지 못한다. 그래서 타입이 붙은 바인딩
//! 크레이트 대신 이름으로 부른다. 디버그 빌드의 objc2 는 부를 때마다 인자 타입을 런타임의 선언과 견주므로, 틀린 선언은 Mac 의 시험에서 드러난다.
//!
//! OS 가 같이 주는 바뀐 사각형(dirtyRects)은 쓰지 않는다(DOCS/remote-screen-codec-design.md §8 C9) — 변화는 그림을 견주어 찾는다.

use std::ffi::{c_char, c_void, CStr};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol};
use objc2::{define_class, extern_protocol, msg_send, sel, AnyThread, DefinedClass};
use objc2_foundation::{NSArray, NSError};

use crate::macos_sys::*;

const SCREEN_CAPTURE_KIT: &CStr = c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit";
/// `SCStreamOutputTypeScreen`
const STREAM_OUTPUT_SCREEN: isize = 0;
/// `SCCaptureResolutionBest`(macOS 14) — 기본값(자동)이 Retina 화면을 포인트 크기로 낼 여지를 남기지 않는다.
const CAPTURE_RESOLUTION_BEST: isize = 1;
/// 동시에 잡히는 장: 기다리는 새 장 하나 + 읽는 중인 장 하나 + OS 가 그리는 장. 기본값 3 이면 읽는 동안 다음 장이 밀릴 수 있다.
const STREAM_QUEUE_DEPTH: isize = 4;
/// 끝낼 때 OS 의 답을 기다리는 한도. 감독이 캡쳐 자식에 주는 700ms(`MACOS_CAPTURE_STOP_GRACE`)보다 짧아야 한다.
const STREAM_STOP_GRACE: Duration = Duration::from_millis(400);

extern "C" {
    /// libSystem(기본 링크). 돌려주는 큐는 Objective-C 객체이고 +1 로 온다. attr NULL = 직렬 큐.
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut AnyObject;
}

#[repr(C)]
struct OpaqueCMSampleBuffer {
    _opaque: [u8; 0],
}

// SAFETY: CMSampleBuffer.h 의 `struct opaqueCMSampleBuffer *` 다.
unsafe impl RefEncode for OpaqueCMSampleBuffer {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("opaqueCMSampleBuffer", &[]));
}

// SAFETY: CMTime.h 의 이름 없는 구조체 { int64_t, int32_t, uint32_t, int64_t } 다.
unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}

extern_protocol!(
    // SAFETY: SCStream.h 의 이름과 인자 그대로다.
    unsafe trait SCStreamOutput: NSObjectProtocol {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        #[optional]
        fn stream_did_output(&self, stream: &AnyObject, sample: *const OpaqueCMSampleBuffer, output_type: isize);
    }
);

extern_protocol!(
    // SAFETY: SCStream.h 의 이름과 인자 그대로다.
    unsafe trait SCStreamDelegate: NSObjectProtocol {
        #[unsafe(method(stream:didStopWithError:))]
        #[optional]
        fn stream_did_stop(&self, stream: &AnyObject, error: *mut NSError);
    }
);

struct StreamReceiverIvars {
    pictures: Arc<StreamedPictures>,
    events: Sender<StreamEvent>,
}

define_class!(
    // SAFETY: NSObject 는 하위 클래스에 거는 조건이 없고, 이 타입은 Drop 을 구현하지 않는다.
    #[unsafe(super(NSObject))]
    #[name = "GpvScreenStreamReceiver"]
    #[ivars = StreamReceiverIvars]
    struct StreamReceiver;

    unsafe impl NSObjectProtocol for StreamReceiver {}

    unsafe impl SCStreamOutput for StreamReceiver {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output(&self, _stream: &AnyObject, sample: *const OpaqueCMSampleBuffer, _output_type: isize) {
            // 그림이 없는 알림(화면이 그대로다 · 잠시 멈췄다)은 할 일이 없다
            let Some(picture) = StreamedPicture::of_sample(sample.cast()) else { return };
            // 아직 안 가져간 장은 버리고 새 장만 둔다
            self.ivars().pictures.lock().newest = Some(picture);
            self.ivars().pictures.arrived.notify_one();
        }
    }

    unsafe impl SCStreamDelegate for StreamReceiver {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop(&self, _stream: &AnyObject, error: *mut NSError) {
            tell_the_stream_thread(&self.ivars().events, StreamEvent::Ended(error_text(error)));
        }
    }
);

impl StreamReceiver {
    fn new(pictures: Arc<StreamedPictures>, events: Sender<StreamEvent>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(StreamReceiverIvars { pictures, events });
        // SAFETY: NSObject 의 init 이다.
        unsafe { msg_send![super(this), init] }
    }
}

/// OS 의 콜백이 부른다. 스트림 스레드가 이미 끝났으면(멈추기를 기다리다 한도를 넘겼다) 받을 곳이 없다 — 그때는 할 일도 없다.
fn tell_the_stream_thread(events: &Sender<StreamEvent>, event: StreamEvent) {
    let _ = events.send(event);
}

fn error_text(error: *mut NSError) -> String {
    // SAFETY: 완료 처리기 · 대리자가 받은 오류다 — NULL 이거나 그 호출 동안 살아 있다.
    match unsafe { error.as_ref() } {
        Some(error) => format!("{} ({} {})", error.localizedDescription(), error.domain(), error.code()),
        None => "no reason given".to_string(),
    }
}

/// 스트림이 낸 한 장. 놓을 때까지 OS 가 그 화면 버퍼를 다시 쓰지 않는다.
pub(crate) struct StreamedPicture(CMSampleBufferRef);

// SAFETY: CMSampleBuffer 의 잡기 · 놓기 · 읽기는 어느 스레드에서 해도 된다.
unsafe impl Send for StreamedPicture {}

impl StreamedPicture {
    fn of_sample(sample: CMSampleBufferRef) -> Option<Self> {
        // SAFETY: 콜백이 받은 표본이다 — 그 호출 동안 살아 있으므로 하나 더 잡아 둔다.
        unsafe {
            if sample.is_null() || CMSampleBufferGetImageBuffer(sample).is_null() {
                return None;
            }
            Some(Self(CFRetain(sample)))
        }
    }

    /// 행을 읽게 해 준다. Err = 청한 크기의 BGRA 가 아니다(사유).
    pub(crate) fn with_rows<T>(&self, width: usize, height: usize, read: impl FnOnce(&dyn Fn(usize) -> *const [u8]) -> T) -> Result<T, String> {
        // SAFETY: 표본이 그림을 쥐고 있고(`of_sample` 이 있는지 봤다), 잠근 동안에만 크기를 확인한 행을 읽는다.
        unsafe {
            let image = CMSampleBufferGetImageBuffer(self.0);
            let (image_width, image_height, format) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image), CVPixelBufferGetPixelFormatType(image));
            if (image_width, image_height, format) != (width, height, kCVPixelFormatType_32BGRA) {
                return Err(format!("the stream sent {image_width}x{image_height} in format {format:#010x}, not {width}x{height} BGRA"));
            }
            let locked = CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
            if locked != kCVReturnSuccess {
                return Err(format!("the stream's picture could not be read (CVReturn {locked})"));
            }
            let (base, bytes_per_row) = (CVPixelBufferGetBaseAddress(image).cast::<u8>().cast_const(), CVPixelBufferGetBytesPerRow(image));
            let result = if base.is_null() || bytes_per_row < width * 4 {
                Err(format!("the stream's picture has no rows to read ({bytes_per_row} bytes per row)"))
            } else {
                Ok(read(&|y| std::ptr::slice_from_raw_parts(base.add(y * bytes_per_row), width * 4)))
            };
            CVPixelBufferUnlockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
            result
        }
    }
}

impl Drop for StreamedPicture {
    fn drop(&mut self) {
        // SAFETY: `of_sample` 이 잡은 것을 한 번 놓는다.
        unsafe { CFRelease(self.0) };
    }
}

#[derive(Default)]
struct StreamedState {
    newest: Option<StreamedPicture>,
    /// 스트림이 끝난 까닭(띄우지 못한 것도 여기 온다).
    ended: Option<String>,
}

#[derive(Default)]
struct StreamedPictures {
    state: Mutex<StreamedState>,
    arrived: Condvar,
}

impl StreamedPictures {
    fn lock(&self) -> MutexGuard<'_, StreamedState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct ShareableContent(Retained<AnyObject>);

// SAFETY: SCShareableContent 는 만들어진 뒤 바뀌지 않는다 — 완료 처리기의 스레드에서 스트림 스레드로 한 번 건넬 뿐이다.
unsafe impl Send for ShareableContent {}

enum StreamEvent {
    Content(Result<ShareableContent, String>),
    /// 띄우기가 끝났다. Some = 못 띄운 까닭.
    Started(Option<String>),
    /// 돌던 스트림을 OS 가 끝냈다.
    Ended(String),
    StopRequested,
    Stopped,
}

/// 띄우고 끝내는 일은 스레드 하나가 맡는다 — OS 의 답이 전부 비동기라, 캡쳐 루프는 그동안 하던 대로 긁는다.
pub(crate) struct ScreenStream {
    pictures: Arc<StreamedPictures>,
    events: Sender<StreamEvent>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ScreenStream {
    /// 띄우기를 시작만 한다 — 첫 그림이나 실패는 `next_picture` 가 알린다. 부르기 전에 CoreGraphics 를 한 번 불러 둬야 한다(디스플레이
    /// 열거면 된다): 창 서버에 붙지 않은 명령줄 프로세스에서 ScreenCaptureKit 은 `CGS_REQUIRE_INIT` 단언으로 죽는다.
    pub(crate) fn start(display_id: CGDirectDisplayID, width: usize, height: usize, fps: u32) -> Result<Self, String> {
        // SAFETY: NUL 로 끝나는 경로다. 연 프레임워크는 프로세스가 끝날 때까지 닫지 않는다(클래스가 거기 산다).
        if unsafe { libc::dlopen(SCREEN_CAPTURE_KIT.as_ptr(), libc::RTLD_LAZY) }.is_null() {
            return Err("this macOS has no ScreenCaptureKit (12.3 and later have it)".to_string());
        }
        let pictures = Arc::new(StreamedPictures::default());
        let (events, received) = channel();
        let thread = std::thread::Builder::new()
            .name("gpv-screen-stream".into())
            .spawn({
                let (pictures, events) = (pictures.clone(), events.clone());
                move || {
                    let ended = objc2::rc::autoreleasepool(|_| run_screen_stream(display_id, width, height, fps, &pictures, &events, StreamEvents { received, give_up_at: None }));
                    if let Err(reason) = ended {
                        pictures.lock().ended = Some(reason);
                        pictures.arrived.notify_one();
                    }
                }
            })
            .map_err(|error| format!("the stream thread did not start: {error}"))?;
        Ok(Self { pictures, events, thread: Some(thread) })
    }

    /// 띄워졌지만 아무것도 보내지 않는 스트림.
    #[cfg(test)]
    pub(crate) fn silent() -> Self {
        Self { pictures: Arc::default(), events: channel().0, thread: None }
    }

    /// `wait_until` 까지 새 그림을 기다린다. Ok(None) = 그때까지 오지 않았다, Err = 스트림이 끝났다(사유).
    pub(crate) fn next_picture(&self, wait_until: Instant) -> Result<Option<StreamedPicture>, String> {
        let mut state = self.pictures.lock();
        loop {
            if let Some(picture) = state.newest.take() {
                return Ok(Some(picture));
            }
            if let Some(reason) = &state.ended {
                return Err(reason.clone());
            }
            let left = wait_until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            state = self.pictures.arrived.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

impl Drop for ScreenStream {
    /// OS 가 답할 때까지(길어야 `STREAM_STOP_GRACE`) 기다린다 — 답하기 전에 프로세스가 사라지면 화면 기록 데몬이 실행 파일을 못 찾아 허용 창을
    /// 또 띄운다(`capture_macos::finish_the_grab_before_stopping`).
    fn drop(&mut self) {
        tell_the_stream_thread(&self.events, StreamEvent::StopRequested);
        if self.thread.take().is_some_and(|thread| thread.join().is_err()) {
            agent_log!("capture: the ScreenCaptureKit thread panicked");
        }
    }
}

struct StreamEvents {
    received: Receiver<StreamEvent>,
    /// 끝내라는 말을 들었다 — 이때까지만 OS 의 답을 기다린다.
    give_up_at: Option<Instant>,
}

impl StreamEvents {
    /// None = 끝낼 때가 됐는데 답이 없다.
    fn next(&mut self) -> Option<StreamEvent> {
        let event = match self.give_up_at {
            None => self.received.recv().ok()?,
            Some(at) => self.received.recv_timeout(at.saturating_duration_since(Instant::now())).ok()?,
        };
        if matches!(event, StreamEvent::StopRequested) {
            self.give_up_at = Some(Instant::now() + STREAM_STOP_GRACE);
        }
        Some(event)
    }

    fn stopping(&self) -> bool {
        self.give_up_at.is_some()
    }
}

/// 스트림 스레드의 몸통 — 화면 목록을 받고, 띄우고, 끝날 때까지 산다. Ok = 끝내라고 해서 끝냈다, Err = 못 띄웠거나 OS 가 끝냈다(사유).
fn run_screen_stream(display_id: CGDirectDisplayID, width: usize, height: usize, fps: u32, pictures: &Arc<StreamedPictures>, events: &Sender<StreamEvent>, mut received: StreamEvents) -> Result<(), String> {
    let on_content = RcBlock::new({
        let events = events.clone();
        move |content: *mut AnyObject, error: *mut NSError| {
            // SAFETY: 완료 처리기가 받은 객체를 하나 더 잡는다(NULL 이면 None).
            let content = unsafe { Retained::retain(content) }.map(ShareableContent).ok_or_else(|| error_text(error));
            tell_the_stream_thread(&events, StreamEvent::Content(content));
        }
    });
    // SAFETY: SCShareableContent.h 의 선언대로 부른다.
    let _: () = unsafe { msg_send![screen_capture_kit_class(c"SCShareableContent")?, getShareableContentExcludingDesktopWindows: false, onScreenWindowsOnly: true, completionHandler: &*on_content] };
    let content = loop {
        match received.next() {
            Some(StreamEvent::Content(content)) => break content,
            Some(_) => {}
            None => return Ok(()),
        }
    };
    if received.stopping() {
        return Ok(());
    }
    let receiver = StreamReceiver::new(pictures.clone(), events.clone());
    let stream = new_screen_stream(&content?.0, display_id, width, height, fps, &receiver)?;
    let on_started = RcBlock::new({
        let events = events.clone();
        move |error: *mut NSError| tell_the_stream_thread(&events, StreamEvent::Started((!error.is_null()).then(|| error_text(error))))
    });
    let on_stopped = RcBlock::new({
        let events = events.clone();
        // 이미 끝난 스트림을 멈추면 오류가 온다 — 멈춘 것은 같다
        move |_error: *mut NSError| tell_the_stream_thread(&events, StreamEvent::Stopped)
    });
    // SAFETY: SCStream.h 의 선언대로 부른다.
    let _: () = unsafe { msg_send![&*stream, startCaptureWithCompletionHandler: &*on_started] };
    let mut started = false;
    loop {
        match received.next() {
            Some(StreamEvent::Started(Some(reason)) | StreamEvent::Ended(reason)) => return if received.stopping() { Ok(()) } else { Err(reason) },
            Some(StreamEvent::Started(None)) => started = true,
            Some(StreamEvent::StopRequested | StreamEvent::Content(_)) => {}
            Some(StreamEvent::Stopped) | None => return Ok(()),
        }
        // 띄우는 중에 들은 끝내기는 떴다는 답이 온 뒤에 한다
        if started && received.stopping() {
            // SAFETY: 위와 같다.
            let _: () = unsafe { msg_send![&*stream, stopCaptureWithCompletionHandler: &*on_stopped] };
            started = false;
        }
    }
}

fn screen_capture_kit_class(name: &CStr) -> Result<&'static AnyClass, String> {
    AnyClass::get(name).ok_or_else(|| format!("ScreenCaptureKit has no class {}", name.to_string_lossy()))
}

fn new_screen_stream(content: &AnyObject, display_id: CGDirectDisplayID, width: usize, height: usize, fps: u32, receiver: &StreamReceiver) -> Result<Retained<AnyObject>, String> {
    // SAFETY: SCShareableContent.h · SCStream.h 의 선언대로 부른다. `setCaptureResolution:` 은 macOS 14 부터라 있는지 보고 부른다.
    unsafe {
        let displays: Retained<NSArray<AnyObject>> = msg_send![content, displays];
        let display = displays
            .iter()
            .find(|display| {
                let id: CGDirectDisplayID = msg_send![&**display, displayID];
                id == display_id
            })
            .ok_or_else(|| format!("ScreenCaptureKit does not list display {display_id} (it lists {})", displays.count()))?;

        let filter: Allocated<AnyObject> = msg_send![screen_capture_kit_class(c"SCContentFilter")?, alloc];
        let no_windows = NSArray::<AnyObject>::new();
        let filter: Retained<AnyObject> = msg_send![filter, initWithDisplay: &*display, excludingWindows: &*no_windows];

        let settings: Retained<AnyObject> = msg_send![screen_capture_kit_class(c"SCStreamConfiguration")?, new];
        let _: () = msg_send![&*settings, setWidth: width];
        let _: () = msg_send![&*settings, setHeight: height];
        // 캡쳐 루프가 재는 간격의 5/6 — 화면 주기와 똑같이 청하면 조금 일찍 온 장을 OS 가 버린다(CI 러너 실측: 60Hz 에서 5 ~ 7% 적었고, 절반까지
        // 줄여도 더 늘지 않았다). 루프는 새 장만 가져가므로 더 온 장은 버려질 뿐이다.
        let _: () = msg_send![&*settings, setMinimumFrameInterval: CMTime { value: 5, timescale: fps as i32 * 6, flags: kCMTimeFlags_Valid, epoch: 0 }];
        let _: () = msg_send![&*settings, setPixelFormat: kCVPixelFormatType_32BGRA];
        // 긁는 길(CGDisplayCreateImage)과 같다 — 뷰어에서는 자기 포인터가 보인다
        let _: () = msg_send![&*settings, setShowsCursor: false];
        let _: () = msg_send![&*settings, setQueueDepth: STREAM_QUEUE_DEPTH];
        if msg_send![&*settings, respondsToSelector: sel!(setCaptureResolution:)] {
            let _: () = msg_send![&*settings, setCaptureResolution: CAPTURE_RESOLUTION_BEST];
        }

        let stream: Allocated<AnyObject> = msg_send![screen_capture_kit_class(c"SCStream")?, alloc];
        let stream: Retained<AnyObject> = msg_send![stream, initWithFilter: &*filter, configuration: &*settings, delegate: receiver];
        let queue = Retained::from_raw(dispatch_queue_create(c"gpv-screen-stream".as_ptr(), std::ptr::null())).ok_or("the stream's queue was not made")?;
        let added: Result<(), Retained<NSError>> = msg_send![&*stream, addStreamOutput: receiver, type: STREAM_OUTPUT_SCREEN, sampleHandlerQueue: &*queue, error: _];
        added.map_err(|error| error_text(Retained::as_ptr(&error).cast_mut()))?;
        Ok(stream)
    }
}
