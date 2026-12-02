//! `--capture --encoder mf-hw`: Media Foundation 하드웨어 H.264 MFT(비동기) — DOCS/remote-native-capture-design.md §3.1 · §8.
//! 캡쳐 어댑터의 MFT 를 고르고(MFTEnum2 + 어댑터 LUID — NVIDIA NVENC · Intel QSV · AMD AMF 가 전부 이 모양으로 나온다), 비디오
//! 프로세서가 만든 NV12 텍스처를 GPU 에 둔 채 받는다. 출력(Annex B)은 MFT 의 이벤트 스레드가 바로 FLV 로 쓴다 — 주 스레드는 캡쳐와
//! "다음 입력을 청했는가"만 본다.
//!
//! 이 개발기(NVIDIA)에서만 쟀다. 받아 주는 `ICodecAPI` 속성 · 이벤트 순서는 벤더마다 다를 자리다(§9) — 속성은 `SetValue` 의 결과로
//! 판정하고(`IsModifiable` 은 NVIDIA 에서 전부 미구현이다), 레이트 컨트롤 · 비트레이트만 빠질 수 없다.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Foundation::{E_POINTER, LUID};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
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

use crate::native_capture::{FlvStreamWriter, CAPTURE_EXIT_ENCODE_FAILED};

/// MF 샘플 시각의 단위(100ns)로 1ms.
const MF_TICKS_PER_MS: i64 = 10_000;

/// 하드웨어 MFT 에 거는 값(§8 실측). 순수 함수라 벤더 차이로 바꿀 때 테스트가 값을 본다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MfHardwareRateControl {
    mode: u32,
    mean_bps: u32,
    max_bps: u32,
    buffer_bits: u32,
}

/// 품질 모드(Quality)는 상한을 지키지 않는다 — NVIDIA 에서 상한 1000k 에 1614k, 4K 첫 IDR 0.7~1MB(8Mbps 링크에서 첫 화면이 0.7~1초
/// 늦는다). PeakConstrainedVBR 평균 6M · 최대 8M · 버퍼 2Mbit(250ms)에서 4K 60fps 깜빡이는 화면이 3005k, 첫 IDR 160KB 였다(§8 · 스파이크
/// `vbv`). 버퍼를 주지 않으면 드라이버 기본값이 88Mbit 라 첫 IDR 이 커진다. 같은 비율을 단의 상한(8000 · 4000 · 1500)에 건다.
fn mf_hardware_rate_control(max_kbps: u32) -> MfHardwareRateControl {
    let max_bps = max_kbps.saturating_mul(1000);
    MfHardwareRateControl {
        mode: eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
        mean_bps: max_bps / 4 * 3,
        max_bps,
        buffer_bits: max_kbps.saturating_mul(250),
    }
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

fn mf_hardware_codec_properties(rate: MfHardwareRateControl) -> Vec<MfCodecProperty> {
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
        // 0 이면 NVENC 점유가 절반이고 지연은 같다(§8).
        property("AVEncCommonQualityVsSpeed", CODECAPI_AVEncCommonQualityVsSpeed, mf_variant_u32(0), false),
        property("AVEncH264CABACEnable", CODECAPI_AVEncH264CABACEnable, mf_variant_bool(true), false),
    ]
}

/// MFT 이벤트 스레드 → 주 스레드.
enum MfEncoderEvent {
    NeedInput,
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
    shutting_down: Arc<AtomicBool>,
    frame_duration_ticks: i64,
}

fn join_com_multithreaded_apartment() -> Result<(), String> {
    // S_FALSE(이미 MTA)도 성공이다. RPC_E_CHANGED_MODE 면 이 스레드가 STA 라 비동기 MFT 를 부를 수 없다.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().map_err(|error| format!("COM did not start in the multithreaded apartment: {error}"))
}

fn mft_friendly_name(activate: &IMFActivate) -> String {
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

/// 이 어댑터의 하드웨어 H.264 인코더(정렬된 첫 번째). 없으면 Err — 감독 루프가 OpenH264 로 내려간다.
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

fn video_media_type(subtype: &GUID, (width, height): (u32, u32), fps: u32) -> windows::core::Result<IMFMediaType> {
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
        let rate = mf_hardware_rate_control(max_kbps);
        let properties = mf_hardware_codec_properties(rate);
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
        let refused: Vec<&str> = properties.iter().zip(&accepted).filter(|(_, accepted)| !**accepted).map(|(property, _)| property.name).collect();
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
        let pump = MfEventPump { transform: MfSendable(transform.clone()), provides_samples, output_buffer_bytes, writer: FlvStreamWriter::new(output), events: event_sender, shutting_down: Arc::clone(&shutting_down) };
        std::thread::Builder::new().name("gpv-capture-mf-events".into()).spawn(move || pump.run()).map_err(|error| format!("the encoder event thread did not start: {error}"))?;
        Ok(Self { transform, activate, _device_manager: device_manager, events, input_requests: 0, shutting_down, frame_duration_ticks: 10_000_000 / i64::from(fps.max(1)) })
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
            MfEncoderEvent::Ended(code) => Err(code),
        }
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
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_control_is_peak_constrained_with_a_quarter_second_buffer() {
        // §8 의 스파이크 `vbv`(평균 6M · 최대 8M · 버퍼 2Mbit) — 단마다 같은 비율
        assert_eq!(mf_hardware_rate_control(8_000), MfHardwareRateControl { mode: 1, mean_bps: 6_000_000, max_bps: 8_000_000, buffer_bits: 2_000_000 });
        assert_eq!(mf_hardware_rate_control(1_500), MfHardwareRateControl { mode: 1, mean_bps: 1_125_000, max_bps: 1_500_000, buffer_bits: 375_000 });
        // 품질 모드(3)는 상한을 지키지 않는다 — 쓰지 않는다
        assert_ne!(mf_hardware_rate_control(4_000).mode, windows::Win32::Media::MediaFoundation::eAVEncCommonRateControlMode_Quality.0 as u32);
        let required: Vec<&str> = mf_hardware_codec_properties(mf_hardware_rate_control(4_000)).into_iter().filter(|property| property.required).map(|property| property.name).collect();
        assert_eq!(required, ["AVEncCommonRateControlMode", "AVEncCommonMeanBitRate", "AVEncCommonMaxBitRate"]);
    }
}
