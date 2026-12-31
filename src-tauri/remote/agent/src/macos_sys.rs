//! macOS 호스트가 부르는 OS 함수(CoreGraphics · CoreFoundation · IOKit · 손쉬운 사용)의 C 선언 — 프레임워크를 직접 링크한다. 값과 이름은
//! SDK 헤더 그대로다. Objective-C 로만 부를 수 있는 것(ScreenCaptureKit)은 여기 없다 — `capture_macos_stream.rs` 가 objc2 로 부른다.
//!
//! `CGDisplayCreateImage` 는 macOS 14 에서 폐기 예정으로 표시됐지만 macOS 27.2 에서도 실행 중에 동작한다(2026-12-02 실측 — Retina
//! 3024×1964 한 장 약 26ms).

#![allow(non_upper_case_globals, non_snake_case, non_camel_case_types)]

use std::ffi::c_void;

pub(crate) type CGDirectDisplayID = u32;
pub(crate) type CGError = i32;
pub(crate) type CFTypeRef = *const c_void;
pub(crate) type CGImageRef = *const c_void;
pub(crate) type CGDataProviderRef = *const c_void;
pub(crate) type CFDataRef = *const c_void;
pub(crate) type CFStringRef = *const c_void;
pub(crate) type CFDictionaryRef = *const c_void;
pub(crate) type CGDisplayModeRef = *const c_void;
pub(crate) type CFArrayRef = *const c_void;
/// `CFIndex` = signed long.
pub(crate) type CFIndex = isize;
pub(crate) type CGEventRef = *mut c_void;
pub(crate) type CGEventSourceRef = *mut c_void;
pub(crate) type IOPMAssertionID = u32;
/// mach 포트 이름 — `io_object_t` · `io_connect_t` · `task_t` 가 다 이것이다.
pub(crate) type mach_port_t = u32;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CGPoint {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CGSize {
    pub(crate) width: f64,
    pub(crate) height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CGRect {
    pub(crate) origin: CGPoint,
    pub(crate) size: CGSize,
}

pub(crate) const kCGErrorSuccess: CGError = 0;
pub(crate) const kCGNullDirectDisplay: CGDirectDisplayID = 0;

// CGImage 의 바이트 배치: 리틀 엔디언 32비트 + 알파가 앞(= 메모리에서 B G R A).
pub(crate) const kCGBitmapByteOrderMask: u32 = 0x7000;
pub(crate) const kCGBitmapByteOrder32Little: u32 = 2 << 12;
pub(crate) const kCGBitmapAlphaInfoMask: u32 = 0x1f;
pub(crate) const kCGImageAlphaPremultipliedFirst: u32 = 2;
pub(crate) const kCGImageAlphaFirst: u32 = 4;
pub(crate) const kCGImageAlphaNoneSkipFirst: u32 = 6;

// CGEventType
pub(crate) const kCGEventLeftMouseDown: u32 = 1;
pub(crate) const kCGEventLeftMouseUp: u32 = 2;
pub(crate) const kCGEventRightMouseDown: u32 = 3;
pub(crate) const kCGEventRightMouseUp: u32 = 4;
pub(crate) const kCGEventMouseMoved: u32 = 5;
pub(crate) const kCGEventLeftMouseDragged: u32 = 6;
pub(crate) const kCGEventRightMouseDragged: u32 = 7;
pub(crate) const kCGEventOtherMouseDown: u32 = 25;
pub(crate) const kCGEventOtherMouseUp: u32 = 26;
pub(crate) const kCGEventOtherMouseDragged: u32 = 27;

// CGEventFlags
pub(crate) const kCGEventFlagMaskShift: u64 = 0x0002_0000;
pub(crate) const kCGEventFlagMaskControl: u64 = 0x0004_0000;
pub(crate) const kCGEventFlagMaskAlternate: u64 = 0x0008_0000;
pub(crate) const kCGEventFlagMaskCommand: u64 = 0x0010_0000;
pub(crate) const kCGEventFlagMaskAlphaShift: u64 = 0x0001_0000;

// CGEventField
pub(crate) const kCGMouseEventClickState: u32 = 1;
pub(crate) const kCGKeyboardEventAutorepeat: u32 = 8;

pub(crate) const kCGHIDEventTap: u32 = 0;
pub(crate) const kCGEventSourceStateHIDSystemState: i32 = 1;
pub(crate) const kCGScrollEventUnitLine: u32 = 1;

pub(crate) const kCFStringEncodingUTF8: u32 = 0x0800_0100;
pub(crate) const kIOPMAssertionLevelOn: u32 = 255;
pub(crate) const kIOReturnSuccess: i32 = 0;
/// `kIOMainPortDefault`(옛 이름 kIOMasterPortDefault) = MACH_PORT_NULL.
pub(crate) const kIOMainPortDefault: mach_port_t = 0;
// IOKit/hidsystem/IOHIDShared.h · IOHIDLib 의 값
pub(crate) const kIOHIDParamConnectType: u32 = 1;
pub(crate) const kIOHIDCapsLockState: i32 = 0x0000_0001;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub(crate) fn CGGetActiveDisplayList(max_displays: u32, active_displays: *mut CGDirectDisplayID, display_count: *mut u32) -> CGError;
    pub(crate) fn CGMainDisplayID() -> CGDirectDisplayID;
    pub(crate) fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    pub(crate) fn CGDisplayMirrorsDisplay(display: CGDirectDisplayID) -> CGDirectDisplayID;
    pub(crate) fn CGDisplayCopyDisplayMode(display: CGDirectDisplayID) -> CGDisplayModeRef;
    pub(crate) fn CGDisplayModeGetPixelWidth(mode: CGDisplayModeRef) -> usize;
    pub(crate) fn CGDisplayModeGetPixelHeight(mode: CGDisplayModeRef) -> usize;
    pub(crate) fn CGDisplayModeRelease(mode: CGDisplayModeRef);

    pub(crate) fn CGDisplayCreateImage(display: CGDirectDisplayID) -> CGImageRef;
    pub(crate) fn CGImageGetWidth(image: CGImageRef) -> usize;
    pub(crate) fn CGImageGetHeight(image: CGImageRef) -> usize;
    pub(crate) fn CGImageGetBytesPerRow(image: CGImageRef) -> usize;
    pub(crate) fn CGImageGetBitsPerPixel(image: CGImageRef) -> usize;
    pub(crate) fn CGImageGetBitmapInfo(image: CGImageRef) -> u32;
    pub(crate) fn CGImageGetDataProvider(image: CGImageRef) -> CGDataProviderRef;
    pub(crate) fn CGImageRelease(image: CGImageRef);
    pub(crate) fn CGDataProviderCopyData(provider: CGDataProviderRef) -> CFDataRef;

    pub(crate) fn CGPreflightScreenCaptureAccess() -> bool;
    pub(crate) fn CGRequestScreenCaptureAccess() -> bool;

    pub(crate) fn CGEventSourceCreate(state: i32) -> CGEventSourceRef;
    pub(crate) fn CGEventSourceFlagsState(state: i32) -> u64;
    pub(crate) fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    pub(crate) fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    pub(crate) fn CGEventCreateKeyboardEvent(source: CGEventSourceRef, keycode: u16, key_down: bool) -> CGEventRef;
    pub(crate) fn CGEventCreateMouseEvent(source: CGEventSourceRef, event_type: u32, location: CGPoint, button: u32) -> CGEventRef;
    pub(crate) fn CGEventCreateScrollWheelEvent(source: CGEventSourceRef, units: u32, wheel_count: u32, wheel1: i32, ...) -> CGEventRef;
    pub(crate) fn CGEventSetFlags(event: CGEventRef, flags: u64);
    pub(crate) fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    pub(crate) fn CGEventPost(tap: u32, event: CGEventRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(crate) fn CFRelease(cf: CFTypeRef);
    pub(crate) fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
    pub(crate) fn CFDataGetLength(data: CFDataRef) -> isize;
    pub(crate) fn CFStringCreateWithCString(alloc: *const c_void, c_str: *const std::ffi::c_char, encoding: u32) -> CFStringRef;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    pub(crate) fn IOPMAssertionCreateWithName(assertion_type: CFStringRef, level: u32, name: CFStringRef, id: *mut IOPMAssertionID) -> i32;
    pub(crate) fn IOPMAssertionRelease(id: IOPMAssertionID) -> i32;
    pub(crate) fn IOPMAssertionDeclareUserActivity(name: CFStringRef, user_type: u32, id: *mut IOPMAssertionID) -> i32;

    /// 돌려주는 사전은 `IOServiceGetMatchingService` 가 가져간다(놓지 않는다).
    pub(crate) fn IOServiceMatching(name: *const std::ffi::c_char) -> CFDictionaryRef;
    pub(crate) fn IOServiceGetMatchingService(main_port: mach_port_t, matching: CFDictionaryRef) -> mach_port_t;
    pub(crate) fn IOServiceOpen(service: mach_port_t, owning_task: mach_port_t, connect_type: u32, connect: *mut mach_port_t) -> i32;
    pub(crate) fn IOServiceClose(connect: mach_port_t) -> i32;
    pub(crate) fn IOObjectRelease(object: mach_port_t) -> i32;
    pub(crate) fn IOHIDSetModifierLockState(handle: mach_port_t, selector: i32, state: bool) -> i32;
}

// libSystem(기본 링크) — C 의 `mach_task_self()` 매크로가 읽는 전역이다.
extern "C" {
    pub(crate) static mach_task_self_: mach_port_t;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub(crate) fn AXIsProcessTrusted() -> bool;
    pub(crate) fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    pub(crate) static kAXTrustedCheckOptionPrompt: CFStringRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(crate) static kCFBooleanTrue: CFTypeRef;
    pub(crate) static kCFTypeDictionaryKeyCallBacks: c_void;
    pub(crate) static kCFTypeDictionaryValueCallBacks: c_void;
    pub(crate) fn CFDictionaryCreate(alloc: *const c_void, keys: *const CFTypeRef, values: *const CFTypeRef, count: isize, key_callbacks: *const c_void, value_callbacks: *const c_void) -> CFDictionaryRef;
    pub(crate) fn CFDictionaryGetValue(dictionary: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    pub(crate) fn CFBooleanGetValue(boolean: CFTypeRef) -> bool;
    pub(crate) fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub(crate) fn CFBooleanGetTypeID() -> usize;
}

// 원격 모니터 해상도 바꾸기(displays_macos.rs, 원격 도입 설계서 §10-Q). `CGDisplayCopyAllDisplayModes` 의 배열은 Copy 규칙(CFRelease),
// 그 안의 모드는 배열이 쥔 것(Get 규칙)이다. 모드의 Width 는 포인트, PixelWidth 는 픽셀이다 — 둘의 비가 배율이다.
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub(crate) fn CGDisplayCopyAllDisplayModes(display: CGDirectDisplayID, options: CFDictionaryRef) -> CFArrayRef;
    pub(crate) fn CGDisplayModeGetWidth(mode: CGDisplayModeRef) -> usize;
    pub(crate) fn CGDisplayModeGetRefreshRate(mode: CGDisplayModeRef) -> f64;
    pub(crate) fn CGDisplayModeIsUsableForDesktopGUI(mode: CGDisplayModeRef) -> bool;
    pub(crate) fn CGDisplaySetDisplayMode(display: CGDirectDisplayID, mode: CGDisplayModeRef, options: CFDictionaryRef) -> CGError;
    pub(crate) fn CGRestorePermanentDisplayConfiguration();
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(crate) fn CFArrayGetCount(array: CFArrayRef) -> CFIndex;
    pub(crate) fn CFArrayGetValueAtIndex(array: CFArrayRef, index: CFIndex) -> *const c_void;
}

// 세션 끝 잠금의 확인(desktop_macos.rs) — 이 세션의 화면이 잠겼는가(`CGSSessionScreenIsLocked`).
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub(crate) fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

// `--capture --encoder vt` 의 VideoToolbox H.264 인코더(h264_videotoolbox_macos.rs). 이름 · 인자 순서 · 폭은 SDK 헤더
// (VTCompressionSession.h · VTSession.h · VTErrors.h · VTCompressionProperties.h · CMTime.h · CMSampleBuffer.h · CMBlockBuffer.h ·
// CMFormatDescription.h · CVPixelBuffer.h · CVImageBuffer.h · CFNumber.h · CFArray.h) 그대로다. 이 개발기는 Mac 이 아니라 컴파일만 된다 —
// 선언이 틀리면 Mac 에서야 죽는다.
pub(crate) type OSStatus = i32;
/// MacTypes.h 의 `Boolean` = unsigned char(C99 `bool` 이 아니다).
pub(crate) type Boolean = u8;
pub(crate) type OSType = u32;
pub(crate) type CFAllocatorRef = *const c_void;
pub(crate) type CFNumberRef = *const c_void;
/// `CF_ENUM(CFIndex, CFNumberType)` — 32비트가 아니다.
pub(crate) type CFNumberType = CFIndex;
pub(crate) type CVReturn = i32;
pub(crate) type CVOptionFlags = u64;
pub(crate) type CVPixelBufferRef = *const c_void;
pub(crate) type CMSampleBufferRef = *const c_void;
pub(crate) type CMBlockBufferRef = *const c_void;
pub(crate) type CMFormatDescriptionRef = *const c_void;
/// FourCharCode.
pub(crate) type CMVideoCodecType = u32;
pub(crate) type VTCompressionSessionRef = *const c_void;
/// `CF_OPTIONS(UInt32, VTEncodeInfoFlags)`.
pub(crate) type VTEncodeInfoFlags = u32;
pub(crate) type VTCompressionOutputCallback =
    Option<unsafe extern "C" fn(output_callback_ref_con: *mut c_void, source_frame_ref_con: *mut c_void, status: OSStatus, info_flags: VTEncodeInfoFlags, sample_buffer: CMSampleBufferRef)>;

/// CMTime.h 는 `#pragma pack(push, 4)` 아래에 있다 — 크기 24, 정렬 4. 필드 자리는 자연 정렬과 같지만 정렬까지 헤더에 맞춘다.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct CMTime {
    pub(crate) value: i64,
    pub(crate) timescale: i32,
    pub(crate) flags: u32,
    pub(crate) epoch: i64,
}

pub(crate) const kCMTimeFlags_Valid: u32 = 1;
/// CoreMedia 가 내보내는 `kCMTimeInvalid` 와 같은 값(모든 필드 0)을 직접 만든다 — 값으로 넘기는 구조체라 전역을 읽을 까닭이 없다.
pub(crate) const kCMTimeInvalid: CMTime = CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 };
pub(crate) const kCMVideoCodecType_H264: CMVideoCodecType = u32::from_be_bytes(*b"avc1");
pub(crate) const kCVPixelFormatType_32BGRA: OSType = u32::from_be_bytes(*b"BGRA");
pub(crate) const kCVReturnSuccess: CVReturn = 0;
pub(crate) const kCVPixelBufferLock_ReadOnly: CVOptionFlags = 1;
pub(crate) const kVTEncodeInfo_FrameDropped: VTEncodeInfoFlags = 1 << 1;
pub(crate) const kCFNumberSInt64Type: CFNumberType = 4;

