//! 캡쳐 자식의 인자 조립(설계서 §6.1·§6.2·§6.7). 순수 함수만 둔다 — 스폰은 `capture_supervisor` 가, 디스플레이 열거는
//! `displays_windows` · `displays_x11` · `displays_macos` 가 한다.
//!
//! 후보는 가짜 모드의 시험 무늬(도우미 자신의 `--capture` — `native_capture`), Windows 의 `--capture` 셋(하드웨어 MFT ·
//! OpenH264 · Windows 에 든 소프트웨어 MFT), macOS 의 `--capture` 둘(VideoToolbox · OpenH264), Linux X11 · Wayland(PipeWire) 의 `--capture` OpenH264 하나씩이다. 다른 후보는 그 OS · 장치에서 잰 뒤에 더한다 — 추측으로 미리 써 두지 않는다.

use crate::desktop_backend::ViewerCaptureBox;

#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_CAPTURE_WIDTH: u32 = 1280;
#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_CAPTURE_HEIGHT: u32 = 720;
#[cfg(feature = "fake-agent")]
const FAKE_CAPTURE_FPS: u32 = 30;
/// 가짜 화면의 크기. `GPV_REMOTE_FAKE_CAPTURE_SIZE=3840x2160` 으로 키우면 e2e 가 큰 화면의 세로 기둥 분할(기둥마다 Worker 하나)을 실제
/// 웹뷰에서 본다 — 기본 크기는 기둥이 하나라 그 길을 지나지 않는다. 틀린 값은 기본 크기다.
#[cfg(feature = "fake-agent")]
fn fake_capture_size() -> (u32, u32) {
    std::env::var("GPV_REMOTE_FAKE_CAPTURE_SIZE").ok().and_then(|text| crate::native_capture::parse_size(&text)).filter(|&(width, height)| width > 0 && height > 0).unwrap_or((FAKE_CAPTURE_WIDTH, FAKE_CAPTURE_HEIGHT))
}
/// 가짜 모니터 수 — `GPV_REMOTE_FAKE_DISPLAY_COUNT=2` 면 둘째 모니터(같은 시험 무늬)가 생겨 e2e 가 보조 화면(모니터를 새 창으로)을 연다.
/// 1 · 2 밖의 값은 1 이다(기존 시험은 모니터 하나를 전제한다).
#[cfg(feature = "fake-agent")]
pub(crate) fn fake_display_count() -> u32 {
    std::env::var("GPV_REMOTE_FAKE_DISPLAY_COUNT").ok().and_then(|text| text.trim().parse().ok()).filter(|count| (1..=2).contains(count)).unwrap_or(1)
}
/// 가짜에는 품질 단이 없다 — 1280x720 이 드는 사다리의 가운데 단(4M) 상한이다.
#[cfg(feature = "fake-agent")]
const FAKE_CAPTURE_MAX_KBPS: u32 = 4_000;

/// 그림을 종횡비대로 min(기본 상자, 뷰어 상자) 안으로 줄인다. 넘는 스트림은 뷰어 net 이 끊는다(§6.5) — 기본 상자는 세로로 세운 4K 처럼
/// 뷰어가 기본값을 실은 경우의 상한이다.
fn shrink_inside_viewer_box(width: u64, height: u64, viewer_box: ViewerCaptureBox) -> (u64, u64) {
    use gpv_remote_core::wire::{VIEWER_MAX_HEIGHT_DEFAULT, VIEWER_MAX_WIDTH_DEFAULT};
    let max_width = u64::from(viewer_box.max_width.min(VIEWER_MAX_WIDTH_DEFAULT));
    let max_height = u64::from(viewer_box.max_height.min(VIEWER_MAX_HEIGHT_DEFAULT));
    let (mut width, mut height) = (width, height);
    if width > max_width {
        (width, height) = (max_width, height * max_width / width);
    }
    if height > max_height {
        (width, height) = (width * max_height / height, max_height);
    }
    (width, height)
}

/// `shrink_inside_viewer_box` 뒤 짝수로 내린다(H.264 후보). 상자보다 작으면 짝수로만 내린다.
fn fit_inside_viewer_box(width: u64, height: u64, viewer_box: ViewerCaptureBox) -> (u32, u32) {
    let (width, height) = shrink_inside_viewer_box(width, height, viewer_box);
    // 4:2:0 은 홀수 크기를 담지 못한다.
    let even = |side: u64| (side & !1).max(2) as u32;
    (even(width), even(height))
}

/// gsc 후보의 fps 상한 [가정] — 실제로 나가는 장은 뷰어의 요청이 정한다(`screen_codec_capture`).
const SCREEN_CODEC_CAPTURE_FPS: u32 = 60;
/// gsc 는 비트레이트를 쓰지 않는다(눈금은 밀림으로 정한다). `--max-kbps` 가 빠지면 파서가 거절하므로 단 0 의 값을 싣는다.
const SCREEN_CODEC_CAPTURE_MAX_KBPS: u32 = 8_000;

/// 자체 화면 코덱(gsc1) 후보: 품질 단과 상관없이 화면 크기 그대로(뷰어 상자보다 크면 그 안으로만 — 짝수로 내리지 않는다). 글자가 흐려지지
/// 않게 크기는 줄이지 않고 화질 눈금으로만 맞춘다(설계서 §5.2 · 계약 §3). H.264 후보 앞에 둔다 — 실패하면 감독 루프가 그 뒤로 내려간다.
pub(crate) fn screen_codec_capture_child_spec(
    source: crate::native_capture::NativeCaptureSource,
    display_width: u32,
    display_height: u32,
    viewer_box: ViewerCaptureBox,
) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder};
    let (width, height) = shrink_inside_viewer_box(u64::from(display_width), u64::from(display_height), viewer_box);
    let edge = |side: u64| side.clamp(1, u64::from(gpv_screen_codec::SCREEN_EDGE_MAX)) as u32;
    let encoder = NativeCaptureEncoder::ScreenCodec;
    let args = NativeCaptureArgs {
        source,
        encoder,
        width: edge(width),
        height: edge(height),
        fps: SCREEN_CODEC_CAPTURE_FPS,
        max_kbps: SCREEN_CODEC_CAPTURE_MAX_KBPS,
        source_fd: None,
        no_cursor: false,
    };
    crate::capture_supervisor::CaptureChildSpec {
        encoder_name: encoder.name(),
        args: args.to_child_args(),
        #[cfg(target_os = "linux")]
        source_fd: None,
    }
}

