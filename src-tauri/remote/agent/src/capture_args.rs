//! 캡쳐 자식의 인자 조립(설계서 §6.1·§6.2·§6.7). 순수 함수만 둔다 — 스폰은 `capture_supervisor` 가, 디스플레이 열거는
//! `displays_windows` · `displays_x11` · `displays_macos` 가 한다.
//!
//! H.264 후보는 Windows 의 `--capture` 둘(하드웨어 MFT · Windows 에 든 소프트웨어 MFT), macOS 의 VideoToolbox 하나, 가짜 모드(Windows)의 시험 무늬
//! 하나다(도우미 자신의 `--capture` — `native_capture`). Linux(X11 · Wayland)에는 H.264 후보가 없다 — 화면 코덱(gsc) 후보뿐이다. 다른 후보는 그
//! OS · 장치에서 잰 뒤에 더한다 — 추측으로 미리 써 두지 않는다.

use crate::desktop_backend::ViewerCaptureBox;
use gpv_remote_core::wire::RemoteScreenProfile;

#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_CAPTURE_WIDTH: u32 = 1280;
#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_CAPTURE_HEIGHT: u32 = 720;
#[cfg(all(feature = "fake-agent", windows))]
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
#[cfg(all(feature = "fake-agent", windows))]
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
#[cfg(any(windows, target_os = "macos"))]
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

/// 자체 화면 코덱(gsc1) 후보: 품질 단과 상관없이 화면 크기 그대로(뷰어 상자보다 크면 그 안으로만 — 짝수로 내리지 않는다). 크기는 사용자가 고른
/// [화면] 단계만 줄인다(`capture_spec_with_screen_profile` — 글자 우선은 원래 크기), 그 밖은 화질 눈금으로만 맞춘다(설계서 §5.2 · 계약 §3).
/// H.264 후보 앞에 둔다 — 실패하면 감독 루프가 그 뒤로 내려간다(H.264 후보가 없는 호스트 — Linux — 에서는 이것 하나다).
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
        threads: None,
        columns: None,
        window_extra: 0,
        codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen,
    };
    crate::capture_supervisor::CaptureChildSpec {
        encoder_name: encoder.name(),
        args: args.to_child_args(),
        #[cfg(target_os = "linux")]
        source_fd: None,
    }
}

/// Wayland 후보: PipeWire 스트림을 gsc 로 잡는다. 실행마다 새 PipeWire 연결을 여는 것을 싣는다 — 없으면 자식이 `--source-fd` 없이 떠서
/// 곧바로 끝난다.
#[cfg(target_os = "linux")]
pub(crate) fn pipewire_screen_codec_capture_child_spec(
    node_id: u32,
    stream_width: u32,
    stream_height: u32,
    viewer_box: ViewerCaptureBox,
    source_fd: crate::capture_supervisor::CaptureSourceFdOpener,
) -> crate::capture_supervisor::CaptureChildSpec {
    crate::capture_supervisor::CaptureChildSpec {
        source_fd: Some(source_fd),
        ..screen_codec_capture_child_spec(crate::native_capture::NativeCaptureSource::PipeWire { node_id }, stream_width, stream_height, viewer_box)
    }
}

/// 화면을 잡지 않는 시험 무늬 → Windows 에 든 소프트웨어 MFT(가짜 모드). 띄우는 것은 다른 후보처럼 도우미 자신이다. 가짜 호스트는 그 OS 의
/// 실제 호스트를 본뜬다 — H.264 인코더가 없는 OS(Linux)와 macOS 의 가짜에는 H.264 후보가 없다(gsc 뿐).
/// 장면 벤치(`capture_corpus` — 환경 변수로 장면 파일을 줬을 때)는 H.264 의 소프트웨어 기준선을 재므로 Windows 의 소프트웨어 후보와 같은
/// 크기 · fps · 상한을 쓰고 품질 단을 따른다(`windows_capture_child_specs_for_source`). 시험 무늬(e2e 74)는 단이 없다.
#[cfg(all(feature = "fake-agent", windows))]
pub(crate) fn fake_capture_child_spec(viewer_box: ViewerCaptureBox, rung: u8) -> crate::capture_supervisor::CaptureChildSpec {
    fake_capture_child_spec_for(viewer_box, rung, std::env::var_os(crate::capture_corpus::FAKE_CORPUS_ENV).is_some())
}

#[cfg(all(feature = "fake-agent", windows))]
fn fake_capture_child_spec_for(viewer_box: ViewerCaptureBox, rung: u8, corpus_scene: bool) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let (display_width, display_height) = fake_capture_size();
    let encoder = NativeCaptureEncoder::MfSoftware;
    let (width, height, fps, max_kbps) = if corpus_scene {
        let rung_capture = quality_rung_capture(rung);
        let (width, height) = software_encoder_frame_size(display_width, display_height, rung, viewer_box);
        (width, height, rung_capture.software_fps, rung_capture.max_kbps)
    } else {
        let (width, height) = fit_inside_viewer_box(u64::from(display_width), u64::from(display_height), viewer_box);
        (width, height, FAKE_CAPTURE_FPS, FAKE_CAPTURE_MAX_KBPS)
    };
    let args = NativeCaptureArgs { source: NativeCaptureSource::TestPattern, encoder, width, height, fps, max_kbps, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
    crate::capture_supervisor::CaptureChildSpec { encoder_name: WINDOWS_SOFTWARE_MF_ENCODER_NAME, args: args.to_child_args() }
}

/// 가짜 모드의 gsc 후보 — 시험 무늬를 gsc 로.
#[cfg(feature = "fake-agent")]
pub(crate) fn fake_screen_codec_capture_child_spec(viewer_box: ViewerCaptureBox) -> crate::capture_supervisor::CaptureChildSpec {
    let (width, height) = fake_capture_size();
    screen_codec_capture_child_spec(crate::native_capture::NativeCaptureSource::TestPattern, width, height, viewer_box)
}

/// 가짜 모드의 후보 — 뷰어가 gsc1 을 풀 수 있으면 gsc 가 앞, 그 뒤 H.264 하나(Windows 만 — 주 화면 · 보조 화면이 같다).
#[cfg(feature = "fake-agent")]
#[cfg_attr(not(windows), allow(unused_variables))]
pub(crate) fn fake_capture_child_specs(viewer_box: ViewerCaptureBox, rung: u8, screen_codec: bool) -> Vec<crate::capture_supervisor::CaptureChildSpec> {
    let screen_codec = screen_codec.then(|| fake_screen_codec_capture_child_spec(viewer_box));
    #[cfg(windows)]
    let h264 = Some(fake_capture_child_spec(viewer_box, rung));
    #[cfg(not(windows))]
    let h264 = None;
    screen_codec.into_iter().chain(h264).collect()
}

