//! `--capture --encoder mf-hw`: Media Foundation 하드웨어 H.264 MFT(비동기) — DOCS/remote-native-capture-design.md §3.1 · §8.
//! 캡쳐 어댑터의 MFT 를 고르고(MFTEnum2 + 어댑터 LUID — NVIDIA NVENC · Intel QSV · AMD AMF 가 전부 이 모양으로 나온다), 비디오
//! 프로세서가 만든 NV12 텍스처를 GPU 에 둔 채 받는다. 출력(Annex B)은 MFT 의 이벤트 스레드가 바로 FLV 로 쓴다 — 주 스레드는 캡쳐와
//! "다음 입력을 청했는가"만 본다.
//!
//! 이 개발기(NVIDIA)에서만 쟀다. 받아 주는 `ICodecAPI` 속성 · 이벤트 순서는 벤더마다 다를 자리다(§9) — 속성은 `SetValue` 의 결과로
//! 판정하고(`IsModifiable` 은 NVIDIA 에서 전부 미구현이다), 레이트 컨트롤 · 비트레이트만 빠질 수 없다.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Foundation::{E_POINTER, LUID};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncH264VProfile_High, ICodecAPI, IMF2DBuffer, IMFActivate, IMFAttributes, IMFDXGIDeviceManager,
    IMFMediaEventGenerator, IMFMediaType, IMFTransform, METransformDrainComplete, METransformHaveOutput, METransformMarker, METransformNeedInput, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFNominalRange_16_235,
    MFStartup, MFTEnum2, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT709, CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncH264CABACEnable, CODECAPI_AVEncMPVDefaultBPictureCount,
    CODECAPI_AVEncMPVGOPSize, CODECAPI_AVLowLatencyMode, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MFSTARTUP_FULL, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
    MF_MT_YUV_MATRIX, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UI4};

use crate::native_capture::{CursorShapeInbox, FlvStreamWriter, CAPTURE_EXIT_ENCODE_FAILED};

/// MF 샘플 시각의 단위(100ns)로 1ms.
pub(crate) const MF_TICKS_PER_MS: i64 = 10_000;

/// 하드웨어 MFT 에 거는 값(§8 실측). 순수 함수라 벤더 차이로 바꿀 때 테스트가 값을 본다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MfHardwareRateControl {
    pub(crate) mode: u32,
    pub(crate) mean_bps: u32,
    pub(crate) max_bps: u32,
    pub(crate) buffer_bits: u32,
}

/// 품질 모드(Quality)는 상한을 지키지 않는다 — NVIDIA 에서 상한 1000k 에 1614k, 4K 첫 IDR 0.7~1MB(8Mbps 링크에서 첫 화면이 0.7~1초
/// 늦는다). PeakConstrainedVBR 평균 6M · 최대 8M · 버퍼 2Mbit(250ms)에서 4K 60fps 깜빡이는 화면이 3005k, 첫 IDR 160KB 였다(§8 · 스파이크
/// `vbv`). 버퍼를 주지 않으면 드라이버 기본값이 88Mbit 라 첫 IDR 이 커진다. 같은 비율을 단의 상한(8000 · 4000 · 1500)에 건다.
pub(crate) fn mf_hardware_rate_control(max_kbps: u32) -> MfHardwareRateControl {
    let max_bps = max_kbps.saturating_mul(1000);
    MfHardwareRateControl {
        mode: eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
        mean_bps: max_bps / 4 * 3,
        max_bps,
        buffer_bits: max_kbps.saturating_mul(250),
    }
}

pub(crate) fn mf_variant_u32(value: u32) -> VARIANT {
    let mut variant = VARIANT::default();
    // SAFETY: 기본값(VT_EMPTY)에 형과 값을 같이 적는다 — 해제할 자원이 없는 형이다.
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_UI4;
        (*variant.Anonymous.Anonymous).Anonymous.ulVal = value;
    }
    variant
}

pub(crate) fn mf_variant_bool(value: bool) -> VARIANT {
    let mut variant = VARIANT::default();
    // SAFETY: 위와 같다.
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_BOOL;
        (*variant.Anonymous.Anonymous).Anonymous.boolVal = value.into();
    }
    variant
}

/// 인코더 속성 하나. `required` 가 거부되면 이 MFT 로는 상한을 지킬 수 없다 — 열지 못한 것으로 친다.
pub(crate) struct MfCodecProperty {
    pub(crate) name: &'static str,
    pub(crate) key: GUID,
    pub(crate) value: VARIANT,
    pub(crate) required: bool,
}

/// PCI 벤더 ID — NVIDIA.
const MF_VENDOR_ID_NVIDIA: u32 = 0x10DE;

/// `AVEncCommonQualityVsSpeed`(2026-12-08 §8 표 5 · 7). NVIDIA 1080p 60fps 8000k 글자 문서 스크롤이 33 에서 54px 18.6 → 25.1dB · 18px
/// +2.1dB, 장당 인코딩 평균 3.1 → 4.6ms — "0 이면 NVENC 점유가 절반"(§8)을 화질과 맞바꾼다. Intel 은 33 에서 −1.2dB 라 0. NVIDIA 4K 는
/// 33 의 최대 16.2ms 가 60fps 간격(16.7ms)에 닿아 0 — 2560×1440 까지만 올린다. 벤더를 모르면 0(재 본 적 없는 MFT).
fn mf_hardware_quality_vs_speed(vendor_id: Option<u32>, (width, height): (u32, u32)) -> u32 {
    if vendor_id == Some(MF_VENDOR_ID_NVIDIA) && u64::from(width) * u64::from(height) <= 2560 * 1440 {
        33
    } else {
        0
    }
}

/// 캡쳐 장치가 붙은 어댑터의 PCI 벤더 ID — MFT 는 그 어댑터의 LUID 로 골랐다(`hardware_h264_encoder_on_adapter`). 못 읽으면 None.
fn mf_device_vendor_id(device: &ID3D11Device) -> Option<u32> {
    let description = device.cast::<IDXGIDevice>().and_then(|device| unsafe { device.GetAdapter() }).and_then(|adapter| unsafe { adapter.GetDesc() });
    match description {
        Ok(description) => Some(description.VendorId),
        Err(error) => {
            agent_log!("capture: the capture adapter's vendor could not be read ({error}); the hardware encoder keeps the vendor-neutral settings");
            None
        }
    }
}

/// `open` 이 거는 속성 그대로 — 측정(`tests`)도 이것에서 시작한다.
fn mf_product_codec_properties(device: &ID3D11Device, size: (u32, u32), rate: MfHardwareRateControl) -> Vec<MfCodecProperty> {
    mf_hardware_codec_properties(rate, mf_hardware_quality_vs_speed(mf_device_vendor_id(device), size))
}

fn mf_hardware_codec_properties(rate: MfHardwareRateControl, quality_vs_speed: u32) -> Vec<MfCodecProperty> {
    let property = |name, key, value, required| MfCodecProperty { name, key, value, required };
    vec![
        property("AVLowLatencyMode", CODECAPI_AVLowLatencyMode, mf_variant_bool(true), false),
        property("AVEncCommonRateControlMode", CODECAPI_AVEncCommonRateControlMode, mf_variant_u32(rate.mode), true),
        property("AVEncCommonMeanBitRate", CODECAPI_AVEncCommonMeanBitRate, mf_variant_u32(rate.mean_bps), true),
        property("AVEncCommonMaxBitRate", CODECAPI_AVEncCommonMaxBitRate, mf_variant_u32(rate.max_bps), true),
        property("AVEncCommonBufferSize", CODECAPI_AVEncCommonBufferSize, mf_variant_u32(rate.buffer_bits), false),
        // 실행 머리의 IDR 하나(§4 — 무한 GOP). 뷰어가 키프레임이 필요하면 net 이 캡쳐를 다시 띄운다.
        property("AVEncMPVGOPSize", CODECAPI_AVEncMPVGOPSize, mf_variant_u32(u32::MAX), false),
        // NVIDIA 는 거부한다(E_INVALIDARG) — 그래도 B 프레임은 없다(§8). 다른 벤더에게는 뷰어의 "B 프레임 0" 을 청하는 자리다.
        property("AVEncMPVDefaultBPictureCount", CODECAPI_AVEncMPVDefaultBPictureCount, mf_variant_u32(0), false),
        // 벤더 · 크기로 가른다 — `mf_hardware_quality_vs_speed`.
        property("AVEncCommonQualityVsSpeed", CODECAPI_AVEncCommonQualityVsSpeed, mf_variant_u32(quality_vs_speed), false),
        property("AVEncH264CABACEnable", CODECAPI_AVEncH264CABACEnable, mf_variant_bool(true), false),
    ]
}

/// MFT 이벤트 스레드 → 주 스레드.
enum MfEncoderEvent {
    NeedInput,
    /// 액세스 유닛 하나를 썼다(바이트). 넣은 순서대로 나온다 — B 프레임이 없다(§8).
    Output(usize),
    /// 이 종료 코드로 캡쳐를 끝낸다(파이프가 닫힘 = `CAPTURE_EXIT_OK`, 인코딩 실패).
    Ended(i32),
}

/// 인터페이스 포인터를 이벤트 스레드로 넘긴다. 비동기 MFT 는 자유 스레드다 — ProcessInput(주 스레드)과 GetEvent · ProcessOutput(이벤트
/// 스레드)을 다른 스레드에서 부르는 것이 MF 의 비동기 MFT 계약이고, 두 스레드 모두 MTA 에 들어간다.
struct MfSendable<T>(T);
// SAFETY: 위 주석 — 넘기는 것은 비동기 MFT 하나뿐이다.
unsafe impl<T> Send for MfSendable<T> {}

