//! `--capture --encoder vt`: macOS 의 VideoToolbox H.264 인코더. 모든 Mac 에 있고 OS 라이선스로 덮이며 받을 것이 없어서, Cisco OpenH264
//! (h264_openh264.rs)를 받기 전에도 · 그것을 로드하지 않는 권한 있는 프로세스(로그인 창의 LaunchDaemon · LaunchAgent)에서도 쓴다.
//! 후보 순서는 이것 → OpenH264(capture_args.rs). 하드웨어 인코더가 없으면 VideoToolbox 가 스스로 Apple 의 소프트웨어 인코더를 고른다.
//!
//! VideoToolbox 는 비동기(출력 콜백)지만 `BgraH264Encoder` 는 "한 장 넣고 그 장을 받는다"다 — 넣을 때마다
//! `VTCompressionSessionCompleteFrames` 로 그 장의 콜백이 끝날 때까지 기다린다.
//!
//! 순수 함수(비트레이트 값 · 길이 접두 NAL → Annex B · 행 복사)는 어느 OS 의 테스트 빌드에서나 돈다 — 세션 · FFI 만 macOS 다.
//! [미실측] 이 파일의 세션 부분은 Mac 에서 돌려 본 적이 없다(개발기가 Windows) — 실기 항목은 DOCS/remote-native-capture-design.md §3.1.

/// VideoToolbox 에 거는 비트레이트(`kVTCompressionPropertyKey_AverageBitRate` · `_DataRateLimits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VideoToolboxRateControl {
    average_bps: i64,
    /// 1초 구간에 넘지 않을 바이트 — 단의 상한(`max_kbps`) 그대로다.
    limit_bytes_per_second: i64,
}

/// 하드웨어 MFT 경로(`mf_hardware_rate_control` — 평균 3/4 · 최대 = 단의 상한)와 같은 비율. VideoToolbox 의 평균은 목표일 뿐 상한이
/// 아니라서 상한은 `DataRateLimits` 의 1초 구간으로 건다. [미실측] 상한이 실제로 지켜지는지는 Mac 에서 잰다.
fn videotoolbox_rate_control(max_kbps: u32) -> VideoToolboxRateControl {
    let max_bps = i64::from(max_kbps) * 1000;
    VideoToolboxRateControl { average_bps: max_bps / 4 * 3, limit_bytes_per_second: max_bps / 8 }
}

/// 키프레임 간격 — 실행 머리의 IDR 하나뿐이다(OpenH264 · MF 경로와 같은 무한 GOP). 0 은 "인코더가 고른다"라 쓰지 않는다.
#[cfg(target_os = "macos")]
const VIDEOTOOLBOX_MAX_KEY_FRAME_INTERVAL: i64 = i32::MAX as i64;
/// 키프레임 간격(초) — 0 = 제한 없음(헤더의 기본값과 같지만 명시한다).
#[cfg(target_os = "macos")]
const VIDEOTOOLBOX_MAX_KEY_FRAME_INTERVAL_SECONDS: i64 = 0;

/// VideoToolbox 의 샘플(길이 접두 NAL — AVCC)을 Annex B 로 `annexb` 뒤에 붙인다. `parameter_sets`(키프레임이면 형식 설명의 SPS · PPS)를
/// 그 앞에 둔다. 길이 접두가 1 · 2 · 4바이트가 아니거나 사슬이 샘플 끝과 맞지 않으면 거절한다 — 잘린 NAL 을 뷰어에 보내지 않는다.
fn videotoolbox_avcc_to_annexb(avcc: &[u8], nal_length_bytes: usize, parameter_sets: &[&[u8]], annexb: &mut Vec<u8>) -> Result<(), String> {
    const START_CODE: [u8; 4] = [0, 0, 0, 1];
    if !matches!(nal_length_bytes, 1 | 2 | 4) {
        return Err(format!("VideoToolbox declared a {nal_length_bytes} byte NAL length prefix"));
    }
    for set in parameter_sets {
        annexb.extend(START_CODE);
        annexb.extend_from_slice(set);
    }
    let mut rest = avcc;
    while !rest.is_empty() {
        let broken = || format!("a VideoToolbox sample of {} bytes breaks its NAL length chain at byte {}", avcc.len(), avcc.len() - rest.len());
        let (prefix, after_prefix) = rest.split_at_checked(nal_length_bytes).ok_or_else(broken)?;
        let length = prefix.iter().fold(0usize, |length, byte| length << 8 | usize::from(*byte));
        let (nal, after_nal) = after_prefix.split_at_checked(length).ok_or_else(broken)?;
        // 길이 0 인 NAL 은 싣는 것이 없다 — 시작 코드만 남기지 않는다
        if !nal.is_empty() {
            annexb.extend(START_CODE);
            annexb.extend_from_slice(nal);
        }
        rest = after_nal;
    }
    Ok(())
}