/// 화면을 잡지 않는 시험 무늬 → OpenH264(가짜 모드). 띄우는 것은 다른 후보처럼 도우미 자신이다.
/// 장면 벤치(`capture_corpus` — 환경 변수로 장면 파일을 줬을 때)는 H.264 의 소프트웨어 기준선을 재므로 Windows 의 소프트웨어 후보와 같은
/// 크기 · fps · 상한을 쓰고 품질 단을 따른다(`windows_capture_child_specs_for_source`). 인코더는 Windows 에 든 소프트웨어 MFT 다 —
/// OpenH264 화면 모드는 동영상 장면에서 장을 건너뛰어(1080p 8Mbps 에서 119장 중 22장만 냈다) 기준선이 비관적으로 나온다.
/// 시험 무늬(e2e 74)는 단이 없는 OpenH264 그대로다.
#[cfg(feature = "fake-agent")]
pub(crate) fn fake_capture_child_spec(viewer_box: ViewerCaptureBox, rung: u8) -> crate::capture_supervisor::CaptureChildSpec {
    fake_capture_child_spec_for(viewer_box, rung, std::env::var_os(crate::capture_corpus::FAKE_CORPUS_ENV).is_some())
}

#[cfg(feature = "fake-agent")]
fn fake_capture_child_spec_for(viewer_box: ViewerCaptureBox, rung: u8, corpus_scene: bool) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let (display_width, display_height) = fake_capture_size();
    let (encoder, width, height, fps, max_kbps) = if corpus_scene {
        let rung_capture = quality_rung_capture(rung);
        let (width, height) = software_encoder_frame_size(display_width, display_height, rung, viewer_box);
        #[cfg(windows)]
        let encoder = NativeCaptureEncoder::MfSoftware;
        #[cfg(not(windows))]
        let encoder = NativeCaptureEncoder::OpenH264;
        (encoder, width, height, rung_capture.software_fps, rung_capture.max_kbps)
    } else {
        let (width, height) = fit_inside_viewer_box(u64::from(display_width), u64::from(display_height), viewer_box);
        (NativeCaptureEncoder::OpenH264, width, height, FAKE_CAPTURE_FPS, FAKE_CAPTURE_MAX_KBPS)
    };
    let args = NativeCaptureArgs { source: NativeCaptureSource::TestPattern, encoder, width, height, fps, max_kbps, source_fd: None, no_cursor: false };
    crate::capture_supervisor::CaptureChildSpec {
        encoder_name: encoder.name(),
        args: args.to_child_args(),
        #[cfg(target_os = "linux")]
        source_fd: None,
    }
}

/// 가짜 모드의 gsc 후보 — 시험 무늬를 gsc 로.
#[cfg(feature = "fake-agent")]
pub(crate) fn fake_screen_codec_capture_child_spec(viewer_box: ViewerCaptureBox) -> crate::capture_supervisor::CaptureChildSpec {
    let (width, height) = fake_capture_size();
    screen_codec_capture_child_spec(crate::native_capture::NativeCaptureSource::TestPattern, width, height, viewer_box)
}

/// 가짜 모드의 후보 — 뷰어가 gsc1 을 풀 수 있으면 gsc 가 앞, 그 뒤 H.264 하나(주 화면 · 보조 화면이 같다).
#[cfg(feature = "fake-agent")]
pub(crate) fn fake_capture_child_specs(viewer_box: ViewerCaptureBox, rung: u8, screen_codec: bool) -> Vec<crate::capture_supervisor::CaptureChildSpec> {
    let screen_codec = screen_codec.then(|| fake_screen_codec_capture_child_spec(viewer_box));
    screen_codec.into_iter().chain([fake_capture_child_spec(viewer_box, rung)]).collect()
}

/// 품질 사다리의 단 하나가 캡쳐 인자에 싣는 것(§6.7 의 표 — 값은 아직 [가정]이다).
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
struct QualityRungCapture {
    /// 원본 크기에 곱하는 분수(분자, 분모).
    scale: (u32, u32),
    /// 줄여도 짧은 변은 이 아래로 내리지 않는다(원본이 더 작으면 원본 그대로). 글자는 줄이면 못 읽는다 — 단을 내리면 fps ·
    /// 비트레이트를 먼저 내리고 해상도는 바닥까지만(2026-12-08 실사용: 1080p 호스트가 720p · 540p 로 내려가 흐렸다).
    min_short_side: u32,
    // X11 의 후보는 OpenH264 하나다(하드웨어 인코더는 아직 없다 — 설계서 §6.2).
    #[cfg_attr(not(windows), allow(dead_code))]
    hardware_fps: u32,
    /// CPU 인코딩은 4K 60fps 를 못 따라간다 — 프레임을 흘리느니 30 으로 고르게 낸다(`commands/record.rs` 와 같은 규칙).
    software_fps: u32,
    /// `--capture` 후보의 상한(`--max-kbps`).
    max_kbps: u32,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn quality_rung_capture(rung: u8) -> QualityRungCapture {
    match rung {
        0 => QualityRungCapture { scale: (1, 1), min_short_side: 0, hardware_fps: 60, software_fps: 30, max_kbps: 8_000 },
        1 => QualityRungCapture { scale: (2, 3), min_short_side: 1080, hardware_fps: 30, software_fps: 30, max_kbps: 4_000 },
        // 사다리의 바닥. net 이 그 아래 단을 보낼 일은 없지만, 모르는 단을 원본 품질로 받지는 않는다.
        _ => QualityRungCapture { scale: (1, 2), min_short_side: 720, hardware_fps: 15, software_fps: 15, max_kbps: 1_500 },
    }
}

/// 직결 최고 상한(§6.7): 단 0 의 `--max-kbps` 에 곱한다(8000k → 16000k). 중계 서버는 공유 자원이라 net 이 직결에서만 켠다.
const CAPTURE_PEAK_BOOST_FACTOR: u32 = 2;

/// net 이 `CaptureStart.boost` 를 실은 단 0 실행이면 후보마다 비트레이트 상한을 올린다. OS 별 조립이 끝난 목록에 한 번 건다 — 조립
/// 함수마다 인자를 더하면 이 PC 에서 컴파일되지 않는 X11 · macOS 경로까지 손대야 한다. 읽히지 않는 인자(테스트 대역)는 그대로 둔다.
pub(crate) fn capture_spec_with_peak_boost(spec: crate::capture_supervisor::CaptureChildSpec, rung: u8, boost: bool) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{parse_native_capture_args, NATIVE_CAPTURE_ARG};
    if !boost || rung != 0 || spec.args.first().map(String::as_str) != Some(NATIVE_CAPTURE_ARG) {
        return spec;
    }
    let Ok(mut args) = parse_native_capture_args(&spec.args[1..]) else { return spec };
    args.max_kbps = args.max_kbps.saturating_mul(CAPTURE_PEAK_BOOST_FACTOR);
    // 물려줄 원본 연결(Wayland)은 그대로 넘긴다 — 잃으면 자식이 `--source-fd` 없이 떠서 곧바로 끝난다.
    crate::capture_supervisor::CaptureChildSpec {
        encoder_name: spec.encoder_name,
        args: args.to_child_args(),
        #[cfg(target_os = "linux")]
        source_fd: spec.source_fd,
    }
}

