//! 캡쳐 자식의 인자 조립(설계서 §6.1·§6.2·§6.7). 순수 함수만 둔다 — 스폰은 `capture_supervisor` 가, 디스플레이 열거는
//! `displays_windows` · `displays_x11` 이 한다.
//!
//! 후보는 가짜 모드의 testsrc2, Windows 의 ddagrab 넷, Linux X11 의 x11grab 하나다. 다른 후보는 그 OS · 장치에서 잰 뒤에
//! 더한다 — 추측으로 미리 써 두지 않는다.

use crate::desktop_backend::ViewerCaptureBox;

/// 캡쳐 도구가 stderr 에 진행 표시를 쏟지 않고 stdin 을 읽지 않게 한다.
const CAPTURE_TOOL_QUIET_ARGS: [&str; 5] = ["-hide_banner", "-loglevel", "warning", "-nostats", "-nostdin"];
/// 모든 후보의 꼬리. `-bf 0` 이면 FLV 태그 순서가 곧 화면 순서라 net 이 태그를 그대로 프레임으로 가른다(§6.3).
/// `no_duration_filesize`: 되감을 수 없는 stdout 에 길이를 고쳐 쓰려다 내는 종료 경고를 없앤다.
/// `-flush_packets` 는 주지 않는다 — ffmpeg 8.0 은 기본값에서도 패킷마다 내보낸다(M0 V1: 유무 차이 없음).
const CAPTURE_FLV_TO_STDOUT_ARGS: [&str; 7] = ["-bf", "0", "-f", "flv", "-flvflags", "no_duration_filesize", "pipe:1"];

#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_CAPTURE_WIDTH: u32 = 1280;
#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_CAPTURE_HEIGHT: u32 = 720;
#[cfg(feature = "fake-agent")]
const FAKE_CAPTURE_FPS: u32 = 30;

/// 화면을 잡지 않는 lavfi testsrc2 → libx264(가짜 모드). `HostNotice { encoderFallback }.detail` 과 로그에 싣는 이름.
#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_CAPTURE_ENCODER_NAME: &str = "libx264";

/// 그림을 종횡비대로 min(기본 상자, 뷰어 상자) 안으로 줄이고 짝수로 내린다. 상자보다 작으면 짝수로만 내린다.
/// 넘는 스트림은 뷰어 net 이 끊는다(§6.5) — 기본 상자는 세로로 세운 4K 처럼 뷰어가 기본값을 실은 경우의 상한이다.
fn fit_inside_viewer_box(width: u64, height: u64, viewer_box: ViewerCaptureBox) -> (u32, u32) {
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
    // 4:2:0 은 홀수 크기를 담지 못한다.
    let even = |side: u64| (side & !1).max(2) as u32;
    (even(width), even(height))
}

#[cfg(feature = "fake-agent")]
pub(crate) fn fake_capture_child_args(viewer_box: ViewerCaptureBox) -> Vec<String> {
    let (width, height) = fit_inside_viewer_box(u64::from(FAKE_CAPTURE_WIDTH), u64::from(FAKE_CAPTURE_HEIGHT), viewer_box);
    // -re: lavfi 입력은 시계가 없어서, 이것이 없으면 인코더가 낼 수 있는 만큼(초당 수백 장) 쏟아낸다.
    let source = format!("testsrc2=size={width}x{height}:rate={FAKE_CAPTURE_FPS}");
    let source_and_encoder = ["-re", "-f", "lavfi", "-i", &source, "-c:v", "libx264", "-preset", "veryfast", "-tune", "zerolatency", "-pix_fmt", "yuv420p"];
    CAPTURE_TOOL_QUIET_ARGS.iter().chain(&source_and_encoder).chain(&CAPTURE_FLV_TO_STDOUT_ARGS).map(|arg| arg.to_string()).collect()
}

/// 품질 사다리의 단 하나가 캡쳐 인자에 싣는 것(§6.7 의 표 — 값은 아직 [가정]이다).
#[cfg(any(windows, target_os = "linux"))]
struct QualityRungCapture {
    /// 원본 크기에 곱하는 분수(분자, 분모).
    scale: (u32, u32),
    // X11 의 후보는 x264 하나다(하드웨어 인코더는 아직 없다 — 설계서 §6.2).
    #[cfg_attr(not(windows), allow(dead_code))]
    hardware_fps: u32,
    /// CPU 인코딩은 4K 60fps 를 못 따라간다 — 프레임을 흘리느니 30 으로 고르게 낸다(`commands/record.rs` 와 같은 규칙).
    software_fps: u32,
    max_rate: &'static str,
}