/// 행 간격 없는 BGRA(`row_bytes` = 폭 × 4)를 행 간격 `target_stride` 의 픽셀 버퍼로 옮긴다 — CoreVideo 는 행 끝을 정렬하려고
/// 폭 × 4 보다 넓게 잡을 수 있다. `target` 은 마지막 행의 끝까지다.
fn copy_bgra_rows(source: &[u8], row_bytes: usize, target: &mut [u8], target_stride: usize) {
    for (source_row, target_row) in source.chunks_exact(row_bytes).zip(target.chunks_mut(target_stride)) {
        target_row[..row_bytes].copy_from_slice(source_row);
    }
}

#[cfg(target_os = "macos")]
use crate::macos_sys::*;
#[cfg(target_os = "macos")]
use crate::native_capture::BgraH264Encoder;
#[cfg(target_os = "macos")]
use std::ffi::c_void;

/// 출력 콜백이 채우는 것 — 콜백은 VideoToolbox 의 스레드에서 불릴 수 있어 잠가 둔다. 넣는 쪽이 장마다 비우고 읽는다.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct VideoToolboxOutput {
    annexb: Vec<u8>,
    /// 이 장에 나온 그림 수.
    pictures: u32,
    /// 첫 오류 하나(콜백의 OSStatus · 깨진 샘플 · 패닉).
    problem: Option<String>,
}

/// 만든 CF 객체(또는 붙잡은 상수) 하나 — 놓을 때 `CFRelease`.
#[cfg(target_os = "macos")]
struct OwnedCFType(CFTypeRef);

#[cfg(target_os = "macos")]
impl OwnedCFType {
    /// Create 규칙으로 받은 것. NULL = 만들지 못했다.
    fn created(object: CFTypeRef, what: &str) -> Result<Self, String> {
        if object.is_null() {
            return Err(format!("{what} could not be made"));
        }
        Ok(Self(object))
    }

    /// 프레임워크의 상수(CFString · CFBoolean) — 붙잡아 다른 값과 같이 놓게 한다.
    fn constant(object: CFTypeRef) -> Self {
        // SAFETY: 프레임워크가 내보낸 살아 있는 CF 상수다. 붙잡은 만큼 Drop 이 놓는다.
        Self(unsafe { CFRetain(object) })
    }

    fn number(value: i64) -> Result<Self, String> {
        // SAFETY: 값은 이 호출 동안 사는 지역 변수이고 형(SInt64)과 크기가 맞다.
        Self::created(unsafe { CFNumberCreate(std::ptr::null(), kCFNumberSInt64Type, std::ptr::addr_of!(value).cast()) }, "a CFNumber")
    }
}

#[cfg(target_os = "macos")]
impl Drop for OwnedCFType {
    fn drop(&mut self) {
        // SAFETY: `created` · `constant` 가 쥔 참조를 한 번 놓는다.
        unsafe { CFRelease(self.0) };
    }
}

#[cfg(target_os = "macos")]
struct VideoToolboxProperty {
    name: &'static str,
    key: CFStringRef,
    value: OwnedCFType,
    /// 거절되면 열지 않는다 — 비트레이트를 못 걸면 단의 상한을 지킬 수 없다.
    required: bool,
}

