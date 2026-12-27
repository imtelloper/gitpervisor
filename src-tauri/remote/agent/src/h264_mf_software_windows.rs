//! `--capture --encoder mf-sw`: Windows 에 들어 있는 Microsoft H.264 소프트웨어 인코더 MFT(동기 — `CLSID_MSH264EncoderMFT`).
//! Windows 라이선스로 덮이고 받을 것이 없어서 권한 있는 프로세스(로그온 화면 서비스 · 권한 입력 중계가 띄운 SYSTEM 캡쳐)에서도 쓴다.
//! Windows 의 H.264 후보는 이것 하나다(capture_args.rs).
//! 이 MFT 가 없는 판(Windows N · KN, Media Foundation 기능이 없는 Server)에서는 열기 실패(`CAPTURE_EXIT_ENCODER_OPEN_FAILED`)로 끝나
//! 감독 루프가 다음 후보로 간다.
//!
//! 입력은 CPU 에서 바꾼 I420(BT.709 제한 범위 — `bgra_to_i420_bt709`)을 시스템 메모리로 넣는다.

use std::mem::ManuallyDrop;

use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncH264VProfile_High, ICodecAPI, IMFActivate, IMFMediaType, IMFTransform, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFNominalRange_16_235, MFStartup, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_IYUV,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, CLSID_MSH264EncoderMFT,
    CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQualityVsSpeed,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncNumWorkerThreads,
    CODECAPI_AVLowLatencyMode, MFSTARTUP_FULL, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
    MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MFT_TRANSFORM_CLSID_Attribute, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UI4};

use crate::native_capture::BgraH264Encoder;

/// MF 샘플 시각의 단위(100ns)로 1ms.
const MF_TICKS_PER_MS: i64 = 10_000;

/// 이 MFT 의 워커 스레드 수 — 논리 프로세서의 절반(1~4). 원격 화면을 보내는 동안에도 호스트 사용자가 PC 를 쓴다.
fn mf_software_worker_threads(logical_processors: usize) -> u32 {
    (logical_processors / 2).clamp(1, 4) as u32
}

/// `AVEncCommonQualityVsSpeed`. 이 MFT 는 0~33 · 34~66 · 67~100 세 구간으로만 가른다(값마다 바이트까지 같다). 0~33 은 1080p 30fps
/// 4000k 의 가혹한 무늬(움직이는 글자 + 잡음, `measure_tests::moving_screen_luma`)에서 상한을 지키지 못하고(30670 kbps) 화질이 14dB 로 무너졌다 —
/// 34~66 은 2641 kbps · 27.8dB, 장당 9~10ms(2026-12-15 실측 — 버퍼 250ms 때, 이 PC 24 논리 프로세서 · 워커 4). 67~100 은 느리기만 하고
/// 낫지 않다.
const MF_SOFTWARE_QUALITY_VS_SPEED: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MfRateControl {
    mean_bps: u32,
    max_bps: u32,
    buffer_bits: u32,
}

/// PeakConstrainedVBR 의 값: 최대 = 단의 상한, 평균 = 그 3/4, 버퍼 = 상한의 500ms. 버퍼가 250ms 면 이 MFT 의 레이트 컨트롤이 무너진다:
/// 1080p 글자 문서를 장마다 54px 스크롤할 때 15fps 1500k 가 6190 kbps(1초 창 최대 10391) · 22dB, 2560×1440 은 8482 kbps 였다.
/// 500ms 는 1228 kbps(1초 창 최대 1776) · 27.9dB, 30fps 4000k · 8000k 는 250ms 와 같거나 낫다
/// (400ms 1220 · 750ms 1352 · 1s 1490 kbps — 1s 는 UnconstrainedVBR 과 바이트까지 같다. 2026-12-15 실측).
fn mf_software_rate_control(max_kbps: u32) -> MfRateControl {
    let max_bps = max_kbps.saturating_mul(1000);
    MfRateControl { mean_bps: max_bps / 4 * 3, max_bps, buffer_bits: max_kbps.saturating_mul(500) }
}

fn mf_variant_u32(value: u32) -> VARIANT {
    let mut variant = VARIANT::default();
    // SAFETY: 기본값(VT_EMPTY)에 형과 값을 같이 적는다 — 해제할 자원이 없는 형이다.
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_UI4;
        (*variant.Anonymous.Anonymous).Anonymous.ulVal = value;
    }
    variant
}

fn mf_variant_bool(value: bool) -> VARIANT {
    let mut variant = VARIANT::default();
    // SAFETY: 위와 같다.
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_BOOL;
        (*variant.Anonymous.Anonymous).Anonymous.boolVal = value.into();
    }
    variant
}

/// 인코더 속성 하나. `required` 가 거부되면 이 MFT 로는 상한을 지킬 수 없다 — 열지 못한 것으로 친다.
struct MfCodecProperty {
    name: &'static str,
    key: GUID,
    value: VARIANT,
    required: bool,
}

/// Windows N · KN 판은 Media Feature Pack 이 없으면 mfplat.dll 이 없다. 도우미 exe 는 그것을 지연 로드하므로(remote/bins/build.rs) MF 함수를
/// 처음 부르기 전에 반드시 이것을 거친다 — 건너뛰면 지연 로드 실패 예외(0xC06D007E)로 캡쳐 자식이 죽어, 열기 실패 종료 코드로 다음 인코더
/// 후보로 넘어가지 못한다.
fn media_foundation_available() -> Result<(), String> {
    system32_library_loads("mfplat.dll")
        .map_err(|error| format!("Media Foundation is not on this Windows (mfplat.dll: {error}) — N and KN editions need the Media Feature Pack"))
}

fn system32_library_loads(name: &str) -> std::io::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // System32 에서만 찾는다 — 작업 폴더 · PATH 의 같은 이름 DLL 을 읽으면 안 된다. 놓지 않는다: 곧 지연 로드가 이 모듈을 그대로 쓴다.
    // SAFETY: wide 는 NUL 로 끝난다.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn join_com_multithreaded_apartment() -> Result<(), String> {
    // S_FALSE(이미 MTA)도 성공이다.
    // SAFETY: 이 스레드의 COM 을 여는 호출이고 넘기는 포인터가 없다.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().map_err(|error| format!("COM did not start in the multithreaded apartment: {error}"))
}