/// 품질 사다리의 단 하나가 캡쳐 인자에 싣는 것(§6.7 의 표 — 값은 아직 [가정]이다). H.264 후보가 있는 OS 에만 있다.
#[cfg(any(windows, target_os = "macos"))]
struct QualityRungCapture {
    /// 원본 크기에 곱하는 분수(분자, 분모).
    scale: (u32, u32),
    /// 줄여도 짧은 변은 이 아래로 내리지 않는다(원본이 더 작으면 원본 그대로). 글자는 줄이면 못 읽는다 — 단을 내리면 fps ·
    /// 비트레이트를 먼저 내리고 해상도는 바닥까지만(2026-12-08 실사용: 1080p 호스트가 720p · 540p 로 내려가 흐렸다).
    min_short_side: u32,
    // macOS 의 VideoToolbox 는 소프트웨어 값을 쓴다(실기에서 재기 전이다).
    #[cfg_attr(not(windows), allow(dead_code))]
    hardware_fps: u32,
    /// CPU 인코딩은 4K 60fps 를 못 따라간다 — 프레임을 흘리느니 30 으로 고르게 낸다(`commands/record.rs` 와 같은 규칙).
    software_fps: u32,
    /// `--capture` 후보의 상한(`--max-kbps`).
    max_kbps: u32,
}

#[cfg(any(windows, target_os = "macos"))]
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
    capture_spec_with_args(spec, &args)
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
    capture_spec_with_args(spec, &args)
}

/// [화면] 단계 하나가 gsc 실행에 거는 것(DOCS/remote-screen-codec-design.md §7). 화질 눈금 범위 · 색 표본은 단계와 상관없이 지금 값이다 —
/// 단계마다 달리하게 되면 이 구조체에 칸을 더한다(눈금 범위는 `ScreenRateControl::new` 가).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScreenProfileCapture {
    /// 화소 수 상한 — 넘으면 종횡비대로 줄인다. None = 원래 크기.
    pixels_max: Option<u64>,
    /// 장 수 상한(`--fps` — 당김 루프의 고정 간격). None = 후보의 값 그대로.
    fps: Option<u32>,
    /// 기둥 수 하한 — 글자 우선 · 큰 블록 프로필 밖에서는 2 이상이다(뷰어가 기둥마다 Worker 하나로 나눠 풀어 720p 60장 · 1080p 30장의 디코드가 장 간격 안에 든다).
    columns_min: usize,
    /// 뷰어가 왕복으로 정한 요청 창 위로 캡쳐 자식이 더 내는 장 수(`--window-extra`) — 뷰어는 모른다(자식 혼자 더하고 빼서 단계가 뷰어와
    /// 어긋나도 화질 제어가 왕복을 바로 읽는다). 주 화면 실행에만 싣는다(`capture_spec_with_screen_window_extra`).
    window_extra: u32,
}

/// 단계 → 캡쳐 인자. 화소 예산은 짧은 변이 아니라 화소 수다 — 인코드 · 디코드 시간이 화소 수를 따라 울트라와이드 · 16:10 · 세로 화면도 같은 장 수가 나온다.
fn screen_profile_capture(profile: RemoteScreenProfile) -> ScreenProfileCapture {
    const PIXELS_1080P: u64 = 1920 * 1080;
    const PIXELS_720P: u64 = 1280 * 720;
    // 느린 회선: 2Mbps(RTT 40ms)에서 1080p 전체 화면 동영상을 720p 로 보내면 화질 눈금이 가장 거친 값(44)에 붙어 초당 6~8장 · 지연 p50 0.3초대였다.
    // 432p 에서 처음 눈금이 떨어지고 17~18장 · 0.08초다 — 화질(1080p 로 키워 본 PSNR)은 H.264 의 2Mbps 단(720p · 15장)과 같은 수준(2026-12-20 측정).
    const PIXELS_432P: u64 = 768 * 432;
    // 동영상 두 단계는 기둥 넷 · 요청 창 +1 — 기둥 둘 · 선명 창 +0 대비 1080p 동영상 선명이 8코어 빠른 회선 22.9 → 24.5장 · 20Mbps 11.4 → 17.7장 ·
    // 4코어 20Mbps 9.3 → 13.2장, 부드럽게가 4코어 25.8 → 28.2장 · E 코어 4 15.2 → 17.2장, 지연 p95 가 나빠진 칸은 없다(2026-12-21 측정,
    // 호스트는 SMT 식 스레드 10 · 5 로 흉내 냈다). SMT 없는 호스트(7 · 3스레드)도 기둥들이 풀 하나를 나눠 쓴 뒤로 1080p 기둥 넷이 기둥 둘보다
    // 느리지 않아(인코더 단독 7스레드 −3% · 3스레드 같음 — 2026-12-21 측정, 설계서 §10.11) 가르지 않는다. 앱에서 기둥 둘과 견준 칸은 한 번씩뿐이라 근거로 쓰지 않았다.
    // 선명 창 +1 을 기둥 둘에 걸면 뷰어 디코드가 막는 빠른 회선에서 지연 p95 가 +31% 였다 — 기둥 넷이 디코드를 풀어 그 지연이 없어진다.
    // 크기는 같은 눈금에서 1080p 동영상 +1.4 ~ 3.5% 지만 슬라이드 · 지도 같은 화면은 +11 ~ 73% 다. 느린 회선의 기둥은 이번에 재지 않았고,
    // 창 +1 은 2Mbps 에서 장 수 +3% 뿐이라(2026-12-20 측정) 0 이다.
    const VIDEO_COLUMNS_MIN: usize = 4;
    const VIDEO_WINDOW_EXTRA: u32 = 1;
    let shape = match profile {
        RemoteScreenProfile::TextFirst | RemoteScreenProfile::Unknown => ScreenProfileCapture { pixels_max: None, fps: None, columns_min: 1, window_extra: 0 },
        RemoteScreenProfile::VideoSharp => ScreenProfileCapture { pixels_max: Some(PIXELS_1080P), fps: Some(30), columns_min: VIDEO_COLUMNS_MIN, window_extra: VIDEO_WINDOW_EXTRA },
        RemoteScreenProfile::VideoSmooth => ScreenProfileCapture { pixels_max: Some(PIXELS_720P), fps: Some(60), columns_min: VIDEO_COLUMNS_MIN, window_extra: VIDEO_WINDOW_EXTRA },
        RemoteScreenProfile::SlowLink => ScreenProfileCapture { pixels_max: Some(PIXELS_432P), fps: Some(20), columns_min: 2, window_extra: 0 },
    };
    // 측정용 — 가짜 도우미 빌드에만 있다(느린 회선의 크기 · 기둥 · 창을 바꿔 재려고)
    #[cfg(feature = "fake-agent")]
    let shape = crate::capture_corpus::fake_slow_link_shape()
        .filter(|_| profile == RemoteScreenProfile::SlowLink)
        .map_or(shape, |(pixels, columns_min, window_extra)| ScreenProfileCapture { pixels_max: Some(pixels), columns_min, window_extra, ..shape });
    shape
}

/// 화소 수가 예산을 넘을 때만 종횡비대로 줄인다 — 키우지 않고, 결과 화소 ≤ 예산. 줄일 때는 두 변을 짝수로 내린다: 줄이는 길(D3D11 비디오
/// 프로세서)은 지금까지 짝수 출력으로만 지나갔다(H.264 후보). 줄이지 않는 크기는 홀수여도 그대로다(gsc 는 화소마다 담는다).
fn screen_profile_frame_size(width: u32, height: u32, pixels_max: Option<u64>) -> (u32, u32) {
    let (w, h) = (u64::from(width), u64::from(height));
    let Some(max) = pixels_max.filter(|&max| w * h > max) else { return (width, height) };
    let new_w = (max * w / h).isqrt().clamp(1, w);
    // 내림이라 new_w · new_h ≤ max 다
    let new_h = (new_w * h / w).max(1);
    let even = |side: u64| (side & !1).max(1) as u32;
    (even(new_w), even(new_h))
}