#[link(name = "VideoToolbox", kind = "framework")]
extern "C" {
    pub(crate) fn VTCompressionSessionCreate(
        allocator: CFAllocatorRef,
        width: i32,
        height: i32,
        codec_type: CMVideoCodecType,
        encoder_specification: CFDictionaryRef,
        source_image_buffer_attributes: CFDictionaryRef,
        compressed_data_allocator: CFAllocatorRef,
        output_callback: VTCompressionOutputCallback,
        output_callback_ref_con: *mut c_void,
        compression_session_out: *mut VTCompressionSessionRef,
    ) -> OSStatus;
    /// 첫 인자는 `VTSessionRef`(= CFTypeRef) — 압축 세션을 그대로 넘긴다.
    pub(crate) fn VTSessionSetProperty(session: CFTypeRef, property_key: CFStringRef, property_value: CFTypeRef) -> OSStatus;
    pub(crate) fn VTCompressionSessionPrepareToEncodeFrames(session: VTCompressionSessionRef) -> OSStatus;
    pub(crate) fn VTCompressionSessionEncodeFrame(
        session: VTCompressionSessionRef,
        image_buffer: CVPixelBufferRef,
        presentation_time_stamp: CMTime,
        duration: CMTime,
        frame_properties: CFDictionaryRef,
        source_frame_ref_con: *mut c_void,
        info_flags_out: *mut VTEncodeInfoFlags,
    ) -> OSStatus;
    pub(crate) fn VTCompressionSessionCompleteFrames(session: VTCompressionSessionRef, complete_until_presentation_time_stamp: CMTime) -> OSStatus;
    pub(crate) fn VTCompressionSessionInvalidate(session: VTCompressionSessionRef);

    pub(crate) static kVTCompressionPropertyKey_RealTime: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_AllowFrameReordering: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_ProfileLevel: CFStringRef;
    pub(crate) static kVTProfileLevel_H264_High_AutoLevel: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_H264EntropyMode: CFStringRef;
    pub(crate) static kVTH264EntropyMode_CABAC: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_AverageBitRate: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_DataRateLimits: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_MaxKeyFrameInterval: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_ExpectedFrameRate: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_ColorPrimaries: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_TransferFunction: CFStringRef;
    pub(crate) static kVTCompressionPropertyKey_YCbCrMatrix: CFStringRef;
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    pub(crate) fn CMSampleBufferDataIsReady(sbuf: CMSampleBufferRef) -> Boolean;
    pub(crate) fn CMSampleBufferGetDataBuffer(sbuf: CMSampleBufferRef) -> CMBlockBufferRef;
    /// 그림이 없는 표본이면 NULL. 표본이 쥔 것이다(Get 규칙).
    pub(crate) fn CMSampleBufferGetImageBuffer(sbuf: CMSampleBufferRef) -> CVPixelBufferRef;
    pub(crate) fn CMSampleBufferGetFormatDescription(sbuf: CMSampleBufferRef) -> CMFormatDescriptionRef;
    pub(crate) fn CMSampleBufferGetSampleAttachmentsArray(sbuf: CMSampleBufferRef, create_if_necessary: Boolean) -> CFArrayRef;
    pub(crate) fn CMBlockBufferGetDataLength(the_buffer: CMBlockBufferRef) -> usize;
    pub(crate) fn CMBlockBufferCopyDataBytes(the_source_buffer: CMBlockBufferRef, offset_to_data: usize, data_length: usize, destination: *mut c_void) -> OSStatus;
    /// 포인터 · 크기 · 개수 · 길이 접두 출력은 각각 NULL 이어도 된다(헤더의 CM_NULLABLE). 마지막은 C `int`.
    pub(crate) fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        video_desc: CMFormatDescriptionRef,
        parameter_set_index: usize,
        parameter_set_pointer_out: *mut *const u8,
        parameter_set_size_out: *mut usize,
        parameter_set_count_out: *mut usize,
        nal_unit_header_length_out: *mut i32,
    ) -> OSStatus;

    pub(crate) static kCMSampleAttachmentKey_NotSync: CFStringRef;
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    pub(crate) fn CVPixelBufferCreate(
        allocator: CFAllocatorRef,
        width: usize,
        height: usize,
        pixel_format_type: OSType,
        pixel_buffer_attributes: CFDictionaryRef,
        pixel_buffer_out: *mut CVPixelBufferRef,
    ) -> CVReturn;
    pub(crate) fn CVPixelBufferLockBaseAddress(pixel_buffer: CVPixelBufferRef, lock_flags: CVOptionFlags) -> CVReturn;
    pub(crate) fn CVPixelBufferUnlockBaseAddress(pixel_buffer: CVPixelBufferRef, unlock_flags: CVOptionFlags) -> CVReturn;
    pub(crate) fn CVPixelBufferGetBaseAddress(pixel_buffer: CVPixelBufferRef) -> *mut c_void;
    pub(crate) fn CVPixelBufferGetBytesPerRow(pixel_buffer: CVPixelBufferRef) -> usize;
    pub(crate) fn CVPixelBufferGetWidth(pixel_buffer: CVPixelBufferRef) -> usize;
    pub(crate) fn CVPixelBufferGetHeight(pixel_buffer: CVPixelBufferRef) -> usize;
    pub(crate) fn CVPixelBufferGetPixelFormatType(pixel_buffer: CVPixelBufferRef) -> OSType;

    pub(crate) static kCVImageBufferColorPrimaries_ITU_R_709_2: CFStringRef;
    pub(crate) static kCVImageBufferTransferFunction_ITU_R_709_2: CFStringRef;
    pub(crate) static kCVImageBufferYCbCrMatrix_ITU_R_709_2: CFStringRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(crate) fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub(crate) fn CFNumberCreate(allocator: CFAllocatorRef, the_type: CFNumberType, value_ptr: *const c_void) -> CFNumberRef;
    pub(crate) fn CFArrayCreate(allocator: CFAllocatorRef, values: *const *const c_void, num_values: CFIndex, call_backs: *const c_void) -> CFArrayRef;
    pub(crate) static kCFTypeArrayCallBacks: c_void;
    pub(crate) static kCFBooleanFalse: CFTypeRef;
}