#[cfg(target_os = "macos")]
fn videotoolbox_session_properties(fps: u32, max_kbps: u32) -> Result<Vec<VideoToolboxProperty>, String> {
    let rate = videotoolbox_rate_control(max_kbps);
    let property = |name, key, value, required| VideoToolboxProperty { name, key, value, required };
    let one_second_limit = {
        let (bytes, seconds) = (OwnedCFType::number(rate.limit_bytes_per_second)?, OwnedCFType::number(1)?);
        let values = [bytes.0, seconds.0];
        // SAFETY: 두 값은 이 호출 동안 산다 — 배열이 CFType 콜백으로 붙잡는다.
        OwnedCFType::created(unsafe { CFArrayCreate(std::ptr::null(), values.as_ptr(), 2, &kCFTypeArrayCallBacks) }, "the DataRateLimits array")?
    };
    // SAFETY: 아래 상수는 전부 프레임워크가 내보낸 전역 CFString · CFBoolean 이다(읽기만 한다).
    let properties = unsafe {
        vec![
            property("RealTime", kVTCompressionPropertyKey_RealTime, OwnedCFType::constant(kCFBooleanTrue), false),
            // B 프레임 없이 넣은 순서대로 낸다 — `encode_pixel_buffer` 의 "한 장 넣고 그 장을 받는다"가 이것에 기댄다.
            property("AllowFrameReordering", kVTCompressionPropertyKey_AllowFrameReordering, OwnedCFType::constant(kCFBooleanFalse), false),
            property("ProfileLevel", kVTCompressionPropertyKey_ProfileLevel, OwnedCFType::constant(kVTProfileLevel_H264_High_AutoLevel), false),
            property("H264EntropyMode", kVTCompressionPropertyKey_H264EntropyMode, OwnedCFType::constant(kVTH264EntropyMode_CABAC), false),
            property("AverageBitRate", kVTCompressionPropertyKey_AverageBitRate, OwnedCFType::number(rate.average_bps)?, true),
            property("DataRateLimits", kVTCompressionPropertyKey_DataRateLimits, one_second_limit, false),
            property("MaxKeyFrameInterval", kVTCompressionPropertyKey_MaxKeyFrameInterval, OwnedCFType::number(VIDEOTOOLBOX_MAX_KEY_FRAME_INTERVAL)?, false),
            property("MaxKeyFrameIntervalDuration", kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, OwnedCFType::number(VIDEOTOOLBOX_MAX_KEY_FRAME_INTERVAL_SECONDS)?, false),
            property("ExpectedFrameRate", kVTCompressionPropertyKey_ExpectedFrameRate, OwnedCFType::number(i64::from(fps))?, false),
            // 화면(sRGB)은 BT.709 원색 · 전달 특성이다. 행렬도 BT.709 — VUI 에 그렇게 적혀야 뷰어(WebCodecs)가 색을 맞게 되돌린다.
            property("ColorPrimaries", kVTCompressionPropertyKey_ColorPrimaries, OwnedCFType::constant(kCVImageBufferColorPrimaries_ITU_R_709_2), false),
            property("TransferFunction", kVTCompressionPropertyKey_TransferFunction, OwnedCFType::constant(kCVImageBufferTransferFunction_ITU_R_709_2), false),
            property("YCbCrMatrix", kVTCompressionPropertyKey_YCbCrMatrix, OwnedCFType::constant(kCVImageBufferYCbCrMatrix_ITU_R_709_2), false),
        ]
    };
    Ok(properties)
}

/// 샘플의 첫 첨부 사전에 `NotSync = true` 가 없으면 키프레임이다(첨부가 없으면 키프레임 — ffmpeg videotoolboxenc 와 같은 판정).
///
/// # Safety
/// `sample` 은 콜백이 받은 살아 있는 샘플이다.
#[cfg(target_os = "macos")]
unsafe fn videotoolbox_sample_is_keyframe(sample: CMSampleBufferRef) -> bool {
    let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, 0);
    if attachments.is_null() || CFArrayGetCount(attachments) == 0 {
        return true;
    }
    let first = CFArrayGetValueAtIndex(attachments, 0);
    let not_sync = CFDictionaryGetValue(first, kCMSampleAttachmentKey_NotSync);
    !(!not_sync.is_null() && CFGetTypeID(not_sync) == CFBooleanGetTypeID() && CFBooleanGetValue(not_sync))
}