/// net 이 `CaptureStart.cursor = false` 를 실은 실행이면(원격 도입 설계서 §10-P — 제어 세션의 "원격 모양") 후보마다 끝에 `--no-cursor`
/// 를 붙인다. `capture_spec_with_peak_boost` 와 같은 자리에서 같은 꼴로 건다. 읽히지 않는 인자(테스트 대역)는 그대로 둔다.
pub(crate) fn capture_spec_with_video_cursor(spec: crate::capture_supervisor::CaptureChildSpec, cursor: bool) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{parse_native_capture_args, NATIVE_CAPTURE_ARG};
    if cursor || spec.args.first().map(String::as_str) != Some(NATIVE_CAPTURE_ARG) {
        return spec;
    }
    let Ok(mut args) = parse_native_capture_args(&spec.args[1..]) else { return spec };
    args.no_cursor = true;
    // 물려줄 원본 연결(Wayland)은 그대로 넘긴다 — 잃으면 자식이 `--source-fd` 없이 떠서 곧바로 끝난다.
    crate::capture_supervisor::CaptureChildSpec {
        encoder_name: spec.encoder_name,
        args: args.to_child_args(),
        #[cfg(target_os = "linux")]
        source_fd: spec.source_fd,
    }
}

/// 그 단에서 내보낼 그림 크기: 단의 분수를 곱한 뒤(짧은 변은 단의 바닥까지만) 뷰어 상자 안으로(`fit_inside_viewer_box`).
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn capture_frame_size(display_width: u32, display_height: u32, rung: u8, viewer_box: ViewerCaptureBox) -> (u32, u32) {
    let rung_capture = quality_rung_capture(rung);
    let (mut numerator, mut denominator) = (u64::from(rung_capture.scale.0), u64::from(rung_capture.scale.1));
    let short_side = u64::from(display_width.min(display_height));
    let floor = short_side.min(u64::from(rung_capture.min_short_side));
    // 짧은 변이 0 이면 바닥도 0 이라 이 분기에 들지 않는다 — 0 으로 나누지 않는다.
    if short_side * numerator / denominator < floor {
        (numerator, denominator) = (floor, short_side);
    }
    let scaled = |side: u32| u64::from(side) * numerator / denominator;
    fit_inside_viewer_box(scaled(display_width), scaled(display_height), viewer_box)
}

/// 소프트웨어 인코더(OpenH264)가 30fps 를 지키는 크기의 상자(긴 변 × 짧은 변) — 어셈블리 판으로도 4K 전체 스크롤은 한 장 46ms,
/// 2560×1440 은 21ms 다(DOCS/remote-native-capture-design.md §8 D4). 인코딩 시간은 화소 수를 따르므로 세로 그림에는 돌려서 댄다.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
const SOFTWARE_ENCODER_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 2560, max_height: 1440 };

/// 소프트웨어 인코더 후보가 그 단에서 내보낼 크기: `capture_frame_size` 를 종횡비대로 `SOFTWARE_ENCODER_BOX` 안으로 한 번 더(짝수) —
/// 긴 변 ≤ 2560 · 짧은 변 ≤ 1440. 가로 상자를 그대로 대면 세로로 세운 4K 가 808×1440 까지 줄었다.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn software_encoder_frame_size(display_width: u32, display_height: u32, rung: u8, viewer_box: ViewerCaptureBox) -> (u32, u32) {
    let (width, height) = capture_frame_size(display_width, display_height, rung, viewer_box);
    let ViewerCaptureBox { max_width: long, max_height: short } = SOFTWARE_ENCODER_BOX;
    let software_box = if height > width { ViewerCaptureBox { max_width: short, max_height: long } } else { SOFTWARE_ENCODER_BOX };
    fit_inside_viewer_box(u64::from(width), u64::from(height), software_box)
}

/// 잡을 출력 하나. 크기는 물리 픽셀이다(Per-Monitor DPI 인식을 선언한 프로세스가 본 DXGI 좌표 — Desktop Duplication 이 내는 크기와 같다).
#[cfg(windows)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct WindowsCaptureSource {
    pub(crate) adapter_index: u32,
    /// 그 어댑터 안에서의 번호(`--source dxgi:<어댑터>:<출력>`).
    pub(crate) output_index: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// 하드웨어 후보의 이름(`HostNotice { encoderFallback }.detail` 과 로그). `--encoder` 값(`mf-hw`)이 아니라 인코더의 이름이다 —
/// OpenH264 후보는 `openh264` 그대로다.
#[cfg(windows)]
const WINDOWS_HARDWARE_ENCODER_NAME: &str = "h264_mf";
/// Windows 에 든 Microsoft 소프트웨어 H.264 MFT 후보의 이름(`--encoder mf-sw`).
#[cfg(windows)]
const WINDOWS_SOFTWARE_MF_ENCODER_NAME: &str = "h264_mf_sw";