#[cfg(any(windows, target_os = "linux"))]
fn quality_rung_capture(rung: u8) -> QualityRungCapture {
    match rung {
        0 => QualityRungCapture { scale: (1, 1), hardware_fps: 60, software_fps: 30, max_rate: "8M" },
        1 => QualityRungCapture { scale: (2, 3), hardware_fps: 30, software_fps: 30, max_rate: "4M" },
        // 사다리의 바닥. net 이 그 아래 단을 보낼 일은 없지만, 모르는 단을 원본 품질로 받지는 않는다.
        _ => QualityRungCapture { scale: (1, 2), hardware_fps: 15, software_fps: 15, max_rate: "1500k" },
    }
}

/// 그 단에서 내보낼 그림 크기: 단의 분수를 곱한 뒤 뷰어 상자 안으로(`fit_inside_viewer_box`).
#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn capture_frame_size(display_width: u32, display_height: u32, rung: u8, viewer_box: ViewerCaptureBox) -> (u32, u32) {
    let (numerator, denominator) = quality_rung_capture(rung).scale;
    let scaled = |side: u32| u64::from(side) * u64::from(numerator) / u64::from(denominator);
    fit_inside_viewer_box(scaled(display_width), scaled(display_height), viewer_box)
}

/// Windows 의 인코더 후보(§6.2). 시도 순서는 `windows_capture_encoders_for_adapter` 가 정한다.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowsCaptureEncoder {
    Nvenc,
    /// 이 개발기에는 AMD 가 없어 인코더가 열리지 않는다("DLL amfrt64.dll failed to open") — 인자는 옵션 이름만 확인했다.
    /// **실기 필수 · 미실측**: 지연 · avcC · 품질(비트레이트 인자가 없다) · 단별 상한.
    Amf,
    /// 캡쳐 어댑터가 Intel 일 때만 후보다. 이 개발기는 NVIDIA 가 화면을 구동해 `hwmap=derive_device=qsv` 가 실패한다
    /// ("Error creating a MFX session: -9") — **실기 필수 · 미실측**: 직결 캡쳐 전체. 인코더 꼬리는 testsrc2 입력으로 쟀다.
    Qsv,
    X264,
}

#[cfg(windows)]
impl WindowsCaptureEncoder {
    /// `HostNotice { encoderFallback }.detail` 과 로그에 싣는 이름.
    pub(crate) fn encoder_name(self) -> &'static str {
        match self {
            Self::Nvenc => "h264_nvenc",
            Self::Amf => "h264_amf",
            Self::Qsv => "h264_qsv",
            Self::X264 => "libx264",
        }
    }
}

#[cfg(windows)]
const DXGI_VENDOR_NVIDIA: u32 = 0x10DE;
#[cfg(windows)]
const DXGI_VENDOR_AMD: u32 = 0x1002;
#[cfg(windows)]
const DXGI_VENDOR_INTEL: u32 = 0x8086;

/// 캡쳐 출력이 속한 어댑터의 `VendorId` 로 거른 시도 순서 — 마지막은 언제나 x264 다. 거르지 않으면 NVIDIA PC 에서 nvenc 가
/// 실패한 세션이 amf(첫 프레임 기한 2초를 통째로 쓴다) · qsv(0.7~1.7초에 실패)를 지나 x264 에 닿기까지 4~6초가 든다(M0 V2).
#[cfg(windows)]
pub(crate) fn windows_capture_encoders_for_adapter(adapter_vendor_id: u32) -> &'static [WindowsCaptureEncoder] {
    use WindowsCaptureEncoder::{Amf, Nvenc, Qsv, X264};
    match adapter_vendor_id {
        DXGI_VENDOR_NVIDIA => &[Nvenc, X264],
        DXGI_VENDOR_AMD => &[Amf, X264],
        DXGI_VENDOR_INTEL => &[Qsv, X264],
        _ => &[X264],
    }
}

/// 잡을 출력 하나. 크기는 물리 픽셀이다(Per-Monitor DPI 인식을 선언한 프로세스가 본 DXGI 좌표 — ddagrab 이 내는 크기와 같다).
#[cfg(windows)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct WindowsCaptureSource {
    pub(crate) adapter_index: u32,
    /// 그 어댑터 안에서의 번호 = ddagrab `output_idx`.
    pub(crate) output_index: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// 프레임 안의 SPS(7) · PPS(8)를 뗀다. 뷰어 net 은 프레임 안의 파라미터 셋을 규약 위반으로 끊는데(§6.5 — 해상도 상한의 우회를
/// 막는다) h264_qsv 는 첫 프레임에 둘을 한 번씩 넣는다(ffmpeg 8.0 실측: 120프레임 중 1프레임, 이 필터를 걸면 0 이고 avcC 는
/// 그대로다). avcC 는 인코더의 extradata 에서 오므로 프레임에서 떼도 스트림 머리는 남는다.
#[cfg(windows)]
const STRIP_PARAMETER_SETS_FROM_FRAMES: &str = "filter_units=remove_types=7-8";