/// 콜백 하나를 `annexb` 뒤에 붙인다. Ok(true) = 그림 하나, Ok(false) = 이 장은 버려졌다(레이트 컨트롤 — 건너뛴 장과 같이 본다).
///
/// # Safety
/// `sample` 은 NULL 이거나 콜백이 받은 살아 있는 샘플이다.
#[cfg(target_os = "macos")]
unsafe fn append_videotoolbox_sample(status: OSStatus, info_flags: VTEncodeInfoFlags, sample: CMSampleBufferRef, annexb: &mut Vec<u8>) -> Result<bool, String> {
    if status != 0 {
        return Err(format!("VideoToolbox failed to encode a frame (OSStatus {status})"));
    }
    if info_flags & kVTEncodeInfo_FrameDropped != 0 || sample.is_null() {
        return Ok(false);
    }
    if CMSampleBufferDataIsReady(sample) == 0 {
        return Err("VideoToolbox returned a sample whose data is not ready".to_string());
    }
    let format = CMSampleBufferGetFormatDescription(sample);
    if format.is_null() {
        return Err("VideoToolbox returned a sample without a format description".to_string());
    }
    let (mut set_count, mut nal_length_bytes) = (0usize, 0i32);
    let described = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, 0, std::ptr::null_mut(), std::ptr::null_mut(), &mut set_count, &mut nal_length_bytes);
    if described != 0 {
        return Err(format!("CMVideoFormatDescriptionGetH264ParameterSetAtIndex failed (OSStatus {described})"));
    }
    let mut parameter_sets = Vec::new();
    if videotoolbox_sample_is_keyframe(sample) {
        for index in 0..set_count {
            let (mut set, mut size) = (std::ptr::null::<u8>(), 0usize);
            let got = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, index, &mut set, &mut size, std::ptr::null_mut(), std::ptr::null_mut());
            if got != 0 || set.is_null() {
                return Err(format!("the H.264 parameter set {index} of {set_count} could not be read (OSStatus {got})"));
            }
            // 형식 설명이 쥔 바이트다 — 샘플이 사는 이 콜백 동안 유효하다.
            let set = std::slice::from_raw_parts(set, size);
            // VideoToolbox 는 재정렬을 꺼도 SPS 에 적지 않는다 — 적지 않으면 뷰어의 디코더가 여러 장을 쥐고 늦게 내놓는다
            parameter_sets.push(gpv_remote_core::avc::sps_declaring_no_frame_reordering(set).unwrap_or_else(|| set.to_vec()));
        }
        if parameter_sets.is_empty() {
            return Err("VideoToolbox returned a keyframe without SPS/PPS".to_string());
        }
    }
    let block = CMSampleBufferGetDataBuffer(sample);
    if block.is_null() {
        return Err("VideoToolbox returned a sample without data".to_string());
    }
    let length = CMBlockBufferGetDataLength(block);
    let mut avcc = vec![0u8; length];
    let copied = CMBlockBufferCopyDataBytes(block, 0, length, avcc.as_mut_ptr().cast());
    if copied != 0 {
        return Err(format!("CMBlockBufferCopyDataBytes({length} bytes) failed (OSStatus {copied})"));
    }
    let nal_length_bytes = usize::try_from(nal_length_bytes).map_err(|_| format!("VideoToolbox declared a {nal_length_bytes} byte NAL length prefix"))?;
    let parameter_sets: Vec<&[u8]> = parameter_sets.iter().map(Vec::as_slice).collect();
    videotoolbox_avcc_to_annexb(&avcc, nal_length_bytes, &parameter_sets, annexb)?;
    Ok(true)
}