pub(crate) struct MfHardwareH264Encoder {
    transform: IMFTransform,
    activate: IMFActivate,
    // MFT 가 장치를 쓰는 동안 살아 있어야 한다.
    _device_manager: IMFDXGIDeviceManager,
    events: mpsc::Receiver<MfEncoderEvent>,
    /// 받은 METransformNeedInput 중 아직 쓰지 않은 수.
    input_requests: u32,
    /// 이벤트 스레드가 쓴 액세스 유닛의 바이트 중 주 스레드가 아직 가져가지 않은 것(`take_output_bytes`).
    output_bytes: VecDeque<usize>,
    mean_frame_bytes: usize,
    shutting_down: Arc<AtomicBool>,
    frame_duration_ticks: i64,
    /// 이벤트 스레드의 writer 가 다음 출력 앞에 쓸 커서 모양을 받는 칸.
    cursor_shapes: CursorShapeInbox,
}

/// Windows N · KN 판은 Media Feature Pack 이 없으면 mfplat.dll 이 없다. 도우미 exe 는 그것을 지연 로드하므로(remote/bins/build.rs) MF 함수를
/// 처음 부르기 전에 반드시 이것을 거친다 — 건너뛰면 지연 로드 실패 예외(0xC06D007E)로 캡쳐 자식이 죽어, 열기 실패 종료 코드로 다음 인코더
/// 후보로 넘어가지 못한다.
pub(crate) fn media_foundation_available() -> Result<(), String> {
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

pub(crate) fn join_com_multithreaded_apartment() -> Result<(), String> {
    // S_FALSE(이미 MTA)도 성공이다. RPC_E_CHANGED_MODE 면 이 스레드가 STA 라 비동기 MFT 를 부를 수 없다.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().map_err(|error| format!("COM did not start in the multithreaded apartment: {error}"))
}

pub(crate) fn mft_friendly_name(activate: &IMFActivate) -> String {
    let (mut text, mut length) = (PWSTR::null(), 0);
    match unsafe { activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut length) } {
        Ok(()) => {
            let name = unsafe { text.to_string() }.unwrap_or_else(|error| format!("(name not UTF-16: {error})"));
            unsafe { CoTaskMemFree(Some(text.0 as _)) };
            name
        }
        Err(error) => format!("(no name: {error})"),
    }
}

/// 이 어댑터의 하드웨어 H.264 인코더(정렬된 첫 번째). 없으면 Err — 감독 루프가 다음 후보로 내려간다.
fn hardware_h264_encoder_on_adapter(adapter_luid: LUID) -> Result<IMFActivate, String> {
    let mut attributes: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut attributes, 1) }.map_err(|error| format!("MFCreateAttributes failed: {error}"))?;
    let attributes = attributes.ok_or("MFCreateAttributes returned nothing")?;
    let luid_bytes = [adapter_luid.LowPart.to_le_bytes(), adapter_luid.HighPart.to_le_bytes()].concat();
    unsafe { attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid_bytes) }.map_err(|error| format!("the adapter LUID filter was not set: {error}"))?;
    let output_type = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
    let (mut found, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0u32);
    unsafe { MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(&output_type), &attributes, &mut found, &mut count) }
        .map_err(|error| format!("MFTEnum2 failed: {error}"))?;
    let mut activates = Vec::with_capacity(count as usize);
    if !found.is_null() {
        for index in 0..count as usize {
            // SAFETY: MFTEnum2 가 `count` 개의 참조를 넘겨준 배열이다 — 하나씩 꺼내 소유를 옮기고(read) 배열만 놓는다.
            activates.extend(unsafe { std::ptr::read(found.add(index)) });
        }
        unsafe { CoTaskMemFree(Some(found as _)) };
    }
    activates.into_iter().next().ok_or_else(|| format!("no hardware H.264 encoder on the capture adapter (LUID {:08x}:{:08x})", adapter_luid.HighPart, adapter_luid.LowPart))
}

pub(crate) fn video_media_type(subtype: &GUID, (width, height): (u32, u32), fps: u32) -> windows::core::Result<IMFMediaType> {
    let media_type = unsafe { MFCreateMediaType()? };
    unsafe {
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media_type.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(width) << 32) | u64::from(height))?;
        media_type.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
        media_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        // 비디오 프로세서가 BT.709 제한 범위로 바꾼다 — 인코더가 SPS 의 VUI 에 같은 것을 적는다(§4).
        media_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    }
    Ok(media_type)
}

impl MfHardwareH264Encoder {
    /// `device` = 캡쳐가 쓰는 장치(멀티스레드 보호가 켜져 있어야 한다). `output` 에 FLV 를 쓴다.
    pub(crate) fn open(adapter_luid: LUID, device: &ID3D11Device, size: (u32, u32), fps: u32, max_kbps: u32, output: impl std::io::Write + Send + 'static) -> Result<Self, String> {
        let rate = mf_hardware_rate_control(max_kbps);
        Self::open_with_properties(adapter_luid, device, size, fps, rate, mf_product_codec_properties(device, size, rate), output).map(|(encoder, _refused)| encoder)
    }

    /// 측정(`tests`)이 속성을 바꿔 열 수 있게 가른 것. 둘째 값 = 거부된 속성 이름(로그에도 적는다).
    fn open_with_properties(
        adapter_luid: LUID,
        device: &ID3D11Device,
        size: (u32, u32),
        fps: u32,
        rate: MfHardwareRateControl,
        properties: Vec<MfCodecProperty>,
        output: impl std::io::Write + Send + 'static,
    ) -> Result<(Self, Vec<&'static str>), String> {
        let max_kbps = rate.max_bps / 1000;
        media_foundation_available()?;
        join_com_multithreaded_apartment()?;
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.map_err(|error| format!("MFStartup failed: {error}"))?;
        let activate = hardware_h264_encoder_on_adapter(adapter_luid)?;
        let name = mft_friendly_name(&activate);
        let failed = |what: &str, error: windows::core::Error| format!("hardware H.264 encoder '{name}': {what} failed: {error}");
        let transform: IMFTransform = unsafe { activate.ActivateObject() }.map_err(|error| failed("ActivateObject", error))?;
        let attributes = unsafe { transform.GetAttributes() }.map_err(|error| failed("GetAttributes", error))?;
        // 비동기 MFT 는 이것을 켜야 ProcessInput 을 받는다.
        unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }.map_err(|error| failed("MF_TRANSFORM_ASYNC_UNLOCK", error))?;
        if let Err(error) = unsafe { attributes.SetUINT32(&MF_LOW_LATENCY, 1) } {
            agent_log!("capture: hardware H.264 encoder '{name}' refused MF_LOW_LATENCY ({error}); continuing");
        }
        let (mut reset_token, mut device_manager) = (0u32, None);
        unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut device_manager) }.map_err(|error| failed("MFCreateDXGIDeviceManager", error))?;
        let device_manager = device_manager.ok_or_else(|| failed("MFCreateDXGIDeviceManager", E_POINTER.into()))?;
        unsafe { device_manager.ResetDevice(device, reset_token) }.map_err(|error| failed("IMFDXGIDeviceManager::ResetDevice", error))?;
        unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, device_manager.as_raw() as usize) }.map_err(|error| failed("MFT_MESSAGE_SET_D3D_MANAGER", error))?;
        let codec: ICodecAPI = transform.cast().map_err(|error| failed("ICodecAPI", error))?;
        // 스파이크가 잰 순서 그대로 형식을 정하기 전과 뒤에 한 번씩 건다 — 벤더에 따라 형식을 정한 뒤에야 받는 속성이 있다.
        let mut accepted = vec![false; properties.len()];
        let set_all = |accepted: &mut [bool]| {
            for (property, accepted) in properties.iter().zip(accepted.iter_mut()) {
                *accepted |= unsafe { codec.SetValue(&property.key, &property.value) }.is_ok();
            }
        };
        set_all(&mut accepted);
        let output_type = video_media_type(&MFVideoFormat_H264, size, fps)
            .and_then(|output_type| unsafe {
                output_type.SetUINT32(&MF_MT_AVG_BITRATE, rate.mean_bps)?;
                output_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
                Ok(output_type)
            })
            .map_err(|error| failed("the H.264 media type", error))?;
        unsafe { transform.SetOutputType(0, &output_type, 0) }.map_err(|error| failed(&format!("SetOutputType(H.264 {}x{} {fps}fps High)", size.0, size.1), error))?;
        let input_type = video_media_type(&MFVideoFormat_NV12, size, fps).map_err(|error| failed("the NV12 media type", error))?;
        unsafe { transform.SetInputType(0, &input_type, 0) }.map_err(|error| failed("SetInputType(NV12)", error))?;
        set_all(&mut accepted);
        let refused: Vec<&'static str> = properties.iter().zip(&accepted).filter(|(_, accepted)| !**accepted).map(|(property, _)| property.name).collect();
        if !refused.is_empty() {
            agent_log!("capture: hardware H.264 encoder '{name}' refused {refused:?}; continuing without them");
        }
        if let Some(property) = properties.iter().zip(&accepted).find(|(property, accepted)| property.required && !**accepted) {
            return Err(format!("hardware H.264 encoder '{name}' refused {}, so it cannot keep the {max_kbps} kbps cap", property.0.name));
        }
        let stream_info = unsafe { transform.GetOutputStreamInfo(0) }.map_err(|error| failed("GetOutputStreamInfo", error))?;
        let provides_samples = stream_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        // MFT 가 샘플을 주지 않으면 우리가 만든다 — 크기를 모른다고 하는 MFT 를 위해 NV12 한 장 크기를 바닥으로 둔다.
        let output_buffer_bytes = stream_info.cbSize.max(size.0 * size.1 * 3 / 2);
        unsafe {
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(|error| failed("BEGIN_STREAMING", error))?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(|error| failed("START_OF_STREAM", error))?;
        }
        agent_log!("capture: hardware H.264 encoder '{name}' opened at {}x{} {fps}fps, peak {max_kbps} kbps", size.0, size.1);
        let (event_sender, events) = mpsc::channel();
        let shutting_down = Arc::new(AtomicBool::new(false));
        let writer = FlvStreamWriter::new(output);
        let cursor_shapes = writer.cursor_shape_inbox();
        let pump = MfEventPump { transform: MfSendable(transform.clone()), provides_samples, output_buffer_bytes, writer, events: event_sender, shutting_down: Arc::clone(&shutting_down) };
        std::thread::Builder::new().name("gpv-capture-mf-events".into()).spawn(move || pump.run()).map_err(|error| format!("the encoder event thread did not start: {error}"))?;
        let encoder = Self {
            transform,
            activate,
            _device_manager: device_manager,
            events,
            input_requests: 0,
            output_bytes: VecDeque::new(),
            mean_frame_bytes: (rate.mean_bps / fps.max(1) / 8) as usize,
            shutting_down,
            frame_duration_ticks: 10_000_000 / i64::from(fps.max(1)),
            cursor_shapes,
        };
        Ok((encoder, refused))
    }

    pub(crate) fn cursor_shape_inbox(&self) -> CursorShapeInbox {
        self.cursor_shapes.clone()
    }

    /// MFT 가 다음 입력을 청할 때까지 기다린다. Err(code) = 이벤트 스레드가 끝났다.
    pub(crate) fn wait_for_input_request(&mut self) -> Result<(), i32> {
        while self.input_requests == 0 {
            match self.events.recv() {
                Ok(event) => self.take_event(event)?,
                Err(mpsc::RecvError) => return Err(self.event_thread_vanished()),
            }
        }
        Ok(())
    }

    /// 화면이 멈춰 있는 동안 불린다 — 이벤트 스레드가 끝났으면(파이프 닫힘 · 인코딩 실패) 그 코드.
    pub(crate) fn check_still_running(&mut self) -> Result<(), i32> {
        loop {
            match self.events.try_recv() {
                Ok(event) => self.take_event(event)?,
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => return Err(self.event_thread_vanished()),
            }
        }
    }

    fn take_event(&mut self, event: MfEncoderEvent) -> Result<(), i32> {
        match event {
            MfEncoderEvent::NeedInput => {
                self.input_requests += 1;
                Ok(())
            }
            MfEncoderEvent::Output(bytes) => {
                self.output_bytes.push_back(bytes);
                Ok(())
            }
            MfEncoderEvent::Ended(code) => Err(code),
        }
    }

    /// 가장 먼저 나온, 아직 가져가지 않은 액세스 유닛의 바이트. MFT 는 출력을 낸 뒤에야 다음 입력을 청하므로(§8 — NVIDIA)
    /// `wait_for_input_request` 가 돌아오면 앞 장의 크기가 여기 있다. 먼저 청하는 MFT 라면 늦게 온다.
    pub(crate) fn take_output_bytes(&mut self) -> Option<usize> {
        self.output_bytes.pop_front()
    }

    /// 레이트 컨트롤의 장당 평균 예산(평균 비트레이트 / fps).
    pub(crate) fn mean_frame_bytes(&self) -> usize {
        self.mean_frame_bytes
    }

    fn event_thread_vanished(&self) -> i32 {
        agent_log!("capture: the hardware encoder's event thread ended without saying why");
        CAPTURE_EXIT_ENCODE_FAILED
    }

    /// `wait_for_input_request` 뒤에만 부른다. `ts_ms` 는 캡쳐 시각(실행 시작부터) — 출력 태그의 타임스탬프가 된다.
    pub(crate) fn encode_texture(&mut self, nv12: &ID3D11Texture2D, ts_ms: u32) -> Result<(), i32> {
        let submit = || -> windows::core::Result<()> {
            let sample = unsafe { MFCreateSample()? };
            let buffer = unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, nv12, 0, false)? };
            // 길이를 적지 않으면 0 바이트 버퍼로 보고 거르는 MFT 가 있다(스파이크에서 이 순서로 쟀다).
            let surface: IMF2DBuffer = buffer.cast()?;
            unsafe {
                buffer.SetCurrentLength(surface.GetContiguousLength()?)?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(i64::from(ts_ms) * MF_TICKS_PER_MS)?;
                sample.SetSampleDuration(self.frame_duration_ticks)?;
                self.transform.ProcessInput(0, &sample, 0)
            }
        };
        submit().map_err(|error| {
            agent_log!("capture: the hardware encoder did not take a frame: {error}");
            CAPTURE_EXIT_ENCODE_FAILED
        })?;
        self.input_requests -= 1;
        Ok(())
    }
}