fn mft_friendly_name(activate: &IMFActivate) -> String {
    let (mut text, mut length) = (PWSTR::null(), 0);
    // SAFETY: 출력 포인터 둘은 이 함수의 지역 변수이고, 받은 문자열은 아래에서 한 번 놓는다.
    match unsafe { activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut length) } {
        Ok(()) => {
            // SAFETY: 성공했으면 NUL 로 끝나는 문자열이다.
            let name = unsafe { text.to_string() }.unwrap_or_else(|error| format!("(name not UTF-16: {error})"));
            // SAFETY: GetAllocatedString 이 CoTaskMemAlloc 으로 준 것이다.
            unsafe { CoTaskMemFree(Some(text.0 as _)) };
            name
        }
        Err(error) => format!("(no name: {error})"),
    }
}

/// 색은 BT.709 제한 범위 — `bgra_to_i420_bt709` 와 같다.
fn video_media_type(subtype: &GUID, (width, height): (u32, u32), fps: u32) -> windows::core::Result<IMFMediaType> {
    // SAFETY: 새 IMFMediaType 을 만들고 그것에 값만 적는다(아래 블록도).
    let media_type = unsafe { MFCreateMediaType()? };
    unsafe {
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media_type.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(width) << 32) | u64::from(height))?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
        media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        media_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    }
    Ok(media_type)
}

/// BGRA(sRGB) → I420(Y · U · V 평면을 행 간격 없이 잇댄 것), BT.709 제한 범위(Y 16–235 · 색 16–240). 색은 2×2 마다 평균 하나.
/// 이 MFT 는 SPS 에 색 정보(VUI)를 적지 않는다(ffprobe 로 "unknown", 2026-12-15) — 색 정보가 없는 스트림을 뷰어(WebCodecs)는 BT.709 제한
/// 범위로 본다("Pick Color Space"). 그래서 BT.601 변환을 쓰지 않는다.
fn bgra_to_i420_bt709(bgra: &[u8], width: usize, height: usize, i420: &mut [u8]) {
    let (luma, chroma) = i420.split_at_mut(width * height);
    let (u_plane, v_plane) = chroma.split_at_mut(width * height / 4);
    // 밝기와 색을 따로 돈다 — 한 루프에 섞으면 1440p 한 장이 8ms 였다(따로 돌면 3.9ms — 릴리스, 2026-12-15).
    for (pixel, luma) in bgra.as_chunks::<4>().0.iter().zip(luma.iter_mut()) {
        let (b, g, r) = (u32::from(pixel[0]), u32::from(pixel[1]), u32::from(pixel[2]));
        // 0.2126 · 0.7152 · 0.0722 × 219/255 × 1024 — 256 배로는 초록이 한 단계 어긋난다
        *luma = (((187 * r + 629 * g + 63 * b + 512) >> 10) + 16) as u8;
    }
    let rows = bgra.chunks_exact(width * 8).zip(u_plane.chunks_exact_mut(width / 2).zip(v_plane.chunks_exact_mut(width / 2)));
    for (pixels, (u_row, v_row)) in rows {
        let (top, bottom) = pixels.split_at(width * 4);
        for (((top, bottom), u), v) in top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0).zip(u_row.iter_mut()).zip(v_row.iter_mut()) {
            let sum = |at: usize| i32::from(top[at]) + i32::from(top[at + 4]) + i32::from(bottom[at]) + i32::from(bottom[at + 4]);
            let (b, g, r) = (sum(0), sum(1), sum(2));
            // 네 점의 합이라 4 × 1024 로 나눈다(반올림). 계수 합이 0 이라 회색은 128 그대로다.
            *u = (((-103 * r - 347 * g + 450 * b + 2048) >> 12) + 128) as u8;
            *v = (((450 * r - 409 * g - 41 * b + 2048) >> 12) + 128) as u8;
        }
    }
}

fn mf_software_codec_properties(rate: MfRateControl, worker_threads: u32) -> Vec<MfCodecProperty> {
    let property = |name, key, value, required| MfCodecProperty { name, key, value, required };
    vec![
        // B 프레임 없이 넣은 장마다 그 장을 곧바로 낸다 — `encode_bgra` 의 "한 장 넣고 그 장을 받는다"가 이것에 기댄다.
        property("AVLowLatencyMode", CODECAPI_AVLowLatencyMode, mf_variant_bool(true), false),
        property("AVEncCommonRateControlMode", CODECAPI_AVEncCommonRateControlMode, mf_variant_u32(eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32), true),
        property("AVEncCommonMeanBitRate", CODECAPI_AVEncCommonMeanBitRate, mf_variant_u32(rate.mean_bps), true),
        property("AVEncCommonMaxBitRate", CODECAPI_AVEncCommonMaxBitRate, mf_variant_u32(rate.max_bps), true),
        property("AVEncCommonBufferSize", CODECAPI_AVEncCommonBufferSize, mf_variant_u32(rate.buffer_bits), false),
        // 실행 머리의 IDR 하나(§4 — 무한 GOP). 뷰어가 키프레임이 필요하면 net 이 캡쳐를 다시 띄운다.
        property("AVEncMPVGOPSize", CODECAPI_AVEncMPVGOPSize, mf_variant_u32(u32::MAX), false),
        property("AVEncMPVDefaultBPictureCount", CODECAPI_AVEncMPVDefaultBPictureCount, mf_variant_u32(0), false),
        property("AVEncCommonQualityVsSpeed", CODECAPI_AVEncCommonQualityVsSpeed, mf_variant_u32(MF_SOFTWARE_QUALITY_VS_SPEED), false),
        property("AVEncNumWorkerThreads", CODECAPI_AVEncNumWorkerThreads, mf_variant_u32(worker_threads), false),
    ]
}