/// gsc 후보에 [화면] 단계(크기 · 장 수 · 기둥 수)와 부호화 스레드 몫(`--threads`)을 싣는다. 캡쳐 자식은 같은 세션의 다른 화면을 모른다(SYSTEM
/// 중계 자식이면 다른 프로세스 트리다) — `screens` = 이 세션에서 동시에 도는 화면 수. 기둥 수는 자식과 같은 판정(`screen_codec_columns`)에
/// 단계의 하한을 건 것이고, 크기로 고른 수와 같으면 `--columns` 를 싣지 않는다 — 글자 우선의 인자는 `--threads` 하나만 더해져 비트열이
/// 이 단계 전과 같다(스레드 수는 비트열을 바꾸지 않는다). 크기는 이미 있는 축소 길(원본이 `--size` 로 줄인다)을 쓴다. H.264 후보 · 읽히지
/// 않는 인자(테스트 대역)는 그대로 둔다.
pub(crate) fn capture_spec_with_screen_profile(
    spec: crate::capture_supervisor::CaptureChildSpec,
    profile: RemoteScreenProfile,
    cpus: crate::host_cpus::HostCpus,
    screens: usize,
) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{parse_native_capture_args, NativeCaptureEncoder, NATIVE_CAPTURE_ARG};
    if spec.args.first().map(String::as_str) != Some(NATIVE_CAPTURE_ARG) {
        return spec;
    }
    let Ok(mut args) = parse_native_capture_args(&spec.args[1..]) else { return spec };
    if args.encoder != NativeCaptureEncoder::ScreenCodec {
        return spec;
    }
    let shape = screen_profile_capture(profile);
    (args.width, args.height) = screen_profile_frame_size(args.width, args.height, shape.pixels_max);
    if let Some(fps) = shape.fps {
        args.fps = fps;
    }
    let sized = gpv_screen_codec::screen_codec_columns(args.width, args.height);
    // 큰 블록 프로필은 늘 기둥 하나다. 그래도 매크로블록 줄이 겹쳐 돌아 스레드를 여럿 쓰므로 스레드 몫은 기둥 여럿인 실행과 같다
    let large_block = args.codec_profile == gpv_screen_codec::ScreenCodecProfile::LargeBlock;
    let columns = if large_block { 1 } else { sized.max(shape.columns_min) };
    args.columns = (columns != sized).then_some(columns);
    args.threads = Some(crate::screen_codec_capture::screen_codec_threads(cpus, if large_block { 2 } else { columns }, screens));
    capture_spec_with_args(spec, &args)
}

/// 주 화면 gsc 후보에 [화면] 단계의 요청 창 보정(`--window-extra`)을 싣는다. 보조 화면 창은 왕복을 모른다(늘 창 2) — 그 실행에는 싣지 않는다
/// (보조 화면 경로는 이것을 부르지 않는다). H.264 후보 · 읽히지 않는 인자 · 보정 0 은 그대로 둔다.
pub(crate) fn capture_spec_with_screen_window_extra(spec: crate::capture_supervisor::CaptureChildSpec, profile: RemoteScreenProfile) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{parse_native_capture_args, NativeCaptureEncoder, NATIVE_CAPTURE_ARG};
    let window_extra = screen_profile_capture(profile).window_extra;
    if window_extra == 0 || spec.args.first().map(String::as_str) != Some(NATIVE_CAPTURE_ARG) {
        return spec;
    }
    let Ok(mut args) = parse_native_capture_args(&spec.args[1..]) else { return spec };
    if args.encoder != NativeCaptureEncoder::ScreenCodec {
        return spec;
    }
    args.window_extra = window_extra;
    capture_spec_with_args(spec, &args)
}

/// 동영상 프로필(gsc2)로 보내는 [화면] 단계 — 얼린 단계 집합은 이 표 하나다. 바꾸면 `screen_codec_profile_for_step` 의 여덟 경우 시험과
/// 설계서 §7 의 표를 같이 고친다. 2026-12-23 밤 앱 측정(PC 부하 60% 아래, 설계서 §4.7): 부드럽게 · 느린 회선은 잰 모든 칸에서 장 수가 내리거나
/// 지연이 나빠지지 않았다. 선명은 내린 칸은 없지만 주 칸(8코어 · 빠른 회선 · 1080p 동영상)의 장 수가 1.01배라 재기 전에 정한 조건(1.03배)에
/// 못 미쳐 넣지 않았다.
const SCREEN_CODEC_VIDEO_STEPS: &[RemoteScreenProfile] = &[RemoteScreenProfile::VideoSmooth, RemoteScreenProfile::SlowLink];

/// 큰 블록 프로필(gsc3)로 보내는 [화면] 단계 — `SCREEN_CODEC_VIDEO_STEPS` 와 같은 규칙이고, 뷰어가 gsc3 을 알렸으면 이 표가 먼저다.
/// 지금은 비어 있다: 화질 눈금 범위가 모든 단계에 같은 동안(가장 거친 값 44)에는 그림을 키우면 장 수가 모자라고, 432p 그대로면 이득이 눈에 안 보인다
/// (설계서 §4.8). 느린 회선을 여기에 넣는 것은 그 범위와 함께 정한다(§12).
const SCREEN_CODEC_LARGE_BLOCK_STEPS: &[RemoteScreenProfile] = &[];

/// 주 화면 gsc 실행의 스트림 프로필 — 사용자가 고른 [화면] 단계와 뷰어가 gsc2 · gsc3 을 알렸는가(`CaptureStart.screen_codec_video` · `screen_codec_large_block`)의
/// 함수 하나다. 망 상태 · 처리 시간 · 화면 내용 · 해상도로 고르지 않는다(단계가 바뀌지 않으면 프로필도 그대로다). gsc2 를 모르는 뷰어(v0.29.0 까지)에게는 늘
/// gsc1 이고, gsc3 을 모르는 뷰어(v0.30.0)에게는 gsc2 까지다.
pub(crate) fn screen_codec_profile_for_step(profile: RemoteScreenProfile, viewer_accepts_video: bool, viewer_accepts_large_block: bool) -> gpv_screen_codec::ScreenCodecProfile {
    if viewer_accepts_large_block && SCREEN_CODEC_LARGE_BLOCK_STEPS.contains(&profile) {
        gpv_screen_codec::ScreenCodecProfile::LargeBlock
    } else if viewer_accepts_video && SCREEN_CODEC_VIDEO_STEPS.contains(&profile) {
        gpv_screen_codec::ScreenCodecProfile::Video
    } else {
        gpv_screen_codec::ScreenCodecProfile::Screen
    }
}

/// gsc 후보에 스트림 프로필(`--codec-profile`)을 싣는다. 화면 프로필이면 후보를 건드리지 않는다 — 글자 우선 · 선명의 인자는 이 길 전과 같다.
/// H.264 후보 · 읽히지 않는 인자도 그대로 둔다.
pub(crate) fn capture_spec_with_codec_profile(spec: crate::capture_supervisor::CaptureChildSpec, codec_profile: gpv_screen_codec::ScreenCodecProfile) -> crate::capture_supervisor::CaptureChildSpec {
    use crate::native_capture::{parse_native_capture_args, NativeCaptureEncoder, NATIVE_CAPTURE_ARG};
    if codec_profile == gpv_screen_codec::ScreenCodecProfile::Screen || spec.args.first().map(String::as_str) != Some(NATIVE_CAPTURE_ARG) {
        return spec;
    }
    let Ok(mut args) = parse_native_capture_args(&spec.args[1..]) else { return spec };
    if args.encoder != NativeCaptureEncoder::ScreenCodec {
        return spec;
    }
    args.codec_profile = codec_profile;
    capture_spec_with_args(spec, &args)
}