impl Drop for MfHardwareH264Encoder {
    fn drop(&mut self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        // 인코더 세션을 놓고, 이벤트 스레드의 GetEvent 를 MF_E_SHUTDOWN 으로 풀어 준다. MFShutdown 은 부르지 않는다 — 이 객체가 놓이면
        // 캡쳐 자식은 곧바로 끝나고, 이벤트 스레드가 아직 MF 를 부르고 있을 수 있다.
        if let Err(error) = unsafe { self.activate.ShutdownObject() } {
            agent_log!("capture: the hardware encoder did not shut down: {error}");
        }
    }
}

/// MFT 이벤트 스레드 — 청함을 주 스레드에 알리고, 나온 액세스 유닛을 FLV 로 쓴다.
struct MfEventPump<W: std::io::Write> {
    transform: MfSendable<IMFTransform>,
    provides_samples: bool,
    output_buffer_bytes: u32,
    writer: FlvStreamWriter<W>,
    events: mpsc::Sender<MfEncoderEvent>,
    shutting_down: Arc<AtomicBool>,
}

impl<W: std::io::Write> MfEventPump<W> {
    fn run(mut self) {
        let code = self.pump_until_ended();
        // 주 스레드가 먼저 끝났으면 받을 곳이 없다 — 프로세스가 내려가는 중이다.
        let _ = self.events.send(MfEncoderEvent::Ended(code));
    }