/// `VTCompressionSessionCreate` 에 넘기는 출력 콜백. 패닉은 FFI 경계를 넘기지 않고 오류로 적는다.
#[cfg(target_os = "macos")]
extern "C" fn videotoolbox_output_callback(refcon: *mut c_void, _source_frame_refcon: *mut c_void, status: OSStatus, info_flags: VTEncodeInfoFlags, sample: CMSampleBufferRef) {
    // SAFETY: refcon 은 세션을 만들 때 넘긴 `VideoToolboxH264Encoder::output` 상자다 — 세션을 Invalidate 한 뒤에야 놓는다(Drop).
    let output = unsafe { &*refcon.cast::<std::sync::Mutex<VideoToolboxOutput>>() };
    let mut output = output.lock().unwrap_or_else(|e| e.into_inner());
    let output = &mut *output;
    // SAFETY: VideoToolbox 가 이 콜백 동안 살아 있는 샘플(또는 NULL)을 준다.
    let appended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe { append_videotoolbox_sample(status, info_flags, sample, &mut output.annexb) }));
    match appended {
        Ok(Ok(true)) => output.pictures += 1,
        Ok(Ok(false)) => {}
        Ok(Err(problem)) => {
            output.problem.get_or_insert(problem);
        }
        Err(_) => {
            output.problem.get_or_insert_with(|| "the VideoToolbox output callback panicked".to_string());
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) struct VideoToolboxH264Encoder {
    session: VTCompressionSessionRef,
    /// 넣을 그림 — 이 인코더가 만든 버퍼다(빌린 슬라이스를 감싸지 않는다: VideoToolbox 가 호출 뒤에도 쥘 수 있다). 장마다 다시 쓴다:
    /// `CompleteFrames` 가 돌아오면 그 장은 다 끝났다. 마지막 그림이 그대로 남아 보정 장(`encode_last_picture`)이 이것을 다시 넣는다.
    pixel_buffer: CVPixelBufferRef,
    /// 출력 콜백의 refcon. 세션보다 오래 살아야 한다 — 필드 순서상 Drop 본문(Invalidate · CFRelease) 뒤에 놓인다.
    output: Box<std::sync::Mutex<VideoToolboxOutput>>,
    width: usize,
    height: usize,
    frame_duration: CMTime,
    /// 마지막으로 넣은 표시 시각(ms) — VideoToolbox 는 같거나 되돌아간 시각을 거절한다.
    last_pts_ms: Option<i64>,
    annexb: Vec<u8>,
}

#[cfg(target_os = "macos")]
impl VideoToolboxH264Encoder {
    pub(crate) fn open(width: u32, height: u32, fps: u32, max_kbps: u32) -> Result<Self, String> {
        if width % 2 != 0 || height % 2 != 0 || width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(format!("VideoToolbox cannot encode a {width}x{height} picture"));
        }
        let output = Box::new(std::sync::Mutex::new(VideoToolboxOutput::default()));
        let refcon = std::ptr::from_ref(&*output).cast_mut().cast::<c_void>();
        let mut session = std::ptr::null();
        // SAFETY: 출력 포인터는 지역 변수다. refcon 은 아래 `Self` 가 세션과 같이 쥐고 Drop 에서 세션을 먼저 내린다.
        let created = unsafe {
            VTCompressionSessionCreate(
                std::ptr::null(),
                width as i32,
                height as i32,
                kCMVideoCodecType_H264,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                Some(videotoolbox_output_callback),
                refcon,
                &mut session,
            )
        };
        if created != 0 || session.is_null() {
            return Err(format!("VTCompressionSessionCreate(H.264 {width}x{height}) failed (OSStatus {created})"));
        }
        // 여기부터의 실패는 `encoder` 의 Drop 이 세션을 내린다.
        let mut encoder = Self {
            session,
            pixel_buffer: std::ptr::null(),
            output,
            width: width as usize,
            height: height as usize,
            frame_duration: CMTime { value: 1, timescale: fps.clamp(1, i32::MAX as u32) as i32, flags: kCMTimeFlags_Valid, epoch: 0 },
            last_pts_ms: None,
            annexb: Vec::new(),
        };
        let mut refused = Vec::new();
        for property in videotoolbox_session_properties(fps, max_kbps)? {
            // SAFETY: 살아 있는 세션에 프레임워크의 키와 살아 있는 값을 넘긴다(세션이 값을 붙잡는다).
            let status = unsafe { VTSessionSetProperty(encoder.session, property.key, property.value.0) };
            if status == 0 {
                continue;
            }
            if property.required {
                return Err(format!("VideoToolbox refused {} (OSStatus {status}), so it cannot keep the {max_kbps} kbps cap", property.name));
            }
            refused.push(format!("{} (OSStatus {status})", property.name));
        }
        if !refused.is_empty() {
            agent_log!("capture: VideoToolbox refused {refused:?}; continuing without them");
        }
        // SAFETY: 살아 있는 세션이다.
        let prepared = unsafe { VTCompressionSessionPrepareToEncodeFrames(encoder.session) };
        if prepared != 0 {
            return Err(format!("VTCompressionSessionPrepareToEncodeFrames failed (OSStatus {prepared})"));
        }
        let mut pixel_buffer = std::ptr::null();
        // SAFETY: 출력 포인터는 지역 변수다 — 받은 버퍼는 곧바로 `encoder` 가 쥔다(Drop 이 놓는다).
        let made = unsafe { CVPixelBufferCreate(std::ptr::null(), encoder.width, encoder.height, kCVPixelFormatType_32BGRA, std::ptr::null(), &mut pixel_buffer) };
        if made != kCVReturnSuccess || pixel_buffer.is_null() {
            return Err(format!("CVPixelBufferCreate(BGRA {width}x{height}) failed (CVReturn {made})"));
        }
        encoder.pixel_buffer = pixel_buffer;
        // 첫 `encode_bgra` 전의 보정 장도 정해진 그림(검정)이다.
        encoder.write_pixels(|pixels, _| pixels.fill(0))?;
        agent_log!("capture: VideoToolbox H.264 encoder opened at {width}x{height} {fps}fps, peak {max_kbps} kbps");
        Ok(encoder)
    }

    /// 픽셀 버퍼를 잠그고 `write(마지막 행 끝까지의 바이트, 행 간격)` 를 부른 뒤 푼다.
    fn write_pixels(&mut self, write: impl FnOnce(&mut [u8], usize)) -> Result<(), String> {
        let row_bytes = self.width * 4;
        // SAFETY: 이 인코더가 만든 살아 있는 버퍼다. 아래 Unlock 까지 쓴다.
        let locked = unsafe { CVPixelBufferLockBaseAddress(self.pixel_buffer, 0) };
        if locked != kCVReturnSuccess {
            return Err(format!("CVPixelBufferLockBaseAddress failed (CVReturn {locked})"));
        }
        // SAFETY: 잠근 버퍼의 질의다.
        let (base, stride) = unsafe { (CVPixelBufferGetBaseAddress(self.pixel_buffer), CVPixelBufferGetBytesPerRow(self.pixel_buffer)) };
        let written = if base.is_null() || stride < row_bytes {
            Err(format!("the BGRA pixel buffer has no memory or a {stride} byte row for a {}x{} picture", self.width, self.height))
        } else {
            // SAFETY: 잠근 비평면 버퍼는 행 간격 × 높이를 담는다 — 마지막 행은 폭 × 4 까지만 본다. Unlock 전까지만 쓴다.
            write(unsafe { std::slice::from_raw_parts_mut(base.cast::<u8>(), stride * (self.height - 1) + row_bytes) }, stride);
            Ok(())
        };
        // SAFETY: 위에서 잠근 버퍼를 한 번 푼다.
        let unlocked = unsafe { CVPixelBufferUnlockBaseAddress(self.pixel_buffer, 0) };
        written?;
        if unlocked != kCVReturnSuccess {
            return Err(format!("CVPixelBufferUnlockBaseAddress failed (CVReturn {unlocked})"));
        }
        Ok(())
    }

    /// 픽셀 버퍼를 한 장으로 넣고 그 장이 나올 때까지 기다린다.
    fn encode_pixel_buffer(&mut self, ts_ms: u32) -> Result<&[u8], String> {
        {
            let mut output = self.output.lock().unwrap_or_else(|e| e.into_inner());
            output.annexb.clear();
            output.pictures = 0;
            output.problem = None;
        }
        // 32비트 ms 가 49일 뒤 되돌아가도 · 같은 ms 에 두 장이 와도 늘어나는 시각을 준다.
        let pts_ms = self.last_pts_ms.map_or(i64::from(ts_ms), |last| i64::from(ts_ms).max(last + 1));
        self.last_pts_ms = Some(pts_ms);
        let pts = CMTime { value: pts_ms, timescale: 1000, flags: kCMTimeFlags_Valid, epoch: 0 };
        let mut info_flags = 0;
        // SAFETY: 살아 있는 세션 · 버퍼와 값 인자다. 콜백이 이 호출 안에서 돌아도 잠금을 쥐고 있지 않다.
        let encoded = unsafe { VTCompressionSessionEncodeFrame(self.session, self.pixel_buffer, pts, self.frame_duration, std::ptr::null(), std::ptr::null_mut(), &mut info_flags) };
        if encoded != 0 {
            return Err(format!("VTCompressionSessionEncodeFrame failed (OSStatus {encoded})"));
        }
        // 시각이 숫자가 아니면(kCMTimeInvalid) 밀린 장을 전부 내보낸 뒤 돌아온다 — 이 장의 콜백이 끝났다.
        // SAFETY: 살아 있는 세션이다.
        let completed = unsafe { VTCompressionSessionCompleteFrames(self.session, kCMTimeInvalid) };
        if completed != 0 {
            return Err(format!("VTCompressionSessionCompleteFrames failed (OSStatus {completed})"));
        }
        let mut output = self.output.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(problem) = output.problem.take() {
            return Err(problem);
        }
        // 한 FLV 태그에 그림 둘을 담을 수 없다 — 프레임 재정렬이 꺼지지 않았다. 감독 루프가 다음 후보로 간다.
        if output.pictures > 1 {
            return Err(format!("VideoToolbox returned {} pictures for one input — frame reordering is not off", output.pictures));
        }
        std::mem::swap(&mut self.annexb, &mut output.annexb);
        drop(output);
        Ok(&self.annexb)
    }
}