/// Windows 의 후보를 시도 순서대로(DOCS/remote-native-capture-design.md §3.1): 캡쳐 어댑터의 하드웨어 H.264 MFT → OpenH264 → Windows 에 든
/// 소프트웨어 H.264 MFT. 셋 다 도우미 자신의 `--capture` 다. 어댑터 제조사로 거르지 않는다 — MFT 열거가 캡쳐 어댑터의 LUID 로
/// 거르고, 없으면 자식이 곧바로 끝나(`CAPTURE_EXIT_ENCODER_OPEN_FAILED`) 감독 루프가 다음 후보로 간다. 크기 · fps 는 소프트웨어 둘이 같다.
/// OpenH264 가 소프트웨어 MFT 보다 앞이다(2026-12-16 사용자 결정): 같은 입력 · 30fps 릴리스 빌드에서 1코어 1440p 한 장 11.5ms 대 30.0ms,
/// 1500k · 15fps 1080p 스크롤이 멈춘 뒤 2초에 38.1dB 대 18.9dB(MFT 는 회복하지 않는다). 움직이는 동안 화질은 MFT 가 낫다(8000k 42.1 대 38.6dB).
/// 소프트웨어 MFT 는 받을 것이 없어 권한 있는 프로세스(로그온 화면 · 권한 입력 중계)에서도 쓰이고, OpenH264 가 지금 후보일 때 보안 화면의
/// 대역도 된다(`capture_supervisor::security_screen_stand_in`).
#[cfg(windows)]
pub(crate) fn windows_capture_child_specs_for_source(source: &WindowsCaptureSource, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<crate::capture_supervisor::CaptureChildSpec> {
    use crate::capture_supervisor::CaptureChildSpec;
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let rung_capture = quality_rung_capture(rung);
    let dxgi = NativeCaptureSource::Dxgi { adapter_index: source.adapter_index, output_index: source.output_index };
    let (width, height) = capture_frame_size(source.width, source.height, rung, viewer_box);
    let hardware = NativeCaptureArgs { source: dxgi, encoder: NativeCaptureEncoder::MfHardware, width, height, fps: rung_capture.hardware_fps, max_kbps: rung_capture.max_kbps, source_fd: None, no_cursor: false };
    let (width, height) = software_encoder_frame_size(source.width, source.height, rung, viewer_box);
    let software_mf = NativeCaptureArgs { encoder: NativeCaptureEncoder::MfSoftware, width, height, fps: rung_capture.software_fps, ..hardware };
    let openh264 = NativeCaptureArgs { encoder: NativeCaptureEncoder::OpenH264, ..software_mf };
    vec![
        CaptureChildSpec { encoder_name: WINDOWS_HARDWARE_ENCODER_NAME, args: hardware.to_child_args() },
        CaptureChildSpec { encoder_name: openh264.encoder.name(), args: openh264.to_child_args() },
        CaptureChildSpec { encoder_name: WINDOWS_SOFTWARE_MF_ENCODER_NAME, args: software_mf.to_child_args() },
    ]
}

/// X11 화면의 한 모니터(루트 창 좌표의 사각형)를 도우미 자신의 `--capture` 로 잡아 OpenH264 로 낸다(capture_x11.rs). X 서버는
/// 자식이 물려받는 `$DISPLAY` 로 고른다. fps 는 소프트웨어 값이다 — 1/fps 마다 긁고, 안 바뀐 장은 인코더에 넣지 않는다.
#[cfg(target_os = "linux")]
pub(crate) fn x11_capture_child_spec(monitor: gpv_remote_core::pointer::DesktopPixelRect, rung: u8, viewer_box: ViewerCaptureBox) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let rung_capture = quality_rung_capture(rung);
    let (width, height) = software_encoder_frame_size(monitor.width, monitor.height, rung, viewer_box);
    // 루트 창 좌표는 0 이상이다 — RandR 모니터는 루트 창 안에 있다.
    let source = NativeCaptureSource::X11 { left: monitor.left.max(0) as u32, top: monitor.top.max(0) as u32, width: monitor.width, height: monitor.height };
    let encoder = NativeCaptureEncoder::OpenH264;
    let args = NativeCaptureArgs { source, encoder, width, height, fps: rung_capture.software_fps, max_kbps: rung_capture.max_kbps, source_fd: None, no_cursor: false };
    crate::capture_supervisor::CaptureChildSpec { encoder_name: encoder.name(), args: args.to_child_args(), source_fd: None }
}

/// X11 모니터 하나의 gsc 후보 — 주 화면과 보조 화면이 같이 쓴다.
#[cfg(target_os = "linux")]
pub(crate) fn x11_screen_codec_capture_child_spec(monitor: gpv_remote_core::pointer::DesktopPixelRect, viewer_box: ViewerCaptureBox) -> crate::capture_supervisor::CaptureChildSpec {
    let source = crate::native_capture::NativeCaptureSource::X11 { left: monitor.left.max(0) as u32, top: monitor.top.max(0) as u32, width: monitor.width, height: monitor.height };
    screen_codec_capture_child_spec(source, monitor.width, monitor.height, viewer_box)
}

/// Wayland 포털의 PipeWire 스트림을 도우미 자신의 `--capture` 로 잡아 OpenH264 로 낸다(capture_pipewire.rs). 크기 · fps · 비트레이트는
/// X11 과 같은 규칙이다(스트림 `size` 를 모니터 크기로). PipeWire 연결은 감독 루프가 띄울 때마다 `source_fd` 로 새로 연다.
#[cfg(target_os = "linux")]
pub(crate) fn pipewire_capture_child_spec(
    node_id: u32,
    stream_width: u32,
    stream_height: u32,
    rung: u8,
    viewer_box: ViewerCaptureBox,
    source_fd: crate::capture_supervisor::CaptureSourceFdOpener,
) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let rung_capture = quality_rung_capture(rung);
    let (width, height) = software_encoder_frame_size(stream_width, stream_height, rung, viewer_box);
    let encoder = NativeCaptureEncoder::OpenH264;
    let args = NativeCaptureArgs { source: NativeCaptureSource::PipeWire { node_id }, encoder, width, height, fps: rung_capture.software_fps, max_kbps: rung_capture.max_kbps, source_fd: None, no_cursor: false };
    crate::capture_supervisor::CaptureChildSpec { encoder_name: encoder.name(), args: args.to_child_args(), source_fd: Some(source_fd) }
}

/// macOS 의 VideoToolbox 후보 이름(`--encoder vt`).
#[cfg(target_os = "macos")]
const MACOS_VIDEOTOOLBOX_ENCODER_NAME: &str = "h264_videotoolbox";