    /// 돌려주는 값이 캡쳐의 종료 코드다.
    fn pump_until_ended(&mut self) -> i32 {
        if let Err(problem) = join_com_multithreaded_apartment() {
            agent_log!("capture: the encoder event thread: {problem}");
            return CAPTURE_EXIT_ENCODE_FAILED;
        }
        let generator: IMFMediaEventGenerator = match self.transform.0.cast() {
            Ok(generator) => generator,
            Err(error) => {
                agent_log!("capture: the hardware encoder has no event generator: {error}");
                return CAPTURE_EXIT_ENCODE_FAILED;
            }
        };
        loop {
            let event = match unsafe { generator.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) } {
                Ok(event) => event,
                Err(error) => {
                    if !self.shutting_down.load(Ordering::SeqCst) {
                        agent_log!("capture: waiting for a hardware encoder event failed: {error}");
                    }
                    return CAPTURE_EXIT_ENCODE_FAILED;
                }
            };
            let (event_type, status) = match unsafe { event.GetType().and_then(|event_type| event.GetStatus().map(|status| (event_type, status))) } {
                Ok(read) => read,
                Err(error) => {
                    agent_log!("capture: a hardware encoder event could not be read: {error}");
                    return CAPTURE_EXIT_ENCODE_FAILED;
                }
            };
            if let Err(error) = status.ok() {
                agent_log!("capture: the hardware encoder reported a failure (event {event_type}): {error}");
                return CAPTURE_EXIT_ENCODE_FAILED;
            }
            match event_type as i32 {
                t if t == METransformNeedInput.0 => {
                    if self.events.send(MfEncoderEvent::NeedInput).is_err() {
                        return CAPTURE_EXIT_ENCODE_FAILED;
                    }
                }
                t if t == METransformHaveOutput.0 => {
                    if let Err(code) = self.write_one_output() {
                        return code;
                    }
                }
                // 드레인 · 표식은 청하지 않았다 — 와도 할 일이 없다.
                t if t == METransformDrainComplete.0 || t == METransformMarker.0 => {}
                other => agent_log!("capture: the hardware encoder sent an unexpected event {other}"),
            }
        }
    }

    fn write_one_output(&mut self) -> Result<(), i32> {
        let transform = &self.transform.0;
        let failed = |what: &str, error: windows::core::Error| {
            agent_log!("capture: the hardware encoder's output: {what} failed: {error}");
            CAPTURE_EXIT_ENCODE_FAILED
        };
        let our_sample = if self.provides_samples {
            None
        } else {
            let sample = unsafe { MFCreateSample() }.map_err(|error| failed("MFCreateSample", error))?;
            let buffer = unsafe { MFCreateMemoryBuffer(self.output_buffer_bytes) }.map_err(|error| failed("MFCreateMemoryBuffer", error))?;
            unsafe { sample.AddBuffer(&buffer) }.map_err(|error| failed("AddBuffer", error))?;
            Some(sample)
        };
        let mut output = MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(our_sample), dwStatus: 0, pEvents: ManuallyDrop::new(None) };
        let mut status = 0;
        let produced = unsafe { transform.ProcessOutput(0, std::slice::from_mut(&mut output), &mut status) };
        // 구조체의 두 참조는 ManuallyDrop 이라 손으로 꺼내 소유를 돌려받는다 — 꺼내지 않으면 장마다 샌다.
        let sample = unsafe { ManuallyDrop::take(&mut output.pSample) };
        drop(unsafe { ManuallyDrop::take(&mut output.pEvents) });
        if let Err(error) = produced {
            if error.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                // 출력 형식을 다시 정하라는 뜻이다(크기는 그대로다) — MFT 가 내놓는 첫 형식을 받는다.
                let renegotiated = unsafe { transform.GetOutputAvailableType(0, 0).and_then(|media_type| transform.SetOutputType(0, &media_type, 0)) };
                return renegotiated.map_err(|error| failed("taking the encoder's new output type", error));
            }
            return Err(failed("ProcessOutput", error));
        }
        let sample = sample.ok_or_else(|| failed("ProcessOutput", E_POINTER.into()))?;
        let sample_time = unsafe { sample.GetSampleTime() }.map_err(|error| failed("GetSampleTime", error))?;
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(|error| failed("ConvertToContiguousBuffer", error))?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
        unsafe { buffer.Lock(&mut data, None, Some(&mut length)) }.map_err(|error| failed("locking the output buffer", error))?;
        // SAFETY: Lock 이 Unlock 까지 유효한 `length` 바이트를 준다.
        let annexb = unsafe { std::slice::from_raw_parts(data, length as usize) };
        let written = self.writer.write_access_unit(annexb, (sample_time / MF_TICKS_PER_MS) as u32);
        if let Err(error) = unsafe { buffer.Unlock() } {
            return Err(failed("unlocking the output buffer", error));
        }
        written?;
        // 주 스레드가 먼저 끝났으면 받을 곳이 없다 — NeedInput 을 못 보낼 때와 같이 끝낸다.
        self.events.send(MfEncoderEvent::Output(length as usize)).map_err(|_| CAPTURE_EXIT_ENCODE_FAILED)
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
    fn the_rate_control_is_peak_constrained_with_a_quarter_second_buffer() {
        // §8 의 스파이크 `vbv`(평균 6M · 최대 8M · 버퍼 2Mbit) — 단마다 같은 비율
        assert_eq!(mf_hardware_rate_control(8_000), MfHardwareRateControl { mode: 1, mean_bps: 6_000_000, max_bps: 8_000_000, buffer_bits: 2_000_000 });
        assert_eq!(mf_hardware_rate_control(1_500), MfHardwareRateControl { mode: 1, mean_bps: 1_125_000, max_bps: 1_500_000, buffer_bits: 375_000 });
        // 품질 모드(3)는 상한을 지키지 않는다 — 쓰지 않는다
        assert_ne!(mf_hardware_rate_control(4_000).mode, windows::Win32::Media::MediaFoundation::eAVEncCommonRateControlMode_Quality.0 as u32);
        let required: Vec<&str> = mf_hardware_codec_properties(mf_hardware_rate_control(4_000), 0).into_iter().filter(|property| property.required).map(|property| property.name).collect();
        assert_eq!(required, ["AVEncCommonRateControlMode", "AVEncCommonMeanBitRate", "AVEncCommonMaxBitRate"]);
    }

    #[test]
    fn quality_vs_speed_is_raised_only_on_nvidia_up_to_1440p() {
        // §8 표 5 · 7: NVIDIA 는 33 이 스크롤을 살리고, 4K 는 60fps 간격에 닿고, Intel 은 나빠진다
        let nvidia = Some(MF_VENDOR_ID_NVIDIA);
        assert_eq!(mf_hardware_quality_vs_speed(nvidia, (1920, 1080)), 33);
        assert_eq!(mf_hardware_quality_vs_speed(nvidia, (2560, 1440)), 33);
        assert_eq!(mf_hardware_quality_vs_speed(nvidia, (3840, 2160)), 0);
        assert_eq!(mf_hardware_quality_vs_speed(nvidia, (2560, 1600)), 0);
        assert_eq!(mf_hardware_quality_vs_speed(Some(0x8086), (1920, 1080)), 0, "Intel");
        assert_eq!(mf_hardware_quality_vs_speed(Some(0x1002), (1920, 1080)), 0, "AMD — not measured");
        assert_eq!(mf_hardware_quality_vs_speed(None, (1920, 1080)), 0, "unknown vendor");
        let quality = |vendor| {
            let properties = mf_hardware_codec_properties(mf_hardware_rate_control(8_000), mf_hardware_quality_vs_speed(vendor, (1920, 1080)));
            let property = properties.into_iter().find(|property| property.key == CODECAPI_AVEncCommonQualityVsSpeed).unwrap();
            unsafe { property.value.Anonymous.Anonymous.Anonymous.ulVal }
        };
        assert_eq!((quality(nvidia), quality(Some(0x8086))), (33, 0));
    }


    use super::still_picture_measure::{measure_file, psnr_y, ScrollDocument, MEASURE_SIZE, SCROLL_LINE_HEIGHT};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11DeviceContext, ID3D11Multithread, D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
    use windows::Win32::Media::MediaFoundation::{
        eAVEncAdaptiveMode_None, eAVEncCommonRateControlMode_CBR, eAVScenarioInfo_DisplayRemoting, eAVScenarioInfo_DisplayRemotingWithFeatureMap,
        CODECAPI_AVEncAdaptiveMode, CODECAPI_AVEncVideoMaxNumRefFrame, CODECAPI_AVScenarioInfo,
    };

    /// 측정용 D3D11 장치와 NV12 텍스처 — 화면을 잡지 않고 합성 Y 평면을 올린다(UV 는 회색).
    struct MfMeasureRig {
        size: (usize, usize),
        luid: LUID,
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        staging: ID3D11Texture2D,
        ring: Vec<ID3D11Texture2D>,
    }

    impl MfMeasureRig {
        fn on_adapter(adapter: &IDXGIAdapter1, size: (usize, usize)) -> Result<Self, String> {
            let (width, height) = size;
            let luid = unsafe { adapter.GetDesc1() }.map_err(|error| format!("GetDesc1: {error}"))?.AdapterLuid;
            let (mut device, mut context) = (None, None);
            unsafe {
                D3D11CreateDevice(
                    adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .map_err(|error| format!("D3D11CreateDevice(video): {error}"))?;
            let (device, context) = (device.ok_or("D3D11CreateDevice returned no device")?, context.ok_or("D3D11CreateDevice returned no context")?);
            // MFT 가 자기 스레드에서 같은 컨텍스트를 쓴다(capture_dxgi_windows 와 같은 이유). 돌려주는 값은 이전 설정이다.
            let _ = unsafe { device.cast::<ID3D11Multithread>().map_err(|error| format!("ID3D11Multithread: {error}"))?.SetMultithreadProtected(true) };
            let texture = |usage, bind: u32, cpu: u32| -> Result<ID3D11Texture2D, String> {
                let description = D3D11_TEXTURE2D_DESC {
                    Width: width as u32,
                    Height: height as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: usage,
                    BindFlags: bind,
                    CPUAccessFlags: cpu,
                    MiscFlags: 0,
                };
                let mut texture = None;
                unsafe { device.CreateTexture2D(&description, None, Some(&mut texture)) }.map_err(|error| format!("an NV12 texture: {error}"))?;
                texture.ok_or_else(|| "CreateTexture2D returned nothing".to_string())
            };
            let staging = texture(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_WRITE.0 as u32)?;
            let ring = (0..4).map(|_| texture(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)).collect::<Result<_, _>>()?;
            Ok(Self { size, luid, device, context, staging, ring })
        }

        /// `luma`(폭 × 높이 Y 평면)를 링의 `slot` 에 올린다.
        fn upload(&self, slot: usize, luma: &[u8]) {
            let (width, height) = self.size;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe { self.context.Map(&self.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped)) }.unwrap();
            let (pitch, data) = (mapped.RowPitch as usize, mapped.pData as *mut u8);
            // NV12 스테이징의 UV 평면은 Y 평면 바로 뒤(행 간격 × 높이)에서 시작한다.
            for row in 0..height {
                unsafe { std::ptr::copy_nonoverlapping(luma[row * width..].as_ptr(), data.add(row * pitch), width) };
            }
            for row in height..height * 3 / 2 {
                unsafe { std::ptr::write_bytes(data.add(row * pitch), 128, width) };
            }
            unsafe {
                self.context.Unmap(&self.staging, 0);
                self.context.CopyResource(&self.ring[slot], &self.staging);
            }
        }
    }

    /// 이 PC 의 DXGI 어댑터(이름, 어댑터) — 하드웨어 MFT 가 없는 어댑터(Basic Render · DisplayLink)도 넣어 무엇이 막혔는지 찍는다.
    fn measure_adapters() -> Vec<(String, IDXGIAdapter1)> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        // 열거는 DXGI_ERROR_NOT_FOUND 로 끝난다 — 그 밖의 실패도 여기서 멈춘다(측정용).
        (0..)
            .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok())
            .map(|adapter| {
                let description = unsafe { adapter.GetDesc1() }.unwrap().Description;
                let length = description.iter().position(|&unit| unit == 0).unwrap_or(description.len());
                (String::from_utf16_lossy(&description[..length]), adapter)
            })
            .collect()
    }

    /// 상한에 붙은 움직임 2초 뒤 같은 NV12 텍스처를 `STILL_FRAMES` 장 더 넣고 장마다 바이트 · PSNR(Y)을 찍는다(`still_picture_measure`).
    /// 화면을 잡지도 창을 띄우지도 않는다(합성 NV12). 이 무늬(움직이는 동안 23dB)는 실제 화면보다 훨씬 가혹하다 —
    /// 판단은 아래 `hardware_encoder_refines_a_scrolled_page` 로 했다(DOCS/remote-native-capture-design.md §8 2026-12-08).
    /// `cargo test -p gpv-remote-agent --lib hardware_encoder_refines_a_still_picture -- --ignored --nocapture`
    #[test]
    #[ignore = "measures this machine's hardware H.264 encoder — run by hand"]
    fn hardware_encoder_refines_a_still_picture() {
        for (fps, max_kbps) in [(60, 8_000), (30, 4_000)] {
            for still in [MfStillMeasure::Repeat, MfStillMeasure::ForceKeyFrame, MfStillMeasure::RepeatEvery(100)] {
                measure_hardware_still_refinement(fps, max_kbps, still);
            }
        }
    }

    /// 정지 구간에서 무엇을 하나 — 같은 텍스처를 프레임 간격으로 다시 넣기 / 첫 정지 장을 IDR 로 / 같은 텍스처를 이 ms 간격으로.
    #[derive(Debug, Clone, Copy)]
    enum MfStillMeasure {
        Repeat,
        ForceKeyFrame,
        RepeatEvery(u64),
    }

    fn measure_hardware_still_refinement(fps: u32, max_kbps: u32, still: MfStillMeasure) {
        use super::still_picture_measure::{decode_y_planes, moving_screen_luma, print_still_refinement_table, STILL_FRAMES};
        use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};

        let (width, height) = MEASURE_SIZE;
        let rig = MfMeasureRig::on_adapter(&measure_adapters().remove(0).1, MEASURE_SIZE).unwrap();
        let flv_path = measure_file(&format!("gpv-still-refine-mf-{fps}-{max_kbps}.flv"));
        let file = std::fs::File::create(&flv_path).unwrap();
        let mut encoder = MfHardwareH264Encoder::open(rig.luid, &rig.device, (width as u32, height as u32), fps, max_kbps, file).unwrap();

        let moving = 2 * fps as usize;
        let interval = Duration::from_secs(1) / fps;
        let started = Instant::now();
        let mut last_slot = 0;
        let still_gap = match still {
            MfStillMeasure::RepeatEvery(ms) => Duration::from_millis(ms),
            MfStillMeasure::Repeat | MfStillMeasure::ForceKeyFrame => interval,
        };
        for index in 0..moving + STILL_FRAMES {
            encoder.wait_for_input_request().unwrap();
            let at = if index < moving { interval * index as u32 } else { interval * (moving as u32 - 1) + still_gap * (index - moving + 1) as u32 };
            let due = started + at;
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            if index < moving {
                last_slot = index % rig.ring.len();
                rig.upload(last_slot, &moving_screen_luma(index));
            }
            if index == moving {
                let codec: ICodecAPI = encoder.transform.cast().unwrap();
                let set = match still {
                    MfStillMeasure::Repeat | MfStillMeasure::RepeatEvery(_) => Ok(()),
                    MfStillMeasure::ForceKeyFrame => unsafe { codec.SetValue(&windows::Win32::Media::MediaFoundation::CODECAPI_AVEncVideoForceKeyFrame, &mf_variant_u32(1)) },
                };
                set.unwrap();
            }
            // 정지 구간은 마지막으로 넣은 슬롯을 그대로 다시 넣는다(compose · convert 없이).
            encoder.encode_texture(&rig.ring[last_slot], at.as_millis() as u32).unwrap();
        }
        // 마지막 장이 나오면 MFT 가 다음 입력을 청한다.
        encoder.wait_for_input_request().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        drop(encoder);

        let mut parser = FlvVideoParser::new();
        parser.feed(&std::fs::read(&flv_path).unwrap());
        // 하드웨어는 장을 건너뛰지 않는다 — n 번째 태그가 n 번째로 넣은 장이다.
        let mut outputs = Vec::new();
        while let Some(item) = parser.next_item().unwrap() {
            if let FlvVideoItem::Frame { data, .. } = item {
                outputs.push((outputs.len(), data.len()));
            }
        }
        assert_eq!(outputs.len(), moving + STILL_FRAMES, "every frame put in came out");
        let decoded = decode_y_planes(&flv_path);
        std::fs::remove_file(&flv_path).unwrap();
        let moving_kbps = outputs[..moving].iter().map(|&(_, bytes)| bytes).sum::<usize>() as f64 * 8.0 / 2.0 / 1000.0;
        let label = format!("hardware {width}x{height} {fps}fps cap {max_kbps}k {still:?} (moving {moving_kbps:.0} kbps)");
        print_still_refinement_table(&label, moving, &outputs, &decoded, moving_screen_luma);
    }

    // ───────── 실제 스크롤에 가까운 그림(2026-12-08 두 번째 측정) ─────────

    /// 움직이는 동안 장마다 미는 픽셀 — 세 줄 · 한 줄. NVIDIA 는 세 줄(54px)이면 움직이는 동안 18dB(QvS 0 — 33 이면 25dB)로 움직임 예측이 못 따라온다(2026-12-08).
    const SCROLL_STEPS: [usize; 2] = [3 * SCROLL_LINE_HEIGHT, SCROLL_LINE_HEIGHT];

    #[derive(Debug, Clone, Copy)]
    struct MfScrollFrame {
        /// 보여 줄 문서의 첫 줄. 앞 장과 같으면 마지막으로 올린 텍스처를 그대로 다시 넣는다(compose · convert 없이 — 캡쳐 루프의 보정 장과 같다).
        top: usize,
        /// false = 프레임 간격을 기다리지 않고 인코더가 청하는 대로 넣는다.
        paced: bool,
        /// 이 장을 넣기 전에 스트리밍 중 비트레이트를 이 단(`mf_hardware_rate_control`)으로 바꾼다 — 어떻게 거는지와 함께.
        set_max_kbps: Option<(u32, MfRateChange)>,
        /// 커서를 그린 문서(`ScrollDocument::with_cursor`)에서 보여 준다.
        cursor: bool,
        /// 캡쳐 루프의 규칙(`DxgiStillRefine`)이 넣은 보정 장 — 표에 가르기만 한다.
        refine: bool,
    }

    /// 스트리밍 중 비트레이트를 바꾸는 방법(표 2 · 6). 셋 다 먼저 평균 · 최대 · 버퍼를 `mf_hardware_rate_control` 값으로 건다.
    #[derive(Debug, Clone, Copy)]
    enum MfRateChange {
        Values,
        /// 값 뒤에 `AVEncCommonRateControlMode` 를 이 값으로 다시 건다.
        ValuesThenMode(u32),
        /// 값 뒤에 `AVEncVideoForceKeyFrame`.
        ValuesThenKeyFrame,
    }

    impl MfScrollFrame {
        fn paced_at(top: usize) -> Self {
            Self { top, paced: true, set_max_kbps: None, cursor: false, refine: false }
        }
    }

    struct MfScrollRun {
        frames: Vec<MfScrollFrame>,
        bytes: Vec<usize>,
        psnr: Vec<f64>,
        /// 처음 기다리지 않은 장을 넣은 때부터 마지막 장이 나올 때까지.
        unpaced: Option<Duration>,
        /// 장마다 ProcessInput 부터 MFT 가 다음 입력을 청할 때까지(ms). None = 그때까지 그 장의 출력이 오지 않았다(입력을 먼저 청하는 MFT).
        encode_ms: Vec<Option<f64>>,
        /// 인코더가 거부한 속성(`open_with_properties`).
        refused: Vec<&'static str>,
    }

    /// 측정에서 바꿔 거는 인코더 속성(이름, 키, VT_UI4 값) — 제품 속성(`mf_product_codec_properties`)의 같은 키를 덮고, 없는 키는 뒤에 붙인다.
    /// 비어 있으면 `open` 과 같은 속성이다.
    type MfPropertyOverrides<'a> = &'a [(&'static str, GUID, u32)];

    fn measure_codec_properties(rig: &MfMeasureRig, rate: MfHardwareRateControl, overrides: MfPropertyOverrides) -> Vec<MfCodecProperty> {
        let mut properties = mf_product_codec_properties(&rig.device, (rig.size.0 as u32, rig.size.1 as u32), rate);
        for &(name, key, value) in overrides {
            match properties.iter_mut().find(|property| property.key == key) {
                Some(property) => property.value = mf_variant_u32(value),
                None => properties.push(MfCodecProperty { name, key, value: mf_variant_u32(value), required: false }),
            }
        }
        properties
    }

    /// `encoded` 를 ffmpeg 로 풀며 장마다 원본(`reference(n)`)과 PSNR(Y). 장이 수백이라 풀린 것을 모아 두지 않는다.
    fn luma_psnr_per_frame<'a>(encoded: &std::path::Path, (width, height): (usize, usize), reference: impl Fn(usize) -> &'a [u8]) -> Vec<f64> {
        use std::io::Read;
        let mut child = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(encoded)
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("ffmpeg on PATH");
        let mut stdout = child.stdout.take().unwrap();
        let (mut frame, mut psnr) = (vec![0u8; width * height * 3 / 2], Vec::new());
        loop {
            match stdout.read_exact(&mut frame) {
                Ok(()) => psnr.push(psnr_y(&frame[..width * height], reference(psnr.len()))),
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(error) => panic!("reading ffmpeg's output: {error}"),
            }
        }
        assert!(child.wait().unwrap().success(), "ffmpeg could not decode {}", encoded.display());
        psnr
    }

    /// `next_frame` 이 None 을 줄 때까지 넣는다 — MFT 가 다음 입력을 청한 뒤에 불려 앞 장의 출력 크기를 볼 수 있다(`take_output_bytes`).
    fn run_scroll_frames(
        rig: &MfMeasureRig,
        documents: [&ScrollDocument; 2],
        fps: u32,
        max_kbps: u32,
        overrides: MfPropertyOverrides,
        mut next_frame: impl FnMut(&mut MfHardwareH264Encoder) -> Option<MfScrollFrame>,
        name: &str,
    ) -> MfScrollRun {
        use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
        let (width, height) = rig.size;
        let flv_path = measure_file(&format!("gpv-scroll-{name}.flv"));
        let file = std::fs::File::create(&flv_path).unwrap();
        let rate = mf_hardware_rate_control(max_kbps);
        let (mut encoder, refused) =
            MfHardwareH264Encoder::open_with_properties(rig.luid, &rig.device, (width as u32, height as u32), fps, rate, measure_codec_properties(rig, rate, overrides), file).unwrap();
        let interval = Duration::from_secs(1) / fps;
        let started = Instant::now();
        let (mut slot, mut uploaded, mut unpaced_from, mut frames) = (0, None, None, Vec::new());
        let (mut encode_ms, mut submitted) = (Vec::new(), None::<(Instant, usize)>);
        loop {
            encoder.wait_for_input_request().unwrap();
            if let Some((at, pending)) = submitted.take() {
                // 출력을 낸 뒤에야 다음 입력을 청하는 MFT 면(§8 표 4) 여기까지가 그 장의 인코딩이다. 보정 규칙 측정은 출력을 아래
                // `next_frame` 안에서 가져가므로 그보다 먼저 센다.
                encode_ms.push((encoder.output_bytes.len() > pending).then(|| at.elapsed().as_secs_f64() * 1000.0));
            }
            let Some(frame) = next_frame(&mut encoder) else { break };
            let index = frames.len();
            frames.push(frame);
            let at = interval * index as u32;
            if frame.paced {
                if let Some(wait) = (started + at).checked_duration_since(Instant::now()) {
                    std::thread::sleep(wait);
                }
            } else {
                unpaced_from.get_or_insert_with(Instant::now);
            }
            if let Some((kbps, change)) = frame.set_max_kbps {
                use windows::Win32::Media::MediaFoundation::CODECAPI_AVEncVideoForceKeyFrame;
                let codec: ICodecAPI = encoder.transform.cast().unwrap();
                let rate = mf_hardware_rate_control(kbps);
                let mut sets = vec![
                    ("AVEncCommonMeanBitRate", CODECAPI_AVEncCommonMeanBitRate, rate.mean_bps),
                    ("AVEncCommonMaxBitRate", CODECAPI_AVEncCommonMaxBitRate, rate.max_bps),
                    ("AVEncCommonBufferSize", CODECAPI_AVEncCommonBufferSize, rate.buffer_bits),
                ];
                match change {
                    MfRateChange::Values => {}
                    MfRateChange::ValuesThenMode(mode) => sets.push(("AVEncCommonRateControlMode", CODECAPI_AVEncCommonRateControlMode, mode)),
                    MfRateChange::ValuesThenKeyFrame => sets.push(("AVEncVideoForceKeyFrame", CODECAPI_AVEncVideoForceKeyFrame, 1)),
                }
                for (property, key, value) in sets {
                    let result = unsafe { codec.SetValue(&key, &mf_variant_u32(value)) };
                    println!("    before frame {index}: SetValue({property} = {value}) -> {result:?}");
                }
            }
            if uploaded != Some((frame.top, frame.cursor)) {
                slot = (slot + 1) % rig.ring.len();
                rig.upload(slot, documents[usize::from(frame.cursor)].view(frame.top));
                uploaded = Some((frame.top, frame.cursor));
            }
            let pending = encoder.output_bytes.len();
            submitted = Some((Instant::now(), pending));
            encoder.encode_texture(&rig.ring[slot], at.as_millis() as u32).unwrap();
        }
        let unpaced = unpaced_from.map(|from: Instant| from.elapsed());
        std::thread::sleep(Duration::from_millis(200));
        drop(encoder);
        let mut parser = FlvVideoParser::new();
        parser.feed(&std::fs::read(&flv_path).unwrap());
        // 하드웨어는 장을 건너뛰지 않는다 — n 번째 태그가 n 번째로 넣은 장이다.
        let mut bytes = Vec::new();
        while let Some(item) = parser.next_item().unwrap() {
            if let FlvVideoItem::Frame { data, .. } = item {
                bytes.push(data.len());
            }
        }
        assert_eq!(bytes.len(), frames.len(), "{name}: every frame put in came out");
        let psnr = luma_psnr_per_frame(&flv_path, rig.size, |index| documents[usize::from(frames[index].cursor)].view(frames[index].top));
        std::fs::remove_file(&flv_path).unwrap();
        assert_eq!(psnr.len(), frames.len(), "{name}: every frame decodes");
        MfScrollRun { frames, bytes, psnr, unpaced, encode_ms, refused }
    }

    /// 하드웨어 H.264 MFT 가 있는 어댑터마다 (어댑터 이름, MFT 이름, 장치). 없는 어댑터는 무엇이 막혔는지 찍고 건너뛴다.
    fn measure_hardware_rigs(size: (usize, usize)) -> Vec<(String, String, MfMeasureRig)> {
        media_foundation_available().unwrap();
        join_com_multithreaded_apartment().unwrap();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.unwrap();
        let mut rigs = Vec::new();
        for (adapter_name, adapter) in measure_adapters() {
            let rig = match MfMeasureRig::on_adapter(&adapter, size) {
                Ok(rig) => rig,
                Err(problem) => {
                    println!("adapter '{adapter_name}': skipped — {problem}");
                    continue;
                }
            };
            match hardware_h264_encoder_on_adapter(rig.luid) {
                Ok(activate) => rigs.push((format!("{adapter_name} (LUID {:08x}:{:08x})", rig.luid.HighPart, rig.luid.LowPart), mft_friendly_name(&activate), rig)),
                Err(problem) => println!("adapter '{adapter_name}': skipped — {problem}"),
            }
        }
        rigs
    }

    fn print_scroll_still_table(label: &str, moving: usize, run: &MfScrollRun) {
        let average = |values: &[f64]| values.iter().sum::<f64>() / values.len() as f64;
        let (moving_bytes, moving_psnr) = (&run.bytes[1..moving], &run.psnr[1..moving]);
        let mut sorted = moving_bytes.to_vec();
        sorted.sort_unstable();
        println!(
            "  {label}: moving (frames 1..{moving}) {:.0} kbps-at-frame-rate, frame bytes median {} min {} max {}, PSNR(Y) avg {:.2} min {:.2}; IDR {} B {:.2} dB; last moving {} B {:.2} dB",
            moving_bytes.iter().sum::<usize>() as f64 * 8.0 / (moving - 1) as f64 * (moving as f64 / 2.0) / 1000.0,
            sorted[sorted.len() / 2],
            sorted[0],
            sorted[sorted.len() - 1],
            average(moving_psnr),
            moving_psnr.iter().cloned().fold(f64::MAX, f64::min),
            run.bytes[0],
            run.psnr[0],
            run.bytes[moving - 1],
            run.psnr[moving - 1]
        );
        let still = run.bytes.len() - moving;
        let mut cumulative = 0;
        for offset in 1..=still {
            cumulative += run.bytes[moving + offset - 1];
            if [1, 2, 4, 8, 12, 16, 30, 45, 60, 90, 120].contains(&offset) {
                println!("    still +{offset:<3} {:>6} B  cumulative {:>7} B  PSNR(Y) {:.2} dB ({:+.2})", run.bytes[moving + offset - 1], cumulative, run.psnr[moving + offset - 1], run.psnr[moving + offset - 1] - run.psnr[moving - 1]);
            }
        }
        let sizes: Vec<usize> = run.bytes[moving..].to_vec();
        println!("    still frame bytes: {sizes:?}");
        if let Some(unpaced) = run.unpaced {
            println!("    {still} still frames back to back took {:.1} ms", unpaced.as_secs_f64() * 1000.0);
        }
    }

    /// 표 1 · 3: 스크롤(2초) 뒤 같은 그림을 프레임 간격으로 / 몰아서 다시 넣으면 정지 화면이 얼마나 · 몇 장 만에 선명해지나. 어댑터마다.
    /// `cargo test -p gpv-remote-agent --lib hardware_encoder_refines_a_scrolled_page -- --ignored --nocapture` (ffmpeg 이 PATH 에)
    #[test]
    #[ignore = "measures this machine's hardware H.264 encoders — run by hand (needs ffmpeg)"]
    fn hardware_encoder_refines_a_scrolled_page() {
        let document = ScrollDocument::new(MEASURE_SIZE, MEASURE_SIZE.1 + 120 * SCROLL_STEPS[0]);
        for (adapter_name, mft_name, rig) in measure_hardware_rigs(MEASURE_SIZE) {
            for step in SCROLL_STEPS {
                println!("adapter '{adapter_name}' · MFT '{mft_name}' · scroll {step} px per frame");
                for (fps, max_kbps, still, paced) in [(60, 8_000, 120, true), (30, 4_000, 60, true), (60, 8_000, 120, false)] {
                    let moving = 2 * fps as usize;
                    let mut frames = (0..moving + still).map(|index| MfScrollFrame { paced: index < moving || paced, ..MfScrollFrame::paced_at(index.min(moving - 1) * step) });
                    let run = run_scroll_frames(&rig, [&document; 2], fps, max_kbps, &[], |_| frames.next(), &format!("{fps}-{max_kbps}"));
                    print_scroll_still_table(&format!("{fps}fps cap {max_kbps}k, still frames {}", if paced { "paced" } else { "back to back" }), moving, &run);
                }
            }
        }
    }

    /// 표 2 · 6: 스크롤을 계속하며 스트리밍 중에 비트레이트를 내리고 올리면 따라오는가 — 8000k 2초 → 2000k 2초 → 16000k 2초, 60fps.
    /// 어댑터마다, 거는 방법마다(PeakConstrainedVBR 값만 · CBR 로 열고 값만 · 값 뒤 레이트 컨트롤 모드 다시 · 값 뒤 IDR). 끝에 CBR 의 정지 화면 ·
    /// 첫 IDR 을 PeakConstrainedVBR 와 견준다(1080p · 4K).
    /// `cargo test -p gpv-remote-agent --lib hardware_encoder_follows_a_bitrate_change -- --ignored --nocapture` (ffmpeg 이 PATH 에)
    #[test]
    #[ignore = "measures this machine's hardware H.264 encoders — run by hand (needs ffmpeg)"]
    fn hardware_encoder_follows_a_bitrate_change() {
        const FPS: usize = 60;
        let (cbr, peak) = (eAVEncCommonRateControlMode_CBR.0 as u32, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32);
        let cbr_mode: MfPropertyOverrides = &[("AVEncCommonRateControlMode", CODECAPI_AVEncCommonRateControlMode, cbr)];
        let ways: [(&str, MfPropertyOverrides, MfRateChange); 4] = [
            ("PeakConstrainedVBR, values", &[], MfRateChange::Values),
            ("CBR, values", cbr_mode, MfRateChange::Values),
            ("PeakConstrainedVBR, values then the mode again", &[], MfRateChange::ValuesThenMode(peak)),
            ("PeakConstrainedVBR, values then a key frame", &[], MfRateChange::ValuesThenKeyFrame),
        ];
        let sections = [8_000, 2_000, 16_000];
        let total = sections.len() * 2 * FPS;
        let document = ScrollDocument::new(MEASURE_SIZE, MEASURE_SIZE.1 + total * SCROLL_STEPS[0]);
        for (adapter_name, mft_name, rig) in measure_hardware_rigs(MEASURE_SIZE) {
            for (way, overrides, change) in ways {
                for step in SCROLL_STEPS {
                    println!("adapter '{adapter_name}' · MFT '{mft_name}' · {way} · scroll {step} px per frame, {FPS}fps");
                    let mut frames = (0..total).map(|index| MfScrollFrame {
                        set_max_kbps: (index > 0 && index % (2 * FPS) == 0).then(|| (sections[index / (2 * FPS)], change)),
                        ..MfScrollFrame::paced_at(index * step)
                    });
                    let run = run_scroll_frames(&rig, [&document; 2], FPS as u32, sections[0], overrides, |_| frames.next(), "bitrate-change");
                    println!("  refused {:?}", run.refused);
                    for (section, kbps) in sections.iter().enumerate() {
                        // 첫 구간은 IDR 을 빼고 잰다.
                        let range = (section * 2 * FPS).max(1)..(section + 1) * 2 * FPS;
                        let bytes: usize = run.bytes[range.clone()].iter().sum();
                        println!(
                            "  section {section} (cap {kbps}k): {:.0} kbps, PSNR(Y) avg {:.2}",
                            bytes as f64 * 8.0 / range.len() as f64 * FPS as f64 / 1000.0,
                            run.psnr[range.clone()].iter().sum::<f64>() / range.len() as f64
                        );
                    }
                    // 바뀐 뒤 몇 장 만에 따라오나 — 0.25초(15장)씩.
                    for window in (0..total).step_by(FPS / 4) {
                        let bytes: usize = run.bytes[window..window + FPS / 4].iter().sum();
                        let psnr = run.psnr[window..window + FPS / 4].iter().sum::<f64>() / (FPS / 4) as f64;
                        println!("    frames {window:>3}..{:<3} {:>6.0} kbps  {psnr:.2} dB", window + FPS / 4, bytes as f64 * 8.0 / (FPS / 4) as f64 * FPS as f64 / 1000.0);
                    }
                }
            }
        }
        // CBR 이 정지 화면을 채움 장으로 메우는가, 첫 IDR 이 버퍼 안에 드는가(§8 — PeakConstrainedVBR 4K 깜빡이는 화면 첫 IDR 160KB).
        for size in [MEASURE_SIZE, (3840, 2160)] {
            let document = ScrollDocument::new(size, size.1 + 2 * FPS * SCROLL_STEPS[0]);
            for (adapter_name, mft_name, rig) in measure_hardware_rigs(size) {
                for (mode, overrides) in [("PeakConstrainedVBR", &[][..]), ("CBR", cbr_mode)] {
                    let mut frames = (0..2 * FPS + 60).map(|index| MfScrollFrame::paced_at(index.min(2 * FPS - 1) * SCROLL_STEPS[0]));
                    let run = run_scroll_frames(&rig, [&document; 2], FPS as u32, 8_000, overrides, |_| frames.next(), "rate-mode-still");
                    let still: Vec<usize> = run.bytes[2 * FPS..].to_vec();
                    println!(
                        "adapter '{adapter_name}' · MFT '{mft_name}' · {mode} {}x{} {FPS}fps 8000k: IDR {} B · moving {:.0} kbps · 60 still frames {} B total, sizes {still:?}",
                        size.0,
                        size.1,
                        run.bytes[0],
                        run.bytes[1..2 * FPS].iter().sum::<usize>() as f64 * 8.0 / (2 * FPS - 1) as f64 * FPS as f64 / 1000.0,
                        still.iter().sum::<usize>()
                    );
                }
            }
        }
    }

    /// 캡쳐 루프의 보정 규칙(`capture_dxgi_windows::DxgiStillRefine`)을 이 인코더에 그대로 걸어 본다: 스크롤 2초 → (규칙이 정한 보정 장)
    /// → 커서 켬 → (보정) → 끔 → (보정) → 켬 → (보정). 루프는 DXGI 화면 복제에 묶여 통째로 돌릴 수 없어 그 규칙만 떼어 왔다. 어댑터마다.
    /// `cargo test -p gpv-remote-agent --lib hardware_loop_refine_rule_on_a_scrolled_page -- --ignored --nocapture` (ffmpeg 이 PATH 에)
    #[test]
    #[ignore = "measures this machine's hardware H.264 encoders — run by hand (needs ffmpeg)"]
    fn hardware_loop_refine_rule_on_a_scrolled_page() {
        use crate::capture_dxgi_windows::DxgiStillRefine;
        const FPS: usize = 60;
        let document = ScrollDocument::new(MEASURE_SIZE, MEASURE_SIZE.1 + 2 * FPS * SCROLL_STEPS[0]);
        for (adapter_name, mft_name, rig) in measure_hardware_rigs(MEASURE_SIZE) {
            for step in SCROLL_STEPS {
                println!("adapter '{adapter_name}' · MFT '{mft_name}' · scroll {step} px per frame, {FPS}fps cap 8000k, the capture loop's refine rule");
                let still_top = (2 * FPS - 1) * step;
                let cursor_document = document.with_cursor(still_top);
                let blink = |cursor| vec![MfScrollFrame { cursor, ..MfScrollFrame::paced_at(still_top) }];
                // 움직이는 동안은 눈금마다 실제 변화가 있다 — 보정 장은 묶음 사이(화면이 멈춘 동안)에만 끼어든다.
                let script = [(0..2 * FPS).map(|index| MfScrollFrame::paced_at(index * step)).collect::<Vec<_>>(), blink(true), blink(false), blink(true)];
                let (mut refine, mut group, mut within, mut last) = (None::<DxgiStillRefine>, 0, 0, None);
                let (mut submitted, mut drained, mut late) = (0, 0, 0);
                let run = run_scroll_frames(
                    &rig,
                    [&document, &cursor_document],
                    FPS as u32,
                    8_000,
                    &[],
                    |encoder| {
                        let refine = refine.get_or_insert_with(|| DxgiStillRefine::new(encoder.mean_frame_bytes()));
                        while let Some(bytes) = encoder.take_output_bytes() {
                            refine.on_output(bytes);
                            drained += 1;
                        }
                        // MFT 가 출력보다 입력을 먼저 청했으면 앞 장의 크기를 모르고 정한다.
                        late += usize::from(drained < submitted);
                        submitted += 1;
                        if within == 0 && refine.wants_refine() {
                            refine.on_submitted(false);
                            return last.map(|frame: MfScrollFrame| MfScrollFrame { refine: true, ..frame });
                        }
                        let frame = *script.get(group)?.get(within)?;
                        within += 1;
                        if within == script[group].len() {
                            (group, within) = (group + 1, 0);
                        }
                        refine.on_submitted(true);
                        last = Some(frame);
                        Some(frame)
                    },
                    &format!("refine-rule-{step}"),
                );
                println!("  decided before the previous frame's size came in: {late} of {submitted}");
                // 스크롤 마지막 장과 커서 장마다, 그 뒤 규칙이 넣은 보정 장.
                let mut index = 2 * FPS - 1;
                while index < run.frames.len() {
                    let real = index;
                    index += 1;
                    let from = index;
                    while index < run.frames.len() && run.frames[index].refine {
                        index += 1;
                    }
                    let kind = if real + 1 == 2 * FPS { "last scroll" } else if run.frames[real].cursor { "cursor on" } else { "cursor off" };
                    println!("  real frame {real} ({kind}): {} B {:.2} dB, then {} refine frames", run.bytes[real], run.psnr[real], index - from);
                    let mut cumulative = 0;
                    for (offset, at) in (from..index).enumerate() {
                        cumulative += run.bytes[at];
                        if [1, 2, 4, 8, 16, 30, 45, 60].contains(&(offset + 1)) {
                            println!("    refine +{:<3} {:>6} B  cumulative {:>7} B  PSNR(Y) {:.2} dB", offset + 1, run.bytes[at], cumulative, run.psnr[at]);
                        }
                    }
                }
            }
        }
    }

    // ───────── 인코더 손잡이와 스크롤 화질(2026-12-08 세 번째 측정 — §8 표 5) ─────────

    /// 한 설정 · 한 조건: 스크롤 2초를 프레임 간격으로(화질 · 출력 · 장당 인코딩 시간), 같은 장을 간격 없이 몰아서(처리량 한계) 넣고 한 줄로 찍는다.
    fn print_scroll_variant(rig: &MfMeasureRig, document: &ScrollDocument, (fps, max_kbps, step): (u32, u32, usize), label: &str, overrides: MfPropertyOverrides) {
        let moving = 2 * fps as usize;
        let mut frames = (0..moving).map(|index| MfScrollFrame::paced_at(index * step));
        let run = run_scroll_frames(rig, [document; 2], fps, max_kbps, overrides, |_| frames.next(), "variant");
        let mut frames = (0..moving).map(|index| MfScrollFrame { paced: false, ..MfScrollFrame::paced_at(index * step) });
        let burst = run_scroll_frames(rig, [document; 2], fps, max_kbps, overrides, |_| frames.next(), "variant-burst");
        let psnr = run.psnr[1..].iter().sum::<f64>() / (moving - 1) as f64;
        let kbps = run.bytes[1..].iter().sum::<usize>() as f64 * 8.0 / (moving - 1) as f64 * fps as f64 / 1000.0;
        // 첫 장(IDR)은 따로 — 장치 · 세션 준비가 섞인다.
        let mut times: Vec<f64> = run.encode_ms[1..].iter().flatten().copied().collect();
        times.sort_by(f64::total_cmp);
        let untimed = run.encode_ms.iter().filter(|time| time.is_none()).count();
        let burst_ms = burst.unpaced.unwrap().as_secs_f64() * 1000.0;
        println!(
            "  {label:<34} {}x{} {fps}fps {max_kbps}k {step:>3}px: PSNR(Y) {psnr:.2} dB · {kbps:.0} kbps · encode avg {:.2} p95 {:.2} max {:.2} ms (IDR {:.2}, untimed {untimed}) · {moving} back to back {burst_ms:.0} ms ({:.2} ms/frame) · refused {:?}",
            rig.size.0,
            rig.size.1,
            times.iter().sum::<f64>() / times.len() as f64,
            times[times.len() * 95 / 100],
            times[times.len() - 1],
            run.encode_ms[0].unwrap_or(f64::NAN),
            burst_ms / moving as f64,
            run.refused
        );
    }

    /// 같은 MFT 가 LUID 둘로 두 번 나온다(NVIDIA — 결과는 바이트까지 같다). 하나만 남긴다.
    fn measure_distinct_hardware_rigs(size: (usize, usize)) -> Vec<(String, String, MfMeasureRig)> {
        let mut seen = std::collections::HashSet::new();
        measure_hardware_rigs(size).into_iter().filter(|(_, mft_name, _)| seen.insert(mft_name.clone())).collect()
    }

    /// 표 5: `AVEncCommonQualityVsSpeed` 와 스크롤 화질 · 장당 인코딩 시간 — 어댑터마다, 0 · 33 · 50 · 67 · 100 × (1080p 60fps 8000k
    /// 18 · 54 · 108px, 30fps 4000k 54px, 4K 60fps 8000k 54px).
    /// `cargo test -p gpv-remote-agent --lib hardware_encoder_quality_vs_speed_on_a_scrolled_page -- --ignored --nocapture --test-threads=1` (ffmpeg 이 PATH 에)
    #[test]
    #[ignore = "measures this machine's hardware H.264 encoders — run by hand (needs ffmpeg)"]
    fn hardware_encoder_quality_vs_speed_on_a_scrolled_page() {
        let one_line = SCROLL_LINE_HEIGHT;
        let conditions = [
            (MEASURE_SIZE, vec![(60, 8_000, one_line), (60, 8_000, 3 * one_line), (60, 8_000, 6 * one_line), (30, 4_000, 3 * one_line)]),
            ((3840, 2160), vec![(60, 8_000, 3 * one_line)]),
        ];
        for (size, conditions) in conditions {
            let document = ScrollDocument::new(size, size.1 + 120 * 6 * one_line);
            for (adapter_name, mft_name, rig) in measure_distinct_hardware_rigs(size) {
                println!("adapter '{adapter_name}' · MFT '{mft_name}'");
                for &condition in &conditions {
                    for quality in [0, 33, 50, 67, 100] {
                        let overrides = [("AVEncCommonQualityVsSpeed", CODECAPI_AVEncCommonQualityVsSpeed, quality)];
                        print_scroll_variant(&rig, &document, condition, &format!("QualityVsSpeed {quality}"), &overrides);
                    }
                }
            }
        }
    }

    /// 표 5 아래: QualityVsSpeed 밖의 손잡이 — 화면 원격 시나리오(`AVScenarioInfo`) · 참조 장 수 · 적응 모드. 1080p 60fps 8000k 54 · 108px.
    /// 손잡이는 제품 속성 위에 얹힌다 — 표 5 는 QvS 0 일 때 잰 것이고, 지금 NVIDIA 1080p 의 제품 속성은 QvS 33 이다(`mf_hardware_quality_vs_speed`).
    /// `cargo test -p gpv-remote-agent --lib hardware_encoder_other_knobs_on_a_scrolled_page -- --ignored --nocapture --test-threads=1` (ffmpeg 이 PATH 에)
    #[test]
    #[ignore = "measures this machine's hardware H.264 encoders — run by hand (needs ffmpeg)"]
    fn hardware_encoder_other_knobs_on_a_scrolled_page() {
        let document = ScrollDocument::new(MEASURE_SIZE, MEASURE_SIZE.1 + 120 * 6 * SCROLL_LINE_HEIGHT);
        let (remoting, remoting_map) = (eAVScenarioInfo_DisplayRemoting.0 as u32, eAVScenarioInfo_DisplayRemotingWithFeatureMap.0 as u32);
        let knobs: [(&str, MfPropertyOverrides); 6] = [
            ("as shipped", &[]),
            ("ScenarioInfo DisplayRemoting", &[("AVScenarioInfo", CODECAPI_AVScenarioInfo, remoting)]),
            ("ScenarioInfo DisplayRemotingWithFeatureMap", &[("AVScenarioInfo", CODECAPI_AVScenarioInfo, remoting_map)]),
            ("MaxNumRefFrame 4", &[("AVEncVideoMaxNumRefFrame", CODECAPI_AVEncVideoMaxNumRefFrame, 4)]),
            ("AdaptiveMode None", &[("AVEncAdaptiveMode", CODECAPI_AVEncAdaptiveMode, eAVEncAdaptiveMode_None.0 as u32)]),
            ("DisplayRemoting + QualityVsSpeed 100", &[("AVScenarioInfo", CODECAPI_AVScenarioInfo, remoting), ("AVEncCommonQualityVsSpeed", CODECAPI_AVEncCommonQualityVsSpeed, 100)]),
        ];
        for (adapter_name, mft_name, rig) in measure_distinct_hardware_rigs(MEASURE_SIZE) {
            println!("adapter '{adapter_name}' · MFT '{mft_name}'");
            for step in [3 * SCROLL_LINE_HEIGHT, 6 * SCROLL_LINE_HEIGHT] {
                for (label, overrides) in knobs {
                    print_scroll_variant(&rig, &document, (60, 8_000, step), label, overrides);
                }
            }
        }
    }
}