/// 등록된 동기 H.264 인코더 MFT 중 Microsoft 의 것. 다른 회사의 것(코덱 팩)은 고르지 않는다 — 그 라이선스는 Windows 의 것이 아니다.
fn microsoft_h264_software_encoder() -> Result<IMFActivate, String> {
    let output_type = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
    let (mut found, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0u32);
    // SAFETY: 출력 포인터 둘은 이 함수의 지역 변수이고, 받은 배열은 아래에서 놓는다.
    unsafe { MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(&output_type), &mut found, &mut count) }
        .map_err(|error| format!("MFTEnumEx(synchronous H.264 encoders) failed: {error}"))?;
    let mut activates = Vec::with_capacity(count as usize);
    if !found.is_null() {
        for index in 0..count as usize {
            // SAFETY: MFTEnumEx 가 `count` 개의 참조를 넘겨준 배열이다 — 하나씩 꺼내 소유를 옮기고(read) 배열만 놓는다.
            activates.extend(unsafe { std::ptr::read(found.add(index)) });
        }
        // SAFETY: MFTEnumEx 가 CoTaskMemAlloc 으로 준 배열이고 위에서 원소를 다 꺼냈다.
        unsafe { CoTaskMemFree(Some(found as _)) };
    }
    let names: Vec<String> = activates.iter().map(mft_friendly_name).collect();
    activates
        .into_iter()
        // SAFETY: 살아 있는 IMFActivate 의 속성 조회다.
        .find(|activate| unsafe { activate.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) }.is_ok_and(|clsid| clsid == CLSID_MSH264EncoderMFT))
        .ok_or_else(|| format!("the Microsoft H.264 software encoder is not on this PC (Windows N/KN or Server without Media Foundation?); synchronous H.264 encoders found: {names:?}"))
}

pub(crate) struct MfSoftwareH264Encoder {
    transform: IMFTransform,
    activate: IMFActivate,
    name: String,
    /// 마지막으로 넣은 그림(I420) — 보정 장은 이것을 다시 넣는다. 첫 `encode_bgra` 전에는 0(초록빛 검정)이다.
    i420: Vec<u8>,
    width: usize,
    height: usize,
    frame_duration_ticks: i64,
    provides_samples: bool,
    output_buffer_bytes: u32,
    annexb: Vec<u8>,
}

impl MfSoftwareH264Encoder {
    pub(crate) fn open(width: u32, height: u32, fps: u32, max_kbps: u32) -> Result<Self, String> {
        let workers = crate::native_capture::host_logical_cpus();
        Self::open_with_properties(width, height, fps, max_kbps, mf_software_codec_properties(mf_software_rate_control(max_kbps), mf_software_worker_threads(workers)))
            .map(|(encoder, _refused)| encoder)
    }

    /// 측정(`tests`)이 속성을 바꿔 열 수 있게 가른 것. 둘째 값 = 거부된 속성 이름(로그에도 적는다).
    fn open_with_properties(width: u32, height: u32, fps: u32, max_kbps: u32, properties: Vec<MfCodecProperty>) -> Result<(Self, Vec<&'static str>), String> {
        if width % 2 != 0 || height % 2 != 0 || width == 0 || height == 0 {
            return Err(format!("the Microsoft H.264 software encoder cannot encode a {width}x{height} picture"));
        }
        let size = (width, height);
        let rate = mf_software_rate_control(max_kbps);
        media_foundation_available()?;
        join_com_multithreaded_apartment()?;
        // SAFETY: 프로세스에 한 번이든 여러 번이든 받는다(참조 수를 센다). 끝에 MFShutdown 은 부르지 않는다 — 인코더를 놓으면 캡쳐 자식이 곧 끝난다.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.map_err(|error| format!("MFStartup failed: {error}"))?;
        let activate = microsoft_h264_software_encoder()?;
        let name = mft_friendly_name(&activate);
        let failed = |what: &str, error: windows::core::Error| format!("software H.264 encoder '{name}': {what} failed: {error}");
        // SAFETY: 아래 COM 호출은 전부 살아 있는 인터페이스에 값 인자만 넘긴다.
        let transform: IMFTransform = unsafe { activate.ActivateObject() }.map_err(|error| failed("ActivateObject", error))?;
        let codec: ICodecAPI = transform.cast().map_err(|error| failed("ICodecAPI", error))?;
        // 형식을 정하기 전과 뒤에 한 번씩 건다 — 형식을 정한 뒤에야 받는 속성이 있을 수 있다.
        let mut accepted = vec![false; properties.len()];
        let set_all = |accepted: &mut [bool]| {
            for (property, accepted) in properties.iter().zip(accepted.iter_mut()) {
                // SAFETY: 살아 있는 ICodecAPI 에 GUID · VARIANT 의 참조를 넘긴다.
                *accepted |= unsafe { codec.SetValue(&property.key, &property.value) }.is_ok();
            }
        };
        set_all(&mut accepted);
        // 이 MFT 는 출력 형식을 먼저 정해야 입력 형식을 받는다.
        let output_type = video_media_type(&MFVideoFormat_H264, size, fps)
            // SAFETY: 방금 만든 IMFMediaType 에 값을 적는다.
            .and_then(|output_type| unsafe {
                output_type.SetUINT32(&MF_MT_AVG_BITRATE, rate.mean_bps)?;
                output_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
                Ok(output_type)
            })
            .map_err(|error| failed("the H.264 media type", error))?;
        // SAFETY: 살아 있는 IMFTransform 에 형식을 넘긴다(이하 같은 꼴의 COM 호출).
        unsafe { transform.SetOutputType(0, &output_type, 0) }.map_err(|error| failed(&format!("SetOutputType(H.264 {width}x{height} {fps}fps High)"), error))?;
        let input_type = video_media_type(&MFVideoFormat_IYUV, size, fps).map_err(|error| failed("the I420 media type", error))?;
        unsafe { transform.SetInputType(0, &input_type, 0) }.map_err(|error| failed("SetInputType(I420)", error))?;
        set_all(&mut accepted);
        let refused: Vec<&'static str> = properties.iter().zip(&accepted).filter(|(_, accepted)| !**accepted).map(|(property, _)| property.name).collect();
        if !refused.is_empty() {
            agent_log!("capture: software H.264 encoder '{name}' refused {refused:?}; continuing without them");
        }
        if let Some((property, _)) = properties.iter().zip(&accepted).find(|(property, accepted)| property.required && !**accepted) {
            return Err(format!("software H.264 encoder '{name}' refused {}, so it cannot keep the {max_kbps} kbps cap", property.name));
        }
        let stream_info = unsafe { transform.GetOutputStreamInfo(0) }.map_err(|error| failed("GetOutputStreamInfo", error))?;
        let provides_samples = stream_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        // 크기를 모른다고 하는 MFT 를 위해 I420 한 장 크기를 바닥으로 둔다.
        let output_buffer_bytes = stream_info.cbSize.max(width * height * 3 / 2);
        unsafe {
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(|error| failed("BEGIN_STREAMING", error))?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(|error| failed("START_OF_STREAM", error))?;
        }
        agent_log!("capture: software H.264 encoder '{name}' opened at {width}x{height} {fps}fps, peak {max_kbps} kbps");
        let (width, height) = (width as usize, height as usize);
        let encoder = Self {
            transform,
            activate,
            name,
            i420: vec![0; width * height * 3 / 2],
            width,
            height,
            frame_duration_ticks: 10_000_000 / i64::from(fps.max(1)),
            provides_samples,
            output_buffer_bytes,
            annexb: Vec::new(),
        };
        Ok((encoder, refused))
    }