/// `-c:v` 부터 `pipe:1` 까지 — 입력이 무엇이든 같은 꼬리다(테스트가 화면 대신 testsrc2 를 이 꼬리에 물려 잰다).
#[cfg(windows)]
fn windows_capture_output_args(encoder: WindowsCaptureEncoder, rung: u8) -> Vec<String> {
    let max_rate = quality_rung_capture(rung).max_rate;
    let encoder_args = match encoder {
        // 글자 선명도는 품질 고정(cq) + 상한으로 지킨다 — 고정 비트레이트면 4K 화면의 글자가 뭉개진다(§6.1).
        // `-profile:v high`: 없으면 Main 이 나온다(M0 V1). M0 가 지연을 잰 인자 그대로다(4K 주 모니터 p50 21 · p95 32ms).
        WindowsCaptureEncoder::Nvenc => vec![
            "-c:v", "h264_nvenc", "-preset", "p1", "-tune", "ull", "-zerolatency", "1", "-delay", "0", "-profile:v", "high", "-rc", "vbr", "-cq", "25", "-b:v", "0",
            "-maxrate", max_rate,
        ],
        // 프레임 안에 파라미터 셋을 넣는지 이 PC 에서 잴 수 없어 qsv 와 같은 필터를 미리 건다. 넣지 않는 스트림에는 아무 일도 하지 않는다
        // (nvenc · x264 의 출력이 이 필터를 걸어도 바이트 단위로 같았다). 품질 · 상한 인자는 AMD 가 화면을 구동하는 PC 에서 정한다.
        WindowsCaptureEncoder::Amf => vec!["-c:v", "h264_amf", "-usage", "ultralowlatency", "-latency", "1", "-bsf:v", STRIP_PARAMETER_SETS_FROM_FRAMES],
        // `-global_quality` 만 주면 ICQ 라 단별 상한이 실리지 않는다 — 상한을 싣는 모드(QVBR)는 Intel 이 화면을 구동하는 PC 에서 정한다.
        WindowsCaptureEncoder::Qsv => {
            vec!["-c:v", "h264_qsv", "-low_delay_brc", "1", "-async_depth", "1", "-global_quality", "25", "-bsf:v", STRIP_PARAMETER_SETS_FROM_FRAMES]
        }
        WindowsCaptureEncoder::X264 => x264_encoder_args(max_rate).to_vec(),
    };
    encoded_flv_output_args(&encoder_args)
}

/// 품질 고정(crf) + VBV 상한. 버퍼는 1초치다. Windows 의 마지막 후보이자 X11 의 유일한 후보다.
#[cfg(any(windows, target_os = "linux"))]
fn x264_encoder_args(max_rate: &str) -> [&str; 14] {
    ["-c:v", "libx264", "-preset", "veryfast", "-tune", "zerolatency", "-pix_fmt", "yuv420p", "-crf", "25", "-maxrate", max_rate, "-bufsize", max_rate]
}

/// 인코더 인자 뒤의 꼬리. `-enc_time_base 1:1000`: FLV 타임스탬프에 캡쳐 시각이 ms 로 실린다 — 품질 사다리가 "호스트 최신 캡쳐
/// 시각"으로 쓴다(§6.7). 기본 눈금은 1/fps(60fps 면 16.7ms)다.
#[cfg(any(windows, target_os = "linux"))]
fn encoded_flv_output_args(encoder_args: &[&str]) -> Vec<String> {
    encoder_args.iter().copied().chain(["-enc_time_base", "1:1000"]).chain(CAPTURE_FLV_TO_STDOUT_ARGS).map(str::to_string).collect()
}

/// X11 의 캡쳐 후보 이름(`HostNotice { encoderFallback }.detail` 과 로그). 하드웨어 인코더(VAAPI · NVENC)는 아직 후보가 아니다 —
/// 지연 · avcC 를 실기에서 재지 않았다(설계서 §6.2 · 미결 사항).
#[cfg(target_os = "linux")]
pub(crate) const X11_CAPTURE_ENCODER_NAME: &str = "libx264";