/// 감싸는 함수들이 고친 인자로 후보를 다시 만든다. 물려줄 원본 연결(Wayland)은 그대로 넘긴다 — 잃으면 자식이 `--source-fd` 없이 떠서 곧바로 끝난다.
fn capture_spec_with_args(spec: crate::capture_supervisor::CaptureChildSpec, args: &crate::native_capture::NativeCaptureArgs) -> crate::capture_supervisor::CaptureChildSpec {
    crate::capture_supervisor::CaptureChildSpec {
        encoder_name: spec.encoder_name,
        args: args.to_child_args(),
        #[cfg(target_os = "linux")]
        source_fd: spec.source_fd,
    }
}

/// 그 단에서 내보낼 그림 크기: 단의 분수를 곱한 뒤(짧은 변은 단의 바닥까지만) 뷰어 상자 안으로(`fit_inside_viewer_box`).
#[cfg(any(windows, target_os = "macos"))]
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

/// 소프트웨어 인코더가 30fps 를 지키는 크기의 상자(긴 변 × 짧은 변) — 그때 잰 소프트웨어 인코더로 4K 전체 스크롤은 한 장 46ms,
/// 2560×1440 은 21ms 였다(DOCS/remote-native-capture-design.md §8 D4). 인코딩 시간은 화소 수를 따르므로 세로 그림에는 돌려서 댄다.
#[cfg(any(windows, target_os = "macos"))]
const SOFTWARE_ENCODER_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 2560, max_height: 1440 };

/// 소프트웨어 인코더 후보가 그 단에서 내보낼 크기: `capture_frame_size` 를 종횡비대로 `SOFTWARE_ENCODER_BOX` 안으로 한 번 더(짝수) —
/// 긴 변 ≤ 2560 · 짧은 변 ≤ 1440. 가로 상자를 그대로 대면 세로로 세운 4K 가 808×1440 까지 줄었다.
#[cfg(any(windows, target_os = "macos"))]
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

/// 하드웨어 후보의 이름(`HostNotice { encoderFallback }.detail` 과 로그). `--encoder` 값(`mf-hw`)이 아니라 인코더의 이름이다.
#[cfg(windows)]
const WINDOWS_HARDWARE_ENCODER_NAME: &str = "h264_mf";
/// Windows 에 든 Microsoft 소프트웨어 H.264 MFT 후보의 이름(`--encoder mf-sw`).
#[cfg(windows)]
const WINDOWS_SOFTWARE_MF_ENCODER_NAME: &str = "h264_mf_sw";