// [한/영] = 시스템의 입력 소스 단축키(inject_macos.rs) — 그 단축키를 읽는다. 돌려주는 값은 Copy 규칙이다(CFRelease).
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(crate) fn CFPreferencesCopyAppValue(key: CFStringRef, application_id: CFStringRef) -> CFTypeRef;
    pub(crate) fn CFDictionaryGetTypeID() -> usize;
    pub(crate) fn CFArrayGetTypeID() -> usize;
    pub(crate) fn CFNumberGetTypeID() -> usize;
    pub(crate) fn CFNumberGetValue(number: CFNumberRef, the_type: CFNumberType, value_ptr: *mut c_void) -> Boolean;
}

/// `CFStringCreateWithCString` 으로 만든 문자열 — 놓을 때 `CFRelease`. None = 만들지 못했다.
pub(crate) struct OwnedCFString(pub(crate) CFStringRef);

impl OwnedCFString {
    pub(crate) fn new(text: &std::ffi::CStr) -> Option<Self> {
        // SAFETY: NUL 로 끝나는 UTF-8 을 넘긴다 — 실패하면 NULL 이다.
        let string = unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), kCFStringEncodingUTF8) };
        (!string.is_null()).then_some(Self(string))
    }
}

impl Drop for OwnedCFString {
    fn drop(&mut self) {
        // SAFETY: `new` 가 만든 Create 규칙의 객체를 한 번 놓는다.
        unsafe { CFRelease(self.0) };
    }
}