    fn failed(&self, what: &str, error: windows::core::Error) -> String {
        format!("software H.264 encoder '{}': {what} failed: {error}", self.name)
    }

    /// `self.i420` 을 한 장으로 넣는다. 버퍼는 장마다 새로 만든다 — MFT 가 넣은 샘플을 언제 놓는지 계약이 없다.
    fn submit_picture(&mut self, ts_ms: u32) -> Result<(), String> {
        let bytes = self.i420.len();
        // SAFETY: 값 인자만 받는 MF 함수다.
        let buffer = unsafe { MFCreateMemoryBuffer(bytes as u32) }.map_err(|error| self.failed("MFCreateMemoryBuffer", error))?;
        let mut data = std::ptr::null_mut();
        // SAFETY: 출력 포인터는 지역 변수다. 아래 Unlock 까지 쓴다.
        unsafe { buffer.Lock(&mut data, None, None) }.map_err(|error| self.failed("locking the input buffer", error))?;
        // SAFETY: Lock 이 Unlock 까지 유효한, 만든 크기(`bytes`) 이상의 버퍼를 준다.
        unsafe { std::slice::from_raw_parts_mut(data, bytes) }.copy_from_slice(&self.i420);
        // SAFETY: 위에서 잠근 버퍼를 한 번 푼다.
        unsafe { buffer.Unlock() }.map_err(|error| self.failed("unlocking the input buffer", error))?;
        let submit = || -> windows::core::Result<()> {
            // SAFETY: 값 인자만 받는 MF 함수와, 살아 있는 샘플 · 버퍼 · MFT 에 대한 COM 호출이다.
            let sample = unsafe { MFCreateSample()? };
            // SAFETY: 같은 이유.
            unsafe {
                buffer.SetCurrentLength(bytes as u32)?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(i64::from(ts_ms) * MF_TICKS_PER_MS)?;
                sample.SetSampleDuration(self.frame_duration_ticks)?;
                self.transform.ProcessInput(0, &sample, 0)
            }
        };
        submit().map_err(|error| self.failed("ProcessInput", error))
    }

    /// 나온 접근 단위 하나를 `self.annexb` 뒤에 붙인다. Ok(false) = 더 나올 것이 없다(다음 입력을 기다린다).
    fn take_one_output(&mut self) -> Result<bool, String> {
        let our_sample = if self.provides_samples {
            None
        } else {
            // SAFETY: 값 인자만 받는 MF 함수와 살아 있는 샘플에 버퍼를 붙이는 COM 호출이다(아래 두 줄도).
            let sample = unsafe { MFCreateSample() }.map_err(|error| self.failed("MFCreateSample", error))?;
            let buffer = unsafe { MFCreateMemoryBuffer(self.output_buffer_bytes) }.map_err(|error| self.failed("MFCreateMemoryBuffer", error))?;
            unsafe { sample.AddBuffer(&buffer) }.map_err(|error| self.failed("AddBuffer", error))?;
            Some(sample)
        };
        let mut output = MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(our_sample), dwStatus: 0, pEvents: ManuallyDrop::new(None) };
        let mut status = 0;
        // SAFETY: `output` 은 이 함수의 지역 변수이고, MFT 가 채운 참조는 바로 아래에서 꺼낸다.
        let produced = unsafe { self.transform.ProcessOutput(0, std::slice::from_mut(&mut output), &mut status) };
        // SAFETY: 구조체의 두 참조는 ManuallyDrop 이라 손으로 꺼내 소유를 돌려받는다 — 꺼내지 않으면 장마다 샌다. 둘 다 한 번만 꺼낸다.
        let sample = unsafe { ManuallyDrop::take(&mut output.pSample) };
        drop(unsafe { ManuallyDrop::take(&mut output.pEvents) });
        if let Err(error) = produced {
            if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                return Ok(false);
            }
            if error.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                // 출력 형식을 다시 정하라는 뜻이다(크기는 그대로다) — MFT 가 내놓는 첫 형식을 받고 다시 꺼낸다.
                // SAFETY: 살아 있는 MFT 에 대한 COM 호출이다.
                let renegotiated = unsafe { self.transform.GetOutputAvailableType(0, 0).and_then(|media_type| self.transform.SetOutputType(0, &media_type, 0)) };
                renegotiated.map_err(|error| self.failed("taking the encoder's new output type", error))?;
                return self.take_one_output();
            }
            return Err(self.failed("ProcessOutput", error));
        }
        let sample = sample.ok_or_else(|| self.failed("ProcessOutput", E_POINTER.into()))?;
        // SAFETY: MFT 가 돌려준 살아 있는 샘플이다.
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(|error| self.failed("ConvertToContiguousBuffer", error))?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
        // SAFETY: 출력 포인터는 지역 변수다. 아래 Unlock 까지 쓴다.
        unsafe { buffer.Lock(&mut data, None, Some(&mut length)) }.map_err(|error| self.failed("locking the output buffer", error))?;
        // SAFETY: Lock 이 Unlock 까지 유효한 `length` 바이트를 준다.
        self.annexb.extend_from_slice(unsafe { std::slice::from_raw_parts(data, length as usize) });
        // SAFETY: 위에서 잠근 버퍼를 한 번 푼다.
        unsafe { buffer.Unlock() }.map_err(|error| self.failed("unlocking the output buffer", error))?;
        Ok(true)
    }
}