/// Windows 의 후보를 시도 순서대로(DOCS/remote-native-capture-design.md §3.1): 캡쳐 어댑터의 하드웨어 H.264 MFT → Windows 에 든 소프트웨어
/// H.264 MFT. 둘 다 도우미 자신의 `--capture` 다. 어댑터 제조사로 거르지 않는다 — MFT 열거가 캡쳐 어댑터의 LUID 로 거르고, 없으면 자식이
/// 곧바로 끝나(`CAPTURE_EXIT_ENCODER_OPEN_FAILED`) 감독 루프가 다음 후보로 간다. 소프트웨어 MFT 는 받을 것이 없어 권한 있는 프로세스
/// (로그온 화면 · 권한 입력 중계)에서도 쓰인다.
#[cfg(windows)]
pub(crate) fn windows_capture_child_specs_for_source(source: &WindowsCaptureSource, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<crate::capture_supervisor::CaptureChildSpec> {
    use crate::capture_supervisor::CaptureChildSpec;
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let rung_capture = quality_rung_capture(rung);
    let dxgi = NativeCaptureSource::Dxgi { adapter_index: source.adapter_index, output_index: source.output_index };
    let (width, height) = capture_frame_size(source.width, source.height, rung, viewer_box);
    let hardware = NativeCaptureArgs { source: dxgi, encoder: NativeCaptureEncoder::MfHardware, width, height, fps: rung_capture.hardware_fps, max_kbps: rung_capture.max_kbps, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
    let (width, height) = software_encoder_frame_size(source.width, source.height, rung, viewer_box);
    let software_mf = NativeCaptureArgs { encoder: NativeCaptureEncoder::MfSoftware, width, height, fps: rung_capture.software_fps, ..hardware };
    vec![
        CaptureChildSpec { encoder_name: WINDOWS_HARDWARE_ENCODER_NAME, args: hardware.to_child_args() },
        CaptureChildSpec { encoder_name: WINDOWS_SOFTWARE_MF_ENCODER_NAME, args: software_mf.to_child_args() },
    ]
}

/// X11 모니터 하나의 gsc 후보 — 주 화면과 보조 화면이 같이 쓴다.
#[cfg(target_os = "linux")]
pub(crate) fn x11_screen_codec_capture_child_spec(monitor: gpv_remote_core::pointer::DesktopPixelRect, viewer_box: ViewerCaptureBox) -> crate::capture_supervisor::CaptureChildSpec {
    let source = crate::native_capture::NativeCaptureSource::X11 { left: monitor.left.max(0) as u32, top: monitor.top.max(0) as u32, width: monitor.width, height: monitor.height };
    screen_codec_capture_child_spec(source, monitor.width, monitor.height, viewer_box)
}

/// macOS 의 VideoToolbox 후보 이름(`--encoder vt`).
#[cfg(target_os = "macos")]
const MACOS_VIDEOTOOLBOX_ENCODER_NAME: &str = "h264_videotoolbox";

/// macOS 디스플레이 하나를 도우미 자신의 `--capture` 로 잡는 H.264 후보: VideoToolbox 하나(capture_macos.rs).
/// VideoToolbox 는 OS 에 들어 있어 받을 것이 없고 권한 있는 프로세스에서도 쓴다. 크기는 픽셀이다(Retina 는 포인트의 두 배) —
/// 소프트웨어 상자(2560×1440) 안으로 줄이고 소프트웨어 fps 다: VideoToolbox 를 실기에서 재기 전이라 소프트웨어 인코더의 값으로 둔다.
#[cfg(target_os = "macos")]
pub(crate) fn macos_capture_child_specs(display_id: u32, pixel_width: u32, pixel_height: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<crate::capture_supervisor::CaptureChildSpec> {
    use crate::capture_supervisor::CaptureChildSpec;
    use crate::native_capture::{NativeCaptureArgs, NativeCaptureEncoder, NativeCaptureSource};
    let rung_capture = quality_rung_capture(rung);
    let (width, height) = software_encoder_frame_size(pixel_width, pixel_height, rung, viewer_box);
    let source = NativeCaptureSource::MacDisplay { display_id };
    let videotoolbox = NativeCaptureArgs { source, encoder: NativeCaptureEncoder::VideoToolbox, width, height, fps: rung_capture.software_fps, max_kbps: rung_capture.max_kbps, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: gpv_screen_codec::ScreenCodecProfile::Screen };
    vec![CaptureChildSpec { encoder_name: MACOS_VIDEOTOOLBOX_ENCODER_NAME, args: videotoolbox.to_child_args() }]
}

#[cfg(test)]
mod screen_profile_tests {
    use super::*;
    use crate::host_cpus::HostCpus;
    use crate::native_capture::{parse_native_capture_args, NativeCaptureSource};

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
    /// 8C/16T — 기둥 하나 8 · 여럿 10 스레드.
    const DESKTOP: HostCpus = HostCpus { logical: 16, physical: 8 };

    fn spec(args: &str) -> crate::capture_supervisor::CaptureChildSpec {
        crate::capture_supervisor::CaptureChildSpec {
            encoder_name: "stand-in",
            args: args.split(' ').map(str::to_string).collect(),
            #[cfg(target_os = "linux")]
            source_fd: None,
        }
    }

    fn gsc_line(width: u32, height: u32, profile: RemoteScreenProfile, cpus: HostCpus, screens: usize) -> String {
        let spec = screen_codec_capture_child_spec(NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 1 }, width, height, DEFAULT_BOX);
        capture_spec_with_screen_profile(spec, profile, cpus, screens).args.join(" ")
    }

    /// 화소 예산: 예산을 넘을 때만 종횡비대로 줄이고(짝수) 키우지 않는다. 결과 화소 ≤ 예산, 화면 모양에서 종횡비 차 < 0.5%(그림이 그만큼
    /// 늘어날 뿐 포인터는 어긋나지 않는다 — 원본 전체를 스트림 전체로 줄이므로 그린 사각형 안의 비율이 곧 원격 화면 안의 비율이다).
    #[test]
    fn screen_profile_frame_size_keeps_the_pixel_budget() {
        const SHARP: Option<u64> = Some(1920 * 1080);
        const SMOOTH: Option<u64> = Some(1280 * 720);
        const SLOW: Option<u64> = Some(768 * 432);
        let table = [
            ((3840, 2160), (1920, 1080), (1280, 720)),
            ((2560, 1440), (1920, 1080), (1280, 720)),
            ((1920, 1080), (1920, 1080), (1280, 720)),
            ((2560, 1600), (1820, 1138), (1214, 758)),
            ((3024, 1964), (1786, 1158), (1190, 772)),
            ((3440, 1440), (2224, 930), (1482, 620)),
            ((5120, 1440), (2714, 762), (1810, 508)),
            ((1080, 1920), (1080, 1920), (720, 1280)),
            ((2160, 3840), (1080, 1920), (720, 1280)),
            ((1366, 768), (1366, 768), (1280, 718)),
            // 줄이지 않는 크기는 홀수 그대로
            ((1366, 767), (1366, 767), (1280, 718)),
            ((1280, 720), (1280, 720), (1280, 720)),
            ((800, 601), (800, 601), (800, 601)),
        ];
        for ((width, height), sharp, smooth) in table {
            assert_eq!(screen_profile_frame_size(width, height, SHARP), sharp, "{width}x{height} sharp");
            assert_eq!(screen_profile_frame_size(width, height, SMOOTH), smooth, "{width}x{height} smooth");
            assert_eq!(screen_profile_frame_size(width, height, None), (width, height));
        }
        for width in (16..=8192).step_by(97) {
            for height in (16..=8192).step_by(89) {
                for budget in [SHARP, SMOOTH, SLOW] {
                    let (w, h) = screen_profile_frame_size(width, height, budget);
                    let max = budget.unwrap();
                    assert!(w <= width && h <= height, "{width}x{height} grew to {w}x{h}");
                    assert!(u64::from(w) * u64::from(h) <= max.max(u64::from(width) * u64::from(height)), "{width}x{height} → {w}x{h}");
                    if u64::from(width) * u64::from(height) > max {
                        assert!(u64::from(w) * u64::from(h) <= max && w % 2 == 0 && h % 2 == 0, "{width}x{height} → {w}x{h}");
                        // 한 변이 좁은 띠는 짝수 내림 한 칸이 비율을 흔든다 — 화면 모양에서만 잰다
                        if w >= 400 && h >= 400 {
                            let drift = (f64::from(w) / f64::from(h)) / (f64::from(width) / f64::from(height));
                            assert!((drift - 1.0).abs() < 0.005, "{width}x{height} → {w}x{h}: aspect drift {drift}");
                        }
                    }
                }
            }
        }
    }

    /// 단계마다 실제 캡쳐 인자(8C/16T 혼자) — 크기 · 장 수 · 기둥 · 스레드. 글자 우선은 지금 인자 + `--threads` 뿐이다(크기 · fps 그대로,
    /// `--columns` 없음 — 기둥은 크기로 고른 수라 비트열이 이 단계 전과 같다).
    #[test]
    fn each_screen_profile_sets_size_fps_columns_and_threads_of_the_screen_codec_run() {
        use RemoteScreenProfile::{SlowLink, TextFirst, VideoSharp, VideoSmooth};
        let head = "--capture --source dxgi:0:1 --encoder gsc --size";
        let table = [
            ((1920, 1080), TextFirst, "1920x1080 --fps 60 --max-kbps 8000 --threads 8"),
            ((2560, 1440), TextFirst, "2560x1440 --fps 60 --max-kbps 8000 --threads 10"),
            ((3840, 2160), TextFirst, "3840x2160 --fps 60 --max-kbps 8000 --threads 10"),
            ((3440, 1440), TextFirst, "3440x1440 --fps 60 --max-kbps 8000 --threads 10"),
            ((1080, 1920), TextFirst, "1080x1920 --fps 60 --max-kbps 8000 --threads 8"),
            ((1920, 1080), VideoSharp, "1920x1080 --fps 30 --max-kbps 8000 --threads 10 --columns 4"),
            ((2560, 1440), VideoSharp, "1920x1080 --fps 30 --max-kbps 8000 --threads 10 --columns 4"),
            ((3840, 2160), VideoSharp, "1920x1080 --fps 30 --max-kbps 8000 --threads 10 --columns 4"),
            ((3440, 1440), VideoSharp, "2224x930 --fps 30 --max-kbps 8000 --threads 10 --columns 4"),
            ((1080, 1920), VideoSharp, "1080x1920 --fps 30 --max-kbps 8000 --threads 10 --columns 4"),
            ((1920, 1080), VideoSmooth, "1280x720 --fps 60 --max-kbps 8000 --threads 10 --columns 4"),
            ((2560, 1440), VideoSmooth, "1280x720 --fps 60 --max-kbps 8000 --threads 10 --columns 4"),
            ((3840, 2160), VideoSmooth, "1280x720 --fps 60 --max-kbps 8000 --threads 10 --columns 4"),
            ((3440, 1440), VideoSmooth, "1482x620 --fps 60 --max-kbps 8000 --threads 10 --columns 4"),
            ((1080, 1920), VideoSmooth, "720x1280 --fps 60 --max-kbps 8000 --threads 10 --columns 4"),
            ((1920, 1080), SlowLink, "768x432 --fps 20 --max-kbps 8000 --threads 10 --columns 2"),
            ((2560, 1440), SlowLink, "768x432 --fps 20 --max-kbps 8000 --threads 10 --columns 2"),
            ((3840, 2160), SlowLink, "768x432 --fps 20 --max-kbps 8000 --threads 10 --columns 2"),
            ((3440, 1440), SlowLink, "890x372 --fps 20 --max-kbps 8000 --threads 10 --columns 2"),
            ((1080, 1920), SlowLink, "432x768 --fps 20 --max-kbps 8000 --threads 10 --columns 2"),
        ];
        for ((width, height), profile, rest) in table {
            let line = gsc_line(width, height, profile, DESKTOP, 1);
            assert_eq!(line, format!("{head} {rest}"), "{width}x{height} {profile:?}");
            // SYSTEM 캡쳐 중계가 받는 정규형이다
            let args: Vec<String> = line.split(' ').map(str::to_string).collect();
            assert_eq!(parse_native_capture_args(&args[1..]).unwrap().to_child_args(), args);
        }
        // 모르는 단계는 글자 우선이다
        assert_eq!(gsc_line(3840, 2160, RemoteScreenProfile::Unknown, DESKTOP, 1), gsc_line(3840, 2160, TextFirst, DESKTOP, 1));
        // 보조 화면이 함께 돌면 몫을 나눈다(기둥 여럿 식 10 → 5)
        assert!(gsc_line(1920, 1080, VideoSmooth, DESKTOP, 2).ends_with("--threads 5 --columns 4"));
    }

    /// 단계는 gsc 후보에만 걸린다 — H.264 후보 · 읽히지 않는 인자는 바이트까지 그대로. 커서 인자는 끝에 남는다.
    #[test]
    fn the_screen_profile_shapes_only_the_screen_codec_candidate() {
        let gsc = capture_spec_with_video_cursor(screen_codec_capture_child_spec(NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 1 }, 3840, 2160, DEFAULT_BOX), false);
        assert_eq!(
            capture_spec_with_screen_profile(gsc, RemoteScreenProfile::VideoSmooth, DESKTOP, 1).args.join(" "),
            "--capture --source dxgi:0:1 --encoder gsc --size 1280x720 --fps 60 --max-kbps 8000 --threads 10 --columns 4 --no-cursor"
        );
        for args in [
            "--capture --source dxgi:0:0 --encoder mf-hw --size 3840x2160 --fps 60 --max-kbps 8000",
            "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 8000 --no-cursor",
            "--capture --source macos:1 --encoder vt --size 2218x1440 --fps 30 --max-kbps 8000",
            "--sleep 5",
        ] {
            for profile in [RemoteScreenProfile::VideoSharp, RemoteScreenProfile::VideoSmooth, RemoteScreenProfile::SlowLink] {
                assert_eq!(capture_spec_with_screen_profile(spec(args), profile, DESKTOP, 1).args.join(" "), args);
            }
        }
    }

    /// 요청 창 보정은 동영상 두 단계의 gsc 후보에만 붙는다 — 다른 단계 · H.264 후보 · 읽히지 않는 인자는 바이트까지 그대로.
    /// 붙은 인자는 SYSTEM 캡쳐 중계가 받는 정규형이다.
    #[test]
    fn the_request_window_extra_goes_only_on_the_video_screen_codec_candidates() {
        use RemoteScreenProfile::{SlowLink, TextFirst, Unknown, VideoSharp, VideoSmooth};
        let gsc = |profile| capture_spec_with_screen_profile(capture_spec_with_video_cursor(screen_codec_capture_child_spec(NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 0 }, 1920, 1080, DEFAULT_BOX), false), profile, DESKTOP, 1);
        for (profile, line) in [
            (VideoSharp, "--capture --source dxgi:0:0 --encoder gsc --size 1920x1080 --fps 30 --max-kbps 8000 --threads 10 --columns 4 --window-extra 1 --no-cursor"),
            (VideoSmooth, "--capture --source dxgi:0:0 --encoder gsc --size 1280x720 --fps 60 --max-kbps 8000 --threads 10 --columns 4 --window-extra 1 --no-cursor"),
        ] {
            let args = capture_spec_with_screen_window_extra(gsc(profile), profile).args;
            assert_eq!(args.join(" "), line, "{profile:?}");
            assert_eq!(parse_native_capture_args(&args[1..]).unwrap().to_child_args(), args, "{profile:?}");
        }
        for profile in [TextFirst, SlowLink, Unknown] {
            assert_eq!(capture_spec_with_screen_window_extra(gsc(profile), profile).args, gsc(profile).args, "{profile:?}");
        }
        for args in ["--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 4000", "--sleep 5"] {
            assert_eq!(capture_spec_with_screen_window_extra(spec(args), VideoSmooth).args.join(" "), args);
        }
    }

    /// 얼린 계약: 단계 × 뷰어가 알린 이름(gsc1 만 · gsc2 까지 · gsc3 까지). 단계 표 둘을 바꾸면 이 표가 빨개진다 — 표와 설계서 §7 을 같이 고친다.
    #[test]
    fn the_stream_profile_is_a_function_of_the_screen_step_and_the_viewers_announcement() {
        use gpv_screen_codec::ScreenCodecProfile::{Screen, Video};
        use RemoteScreenProfile::{SlowLink, TextFirst, Unknown, VideoSharp, VideoSmooth};
        for (profile, want) in [
            (TextFirst, [Screen, Screen, Screen]),
            (VideoSharp, [Screen, Screen, Screen]),
            (VideoSmooth, [Screen, Video, Video]),
            (SlowLink, [Screen, Video, Video]),
            (Unknown, [Screen, Screen, Screen]),
        ] {
            let got = [(false, false), (true, false), (true, true)].map(|(video, large_block)| screen_codec_profile_for_step(profile, video, large_block));
            assert_eq!(got, want, "{profile:?}: a viewer that knows gsc1, gsc2 too, gsc3 too");
        }
    }

    /// 큰 블록 프로필의 실행은 단계의 크기 · 장 수 · 요청 창을 그대로 따르되 기둥은 늘 하나(싣지 않는다)이고, 스레드 몫은 기둥 여럿인 실행과 같다.
    #[test]
    fn a_large_block_run_keeps_the_step_but_has_one_column_and_the_wide_thread_share() {
        use gpv_screen_codec::ScreenCodecProfile::{LargeBlock, Video};
        let line = |codec_profile, profile, screens| {
            let gsc = screen_codec_capture_child_spec(NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 0 }, 1920, 1080, DEFAULT_BOX);
            let spec = capture_spec_with_screen_profile(capture_spec_with_codec_profile(gsc, codec_profile), profile, DESKTOP, screens);
            let args = capture_spec_with_screen_window_extra(spec, profile).args;
            assert_eq!(parse_native_capture_args(&args[1..]).unwrap().to_child_args(), args);
            args[5..].join(" ")
        };
        let (slow, smooth) = (RemoteScreenProfile::SlowLink, RemoteScreenProfile::VideoSmooth);
        assert_eq!(line(Video, slow, 1), "--size 768x432 --fps 20 --max-kbps 8000 --threads 10 --columns 2 --codec-profile video");
        assert_eq!(line(LargeBlock, slow, 1), "--size 768x432 --fps 20 --max-kbps 8000 --threads 10 --codec-profile large-block");
        assert_eq!(line(LargeBlock, slow, 2), "--size 768x432 --fps 20 --max-kbps 8000 --threads 5 --codec-profile large-block");
        assert_eq!(line(LargeBlock, smooth, 1), "--size 1280x720 --fps 60 --max-kbps 8000 --threads 10 --window-extra 1 --codec-profile large-block");
    }

    /// 동영상 프로필은 gsc 후보에만 정규형 자리(`--window-extra` 뒤 · `--no-cursor` 앞)로 실린다. 화면 프로필 · H.264 후보 · 읽히지 않는 인자는 그대로.
    #[test]
    fn the_codec_profile_goes_only_on_the_screen_codec_candidate() {
        use gpv_screen_codec::ScreenCodecProfile::{Screen, Video};
        let gsc_line = "--capture --source test-pattern --encoder gsc --size 1920x1080 --fps 30 --max-kbps 8000 --threads 7 --columns 4 --window-extra 1 --no-cursor";
        let args = capture_spec_with_codec_profile(spec(gsc_line), Video).args;
        assert_eq!(args.join(" "), "--capture --source test-pattern --encoder gsc --size 1920x1080 --fps 30 --max-kbps 8000 --threads 7 --columns 4 --window-extra 1 --codec-profile video --no-cursor");
        assert_eq!(parse_native_capture_args(&args[1..]).unwrap().to_child_args(), args);
        assert_eq!(capture_spec_with_codec_profile(spec(gsc_line), Screen).args.join(" "), gsc_line);
        for line in ["--capture --source test-pattern --encoder mf-sw --size 1280x720 --fps 30 --max-kbps 4000", "--sleep 5"] {
            assert_eq!(capture_spec_with_codec_profile(spec(line), Video).args.join(" "), line);
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;

    #[test]
    fn a_retina_display_is_captured_inside_the_software_box_at_the_rungs_fps() {
        let viewer_box = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
        let lines = |rung| macos_capture_child_specs(1, 3024, 1964, rung, viewer_box).into_iter().map(|spec| (spec.encoder_name, spec.args.join(" "))).collect::<Vec<_>>();
        // 14인치 MacBook Pro 3024×1964 → 짧은 변 1440 이 먼저 닿는다
        assert_eq!(lines(0), [("h264_videotoolbox", "--capture --source macos:1 --encoder vt --size 2218x1440 --fps 30 --max-kbps 8000".to_string())]);
        assert_eq!(lines(2), [("h264_videotoolbox", "--capture --source macos:1 --encoder vt --size 1512x982 --fps 15 --max-kbps 1500".to_string())]);
    }
}

#[cfg(all(test, feature = "fake-agent"))]
mod fake_tests {
    use super::*;

    /// 가짜 호스트는 그 OS 의 실제 호스트를 본뜬다 — H.264 후보는 Windows 에만 있고(소프트웨어 MFT), 그 밖에서는 gsc 뿐이다.
    #[test]
    fn the_fake_candidates_are_the_screen_codec_and_on_windows_the_software_mft() {
        let names = |screen_codec| fake_capture_child_specs(ViewerCaptureBox { max_width: 3840, max_height: 2160 }, 0, screen_codec).into_iter().map(|spec| spec.encoder_name).collect::<Vec<_>>();
        #[cfg(windows)]
        assert_eq!((names(true), names(false)), (vec!["gsc", "h264_mf_sw"], vec!["h264_mf_sw"]));
        #[cfg(not(windows))]
        assert_eq!((names(true), names(false)), (vec!["gsc"], Vec::<&str>::new()));
    }

    #[cfg(windows)]
    #[test]
    fn fake_capture_runs_the_test_pattern_through_the_software_mft() {
        let spec = fake_capture_child_spec(ViewerCaptureBox { max_width: 3840, max_height: 2160 }, 0);
        assert_eq!(spec.encoder_name, "h264_mf_sw");
        assert_eq!(spec.args.join(" "), "--capture --source test-pattern --encoder mf-sw --size 1280x720 --fps 30 --max-kbps 4000");
        // 화면을 잡는 원본이 섞여 들어오면 e2e 가 개발자의 화면을 내보낸다
        assert!(!spec.args.iter().any(|arg| ["dxgi", "x11", "ddagrab", "gdigrab", "avfoundation", "x11grab"].iter().any(|grab| arg.contains(grab))), "{:?}", spec.args);
        // 시험 무늬도 `--no-cursor` 를 받는다(무시한다)
        assert_eq!(capture_spec_with_video_cursor(spec, false).args.join(" "), "--capture --source test-pattern --encoder mf-sw --size 1280x720 --fps 30 --max-kbps 4000 --no-cursor");
    }

    #[cfg(windows)]
    #[test]
    fn a_corpus_scene_measures_the_software_mft_on_the_rung_of_the_windows_software_candidates() {
        let args = |rung| fake_capture_child_spec_for(ViewerCaptureBox { max_width: 3840, max_height: 2160 }, rung, true).args.join(" ");
        assert_eq!(args(0), "--capture --source test-pattern --encoder mf-sw --size 1280x720 --fps 30 --max-kbps 8000");
        assert_eq!(args(2), "--capture --source test-pattern --encoder mf-sw --size 1280x720 --fps 15 --max-kbps 1500");
    }

    #[cfg(windows)]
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

    /// 스레드 몫은 gsc 후보에만 붙고(H.264 인자는 바이트까지 그대로) 기둥 수는 자식과 같은 판정이다. 결과는 파서 → `to_child_args` 의
    /// 정규형이라 SYSTEM 캡쳐 중계(`relay_capture_args_refusal`)도 받는다.
    #[test]
    fn the_thread_share_goes_only_on_the_screen_codec_candidate() {
        use crate::host_cpus::HostCpus;
        use crate::native_capture::{parse_native_capture_args, NativeCaptureSource};
        let box_ = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
        let eight = HostCpus { logical: 8, physical: 8 };
        let gsc = |width, height, cpus, screens| {
            let spec = screen_codec_capture_child_spec(NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 1 }, width, height, box_);
            let spec = capture_spec_with_video_cursor(spec, false);
            capture_spec_with_screen_profile(spec, RemoteScreenProfile::TextFirst, cpus, screens).args.join(" ")
        };
        assert_eq!(gsc(1920, 1080, eight, 1), "--capture --source dxgi:0:1 --encoder gsc --size 1920x1080 --fps 60 --max-kbps 8000 --threads 7 --no-cursor");
        assert_eq!(gsc(1920, 1080, eight, 2), "--capture --source dxgi:0:1 --encoder gsc --size 1920x1080 --fps 60 --max-kbps 8000 --threads 3 --no-cursor");
        // 4K 는 기둥이 여럿이라 그 식(SMT 있는 8C/16T: 논리의 2/3 = 10)
        assert_eq!(gsc(3840, 2160, HostCpus { logical: 16, physical: 8 }, 1), "--capture --source dxgi:0:1 --encoder gsc --size 3840x2160 --fps 60 --max-kbps 8000 --threads 10 --no-cursor");
        let line = gsc(1366, 767, eight, 3).split(' ').map(str::to_string).collect::<Vec<_>>();
        assert_eq!(parse_native_capture_args(&line[1..]).unwrap().to_child_args(), line);
        // H.264 후보 · 읽히지 않는 인자는 그대로
        for args in [
            "--capture --source dxgi:0:0 --encoder mf-hw --size 3840x2160 --fps 60 --max-kbps 8000",
            "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 8000 --no-cursor",
            "--sleep 5",
        ] {
            let spec = crate::capture_supervisor::CaptureChildSpec {
                encoder_name: "stand-in",
                args: args.split(' ').map(str::to_string).collect(),
                #[cfg(target_os = "linux")]
                source_fd: None,
            };
            assert_eq!(capture_spec_with_screen_profile(spec, RemoteScreenProfile::TextFirst, eight, 1).args.join(" "), args);
        }
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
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
    fn the_candidates_are_the_hardware_mft_then_the_software_mft_with_the_rungs_size_fps_and_cap() {
        assert_eq!(
            lines(&UHD_ON_ADAPTER_0, 0, DEFAULT_BOX),
            [
                ("h264_mf", "--capture --source dxgi:0:0 --encoder mf-hw --size 3840x2160 --fps 60 --max-kbps 8000".to_string()),
                // 소프트웨어는 2560×1440 안으로 한 번 더 · 30fps(§8 D4)
                ("h264_mf_sw", "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 8000".to_string()),
            ]
        );
        assert_eq!(
            lines(&UHD_ON_ADAPTER_0, 1, DEFAULT_BOX),
            [
                ("h264_mf", "--capture --source dxgi:0:0 --encoder mf-hw --size 2560x1440 --fps 30 --max-kbps 4000".to_string()),
                ("h264_mf_sw", "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 4000".to_string()),
            ]
        );
        // 다른 어댑터의 출력 · 단 2(15fps · 절반 · 1.5M)
        assert_eq!(
            lines(&WindowsCaptureSource { adapter_index: 1, output_index: 2, width: 2560, height: 1600 }, 2, DEFAULT_BOX),
            [
                ("h264_mf", "--capture --source dxgi:1:2 --encoder mf-hw --size 1280x800 --fps 15 --max-kbps 1500".to_string()),
                ("h264_mf_sw", "--capture --source dxgi:1:2 --encoder mf-sw --size 1280x800 --fps 15 --max-kbps 1500".to_string()),
            ]
        );
        // 작게 선언한 뷰어 상자는 두 후보 모두에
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
                    assert_eq!(specs.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>(), ["h264_mf", "h264_mf_sw"]);
                    for spec in specs {
                        let line = spec.args.join(" ");
                        // 도우미가 읽는 인자다 — 왕복이 되어야 자식이 뜬다
                        let parsed = parse_native_capture_args(&spec.args[1..]).unwrap_or_else(|problem| panic!("{problem}: {line}"));
                        assert_eq!(parsed.source, NativeCaptureSource::Dxgi { adapter_index: source.adapter_index, output_index: source.output_index }, "{line}");
                        let software = parsed.encoder != NativeCaptureEncoder::MfHardware;
                        let expected = if spec.encoder_name == "h264_mf" { NativeCaptureEncoder::MfHardware } else { NativeCaptureEncoder::MfSoftware };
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
        assert_eq!(checked, 60);
    }

    #[test]
    fn peak_boost_doubles_only_the_rung_zero_cap_of_every_candidate() {
        let boosted = |rung, boost| windows_capture_child_specs_for_source(&UHD_ON_ADAPTER_0, rung, DEFAULT_BOX).into_iter().map(|spec| capture_spec_with_peak_boost(spec, rung, boost)).map(|spec| (spec.encoder_name, spec.args.join(" "))).collect::<Vec<_>>();
        assert_eq!(
            boosted(0, true),
            [
                ("h264_mf", "--capture --source dxgi:0:0 --encoder mf-hw --size 3840x2160 --fps 60 --max-kbps 16000".to_string()),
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
    use crate::native_capture::{parse_native_capture_args, NativeCaptureEncoder, NativeCaptureSource};
    use gpv_remote_core::pointer::DesktopPixelRect;

    /// X11 모니터의 후보는 gsc 하나다 — 잡는 것은 모니터 전체, 크기는 뷰어 상자 안으로만(짝수로 내리지 않는다).
    #[test]
    fn the_x11_candidate_is_this_agents_capture_mode_with_the_screen_codec() {
        let line = |monitor, max_width, max_height| x11_screen_codec_capture_child_spec(monitor, ViewerCaptureBox { max_width, max_height }).args.join(" ");
        let spec = x11_screen_codec_capture_child_spec(DesktopPixelRect { left: 1920, top: 0, width: 1920, height: 1080 }, ViewerCaptureBox { max_width: 3840, max_height: 2160 });
        assert_eq!(spec.encoder_name, "gsc");
        assert_eq!(spec.args.join(" "), "--capture --source x11:1920,0,1920x1080 --encoder gsc --size 1920x1080 --fps 60 --max-kbps 8000");
        assert_eq!(line(DesktopPixelRect { left: 0, top: 0, width: 1366, height: 767 }, 3840, 2160), "--capture --source x11:0,0,1366x767 --encoder gsc --size 1366x767 --fps 60 --max-kbps 8000");
        assert_eq!(line(DesktopPixelRect { left: 0, top: 360, width: 5120, height: 2880 }, 1280, 800), "--capture --source x11:0,360,5120x2880 --encoder gsc --size 1280x720 --fps 60 --max-kbps 8000");
        let parsed = parse_native_capture_args(&spec.args[1..]).unwrap();
        assert_eq!((parsed.source, parsed.encoder), (NativeCaptureSource::X11 { left: 1920, top: 0, width: 1920, height: 1080 }, NativeCaptureEncoder::ScreenCodec));
    }

    /// Wayland 의 하나뿐인 후보다 — 직결 상한 · 영상 커서 감싸기를 지나도 PipeWire 연결을 여는 것을 잃으면 모든 Wayland 캡쳐가 인자 오류로 끝난다.
    #[test]
    fn the_pipewire_candidate_carries_its_connection_opener_through_the_wrappers() {
        let opener: crate::capture_supervisor::CaptureSourceFdOpener = std::sync::Arc::new(|| Err("sentinel opener".to_string()));
        let opened = |spec: &crate::capture_supervisor::CaptureChildSpec| spec.source_fd.as_ref().map(|open| open().unwrap_err());
        let box_ = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
        let spec = pipewire_screen_codec_capture_child_spec(63, 1600, 900, box_, opener);
        assert_eq!(spec.encoder_name, "gsc");
        assert_eq!(spec.args.join(" "), "--capture --source pipewire:63 --encoder gsc --size 1600x900 --fps 60 --max-kbps 8000");
        assert_eq!(opened(&spec), Some("sentinel opener".to_string()));
        let boosted = capture_spec_with_peak_boost(spec, 0, true);
        assert!(boosted.args.join(" ").ends_with("--max-kbps 16000"), "{:?}", boosted.args);
        assert_eq!(opened(&boosted), Some("sentinel opener".to_string()));
        let hidden = capture_spec_with_video_cursor(boosted, false);
        assert!(hidden.args.join(" ").ends_with("--no-cursor"), "{:?}", hidden.args);
        assert_eq!(opened(&hidden), Some("sentinel opener".to_string()));
        let shared = capture_spec_with_screen_profile(hidden, RemoteScreenProfile::TextFirst, crate::host_cpus::HostCpus { logical: 4, physical: 4 }, 1);
        assert!(shared.args.join(" ").ends_with("--max-kbps 16000 --threads 3 --no-cursor"), "{:?}", shared.args);
        assert_eq!(opened(&shared), Some("sentinel opener".to_string()));
    }
}