/// 움직임이 멈춘 뒤 같은 그림을 인코더에 몇 장 더 넣으면 마지막 장의 흐림이 걷히는가(2026-12-08 — 화질 보정 장 측정). 하드웨어 MFT 와
/// 소프트웨어 MFT(`h264_mf_software_windows`)의 `#[ignore]` 측정이 같은 그림 · 같은 표를 쓴다. ffmpeg 이 PATH 에 있어야 한다(출력을 풀어 원본과 견준다).
#[cfg(test)]
pub(crate) mod still_picture_measure {
    pub(crate) const MEASURE_SIZE: (usize, usize) = (1920, 1080);
    /// 움직임 뒤에 넣는 같은 그림의 장 수.
    pub(crate) const STILL_FRAMES: usize = 12;

    /// 움직임 구간 `index` 번째 장의 Y 평면. 위 3/4 은 가는 글자 줄 비슷한 무늬를 장마다 아래로 37 · 옆으로 11 픽셀 밀고, 아래 1/4 은
    /// 장마다 바뀌는 약한 잡음(±8)이다 — 상한에 붙어 QP 가 오르게.
    pub(crate) fn moving_screen_luma(index: usize) -> Vec<u8> {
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

    pub(crate) fn psnr_y(decoded: &[u8], reference: &[u8]) -> f64 {
        let squared: u64 = decoded.iter().zip(reference).map(|(&a, &b)| u64::from(a.abs_diff(b)).pow(2)).sum();
        let mse = squared as f64 / reference.len() as f64;
        if mse == 0.0 { 99.0 } else { 10.0 * (255.0 * 255.0 / mse).log10() }
    }

    /// `encoded`(FLV · Annex B)를 ffmpeg 로 풀어 장마다 Y 평면을 돌려준다. 장 수를 바꾸지 않게 passthrough.
    pub(crate) fn decode_y_planes(encoded: &std::path::Path) -> Vec<Vec<u8>> {
        let (width, height) = MEASURE_SIZE;
        let decoded = encoded.with_extension("yuv");
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(encoded)
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "yuv420p"])
            .arg(&decoded)
            .status()
            .expect("ffmpeg on PATH");
        assert!(status.success(), "ffmpeg could not decode {}", encoded.display());
        let raw = std::fs::read(&decoded).unwrap();
        std::fs::remove_file(&decoded).unwrap();
        raw.chunks_exact(width * height * 3 / 2).map(|frame| frame[..width * height].to_vec()).collect()
    }

    /// 움직임 마지막 세 장과 정지 장마다 (번호 · 바이트 · 그때 화면에 있는 그림의 PSNR(Y)). `outputs` = 나온 장의 (넣은 번호, 바이트) —
    /// 건너뛴 장은 없다. `reference_y(n)` = n 번째로 넣은 그림의 Y(인코더 입력 그대로).
    pub(crate) fn print_still_refinement_table(label: &str, moving: usize, outputs: &[(usize, usize)], decoded: &[Vec<u8>], reference_y: impl Fn(usize) -> Vec<u8>) {
        assert_eq!(outputs.len(), decoded.len(), "{label}: every encoded frame decodes");
        let text_rows = MEASURE_SIZE.0 * MEASURE_SIZE.1 * 3 / 4;
        println!("{label}: {} frames in, {} came out", moving + STILL_FRAMES, outputs.len());
        for index in moving - 3..moving + STILL_FRAMES {
            let Some(shown) = outputs.iter().rposition(|&(input, _)| input <= index) else { continue };
            let bytes = outputs.iter().find(|&&(input, _)| input == index).map_or(0, |&(_, bytes)| bytes);
            let reference = reference_y(index.min(moving - 1));
            let kind = if index < moving { "moving".to_string() } else { format!("still +{}", index - moving + 1) };
            println!(
                "  {index:>4} {kind:>9} {bytes:>7} B  PSNR(Y) {:.2} dB (text {:.2})",
                psnr_y(&decoded[shown], &reference),
                psnr_y(&decoded[shown][..text_rows], &reference[..text_rows])
            );
        }
    }

    /// 측정 파일을 둘 곳 — `GPV_MEASURE_DIR`, 없으면 임시 폴더. 측정이 끝나면 지운다.
    pub(crate) fn measure_file(name: &str) -> std::path::PathBuf {
        std::env::var_os("GPV_MEASURE_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from).join(name)
    }

    pub(crate) const SCROLL_LINE_HEIGHT: usize = 18;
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
    pub(crate) struct ScrollDocument {
        size: (usize, usize),
        luma: Vec<u8>,
    }

    impl ScrollDocument {
        pub(crate) fn new(size: (usize, usize), rows: usize) -> Self {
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
        pub(crate) fn view(&self, top: usize) -> &[u8] {
            let (width, height) = self.size;
            &self.luma[top * width..(top + height) * width]
        }

        /// 같은 문서에 `top` 화면 가운데쯤 글자 사이 커서(2×16 밝은 막대)를 그린 것 — 깜빡이는 커서 장.
        pub(crate) fn with_cursor(&self, top: usize) -> Self {
            let width = self.size.0;
            let mut luma = self.luma.clone();
            for row in top + 501..top + 517 {
                luma[row * width + 961..row * width + 963].fill(235);
            }
            Self { size: self.size, luma }
        }
    }
}