impl BgraH264Encoder for MfSoftwareH264Encoder {
    fn encode_bgra(&mut self, bgra: &[u8], ts_ms: u32) -> Result<&[u8], String> {
        if bgra.len() != self.width * self.height * 4 {
            return Err(format!("a {}x{} frame needs {} BGRA bytes, got {}", self.width, self.height, self.width * self.height * 4, bgra.len()));
        }
        bgra_to_i420_bt709(bgra, self.width, self.height, &mut self.i420);
        self.encode_last_picture(ts_ms)
    }

    /// 저지연 모드에서 이 MFT 는 넣은 장마다 그 장 하나를 곧바로 낸다(첫 장 포함 — 실측). 그러니 돌려주는 것은 늘 이 장의 접근 단위다.
    /// 한 번에 둘이 나오면(저지연 모드가 먹지 않아 장이 밀렸다) 한 FLV 태그에 그림 둘을 담을 수 없어 실패로 끝낸다 — 감독 루프가 다음
    /// 후보로 간다. 아무것도 안 나오면 빈 슬라이스(레이트 컨트롤이 건너뛴 장과 같이 본다).
    fn encode_last_picture(&mut self, ts_ms: u32) -> Result<&[u8], String> {
        self.submit_picture(ts_ms)?;
        self.annexb.clear();
        let mut pictures = 0;
        while self.take_one_output()? {
            pictures += 1;
        }
        if pictures > 1 {
            return Err(format!("software H.264 encoder '{}' returned {pictures} pictures for one input — its low latency mode is not in effect", self.name));
        }
        Ok(&self.annexb)
    }
}