/// 화면 기록 권한이 있는가 — 없으면 `CGDisplayCreateImage` 가 바탕화면 · 메뉴 막대만 담은 그림을 돌려준다(창이 빠진다).
pub(crate) fn screen_capture_is_allowed() -> bool {
    // SAFETY: 인자 없는 질의다.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// 손쉬운 사용 권한이 있는가 — 없으면 `CGEventPost` 의 입력이 조용히 버려진다.
pub(crate) fn input_injection_is_allowed() -> bool {
    // SAFETY: 인자 없는 질의다.
    unsafe { AXIsProcessTrusted() }
}

/// 두 권한의 허용 창을 띄운다(이미 허용됐거나 한 번 거절된 권한은 OS 가 다시 묻지 않는다 — 시스템 설정에서 켠다).
/// 권한은 이 도우미가 아니라 띄운 앱(Gitpervisor)에 붙는다 — macOS 는 자식 프로세스의 권한을 책임 앱으로 묻는다.
pub(crate) fn ask_for_missing_permissions(screen: bool, input: bool) {
    if screen {
        // SAFETY: 인자 없는 요청이다(창은 OS 가 띄운다).
        unsafe { CGRequestScreenCaptureAccess() };
    }
    if input {
        // SAFETY: 키 · 값 하나짜리 사전을 만들어 넘기고 놓는다. 두 상수는 프레임워크가 가진 전역이다.
        unsafe {
            let keys = [kAXTrustedCheckOptionPrompt as CFTypeRef];
            let values = [kCFBooleanTrue];
            let options = CFDictionaryCreate(std::ptr::null(), keys.as_ptr(), values.as_ptr(), 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            if !options.is_null() {
                AXIsProcessTrustedWithOptions(options);
                CFRelease(options);
            }
        }
    }
}