#[cfg(target_os = "macos")]
impl BgraH264Encoder for VideoToolboxH264Encoder {
    fn encode_bgra(&mut self, bgra: &[u8], ts_ms: u32) -> Result<&[u8], String> {
        let row_bytes = self.width * 4;
        if bgra.len() != row_bytes * self.height {
            return Err(format!("a {}x{} frame needs {} BGRA bytes, got {}", self.width, self.height, row_bytes * self.height, bgra.len()));
        }
        self.write_pixels(|pixels, stride| copy_bgra_rows(bgra, row_bytes, pixels, stride))?;
        self.encode_pixel_buffer(ts_ms)
    }

    /// 아무것도 안 나오면 빈 슬라이스(레이트 컨트롤이 버린 장과 같이 본다).
    fn encode_last_picture(&mut self, ts_ms: u32) -> Result<&[u8], String> {
        self.encode_pixel_buffer(ts_ms)
    }
}

#[cfg(target_os = "macos")]
impl Drop for VideoToolboxH264Encoder {
    fn drop(&mut self) {
        // SAFETY: Invalidate 뒤로는 콜백이 오지 않는다 — 그다음 세션 · 버퍼를 한 번씩 놓고, refcon 상자는 이 본문 뒤에 필드로 놓인다.
        unsafe {
            VTCompressionSessionInvalidate(self.session);
            CFRelease(self.session);
            if !self.pixel_buffer.is_null() {
                CFRelease(self.pixel_buffer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_follows_the_rungs_cap_like_the_hardware_mft() {
        assert_eq!(videotoolbox_rate_control(8_000), VideoToolboxRateControl { average_bps: 6_000_000, limit_bytes_per_second: 1_000_000 });
        assert_eq!(videotoolbox_rate_control(1_500), VideoToolboxRateControl { average_bps: 1_125_000, limit_bytes_per_second: 187_500 });
        // 직결 최고 상한(16000k)도 넘치지 않는다
        assert_eq!(videotoolbox_rate_control(u32::MAX).limit_bytes_per_second, i64::from(u32::MAX) * 125);
    }

    #[test]
    fn length_prefixed_nals_become_annexb_with_the_parameter_sets_in_front() {
        let (sps, pps): (&[u8], &[u8]) = (&[0x67, 0x64, 0x00, 0x1f], &[0x68, 0xee]);
        let idr: &[u8] = &[0x65, 0x88, 0x84];
        let sei: &[u8] = &[0x06, 0x05];
        let expected = [&[0, 0, 0, 1][..], sps, &[0, 0, 0, 1], pps, &[0, 0, 0, 1], sei, &[0, 0, 0, 1], idr].concat();
        for nal_length_bytes in [1usize, 2, 4] {
            let prefix = |nal: &[u8]| (nal.len() as u32).to_be_bytes()[4 - nal_length_bytes..].to_vec();
            let avcc = [prefix(sei), sei.to_vec(), prefix(idr), idr.to_vec()].concat();
            let mut annexb = vec![0xaa];
            videotoolbox_avcc_to_annexb(&avcc, nal_length_bytes, &[sps, pps], &mut annexb).unwrap();
            // 앞에 있던 것은 그대로 두고 뒤에 붙인다
            assert_eq!(annexb, [&[0xaa][..], &expected].concat(), "{nal_length_bytes} byte prefix");
        }
        // P 장: 파라미터 셋 없이 · 길이 0 인 NAL 은 시작 코드도 남기지 않는다
        let mut annexb = Vec::new();
        videotoolbox_avcc_to_annexb(&[0, 0, 0, 2, 0x41, 0x9a, 0, 0, 0, 0], 4, &[], &mut annexb).unwrap();
        assert_eq!(annexb, [0, 0, 0, 1, 0x41, 0x9a]);
        // 빈 샘플은 아무것도 붙이지 않는다
        videotoolbox_avcc_to_annexb(&[], 4, &[], &mut annexb).unwrap();
        assert_eq!(annexb.len(), 6);
    }

    #[test]
    fn a_truncated_or_odd_sample_is_refused() {
        let mut annexb = Vec::new();
        // 길이가 샘플 끝을 넘는다 · 접두가 잘렸다
        assert!(videotoolbox_avcc_to_annexb(&[0, 0, 0, 5, 0x41, 0x9a], 4, &[], &mut annexb).unwrap_err().contains("at byte 0"));
        assert!(videotoolbox_avcc_to_annexb(&[0, 0, 0, 1, 0x41, 0, 0], 4, &[], &mut annexb).unwrap_err().contains("at byte 5"));
        assert!(videotoolbox_avcc_to_annexb(&[0, 3, 0x41, 0x9a], 2, &[], &mut annexb).is_err());
        // avcC 가 허용하지 않는 접두 크기
        for odd in [0, 3, 5] {
            assert!(videotoolbox_avcc_to_annexb(&[0, 0, 0, 1, 0x41], odd, &[], &mut annexb).unwrap_err().contains("NAL length prefix"), "{odd}");
        }
    }

    #[test]
    fn rows_are_copied_into_a_wider_pixel_buffer_without_touching_the_padding() {
        // 2×2 그림, 행 간격 12바이트(4바이트 덧붙임)
        let source: Vec<u8> = (1..=16).collect();
        let mut target = vec![0xee; 12 + 8];
        copy_bgra_rows(&source, 8, &mut target, 12);
        assert_eq!(target, [&source[..8], &[0xee; 4], &source[8..]].concat());
        // 덧붙임이 없으면 그대로
        let mut tight = vec![0; 16];
        copy_bgra_rows(&source, 8, &mut tight, 8);
        assert_eq!(tight, source);
    }

    /// 실제 VideoToolbox 가 우리 계약대로 도는가: 넣은 장마다 그 장 하나가 곧바로 나오고(첫 장도), 첫 장은 SPS · PPS 를 실은 IDR,
    /// 그 뒤로는 IDR 이 없다(무한 GOP). 버려진 장 · 빈 보정 장도 센다. 화면을 잡지 않는다 — 어느 Mac · macOS 러너에서나 돈다.
    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_returns_each_picture_at_once_with_one_idr_at_the_head() {
        use crate::native_capture::FlvStreamWriter;
        use gpv_remote_core::avc::annexb_access_unit_to_avcc;
        use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
        let (width, height) = (640usize, 360usize);
        // 가로로 흐르는 무늬(장마다 6px)
        let moving = |index: usize| -> Vec<u8> {
            (0..width * height).flat_map(|at| {
                let (x, y) = (at % width + index * 6, at / width);
                [((x / 8 * 37 + y / 12 * 11) % 256) as u8, (x % 256) as u8, (y % 256) as u8, 255]
            }).collect()
        };
        let mut encoder = VideoToolboxH264Encoder::open(width as u32, height as u32, 30, 1_500).unwrap();
        let mut flv = Vec::new();
        let mut writer = FlvStreamWriter::new(&mut flv);
        let mut empty = 0;
        for index in 0..45 {
            let annexb = encoder.encode_bgra(&moving(index), index as u32 * 33).unwrap().to_vec();
            let unit = annexb_access_unit_to_avcc(&annexb);
            if index == 0 {
                assert!(unit.sps.is_some() && unit.pps.is_some() && unit.keyframe, "the first unit carries SPS, PPS and an IDR: {unit:?}");
                // None = 재정렬 없음이 이미 적혀 있다(없으면 뷰어가 새 실행을 되풀이해 청한다)
                assert_eq!(gpv_remote_core::avc::sps_declaring_no_frame_reordering(unit.sps.as_ref().unwrap()), None);
            } else {
                empty += usize::from(annexb.is_empty());
                assert!(!unit.keyframe && unit.sps.is_none(), "frame {index} is an IDR or repeats the SPS: {unit:?}");
            }
            writer.write_access_unit(&annexb, index as u32 * 33).unwrap();
        }
        assert_eq!(empty, 0, "VideoToolbox dropped frames of a 640x360 picture at 1500 kbps");
        // 보정 장(같은 그림)도 한 장씩 곧바로 나온다
        for index in 45..50 {
            let annexb = encoder.encode_last_picture(index * 33).unwrap();
            assert!(!annexb.is_empty() && !annexb_access_unit_to_avcc(annexb).keyframe, "refine frame {index}");
        }
        drop((encoder, writer));
        let mut parser = FlvVideoParser::new();
        parser.feed(&flv);
        let (mut configs, mut frames) = (0, 0);
        while let Some(item) = parser.next_item().unwrap() {
            match item {
                FlvVideoItem::AvcConfig(avcc) => {
                    let shape = gpv_remote_core::avc::avc_stream_shape(&avcc).unwrap();
                    assert_eq!((shape.picture.width, shape.picture.height), (width as u32, height as u32));
                    configs += 1;
                }
                FlvVideoItem::Frame { .. } => frames += 1,
                FlvVideoItem::CursorShape(_) => {}
                FlvVideoItem::ScreenConfig(_) => panic!("an H.264 run carries no screen codec header"),
            }
        }
        assert_eq!((configs, frames), (1, 45));
    }
}