/// macOS 디스플레이 하나를 도우미 자신의 `--capture` 로 잡는 후보를 시도 순서대로: VideoToolbox → OpenH264(capture_macos.rs).
/// VideoToolbox 는 OS 에 들어 있어 받을 것이 없고 권한 있는 프로세스에서도 쓴다. 크기는 픽셀이다(Retina 는 포인트의 두 배) — 둘 다
/// 소프트웨어 상자(2560×1440) 안으로 줄이고 소프트웨어 fps 다: VideoToolbox 를 실기에서 재기 전이라 OpenH264 와 같은 값으로 둔다.
#[cfg(target_os = "macos")]
pub(crate) fn macos_capture_child_specs(display_id: u32, pixel_width: u32, pixel_height: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<crate::capture_supervisor::CaptureChildSpec> {
    use crate::capture_supervisor::CaptureChildSpec;
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let rung_capture = quality_rung_capture(rung);
    let (width, height) = software_encoder_frame_size(pixel_width, pixel_height, rung, viewer_box);
    let source = NativeCaptureSource::MacDisplay { display_id };
    let videotoolbox = NativeCaptureArgs { source, encoder: NativeCaptureEncoder::VideoToolbox, width, height, fps: rung_capture.software_fps, max_kbps: rung_capture.max_kbps, source_fd: None, no_cursor: false };
    let openh264 = NativeCaptureArgs { encoder: NativeCaptureEncoder::OpenH264, ..videotoolbox };
    vec![
        CaptureChildSpec { encoder_name: MACOS_VIDEOTOOLBOX_ENCODER_NAME, args: videotoolbox.to_child_args() },
        CaptureChildSpec { encoder_name: openh264.encoder.name(), args: openh264.to_child_args() },
    ]
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;

    #[test]
    fn a_retina_display_is_captured_inside_the_software_box_at_the_rungs_fps() {
        let viewer_box = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
        let lines = |rung| macos_capture_child_specs(1, 3024, 1964, rung, viewer_box).into_iter().map(|spec| (spec.encoder_name, spec.args.join(" "))).collect::<Vec<_>>();
        // 14인치 MacBook Pro 3024×1964 → 짧은 변 1440 이 먼저 닿는다. 두 후보는 인코더만 다르다
        assert_eq!(
            lines(0),
            [
                ("h264_videotoolbox", "--capture --source macos:1 --encoder vt --size 2218x1440 --fps 30 --max-kbps 8000".to_string()),
                ("openh264", "--capture --source macos:1 --encoder openh264 --size 2218x1440 --fps 30 --max-kbps 8000".to_string()),
            ]
        );
        assert_eq!(
            lines(2),
            [
                ("h264_videotoolbox", "--capture --source macos:1 --encoder vt --size 1512x982 --fps 15 --max-kbps 1500".to_string()),
                ("openh264", "--capture --source macos:1 --encoder openh264 --size 1512x982 --fps 15 --max-kbps 1500".to_string()),
            ]
        );
    }
}

#[cfg(all(test, feature = "fake-agent"))]
mod fake_tests {
    use super::*;

    #[test]
    fn fake_capture_runs_the_test_pattern_through_openh264() {
        let spec = fake_capture_child_spec(ViewerCaptureBox { max_width: 3840, max_height: 2160 }, 0);
        assert_eq!(spec.encoder_name, "openh264");
        assert_eq!(spec.args.join(" "), "--capture --source test-pattern --encoder openh264 --size 1280x720 --fps 30 --max-kbps 4000");
        // 화면을 잡는 원본이 섞여 들어오면 e2e 가 개발자의 화면을 내보낸다
        assert!(!spec.args.iter().any(|arg| ["dxgi", "x11", "ddagrab", "gdigrab", "avfoundation", "x11grab"].iter().any(|grab| arg.contains(grab))), "{:?}", spec.args);
        // 시험 무늬도 `--no-cursor` 를 받는다(무시한다)
        assert_eq!(capture_spec_with_video_cursor(spec, false).args.join(" "), "--capture --source test-pattern --encoder openh264 --size 1280x720 --fps 30 --max-kbps 4000 --no-cursor");
    }

    #[test]
    fn a_corpus_scene_measures_the_software_mft_on_the_rung_of_the_windows_software_candidates() {
        let args = |rung| fake_capture_child_spec_for(ViewerCaptureBox { max_width: 3840, max_height: 2160 }, rung, true).args.join(" ");
        #[cfg(windows)]
        let encoder = "mf-sw";
        #[cfg(not(windows))]
        let encoder = "openh264";
        assert_eq!(args(0), format!("--capture --source test-pattern --encoder {encoder} --size 1280x720 --fps 30 --max-kbps 8000"));
        assert_eq!(args(2), format!("--capture --source test-pattern --encoder {encoder} --size 1280x720 --fps 15 --max-kbps 1500"));
    }

    #[test]
    fn fake_capture_shrinks_into_a_smaller_viewer_box() {
        let size_in = |max_width, max_height| {
            let args = fake_capture_child_spec(ViewerCaptureBox { max_width, max_height }, 0).args;
            args.windows(2).find(|pair| pair[0] == "--size").map(|pair| pair[1].clone()).unwrap()
        };
        assert_eq!(size_in(800, 600), "800x450");
        // 높이가 묶는 상자 · 홀수로 선언한 상자 · 그림보다 큰 상자
        assert_eq!(size_in(1000, 400), "710x400");
        assert_eq!(size_in(641, 999), "640x360");
        assert_eq!(size_in(7680, 4320), "1280x720");
        // 0 을 실은 상자도 나눗셈 없이 가장 작은 짝수 그림이 된다
        assert_eq!(size_in(0, 0), "2x2");
    }

    #[test]
    fn the_screen_codec_candidate_keeps_the_screen_size_without_evening_it() {
        use crate::native_capture::NativeCaptureSource;
        let line = |width, height, max_width, max_height| {
            let spec = screen_codec_capture_child_spec(NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 1 }, width, height, ViewerCaptureBox { max_width, max_height });
            assert_eq!(spec.encoder_name, "gsc");
            spec.args.join(" ")
        };
        assert_eq!(line(1366, 767, 3840, 2160), "--capture --source dxgi:0:1 --encoder gsc --size 1366x767 --fps 60 --max-kbps 8000");
        // 뷰어 상자 · 기본 상자보다 크면 그 안으로만 — 짝수로 내리지 않는다
        assert_eq!(line(3840, 2160, 1921, 1081), "--capture --source dxgi:0:1 --encoder gsc --size 1921x1080 --fps 60 --max-kbps 8000");
        assert_eq!(line(5120, 2880, 7680, 4320), "--capture --source dxgi:0:1 --encoder gsc --size 3840x2160 --fps 60 --max-kbps 8000");
        // 0 을 실은 상자도 1 화소는 남는다(코덱이 0 을 거절한다)
        assert_eq!(line(1920, 1080, 0, 0), "--capture --source dxgi:0:1 --encoder gsc --size 1x1 --fps 60 --max-kbps 8000");
        assert_eq!(fake_screen_codec_capture_child_spec(ViewerCaptureBox { max_width: 3840, max_height: 2160 }).args.join(" "), "--capture --source test-pattern --encoder gsc --size 1280x720 --fps 60 --max-kbps 8000");
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod software_size_tests {
    use super::*;

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    #[test]
    fn the_software_size_cap_keeps_the_aspect_ratio_and_even_sides() {
        assert_eq!(software_encoder_frame_size(3840, 2160, 0, DEFAULT_BOX), (2560, 1440));
        assert_eq!(software_encoder_frame_size(3840, 2160, 1, DEFAULT_BOX), (2560, 1440));
        assert_eq!(software_encoder_frame_size(3840, 2160, 2, DEFAULT_BOX), (1920, 1080));
        assert_eq!(software_encoder_frame_size(1920, 1080, 0, DEFAULT_BOX), (1920, 1080));
        assert_eq!(software_encoder_frame_size(2560, 1440, 0, DEFAULT_BOX), (2560, 1440));
        // 16:10 · 32:9 · 5K
        assert_eq!(software_encoder_frame_size(2560, 1600, 0, DEFAULT_BOX), (2304, 1440));
        assert_eq!(software_encoder_frame_size(5120, 1440, 0, DEFAULT_BOX), (2560, 720));
        assert_eq!(software_encoder_frame_size(5120, 2880, 0, DEFAULT_BOX), (2560, 1440));
        // 뷰어 상자가 더 작으면 그쪽이다
        assert_eq!(software_encoder_frame_size(3840, 2160, 0, ViewerCaptureBox { max_width: 1280, max_height: 800 }), (1280, 720));
    }

    #[test]
    fn a_lower_rung_shrinks_the_short_side_only_down_to_its_floor() {
        // 단 1 은 짧은 변 1080 · 단 2 는 720 아래로 줄이지 않는다 — 그 위라면 단의 분수(2/3 · 1/2)대로다
        let rungs = |width, height| (capture_frame_size(width, height, 1, DEFAULT_BOX), capture_frame_size(width, height, 2, DEFAULT_BOX));
        assert_eq!(rungs(1920, 1080), ((1920, 1080), (1280, 720)));
        assert_eq!(rungs(2560, 1440), ((1920, 1080), (1280, 720)));
        assert_eq!(rungs(3840, 2160), ((2560, 1440), (1920, 1080)));
        assert_eq!(rungs(2560, 1600), ((1728, 1080), (1280, 800)));
        assert_eq!(rungs(1366, 768), ((1366, 768), (1280, 720)));
        // 바닥보다 작은 원본은 키우지 않는다 · 세로 그림은 가로 변이 짧은 변이다
        assert_eq!(rungs(1280, 720), ((1280, 720), (1280, 720)));
        assert_eq!(rungs(1080, 1920), ((1080, 1920), (720, 1280)));
        assert_eq!(capture_frame_size(1, 1, 2, DEFAULT_BOX), (2, 2));
        assert_eq!(capture_frame_size(0, 0, 2, DEFAULT_BOX), (2, 2));
    }

    #[test]
    fn the_software_size_cap_is_the_same_for_portrait_pictures() {
        // 세로 그림에는 상자를 돌려 댄다(긴 변 2560 · 짧은 변 1440). 가로 상자를 그대로 대던 때는 순서대로 1080×1440 · 960×1440 ·
        // 1296×1440 · 808×1440 이었다
        assert_eq!(software_encoder_frame_size(1440, 1920, 0, DEFAULT_BOX), (1440, 1920));
        assert_eq!(software_encoder_frame_size(1600, 2400, 0, DEFAULT_BOX), (1440, 2160));
        // 짧은 변이 1440 을 넘으면 그 변이 묶는다
        assert_eq!(software_encoder_frame_size(1800, 2000, 0, DEFAULT_BOX), (1440, 1600));
        // 세로로 세운 4K: 뷰어의 기본 상자(3840×2160 — net 의 상한은 돌려 대지 않아 높이가 2160 까지다)가 먼저 묶는다
        assert_eq!(software_encoder_frame_size(2160, 3840, 0, DEFAULT_BOX), (1214, 2160));
        assert_eq!(software_encoder_frame_size(2160, 3840, 2, DEFAULT_BOX), (1080, 1920));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::native_capture::{parse_native_capture_args, NativeCaptureEncoder, NativeCaptureSource};

    const UHD_ON_ADAPTER_0: WindowsCaptureSource = WindowsCaptureSource { adapter_index: 0, output_index: 0, width: 3840, height: 2160 };
    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    fn lines(source: &WindowsCaptureSource, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<(&'static str, String)> {
        windows_capture_child_specs_for_source(source, rung, viewer_box).into_iter().map(|spec| (spec.encoder_name, spec.args.join(" "))).collect()
    }

    #[test]
    fn frame_size_follows_the_rung_and_stays_inside_what_viewers_accept() {
        assert_eq!(capture_frame_size(3840, 2160, 0, DEFAULT_BOX), (3840, 2160));
        assert_eq!(capture_frame_size(3840, 2160, 1, DEFAULT_BOX), (2560, 1440));
        assert_eq!(capture_frame_size(3840, 2160, 2, DEFAULT_BOX), (1920, 1080));
        assert_eq!(capture_frame_size(2560, 1600, 0, DEFAULT_BOX), (2560, 1600));
        // 짧은 변은 단의 바닥(단 1 은 1080 · 단 2 는 720)까지만 줄인다
        assert_eq!(capture_frame_size(2560, 1600, 1, DEFAULT_BOX), (1728, 1080));
        assert_eq!(capture_frame_size(1366, 768, 2, DEFAULT_BOX), (1280, 720));
        // 짝수로 내린다
        assert_eq!(capture_frame_size(1366, 767, 0, DEFAULT_BOX), (1366, 766));
        assert_eq!(capture_frame_size(1366, 767, 2, DEFAULT_BOX), (1282, 720));
        // 뷰어의 기본 상한 3840×2160 을 넘는 원본: 5K · 세로로 세운 4K · 32:9
        assert_eq!(capture_frame_size(5120, 2880, 0, DEFAULT_BOX), (3840, 2160));
        assert_eq!(capture_frame_size(2160, 3840, 0, DEFAULT_BOX), (1214, 2160));
        assert_eq!(capture_frame_size(7680, 2160, 0, DEFAULT_BOX), (3840, 1080));
        assert_eq!(capture_frame_size(5120, 2880, 1, DEFAULT_BOX), (3412, 1920));
        // 모르는 단은 바닥 단이다
        assert_eq!(capture_frame_size(3840, 2160, 9, DEFAULT_BOX), (1920, 1080));
        assert_eq!(capture_frame_size(1, 1, 2, DEFAULT_BOX), (2, 2));
        // 뷰어가 작게 선언한 상자(소프트웨어 디코드 뷰어의 1440p · §13-Q28 (a))는 단마다 그 안으로
        let qhd = ViewerCaptureBox { max_width: 2560, max_height: 1440 };
        assert_eq!(capture_frame_size(3840, 2160, 0, qhd), (2560, 1440));
        assert_eq!(capture_frame_size(3840, 2160, 1, qhd), (2560, 1440));
        assert_eq!(capture_frame_size(3840, 2160, 2, qhd), (1920, 1080));
        assert_eq!(capture_frame_size(2160, 3840, 0, qhd), (810, 1440));
        // 크게 선언해도 기본 상자까지다
        assert_eq!(capture_frame_size(7680, 4320, 0, ViewerCaptureBox { max_width: 7680, max_height: 4320 }), (3840, 2160));
    }

    #[test]
    fn the_candidates_are_the_hardware_mft_then_openh264_then_the_software_mft_with_the_rungs_size_fps_and_cap() {
        assert_eq!(
            lines(&UHD_ON_ADAPTER_0, 0, DEFAULT_BOX),
            [
                ("h264_mf", "--capture --source dxgi:0:0 --encoder mf-hw --size 3840x2160 --fps 60 --max-kbps 8000".to_string()),
                // 소프트웨어 둘은 2560×1440 안으로 한 번 더 · 30fps(§8 D4)
                ("openh264", "--capture --source dxgi:0:0 --encoder openh264 --size 2560x1440 --fps 30 --max-kbps 8000".to_string()),
                ("h264_mf_sw", "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 8000".to_string()),
            ]
        );
        assert_eq!(
            lines(&UHD_ON_ADAPTER_0, 1, DEFAULT_BOX),
            [
                ("h264_mf", "--capture --source dxgi:0:0 --encoder mf-hw --size 2560x1440 --fps 30 --max-kbps 4000".to_string()),
                ("openh264", "--capture --source dxgi:0:0 --encoder openh264 --size 2560x1440 --fps 30 --max-kbps 4000".to_string()),
                ("h264_mf_sw", "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 4000".to_string()),
            ]
        );
        // 다른 어댑터의 출력 · 단 2(15fps · 절반 · 1.5M)
        assert_eq!(
            lines(&WindowsCaptureSource { adapter_index: 1, output_index: 2, width: 2560, height: 1600 }, 2, DEFAULT_BOX),
            [
                ("h264_mf", "--capture --source dxgi:1:2 --encoder mf-hw --size 1280x800 --fps 15 --max-kbps 1500".to_string()),
                ("openh264", "--capture --source dxgi:1:2 --encoder openh264 --size 1280x800 --fps 15 --max-kbps 1500".to_string()),
                ("h264_mf_sw", "--capture --source dxgi:1:2 --encoder mf-sw --size 1280x800 --fps 15 --max-kbps 1500".to_string()),
            ]
        );
        // 작게 선언한 뷰어 상자는 세 후보 모두에
        let small = lines(&UHD_ON_ADAPTER_0, 0, ViewerCaptureBox { max_width: 1280, max_height: 800 });
        assert!(small.iter().all(|(_, line)| line.contains("--size 1280x720 ")), "{small:?}");
    }

    #[test]
    fn no_windows_candidate_breaks_the_rules_the_viewer_and_encoders_set() {
        let sources = [
            UHD_ON_ADAPTER_0,
            WindowsCaptureSource { adapter_index: 2, output_index: 1, width: 2560, height: 1600 },
            WindowsCaptureSource { adapter_index: 0, output_index: 4, width: 5120, height: 2880 },
            // 세로로 세운 4K · 홀수 크기
            WindowsCaptureSource { adapter_index: 0, output_index: 3, width: 2160, height: 3840 },
            WindowsCaptureSource { adapter_index: 0, output_index: 5, width: 1366, height: 767 },
        ];
        let mut checked = 0;
        for source in &sources {
            for rung in 0..=2 {
                for viewer_box in [DEFAULT_BOX, ViewerCaptureBox { max_width: 1280, max_height: 800 }] {
                    let specs = windows_capture_child_specs_for_source(source, rung, viewer_box);
                    assert_eq!(specs.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>(), ["h264_mf", "openh264", "h264_mf_sw"]);
                    for spec in specs {
                        let line = spec.args.join(" ");
                        // 도우미가 읽는 인자다 — 왕복이 되어야 자식이 뜬다
                        let parsed = parse_native_capture_args(&spec.args[1..]).unwrap_or_else(|problem| panic!("{problem}: {line}"));
                        assert_eq!(parsed.source, NativeCaptureSource::Dxgi { adapter_index: source.adapter_index, output_index: source.output_index }, "{line}");
                        let software = parsed.encoder != NativeCaptureEncoder::MfHardware;
                        let expected = match spec.encoder_name {
                            "h264_mf" => NativeCaptureEncoder::MfHardware,
                            "h264_mf_sw" => NativeCaptureEncoder::MfSoftware,
                            _ => NativeCaptureEncoder::OpenH264,
                        };
                        assert_eq!(parsed.encoder, expected, "{line}");
                        // 4:2:0 은 짝수만 담는다 · 뷰어 상자를 넘지 않는다 · 키우지 않는다 · 소프트웨어는 2560×1440 안
                        assert!(parsed.width % 2 == 0 && parsed.height % 2 == 0, "{line}");
                        assert!(parsed.width <= viewer_box.max_width && parsed.height <= viewer_box.max_height, "{line}");
                        assert!(parsed.width <= source.width && parsed.height <= source.height, "{line}");
                        assert!(!software || (parsed.width.max(parsed.height) <= 2560 && parsed.width.min(parsed.height) <= 1440), "{line}");
                        assert_eq!(parsed.fps, if software { [30, 30, 15] } else { [60, 30, 15] }[usize::from(rung)], "{line}");
                        assert_eq!(parsed.max_kbps, [8_000, 4_000, 1_500][usize::from(rung)], "{line}");
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 90);
    }

    #[test]
    fn peak_boost_doubles_only_the_rung_zero_cap_of_every_candidate() {
        let boosted = |rung, boost| windows_capture_child_specs_for_source(&UHD_ON_ADAPTER_0, rung, DEFAULT_BOX).into_iter().map(|spec| capture_spec_with_peak_boost(spec, rung, boost)).map(|spec| (spec.encoder_name, spec.args.join(" "))).collect::<Vec<_>>();
        assert_eq!(
            boosted(0, true),
            [
                ("h264_mf", "--capture --source dxgi:0:0 --encoder mf-hw --size 3840x2160 --fps 60 --max-kbps 16000".to_string()),
                ("openh264", "--capture --source dxgi:0:0 --encoder openh264 --size 2560x1440 --fps 30 --max-kbps 16000".to_string()),
                ("h264_mf_sw", "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 16000".to_string()),
            ]
        );
        assert_eq!(boosted(0, false), lines(&UHD_ON_ADAPTER_0, 0, DEFAULT_BOX));
        // boost 는 단 0 에서만 뜻이 있다
        assert_eq!(boosted(1, true), lines(&UHD_ON_ADAPTER_0, 1, DEFAULT_BOX));
        // 읽히지 않는 인자(테스트 대역)는 그대로 둔다
        let stand_in = crate::capture_supervisor::CaptureChildSpec { encoder_name: "stand-in", args: vec!["--capture".into(), "--max-kbps".into()] };
        assert_eq!(capture_spec_with_peak_boost(stand_in, 0, true).args, ["--capture", "--max-kbps"]);
        let other = crate::capture_supervisor::CaptureChildSpec { encoder_name: "stand-in", args: vec!["--sleep".into(), "5".into()] };
        assert_eq!(capture_spec_with_peak_boost(other, 0, true).args, ["--sleep", "5"]);
    }

    #[test]
    fn a_hidden_video_cursor_adds_no_cursor_to_every_candidate_after_the_boost() {
        let specs = |cursor| {
            windows_capture_child_specs_for_source(&UHD_ON_ADAPTER_0, 0, DEFAULT_BOX)
                .into_iter()
                .map(|spec| capture_spec_with_video_cursor(capture_spec_with_peak_boost(spec, 0, true), cursor))
                .map(|spec| (spec.encoder_name, spec.args.join(" ")))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            specs(false),
            [
                ("h264_mf", "--capture --source dxgi:0:0 --encoder mf-hw --size 3840x2160 --fps 60 --max-kbps 16000 --no-cursor".to_string()),
                ("openh264", "--capture --source dxgi:0:0 --encoder openh264 --size 2560x1440 --fps 30 --max-kbps 16000 --no-cursor".to_string()),
                ("h264_mf_sw", "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 16000 --no-cursor".to_string()),
            ]
        );
        // 그리는 실행은 지금과 같은 인자다
        assert!(specs(true).iter().all(|(_, line)| line.ends_with("--max-kbps 16000")), "{:?}", specs(true));
        let stand_in = crate::capture_supervisor::CaptureChildSpec { encoder_name: "stand-in", args: vec!["--sleep".into(), "5".into()] };
        assert_eq!(capture_spec_with_video_cursor(stand_in, false).args, ["--sleep", "5"]);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod x11_tests {
    use super::*;
    use crate::native_capture::{parse_native_capture_args, NativeCaptureSource};
    use gpv_remote_core::pointer::DesktopPixelRect;

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
    const RIGHT_FHD: DesktopPixelRect = DesktopPixelRect { left: 1920, top: 0, width: 1920, height: 1080 };

    fn line(monitor: DesktopPixelRect, rung: u8, viewer_box: ViewerCaptureBox) -> String {
        x11_capture_child_spec(monitor, rung, viewer_box).args.join(" ")
    }

    #[test]
    fn the_x11_candidate_is_this_agents_capture_mode_with_openh264() {
        let spec = x11_capture_child_spec(RIGHT_FHD, 0, DEFAULT_BOX);
        assert_eq!(spec.encoder_name, "openh264");
        assert_eq!(spec.args.join(" "), "--capture --source x11:1920,0,1920x1080 --encoder openh264 --size 1920x1080 --fps 30 --max-kbps 8000");
        // 단 1 · 2: 2/3 · 절반 크기(짧은 변은 1080 · 720 까지만 — 1080p 는 단 1 에서 그대로다), 단 2 는 15fps · 1.5M
        assert_eq!(line(RIGHT_FHD, 1, DEFAULT_BOX), "--capture --source x11:1920,0,1920x1080 --encoder openh264 --size 1920x1080 --fps 30 --max-kbps 4000");
        assert_eq!(
            line(DesktopPixelRect { left: 0, top: 360, width: 2560, height: 1440 }, 2, DEFAULT_BOX),
            "--capture --source x11:0,360,2560x1440 --encoder openh264 --size 1280x720 --fps 15 --max-kbps 1500"
        );
        // 4K 는 단 0 에서도 소프트웨어 상한 2560×1440 이다(§8 D4) — 잡는 것은 모니터 전체다
        assert_eq!(
            line(DesktopPixelRect { left: 0, top: 0, width: 3840, height: 2160 }, 0, DEFAULT_BOX),
            "--capture --source x11:0,0,3840x2160 --encoder openh264 --size 2560x1440 --fps 30 --max-kbps 8000"
        );
    }

    #[test]
    fn no_x11_candidate_breaks_the_rules_the_viewer_and_encoder_set() {
        let monitors = [
            RIGHT_FHD,
            // 홀수 크기 · 5K · 세로로 세운 4K
            DesktopPixelRect { left: 0, top: 0, width: 1366, height: 767 },
            DesktopPixelRect { left: 0, top: 0, width: 5120, height: 2880 },
            DesktopPixelRect { left: 3840, top: 0, width: 2160, height: 3840 },
        ];
        let small_box = ViewerCaptureBox { max_width: 1280, max_height: 800 };
        let mut checked = 0;
        for monitor in monitors {
            for rung in 0..=2 {
                for viewer_box in [DEFAULT_BOX, small_box] {
                    let spec = x11_capture_child_spec(monitor, rung, viewer_box);
                    let line = spec.args.join(" ");
                    // 도우미가 읽는 인자다 — 왕복이 되어야 자식이 뜬다
                    let parsed = parse_native_capture_args(&spec.args[1..]).unwrap_or_else(|problem| panic!("{problem}: {line}"));
                    // 잡는 것은 언제나 모니터 전체 — 줄이는 것은 자식이다
                    let whole_monitor = NativeCaptureSource::X11 { left: monitor.left as u32, top: monitor.top as u32, width: monitor.width, height: monitor.height };
                    assert_eq!(parsed.source, whole_monitor, "{line}");
                    // 4:2:0 은 짝수만 담는다 · 뷰어 상자와 소프트웨어 상한을 넘지 않는다 · 키우지 않는다
                    let (width, height) = (parsed.width, parsed.height);
                    assert!(width % 2 == 0 && height % 2 == 0, "{line}");
                    assert!(width <= viewer_box.max_width && height <= viewer_box.max_height, "{line}");
                    assert!(width.max(height) <= 2560 && width.min(height) <= 1440, "{line}");
                    assert!(width <= monitor.width && height <= monitor.height, "{line}");
                    assert_eq!(parsed.fps, [30, 30, 15][usize::from(rung)], "{line}");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 24);
    }

    fn sentinel_opener() -> crate::capture_supervisor::CaptureSourceFdOpener {
        std::sync::Arc::new(|| Err("sentinel opener".to_string()))
    }

    #[test]
    fn the_pipewire_candidate_follows_the_x11_rules_and_carries_its_connection_opener() {
        let spec = pipewire_capture_child_spec(63, 1600, 900, 0, DEFAULT_BOX, sentinel_opener());
        assert_eq!(spec.encoder_name, "openh264");
        assert_eq!(spec.args.join(" "), "--capture --source pipewire:63 --encoder openh264 --size 1600x900 --fps 30 --max-kbps 8000");
        // 실행마다 여는 것은 받은 그것이다
        assert_eq!(spec.source_fd.as_ref().map(|open| open().unwrap_err()), Some("sentinel opener".to_string()));
        // 4K 스트림 · 단 2 는 X11 과 같은 크기 · fps · 상한
        let x11 = |width, height, rung| x11_capture_child_spec(DesktopPixelRect { left: 0, top: 0, width, height }, rung, DEFAULT_BOX).args[3..].join(" ");
        let pipewire = |width, height, rung| pipewire_capture_child_spec(1, width, height, rung, DEFAULT_BOX, sentinel_opener()).args[3..].join(" ");
        assert_eq!(pipewire(3840, 2160, 0), x11(3840, 2160, 0));
        assert_eq!(pipewire(2560, 1440, 2), x11(2560, 1440, 2));
        // 직결 상한을 올려도 연결을 여는 것을 잃지 않는다
        let boosted = capture_spec_with_peak_boost(spec, 0, true);
        assert!(boosted.args.join(" ").ends_with("--max-kbps 16000"), "{:?}", boosted.args);
        assert!(boosted.source_fd.is_some());
        // 영상 커서를 숨겨도 마찬가지다(PipeWire 자식은 `--no-cursor` 를 받고 무시한다)
        let hidden = capture_spec_with_video_cursor(boosted, false);
        assert!(hidden.args.join(" ").ends_with("--max-kbps 16000 --no-cursor"), "{:?}", hidden.args);
        assert!(hidden.source_fd.is_some());
    }
}