/// X11 화면의 한 모니터(루트 창 좌표의 사각형)를 x11grab 으로 잡아 x264 로 낸다. `display_name` 은 `$DISPLAY` 그대로다 — ffmpeg 가
/// 같은 X 서버에 따로 붙는다(XAUTHORITY 는 도우미의 환경을 물려받는다).
#[cfg(target_os = "linux")]
pub(crate) fn x11_capture_child_args(display_name: &str, monitor: gpv_remote_core::pointer::DesktopPixelRect, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<String> {
    let rung_capture = quality_rung_capture(rung);
    // x11grab 은 화면이 멈춰 있어도 framerate 마다 한 장씩 긁는다(바뀐 곳만 내는 장치가 없다) — 정지 화면의 x264 프레임은 작아
    // 대역은 거의 들지 않지만 긁기 · 색 변환 · 인코딩에 CPU 는 계속 든다. 그래서 하드웨어 fps 가 아니라 소프트웨어 fps(단 0 = 30)다.
    let fps = rung_capture.software_fps.to_string();
    let grab_size = format!("{}x{}", monitor.width, monitor.height);
    // 루트 창 좌표는 0 이상이다 — RandR 모니터는 루트 창 안에 있다.
    let grab_source = format!("{display_name}+{},{}", monitor.left, monitor.top);
    let mut args: Vec<String> = CAPTURE_TOOL_QUIET_ARGS.iter().map(|arg| arg.to_string()).collect();
    args.extend(["-f", "x11grab", "-framerate", &fps, "-video_size", &grab_size, "-draw_mouse", "1", "-i", &grab_source].map(str::to_string));
    let (width, height) = capture_frame_size(monitor.width, monitor.height, rung, viewer_box);
    if (width, height) != (monitor.width, monitor.height) {
        args.extend(["-vf".to_string(), format!("scale={width}:{height}")]);
    }
    args.extend(encoded_flv_output_args(&x264_encoder_args(rung_capture.max_rate)));
    args
}

#[cfg(windows)]
pub(crate) fn windows_capture_child_args(encoder: WindowsCaptureEncoder, source: &WindowsCaptureSource, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<String> {
    let rung_capture = quality_rung_capture(rung);
    let software = encoder == WindowsCaptureEncoder::X264;
    let fps = if software { rung_capture.software_fps } else { rung_capture.hardware_fps };
    // 하드웨어 인코더는 고정 fps(`dup_frames=1`)다: `dup_frames=0` 은 혼자 나온 프레임이 p50 75ms 늦고, nvenc 직결(같은 D3D11
    // 장치)에서는 사용 중인 4K 모니터에서 p50 1.2초까지 무너진다(M0 V1 — 이 조합은 아래 테스트가 막는다).
    // x264 는 `dup_frames=0`(§13-Q25 의 권장 (a)): 고정 fps 면 정지 화면에서도 코어 1~1.5개를 계속 쓴다(4K 144%). 대가는 혼자 나온
    // 프레임의 p50 45~79ms 지연이고, `hwdownload` 가 캡쳐와 인코더의 장치를 가르므로 nvenc 같은 붕괴는 없다.
    let dup_frames = u8::from(!software);
    let mut filters = vec![format!("ddagrab=output_idx={}:framerate={fps}:draw_mouse=1:dup_frames={dup_frames}", source.output_index)];
    let (width, height) = capture_frame_size(source.width, source.height, rung, viewer_box);
    let scaled = (width, height) != (source.width, source.height);
    // GPU 에 머무는 후보는 GPU 에서 줄인다. `format=nv12` 가 없으면 필터가 출력 형식을 정하지 못해 인코더가 열리지 않는다
    // (ffmpeg 8.0 실측: "Unsupported pixel format: (null)").
    let scale_on_gpu = format!("scale_d3d11={width}:{height}:format=nv12");
    match encoder {
        WindowsCaptureEncoder::Nvenc | WindowsCaptureEncoder::Amf => {
            if scaled {
                filters.push(scale_on_gpu);
            }
        }
        WindowsCaptureEncoder::Qsv => {
            if scaled {
                filters.push(scale_on_gpu);
            }
            filters.extend(["hwmap=derive_device=qsv".to_string(), "format=qsv".to_string()]);
        }
        // ddagrab 은 GPU 프레임을 낸다 — CPU 인코더 앞에서 내려받는다. 마지막 후보라 GPU 의 영상 처리기에 기대지 않고 CPU 에서 줄인다.
        WindowsCaptureEncoder::X264 => {
            filters.extend(["hwdownload".to_string(), "format=bgra".to_string()]);
            if scaled {
                filters.push(format!("scale={width}:{height}"));
            }
        }
    }
    let mut args: Vec<String> = CAPTURE_TOOL_QUIET_ARGS.iter().map(|arg| arg.to_string()).collect();
    if source.adapter_index == 0 {
        // M0 가 지연을 잰 모양(`commands/record.rs` 와 같다). ffmpeg 는 기본 어댑터(0번)에 D3D11 장치를 만든다.
        let after_grab = filters.split_off(1);
        args.extend(["-f".to_string(), "lavfi".to_string(), "-i".to_string(), filters.remove(0)]);
        if !after_grab.is_empty() {
            args.extend(["-vf".to_string(), after_grab.join(",")]);
        }
    } else {
        // 출력이 다른 어댑터에 붙은 PC(iGPU 가 내장 패널을 구동하는 노트북): 위 모양으로는 장치를 고를 수 없다. 이 개발기는 출력이
        // 전부 어댑터 0 밑이라 이 모양은 어댑터 0 으로만 돌려 봤다 — **실기 필수 · 미실측**: 다른 어댑터의 출력, 그 구성의 지연.
        args.extend(["-init_hw_device".to_string(), format!("d3d11va=dda:{}", source.adapter_index), "-filter_hw_device".to_string(), "dda".to_string()]);
        args.extend(["-filter_complex".to_string(), filters.join(",")]);
    }
    args.extend(windows_capture_output_args(encoder, rung));
    args
}

#[cfg(test)]
fn has_option(args: &[String], name: &str, value: &str) -> bool {
    args.windows(2).any(|pair| pair[0] == name && pair[1] == value)
}

#[cfg(all(test, feature = "fake-agent"))]
mod fake_tests {
    use super::*;

    #[test]
    fn fake_capture_writes_low_delay_flv_to_stdout() {
        let args = fake_capture_child_args(ViewerCaptureBox { max_width: 3840, max_height: 2160 });
        assert!(has_option(&args, "-f", "flv"), "{args:?}");
        assert!(has_option(&args, "-bf", "0"), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
        assert!(has_option(&args, "-i", "testsrc2=size=1280x720:rate=30"), "{args:?}");
        assert!(has_option(&args, "-c:v", "libx264") && has_option(&args, "-tune", "zerolatency"), "{args:?}");
        assert!(args.iter().any(|arg| arg == "-re"), "{args:?}");
        // 화면을 잡는 입력이 섞여 들어오면 e2e 가 개발자의 화면을 내보낸다
        assert!(!args.iter().any(|arg| ["ddagrab", "gdigrab", "avfoundation", "x11grab"].iter().any(|grab| arg.contains(grab))), "{args:?}");
        assert_eq!(FAKE_CAPTURE_ENCODER_NAME, "libx264");
    }

    #[test]
    fn fake_capture_shrinks_into_a_smaller_viewer_box() {
        let size_in = |max_width, max_height| {
            let args = fake_capture_child_args(ViewerCaptureBox { max_width, max_height });
            args.iter().find_map(|arg| arg.strip_prefix("testsrc2=size=")?.split(':').next().map(str::to_string)).unwrap()
        };
        assert_eq!(size_in(800, 600), "800x450");
        // 높이가 묶는 상자 · 홀수로 선언한 상자 · 그림보다 큰 상자
        assert_eq!(size_in(1000, 400), "710x400");
        assert_eq!(size_in(641, 999), "640x360");
        assert_eq!(size_in(7680, 4320), "1280x720");
        // 0 을 실은 상자도 나눗셈 없이 가장 작은 짝수 그림이 된다
        assert_eq!(size_in(0, 0), "2x2");
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use gpv_remote_core::avc::{avc_stream_shape, check_avcc_frame_carries_no_parameter_sets};
    use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
    use WindowsCaptureEncoder::{Amf, Nvenc, Qsv, X264};

    const ALL_ENCODERS: [WindowsCaptureEncoder; 4] = [Nvenc, Amf, Qsv, X264];
    const UHD_ON_ADAPTER_0: WindowsCaptureSource = WindowsCaptureSource { adapter_index: 0, output_index: 0, width: 3840, height: 2160 };
    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    fn args_line(encoder: WindowsCaptureEncoder, source: &WindowsCaptureSource, rung: u8) -> String {
        windows_capture_child_args(encoder, source, rung, DEFAULT_BOX).join(" ")
    }

    #[test]
    fn candidates_are_filtered_by_the_capture_adapters_vendor() {
        assert_eq!(windows_capture_encoders_for_adapter(0x10DE), [Nvenc, X264]);
        assert_eq!(windows_capture_encoders_for_adapter(0x1002), [Amf, X264]);
        assert_eq!(windows_capture_encoders_for_adapter(0x8086), [Qsv, X264]);
        // Microsoft Basic Render Driver(0x1414) · 가상 디스플레이 · 모르는 값
        assert_eq!(windows_capture_encoders_for_adapter(0x1414), [X264]);
        assert_eq!(windows_capture_encoders_for_adapter(0), [X264]);
        assert_eq!(ALL_ENCODERS.map(WindowsCaptureEncoder::encoder_name), ["h264_nvenc", "h264_amf", "h264_qsv", "libx264"]);
    }

    #[test]
    fn frame_size_follows_the_rung_and_stays_inside_what_viewers_accept() {
        assert_eq!(capture_frame_size(3840, 2160, 0, DEFAULT_BOX), (3840, 2160));
        assert_eq!(capture_frame_size(3840, 2160, 1, DEFAULT_BOX), (2560, 1440));
        assert_eq!(capture_frame_size(3840, 2160, 2, DEFAULT_BOX), (1920, 1080));
        assert_eq!(capture_frame_size(2560, 1600, 0, DEFAULT_BOX), (2560, 1600));
        // 짝수로 내린다
        assert_eq!(capture_frame_size(2560, 1600, 1, DEFAULT_BOX), (1706, 1066));
        assert_eq!(capture_frame_size(1366, 768, 2, DEFAULT_BOX), (682, 384));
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
    fn a_smaller_viewer_box_reaches_the_scale_filter() {
        let line = windows_capture_child_args(Nvenc, &UHD_ON_ADAPTER_0, 0, ViewerCaptureBox { max_width: 1280, max_height: 800 }).join(" ");
        assert!(line.contains("-vf scale_d3d11=1280:720:format=nv12 "), "{line}");
        let line = windows_capture_child_args(X264, &UHD_ON_ADAPTER_0, 0, ViewerCaptureBox { max_width: 1280, max_height: 800 }).join(" ");
        assert!(line.contains("-vf hwdownload,format=bgra,scale=1280:720 "), "{line}");
    }

    #[test]
    fn the_measured_argument_shapes_are_kept_word_for_word() {
        assert_eq!(
            args_line(Nvenc, &UHD_ON_ADAPTER_0, 0),
            "-hide_banner -loglevel warning -nostats -nostdin -f lavfi -i ddagrab=output_idx=0:framerate=60:draw_mouse=1:dup_frames=1 \
             -c:v h264_nvenc -preset p1 -tune ull -zerolatency 1 -delay 0 -profile:v high -rc vbr -cq 25 -b:v 0 -maxrate 8M \
             -enc_time_base 1:1000 -bf 0 -f flv -flvflags no_duration_filesize pipe:1"
        );
        assert_eq!(
            args_line(Nvenc, &UHD_ON_ADAPTER_0, 1),
            "-hide_banner -loglevel warning -nostats -nostdin -f lavfi -i ddagrab=output_idx=0:framerate=30:draw_mouse=1:dup_frames=1 \
             -vf scale_d3d11=2560:1440:format=nv12 \
             -c:v h264_nvenc -preset p1 -tune ull -zerolatency 1 -delay 0 -profile:v high -rc vbr -cq 25 -b:v 0 -maxrate 4M \
             -enc_time_base 1:1000 -bf 0 -f flv -flvflags no_duration_filesize pipe:1"
        );
        assert_eq!(
            args_line(X264, &WindowsCaptureSource { output_index: 3, ..UHD_ON_ADAPTER_0 }, 0),
            "-hide_banner -loglevel warning -nostats -nostdin -f lavfi -i ddagrab=output_idx=3:framerate=30:draw_mouse=1:dup_frames=0 \
             -vf hwdownload,format=bgra \
             -c:v libx264 -preset veryfast -tune zerolatency -pix_fmt yuv420p -crf 25 -maxrate 8M -bufsize 8M \
             -enc_time_base 1:1000 -bf 0 -f flv -flvflags no_duration_filesize pipe:1"
        );
        // 다른 어댑터의 출력은 장치를 고르는 모양으로, 단 2 는 15fps · 절반 크기 · 1.5M
        assert_eq!(
            args_line(X264, &WindowsCaptureSource { adapter_index: 1, output_index: 2, width: 2560, height: 1600 }, 2),
            "-hide_banner -loglevel warning -nostats -nostdin -init_hw_device d3d11va=dda:1 -filter_hw_device dda \
             -filter_complex ddagrab=output_idx=2:framerate=15:draw_mouse=1:dup_frames=0,hwdownload,format=bgra,scale=1280:800 \
             -c:v libx264 -preset veryfast -tune zerolatency -pix_fmt yuv420p -crf 25 -maxrate 1500k -bufsize 1500k \
             -enc_time_base 1:1000 -bf 0 -f flv -flvflags no_duration_filesize pipe:1"
        );
        let qsv = args_line(Qsv, &UHD_ON_ADAPTER_0, 2);
        assert!(qsv.contains("dup_frames=1 -vf scale_d3d11=1920:1080:format=nv12,hwmap=derive_device=qsv,format=qsv -c:v h264_qsv -low_delay_brc 1 -async_depth 1 "), "{qsv}");
        let amf = args_line(Amf, &UHD_ON_ADAPTER_0, 0);
        assert!(amf.contains("framerate=60:draw_mouse=1:dup_frames=1 -c:v h264_amf -usage ultralowlatency -latency 1 "), "{amf}");
    }

    #[test]
    fn no_candidate_breaks_the_rules_the_measurements_set() {
        let sources = [
            UHD_ON_ADAPTER_0,
            WindowsCaptureSource { adapter_index: 2, output_index: 1, width: 2560, height: 1600 },
            WindowsCaptureSource { adapter_index: 0, output_index: 4, width: 5120, height: 2880 },
        ];
        let mut checked = 0;
        for encoder in ALL_ENCODERS {
            for source in &sources {
                for rung in 0..=2 {
                    let args = windows_capture_child_args(encoder, source, rung, DEFAULT_BOX);
                    let line = args.join(" ");
                    let grab = args.iter().find(|arg| arg.starts_with("ddagrab=")).unwrap_or_else(|| panic!("no ddagrab in {line}"));
                    let downloads_frames = line.contains("hwdownload");
                    // 금지: `dup_frames=0` 과 GPU 인코더 직결(§6.2 — 4K 주 모니터에서 지연 p50 1.2초)
                    assert!(grab.contains(":dup_frames=1") || (grab.contains(":dup_frames=0") && downloads_frames), "{line}");
                    assert_eq!(downloads_frames, encoder == X264, "{line}");
                    assert!(grab.contains(":draw_mouse=1"), "{line}");
                    assert!(has_option(&args, "-f", "flv") && has_option(&args, "-bf", "0") && has_option(&args, "-enc_time_base", "1:1000"), "{line}");
                    assert_eq!(args.last().map(String::as_str), Some("pipe:1"), "{line}");
                    assert!(!line.contains("flush_packets"), "{line}");
                    assert!(has_option(&args, "-c:v", encoder.encoder_name()), "{line}");
                    assert_eq!(line.contains("-profile:v high"), encoder == Nvenc, "{line}");
                    // 프레임 안에 SPS · PPS 를 넣는(qsv) · 넣는지 모르는(amf) 인코더는 프레임에서 뗀다
                    assert_eq!(has_option(&args, "-bsf:v", "filter_units=remove_types=7-8"), matches!(encoder, Amf | Qsv), "{line}");
                    // 장치를 고르는 모양은 어댑터 0 이 아닐 때만
                    assert_eq!(line.contains("-filter_complex"), source.adapter_index != 0, "{line}");
                    assert_eq!(has_option(&args, "-init_hw_device", &format!("d3d11va=dda:{}", source.adapter_index)), source.adapter_index != 0, "{line}");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 36);
    }

    /// 인코더 꼬리 하나를 testsrc2 입력(화면이 아니다)에 물려 FLV 를 받는다. None = 이 PC 에서 그 인코더가 열리지 않는다.
    fn flv_from_test_pattern(ffmpeg: &std::path::Path, encoder: WindowsCaptureEncoder) -> Option<Vec<u8>> {
        let output = std::process::Command::new(ffmpeg)
            .args(CAPTURE_TOOL_QUIET_ARGS)
            .args(["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30", "-frames:v", "45"])
            .args(windows_capture_output_args(encoder, 0))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap_or_else(|error| panic!("{} did not start: {error}", ffmpeg.display()));
        if output.stdout.is_empty() {
            let reason = String::from_utf8_lossy(&output.stderr);
            println!("  {}: did not open on this machine ({})", encoder.encoder_name(), reason.lines().next().unwrap_or("no stderr"));
            return None;
        }
        Some(output.stdout)
    }

    /// 뷰어 net 이 스트림에 거는 두 검사(core 의 `avc.rs`)를 호스트의 인코더 꼬리마다 미리 돌린다 — 걸리는 인코더는 세션 첫 프레임에서
    /// 끊긴다. 이 PC 에서 열리는 것만 잴 수 있다: nvenc · qsv · x264 는 쟀고(2026-11-27), amf 는 **실기 필수 · 미실측**이다.
    #[test]
    fn every_encoder_that_opens_here_emits_an_avcc_and_frames_the_viewer_accepts() {
        let ffmpeg = std::env::var_os("GPV_REMOTE_TEST_FFMPEG").map_or_else(|| std::path::PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"), std::path::PathBuf::from);
        if !ffmpeg.is_file() {
            println!("SKIPPED every_encoder_that_opens_here_emits_an_avcc_and_frames_the_viewer_accepts: no ffmpeg at {} (set GPV_REMOTE_TEST_FFMPEG to its path)", ffmpeg.display());
            return;
        }
        let mut measured = Vec::new();
        for encoder in ALL_ENCODERS {
            let Some(flv) = flv_from_test_pattern(&ffmpeg, encoder) else { continue };
            let name = encoder.encoder_name();
            let mut parser = FlvVideoParser::new();
            parser.feed(&flv);
            let Some(FlvVideoItem::AvcConfig(avcc)) = parser.next_item().unwrap_or_else(|error| panic!("{name}: {error}")) else {
                panic!("{name}: the first video tag is not an avcC");
            };
            let shape = avc_stream_shape(&avcc).unwrap_or_else(|error| panic!("{name}: the avcC is refused: {error}"));
            assert_eq!((shape.picture.width, shape.picture.height), (1280, 720), "{name}");
            let mut frames = 0;
            while let Some(item) = parser.next_item().unwrap_or_else(|error| panic!("{name}: {error}")) {
                let FlvVideoItem::Frame { data, .. } = item else { panic!("{name}: a second avcC in one run") };
                check_avcc_frame_carries_no_parameter_sets(&data, shape.nal_length_bytes).unwrap_or_else(|error| panic!("{name}: frame {frames} is refused: {error}"));
                frames += 1;
            }
            assert_eq!(frames, 45, "{name}");
            measured.push(name);
        }
        println!("  encoders measured on this machine: {measured:?}");
        // x264 는 드라이버가 필요 없다 — 이것조차 안 열리면 위 루프는 아무것도 재지 않았다
        assert!(measured.contains(&"libx264"), "{measured:?}");
    }
}

#[cfg(all(test, target_os = "linux"))]
mod x11_tests {
    use super::*;
    use gpv_remote_core::pointer::DesktopPixelRect;

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
    const RIGHT_FHD: DesktopPixelRect = DesktopPixelRect { left: 1920, top: 0, width: 1920, height: 1080 };

    #[test]
    fn the_x11_argument_shape_is_kept_word_for_word() {
        assert_eq!(
            x11_capture_child_args(":0", RIGHT_FHD, 0, DEFAULT_BOX).join(" "),
            "-hide_banner -loglevel warning -nostats -nostdin -f x11grab -framerate 30 -video_size 1920x1080 -draw_mouse 1 -i :0+1920,0 \
             -c:v libx264 -preset veryfast -tune zerolatency -pix_fmt yuv420p -crf 25 -maxrate 8M -bufsize 8M \
             -enc_time_base 1:1000 -bf 0 -f flv -flvflags no_duration_filesize pipe:1"
        );
        // 단 2: 15fps · 절반 크기 · 1.5M. 화면 번호가 붙은 DISPLAY 도 그대로 넘긴다
        assert_eq!(
            x11_capture_child_args(":1.0", DesktopPixelRect { left: 0, top: 360, width: 2560, height: 1440 }, 2, DEFAULT_BOX).join(" "),
            "-hide_banner -loglevel warning -nostats -nostdin -f x11grab -framerate 15 -video_size 2560x1440 -draw_mouse 1 -i :1.0+0,360 -vf scale=1280:720 \
             -c:v libx264 -preset veryfast -tune zerolatency -pix_fmt yuv420p -crf 25 -maxrate 1500k -bufsize 1500k \
             -enc_time_base 1:1000 -bf 0 -f flv -flvflags no_duration_filesize pipe:1"
        );
    }

    #[test]
    fn no_x11_candidate_breaks_the_rules_the_viewer_sets() {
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
                    let args = x11_capture_child_args(":0", monitor, rung, viewer_box);
                    let line = args.join(" ");
                    // 잡는 것은 언제나 모니터 전체 — 줄이는 것은 그 뒤의 scale 이다
                    assert!(has_option(&args, "-video_size", &format!("{}x{}", monitor.width, monitor.height)), "{line}");
                    assert!(has_option(&args, "-i", &format!(":0+{},{}", monitor.left, monitor.top)), "{line}");
                    let (width, height) = capture_frame_size(monitor.width, monitor.height, rung, viewer_box);
                    // 4:2:0 은 짝수만 담는다 · 뷰어 상자를 넘지 않는다
                    assert!(width % 2 == 0 && height % 2 == 0 && width <= viewer_box.max_width && height <= viewer_box.max_height, "{line}");
                    assert_eq!(has_option(&args, "-vf", &format!("scale={width}:{height}")), (width, height) != (monitor.width, monitor.height), "{line}");
                    // core 의 avcC 검사가 받는 모양: 4:2:0 8비트 · B 프레임 없음 · ms 타임스탬프
                    assert!(has_option(&args, "-c:v", "libx264") && has_option(&args, "-pix_fmt", "yuv420p") && has_option(&args, "-tune", "zerolatency"), "{line}");
                    assert!(has_option(&args, "-bf", "0") && has_option(&args, "-enc_time_base", "1:1000") && has_option(&args, "-f", "flv"), "{line}");
                    assert_eq!(args.last().map(String::as_str), Some("pipe:1"), "{line}");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 24);
        assert_eq!(X11_CAPTURE_ENCODER_NAME, "libx264");
    }
}