impl Drop for MfSoftwareH264Encoder {
    fn drop(&mut self) {
        // SAFETY: ActivateObject 로 만든 객체를 한 번 내린다 — 이 뒤로 `transform` 은 쓰지 않는다.
        if let Err(error) = unsafe { self.activate.ShutdownObject() } {
            agent_log!("capture: the software H.264 encoder did not shut down: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_system32_library_is_reported_not_loaded() {
        // N · KN 판의 mfplat.dll 이 없는 경우를 흉내 낸다 — 확인이 실패를 돌려줘야 지연 로드 예외 대신 다음 인코더로 간다.
        assert!(system32_library_loads("gpv-no-such-library-for-test.dll").is_err());
        assert!(system32_library_loads("kernel32.dll").is_ok());
    }

    #[test]
    fn the_software_encoder_is_peak_constrained_with_a_half_second_buffer_and_leaves_half_the_cpu() {
        assert_eq!(mf_software_rate_control(8_000), MfRateControl { mean_bps: 6_000_000, max_bps: 8_000_000, buffer_bits: 4_000_000 });
        assert_eq!(mf_software_rate_control(1_500), MfRateControl { mean_bps: 1_125_000, max_bps: 1_500_000, buffer_bits: 750_000 });
        let required: Vec<&str> = mf_software_codec_properties(mf_software_rate_control(4_000), 2).into_iter().filter(|property| property.required).map(|property| property.name).collect();
        assert_eq!(required, ["AVEncCommonRateControlMode", "AVEncCommonMeanBitRate", "AVEncCommonMaxBitRate"]);
        let value = |key| {
            let properties = mf_software_codec_properties(mf_software_rate_control(8_000), 3);
            let property = properties.into_iter().find(|property| property.key == key).unwrap();
            // SAFETY: `mf_variant_u32` 가 만든 VT_UI4 VARIANT 다.
            unsafe { property.value.Anonymous.Anonymous.Anonymous.ulVal }
        };
        assert_eq!(value(CODECAPI_AVEncCommonRateControlMode), eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32);
        assert_eq!((value(CODECAPI_AVEncCommonMeanBitRate), value(CODECAPI_AVEncCommonMaxBitRate)), (6_000_000, 8_000_000));
        assert_eq!((value(CODECAPI_AVEncNumWorkerThreads), value(CODECAPI_AVEncCommonQualityVsSpeed)), (3, 50));
        assert_eq!([1, 2, 3, 8, 16, 64].map(mf_software_worker_threads), [1, 1, 1, 4, 4, 4]);
    }

    #[test]
    fn bgra_becomes_bt709_limited_range_i420() {
        // 2×2 그림 넷을 4×2 로: 왼쪽 2×2 는 흰 · 검정 줄, 오른쪽 2×2 는 빨강
        let (white, black, red) = ([255, 255, 255, 255], [0, 0, 0, 255], [0, 0, 255, 255]);
        let bgra: Vec<u8> = [white, white, red, red, black, black, red, red].concat();
        let mut i420 = vec![0; 4 * 2 * 3 / 2];
        bgra_to_i420_bt709(&bgra, 4, 2, &mut i420);
        // Y: 흰 235 · 검정 16 · 빨강 63(16 + 0.2126 × 219). 색: 회색 칸은 128 · 128, 빨강은 102 · 240(BT.709 — BT.601 이면 90 · 240)
        assert_eq!(i420, [235, 235, 63, 63, 16, 16, 63, 63, 128, 102, 128, 240]);
        // 초록 · 파랑도 BT.709 값(BT.601 이면 Y 145 · 41)
        let mut i420 = vec![0; 6];
        bgra_to_i420_bt709(&[0, 255, 0, 255].repeat(4), 2, 2, &mut i420);
        assert_eq!(i420, [173, 173, 173, 173, 42, 26]);
        bgra_to_i420_bt709(&[255, 0, 0, 255].repeat(4), 2, 2, &mut i420);
        assert_eq!(i420, [32, 32, 32, 32, 240, 118]);
    }

    /// 가로로 흐르는 무늬(장마다 6px) — 화면을 잡지 않는 시험 그림.
    fn moving_bgra((width, height): (usize, usize), index: usize) -> Vec<u8> {
        (0..width * height)
            .flat_map(|at| {
                let (x, y) = (at % width + index * 6, at / width);
                let mut h = ((x / 8) as u32).wrapping_mul(0x9e37_79b9) ^ ((y / 12) as u32).wrapping_mul(0x85eb_ca6b);
                h ^= h >> 13;
                [(h & 0xff) as u8, (x % 256) as u8, (y % 256) as u8, 255]
            })
            .collect()
    }

    /// Annex B 의 NAL 종류들(시작 코드 3 · 4바이트 둘 다).
    fn nal_types(annexb: &[u8]) -> Vec<u8> {
        let mut types = Vec::new();
        let mut at = 0;
        while at + 3 < annexb.len() {
            if annexb[at..at + 3] == [0, 0, 1] {
                types.push(annexb[at + 3] & 0x1f);
                at += 3;
            } else {
                at += 1;
            }
        }
        types
    }

    /// 이 MFT 가 우리 계약대로 도는가: 넣은 장마다 그 장 하나가 곧바로 나오고(첫 장도), 첫 장은 SPS · PPS 를 대역 안에 실은 IDR,
    /// 그 뒤로는 IDR 이 없다(무한 GOP). 출력은 FLV 로 쓸 수 있다. 화면을 잡지 않는다 — Windows N 처럼 MFT 가 없는 PC 에서는 빨갛다.
    #[test]
    fn the_microsoft_encoder_returns_each_picture_at_once_with_one_idr_at_the_head() {
        use crate::native_capture::FlvStreamWriter;
        use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
        let size = (640, 360);
        let mut encoder = MfSoftwareH264Encoder::open(size.0 as u32, size.1 as u32, 30, 1_500).unwrap();
        let mut flv = Vec::new();
        let mut writer = FlvStreamWriter::new(&mut flv);
        for index in 0..45 {
            let annexb = encoder.encode_bgra(&moving_bgra(size, index), index as u32 * 33).unwrap().to_vec();
            let types = nal_types(&annexb);
            if index == 0 {
                assert!(types.contains(&7) && types.contains(&8) && types.contains(&5), "the first unit carries SPS, PPS and an IDR: {types:?}");
            } else {
                assert!(!annexb.is_empty(), "frame {index} came out empty");
                assert!(!types.contains(&5) && !types.contains(&7), "frame {index} is an IDR or repeats the SPS: {types:?}");
            }
            writer.write_access_unit(&annexb, index as u32 * 33).unwrap();
        }
        // 보정 장도 한 장씩 곧바로 나온다
        for index in 45..50 {
            assert!(!encoder.encode_last_picture(index * 33).unwrap().is_empty(), "refine frame {index} came out empty");
        }
        drop((encoder, writer));
        let mut parser = FlvVideoParser::new();
        parser.feed(&flv);
        let (mut configs, mut frames) = (0, 0);
        while let Some(item) = parser.next_item().unwrap() {
            match item {
                FlvVideoItem::AvcConfig(avcc) => {
                    let shape = gpv_remote_core::avc::avc_stream_shape(&avcc).unwrap();
                    assert_eq!((shape.picture.width, shape.picture.height), (size.0 as u32, size.1 as u32));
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

/// 실측(손으로): 해상도별 장당 인코딩 시간 · 바이트 · 키프레임 · PSNR, 그리고 같은 그림을 다시 넣을 때(보정 장).
/// ffmpeg 이 PATH 에 있어야 한다. 화면을 잡지 않는다(시험 무늬 · 합성 그림).
/// `cargo test -p gpv-remote-agent --features fake-agent --lib mf_software_measure -- --ignored --nocapture --test-threads=1`
#[cfg(all(test, feature = "fake-agent"))]
mod measure_tests {
    use super::*;

    const MEASURE_SIZE: (usize, usize) = (1920, 1080);

    /// 움직임 구간 `index` 번째 장의 Y 평면. 위 3/4 은 가는 글자 줄 비슷한 무늬를 장마다 아래로 37 · 옆으로 11 픽셀 밀고, 아래 1/4 은
    /// 장마다 바뀌는 약한 잡음(±8)이다 — 상한에 붙어 QP 가 오르게.
    fn moving_screen_luma(index: usize) -> Vec<u8> {
        let (width, height) = MEASURE_SIZE;
        let noise_from = height * 3 / 4;
        (0..width * height)
            .map(|at| {
                let (x, y) = (at % width, at / width);
                if y < noise_from {
                    let (tx, ty) = (x + index * 11, y + index * 37);
                    let mut h = ((tx / 6) as u32).wrapping_mul(0x9e37_79b9) ^ ((ty / 14) as u32).wrapping_mul(0x85eb_ca6b);
                    h ^= h >> 13;
                    if ty % 14 < 10 && tx % 6 < 4 && h % 3 != 0 { 220 } else { 30 }
                } else {
                    let mut h = (at as u32).wrapping_mul(0x9e37_79b9) ^ (index as u32).wrapping_mul(0x85eb_ca6b);
                    h ^= h >> 15;
                    120 + (h.wrapping_mul(0x2c1b_3c6d) >> 28) as u8
                }
            })
            .collect()
    }

    fn psnr_y(decoded: &[u8], reference: &[u8]) -> f64 {
        let squared: u64 = decoded.iter().zip(reference).map(|(&a, &b)| u64::from(a.abs_diff(b)).pow(2)).sum();
        let mse = squared as f64 / reference.len() as f64;
        if mse == 0.0 { 99.0 } else { 10.0 * (255.0 * 255.0 / mse).log10() }
    }

    /// 측정 파일을 둘 곳 — `GPV_MEASURE_DIR`, 없으면 임시 폴더. 측정이 끝나면 지운다.
    fn measure_file(name: &str) -> std::path::PathBuf {
        std::env::var_os("GPV_MEASURE_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from).join(name)
    }

    const SCROLL_LINE_HEIGHT: usize = 18;
    const SCROLL_CELL_WIDTH: usize = 9;
    fn scroll_mix(mut x: u64) -> u64 {
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^ (x >> 33)
    }

    /// 어두운 바탕(30)에 밝은(220) "글자 줄" 문서 — 줄 높이 18, 글자 칸 9 마다 무작위 5×9 점 무늬, 줄 길이 · 빈 줄 · 낱말 사이 빈칸도
    /// 무작위(같은 시드라 늘 같은 문서). 장은 이 문서를 세로로만 정수 픽셀 민 창이다 — 순수 평행 이동이라 움직임 예측이 먹어야 한다.
    struct ScrollDocument {
        size: (usize, usize),
        luma: Vec<u8>,
    }

    impl ScrollDocument {
        fn new(size: (usize, usize), rows: usize) -> Self {
            let width = size.0;
            let luma = (0..width * rows)
                .map(|at| {
                    let (x, y) = (at % width, at / width);
                    let (line, row, cell, column) = (y / SCROLL_LINE_HEIGHT, y % SCROLL_LINE_HEIGHT, x / SCROLL_CELL_WIDTH, x % SCROLL_CELL_WIDTH);
                    if !(4..13).contains(&row) || !(2..7).contains(&column) {
                        return 30;
                    }
                    let line_hash = scroll_mix(line as u64 ^ 0x5eed);
                    if line_hash % 7 == 0 || cell as u64 >= 20 + line_hash % 194 {
                        return 30;
                    }
                    let glyph = scroll_mix(((line as u64) << 20) ^ cell as u64 ^ 0x9e37_79b9);
                    let bit = 8 + (row - 4) * 5 + (column - 2);
                    if glyph % 6 != 0 && (glyph >> bit) & 1 == 1 { 220 } else { 30 }
                })
                .collect();
            Self { size, luma }
        }

        /// 문서의 `top` 줄부터 한 화면(Y 평면).
        fn view(&self, top: usize) -> &[u8] {
            let (width, height) = self.size;
            &self.luma[top * width..(top + height) * width]
        }
    }

    fn open_encoder((width, height): (usize, usize), fps: u32, max_kbps: u32) -> MfSoftwareH264Encoder {
        MfSoftwareH264Encoder::open(width as u32, height as u32, fps, max_kbps).unwrap()
    }

    /// Annex B 를 ffmpeg 로 풀어 장마다 Y 평면.
    fn decode_luma(stream: &[u8], (width, height): (usize, usize), name: &str) -> Vec<Vec<u8>> {
        let path = measure_file(&format!("gpv-mf-sw-{name}.h264"));
        std::fs::write(&path, stream).unwrap();
        let decoded = path.with_extension("yuv");
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(&path)
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "yuv420p"])
            .arg(&decoded)
            .status()
            .expect("ffmpeg on PATH");
        assert!(status.success(), "ffmpeg could not decode {}", path.display());
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=profile,color_space,color_range,color_primaries,color_transfer", "-of", "compact=p=0:nk=0"])
            .arg(&path)
            .output()
            .unwrap();
        println!("    ffprobe {name}: {}", String::from_utf8_lossy(&probe.stdout).trim());
        let raw = std::fs::read(&decoded).unwrap();
        std::fs::remove_file(&decoded).unwrap();
        std::fs::remove_file(&path).unwrap();
        raw.chunks_exact(width * height * 3 / 2).map(|frame| frame[..width * height].to_vec()).collect()
    }

    /// 인코더가 넣는 변환(BT.709) 그대로의 Y.
    fn luma_of(bgra: &[u8], (width, height): (usize, usize)) -> Vec<u8> {
        let mut i420 = vec![0; width * height * 3 / 2];
        bgra_to_i420_bt709(bgra, width, height, &mut i420);
        i420.truncate(width * height);
        i420
    }

    /// 시험 무늬(e2e 74 와 같은 그림 — 화면 전체가 장마다 바뀐다) 5초 · 30fps · 단 0 상한(8000k).
    #[test]
    #[ignore = "measures the Microsoft software H.264 encoder — run by hand (needs ffmpeg)"]
    fn mf_software_measure_encode_time_by_size() {
        use crate::capture_test_pattern::TestPatternSource;
        const FPS: u32 = 30;
        const FRAMES: usize = 150;
        for size in [(1280, 720), (1920, 1080), (2560, 1440)] {
            {
                let kind = "mf-sw";
                let mut encoder = open_encoder(size, FPS, 8_000);
                let mut source = TestPatternSource::new(size.0 as u32, size.1 as u32);
                let (mut times, mut stream, mut bytes, mut keyframes, mut empty, mut references) = (Vec::new(), Vec::new(), 0usize, 0, 0, Vec::new());
                for index in 0..FRAMES {
                    let bgra = source.next_frame().to_vec();
                    let started = std::time::Instant::now();
                    let annexb = encoder.encode_bgra(&bgra, (index as u64 * 1000 / u64::from(FPS)) as u32).unwrap();
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                    bytes += annexb.len();
                    empty += usize::from(annexb.is_empty());
                    keyframes += usize::from(annexb.windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 5));
                    if !annexb.is_empty() {
                        stream.extend_from_slice(annexb);
                        references.push(luma_of(&bgra, size));
                    }
                }
                drop(encoder);
                let decoded = decode_luma(&stream, size, &format!("{kind}-{}x{}", size.0, size.1));
                assert_eq!(decoded.len(), references.len(), "{kind}: every encoded frame decodes");
                let psnr = decoded.iter().zip(&references).map(|(d, r)| psnr_y(d, r)).sum::<f64>() / decoded.len() as f64;
                // 첫 장(초기화 · IDR)은 따로
                let first = times[0];
                let rest = &times[1..];
                let mut sorted = rest.to_vec();
                sorted.sort_by(f64::total_cmp);
                println!(
                    "{kind:>8} {}x{} {FPS}fps 8000k: encode avg {:.1} ms p95 {:.1} max {:.1} (first {first:.1}) · {} frames in, {} empty, {} keyframes · {:.0} kbps · decoded {} · PSNR(Y) avg {psnr:.2} dB",
                    size.0,
                    size.1,
                    rest.iter().sum::<f64>() / rest.len() as f64,
                    sorted[sorted.len() * 95 / 100],
                    sorted[sorted.len() - 1],
                    FRAMES,
                    empty,
                    keyframes,
                    bytes as f64 * 8.0 / (FRAMES as f64 / f64::from(FPS)) / 1000.0,
                    decoded.len(),
                );
            }
        }
    }

    /// 실제 화면에 가까운 글자 문서 스크롤(설계서 §8 표 1 과 같은 문서) 2초 뒤 같은 그림 2초 — 상한 · 화질 · 시간 · 보정 장.
    #[test]
    #[ignore = "measures the Microsoft software H.264 encoder on a scrolled page — run by hand (needs ffmpeg)"]
    fn mf_software_measure_scrolled_page() {
        for size in [(1920usize, 1080usize), (2560, 1440)] {
            let document = ScrollDocument::new(size, size.1 + 2 * 30 * 3 * SCROLL_LINE_HEIGHT);
            for step in [3 * SCROLL_LINE_HEIGHT, SCROLL_LINE_HEIGHT] {
                for (fps, max_kbps) in [(30u32, 8_000u32), (30, 4_000), (15, 1_500)] {
                    {
                        let kind = "mf-sw";
                        let mut encoder = open_encoder(size, fps, max_kbps);
                        let moving = 2 * fps as usize;
                        let total = moving + 2 * fps as usize;
                        let (mut stream, mut outputs, mut times, mut refs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                        for index in 0..total {
                            let top = index.min(moving - 1) * step;
                            let ts = (index as u64 * 1000 / u64::from(fps)) as u32;
                            let started = std::time::Instant::now();
                            let annexb = if index < moving {
                                let bgra: Vec<u8> = document.view(top).iter().flat_map(|&v| [v, v, v, 255]).collect();
                                let annexb = encoder.encode_bgra(&bgra, ts).unwrap();
                                refs.push(luma_of(&bgra, size));
                                annexb
                            } else {
                                encoder.encode_last_picture(ts).unwrap()
                            };
                            times.push(started.elapsed().as_secs_f64() * 1000.0);
                            outputs.push(annexb.len());
                            stream.extend_from_slice(annexb);
                        }
                        drop(encoder);
                        let decoded = decode_luma(&stream, size, &format!("scroll-{kind}-{}-{step}-{fps}-{max_kbps}", size.1));
                        let produced: Vec<usize> = (0..total).filter(|&i| outputs[i] > 0).collect();
                        assert_eq!(decoded.len(), produced.len());
                        let shown = |index: usize| produced.iter().rposition(|&p| p <= index).map(|at| psnr_y(&decoded[at], &refs[index.min(moving - 1)])).unwrap_or(f64::NAN);
                        let moving_psnr: Vec<f64> = (1..moving).map(shown).collect();
                        let per_second = |range: std::ops::Range<usize>| range.clone().map(|i| outputs[i]).sum::<usize>() as f64 * 8.0 / (range.len() as f64 / f64::from(fps)) / 1000.0;
                        let peak = (1..=total - fps as usize).map(|from| per_second(from..from + fps as usize)).fold(0.0, f64::max);
                        let mut real: Vec<f64> = times[1..moving].to_vec();
                        real.sort_by(f64::total_cmp);
                        let still_bytes: usize = outputs[moving..].iter().sum();
                        println!(
                            "{kind:>8} {}x{} {step:>2}px {fps}fps {max_kbps}k: moving {:.0} kbps (peak 1s {peak:.0}), PSNR(Y) avg {:.2} last {:.2}; encode avg {:.1} max {:.1} ms; still {} frames {still_bytes} B -> {:.2} dB (+{:.2}), refine encode avg {:.1} ms",
                            size.0,
                            size.1,
                            per_second(1..moving),
                            moving_psnr.iter().sum::<f64>() / moving_psnr.len() as f64,
                            shown(moving - 1),
                            real.iter().sum::<f64>() / real.len() as f64,
                            real[real.len() - 1],
                            total - moving,
                            shown(total - 1),
                            shown(total - 1) - shown(moving - 1),
                            times[moving..].iter().sum::<f64>() / (total - moving) as f64,
                        );
                    }
                }
            }
        }
    }

    /// 상한에 붙은 움직임 2초 뒤 같은 그림을 40장(`SOFTWARE_STILL_REFINE_FRAMES`) 더 넣는다 — 보정 장이 화질을 올리는가 · 매번 큰가.
    #[test]
    #[ignore = "measures how the Microsoft software H.264 encoder treats a repeated picture — run by hand (needs ffmpeg)"]
    fn mf_software_measure_still_refine() {
        const STILL: usize = 40;
        let size = MEASURE_SIZE;
        let bgra_of = |index: usize| -> Vec<u8> { moving_screen_luma(index).into_iter().flat_map(|v| [v, v, v, 255]).collect() };
        for (fps, max_kbps) in [(30u32, 8_000u32), (30, 4_000), (15, 1_500)] {
            {
                let kind = "mf-sw";
                let mut encoder = open_encoder(size, fps, max_kbps);
                let moving = 2 * fps as usize;
                let (mut stream, mut outputs, mut times) = (Vec::new(), Vec::new(), Vec::new());
                let mut last = Vec::new();
                for index in 0..moving + STILL {
                    let ts = (index as u64 * 1000 / u64::from(fps)) as u32;
                    let started = std::time::Instant::now();
                    let annexb = if index < moving {
                        last = bgra_of(index);
                        encoder.encode_bgra(&last, ts).unwrap()
                    } else {
                        encoder.encode_last_picture(ts).unwrap()
                    };
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                    outputs.push(annexb.len());
                    stream.extend_from_slice(annexb);
                }
                drop(encoder);
                let decoded = decode_luma(&stream, size, &format!("refine-{kind}-{fps}-{max_kbps}"));
                let produced: Vec<usize> = (0..outputs.len()).filter(|&i| outputs[i] > 0).collect();
                assert_eq!(decoded.len(), produced.len(), "{kind}: every encoded frame decodes");
                let reference = luma_of(&last, size);
                // 넣은 장마다 그때 화면에 있는 그림(마지막으로 나온 장)의 PSNR — 정지 그림 기준
                let shown_psnr = |index: usize| produced.iter().rposition(|&p| p <= index).map(|at| psnr_y(&decoded[at], &reference));
                let moving_kbps = outputs[1..moving].iter().sum::<usize>() as f64 * 8.0 / ((moving - 1) as f64 / f64::from(fps)) / 1000.0;
                let refine_ms = times[moving..].iter().sum::<f64>() / STILL as f64;
                println!("{kind:>8} {}x{} {fps}fps cap {max_kbps}k: moving {moving_kbps:.0} kbps; refine encode avg {refine_ms:.1} ms", size.0, size.1);
                let base = shown_psnr(moving - 1).unwrap_or(f64::NAN);
                println!("    last moving {:>6} B  {base:.2} dB", outputs[moving - 1]);
                let mut cumulative = 0;
                for offset in 1..=STILL {
                    let index = moving + offset - 1;
                    cumulative += outputs[index];
                    if [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 40].contains(&offset) {
                        let psnr = shown_psnr(index).unwrap_or(f64::NAN);
                        println!("    still +{offset:<3} {:>6} B  cumulative {cumulative:>7} B  PSNR(Y) {psnr:.2} dB ({:+.2})", outputs[index], psnr - base);
                    }
                }
            }
        }
    }
}
