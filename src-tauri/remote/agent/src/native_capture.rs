//! 캡쳐 자식의 `--capture` 모드(DOCS/remote-native-capture-design.md §2 · §4): 원본에서 한 장 → H.264 → stdout 에 FLV.
//! 감독 루프(`capture_supervisor`)가 도우미 자신을 이 모드로 띄운다 — stdout 계약은 ffmpeg 를 띄우던 때(N1 이전)와 같다(머리 9B →
//! avcC 태그 → 영상 태그 …). stderr 에는 사유 한 줄만 쓴다. 화면 내용 · 픽셀은 어디에도 찍지 않는다(본 설계서 §11.6).
//!
//! 도는 조합: Windows 의 `dxgi:` + `mf-hw` · `mf-sw`, macOS 의 `macos:` + `vt`, `fake-agent` 빌드의 `test-pattern` + `mf-sw`(Windows) · `vt`(macOS),
//! 그리고 어느 원본이든 `gsc`(Linux 의 `x11:` · `pipewire:` 는 `gsc` 뿐 — Wayland 는 포털의 PipeWire 연결을 `--source-fd` 로 물려받는다).
//! 그 밖(다른 OS 의 원본 · 이 OS 에 없는 인코더)은 인자로는 읽고 `CAPTURE_EXIT_NOT_IN_THIS_BUILD` 로 끝난다.

use gpv_screen_codec::ScreenCodecProfile;

/// 부모(도우미)가 stdout 을 닫았다 — 거둬 가는 정상 끝이다.
pub const CAPTURE_EXIT_OK: i32 = 0;
pub const CAPTURE_EXIT_BAD_ARGS: i32 = 2;
/// 이 빌드에 없는 원본 · 인코더(시험 무늬는 `fake-agent` 빌드에만 있다).
pub const CAPTURE_EXIT_NOT_IN_THIS_BUILD: i32 = 20;
pub const CAPTURE_EXIT_SOURCE_OPEN_FAILED: i32 = 21;
/// 원본에 접근이 거부됐다(보안 데스크톱 — UAC · 잠금). 감독 루프가 입력 데스크톱으로 가른다(§4).
pub const CAPTURE_EXIT_SOURCE_ACCESS_DENIED: i32 = 22;
/// 원본의 해상도 · 회전 · 모드가 바뀌었다 — 다시 띄우면 된다.
pub const CAPTURE_EXIT_SOURCE_CHANGED: i32 = 23;
pub const CAPTURE_EXIT_ENCODER_OPEN_FAILED: i32 = 24;
pub const CAPTURE_EXIT_ENCODE_FAILED: i32 = 25;

/// 이 모드를 고르는 첫 인자.
pub(crate) const NATIVE_CAPTURE_ARG: &str = "--capture";
/// 영상에 커서를 그리지 않는다(`NativeCaptureArgs::no_cursor`).
const NATIVE_CAPTURE_NO_CURSOR_ARG: &str = "--no-cursor";
const NATIVE_CAPTURE_THREADS_ARG: &str = "--threads";
/// `--threads` 의 상한 — 정책의 상한(16)보다 넉넉하지만 SYSTEM 캡쳐 자식에 닿는 인자라 터무니없는 값은 거절한다.
const NATIVE_CAPTURE_THREADS_MAX: usize = 64;
const NATIVE_CAPTURE_COLUMNS_ARG: &str = "--columns";
/// `--columns` 의 상한 — 코덱의 기둥 수 상한(`gpv_screen_codec` 의 screen_columns.rs `SCREEN_COLUMNS_MAX`)과 같다.
const NATIVE_CAPTURE_COLUMNS_MAX: usize = 4;
const NATIVE_CAPTURE_WINDOW_EXTRA_ARG: &str = "--window-extra";
/// `--window-extra` 의 상한 — 단계 표(`capture_args::screen_profile_capture`)의 값보다 넉넉하지만 SYSTEM 캡쳐 자식에 닿는 인자라 묶는다.
const NATIVE_CAPTURE_WINDOW_EXTRA_MAX: u32 = 3;
/// gsc 스트림의 프로필(`NativeCaptureArgs::codec_profile`).
const NATIVE_CAPTURE_CODEC_PROFILE_ARG: &str = "--codec-profile";
/// 그 값. 화면 프로필은 싣지 않는 값이라 없다 — 받으면 정규형이 둘이 된다.
const NATIVE_CAPTURE_CODEC_PROFILES: [(&str, ScreenCodecProfile); 2] = [("video", ScreenCodecProfile::Video), ("large-block", ScreenCodecProfile::LargeBlock)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeCaptureSource {
    /// 화면을 잡지 않는 코드 그림(`capture_test_pattern`).
    TestPattern,
    /// DXGI 어댑터 · 출력 번호(`displays_windows` 의 열거 순서).
    Dxgi { adapter_index: u32, output_index: u32 },
    /// X11 루트 창 좌표의 모니터 사각형.
    X11 { left: u32, top: u32, width: u32, height: u32 },
    /// macOS 디스플레이 번호(`CGDirectDisplayID`).
    MacDisplay { display_id: u32 },
    /// Wayland 포털 세션이 준 PipeWire 스트림의 노드 번호.
    PipeWire { node_id: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeCaptureEncoder {
    /// Media Foundation 하드웨어 H.264 MFT(N2).
    MfHardware,
    /// Windows 에 들어 있는 Microsoft H.264 소프트웨어 인코더 MFT(`h264_mf_software_windows`).
    MfSoftware,
    /// macOS 의 VideoToolbox H.264 인코더(`h264_videotoolbox_macos`).
    VideoToolbox,
    /// 자체 화면 코덱 gsc1(`screen_codec_capture`) — 뷰어가 당긴 만큼만 내고, stdin 으로 요청을 받는다.
    ScreenCodec,
}

impl NativeCaptureEncoder {
    /// `--encoder` 의 값이자 `HostNotice { encoderFallback }.detail` 과 로그에 싣는 이름.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::MfHardware => "mf-hw",
            Self::MfSoftware => "mf-sw",
            Self::VideoToolbox => "vt",
            Self::ScreenCodec => "gsc",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeCaptureArgs {
    pub(crate) source: NativeCaptureSource,
    pub(crate) encoder: NativeCaptureEncoder,
    /// 내보낼 크기(짝수).
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// 상한.
    pub(crate) fps: u32,
    /// 품질 단의 비트레이트 상한.
    pub(crate) max_kbps: u32,
    /// 물려받은 원본 연결의 fd 번호(`--source-fd` — `pipewire:` 원본의 PipeWire 연결). `to_child_args` 는 쓰지 않는다: 감독 루프가
    /// 띄울 때마다 새로 열어 끝에 붙인다.
    pub(crate) source_fd: Option<i32>,
    /// 영상에 커서를 그리지 않는다(`--no-cursor`, 원격 도입 설계서 §10-P) — 모양 · 숨음 태그는 그대로 싣는다. 커서를 직접 그리지 않는
    /// 원본(PipeWire · macOS · 시험 무늬)은 받고 무시한다. SYSTEM 캡처의 정규형 검사(`relay_capture_args_refusal`)가 이 필드 · 파서 ·
    /// `to_child_args` 의 왕복을 보므로 셋을 같이 고친다.
    pub(crate) no_cursor: bool,
    /// gsc 부호화 스레드(`--threads`) — 도우미가 세션의 화면 수로 나눈 몫(`screen_codec_threads`). None 이면 자식이 이 화면 혼자로 본다.
    /// H.264 인코더는 받지 않는다. `relay_capture_args_refusal` 이 왕복을 보므로 파서 · `to_child_args` 와 같이 고친다.
    pub(crate) threads: Option<usize>,
    /// gsc 세로 기둥 수(`--columns`) — [화면] 단계가 크기로 고른 수보다 늘릴 때만 싣는다(`capture_spec_with_screen_profile`). None 이면 크기로
    /// 고른다(`screen_codec_columns` — 글자 우선의 비트열이 이 필드 전과 같다). `threads` 와 같은 규칙으로 파서 · `to_child_args` 와 같이 고친다.
    pub(crate) columns: Option<usize>,
    /// 이 실행이 뷰어가 청한 `upTo` 위로 더 내는 장 수(`--window-extra` — [화면] 단계의 보정, `capture_args::screen_profile_capture`).
    /// 뷰어는 이 수를 모른다 — 주인이 자식 하나라 뷰어 · 호스트의 단계가 어긋나도 화질 눈금 제어가 읽는 창(`lag_floor_bounds`)은 뷰어가 왕복으로
    /// 정한 그대로다. 0 이면 싣지 않는다(글자 우선의 인자가 이 필드 전과 같다).
    /// `threads` 와 같은 규칙으로 파서 · `to_child_args` 와 같이 고친다.
    pub(crate) window_extra: u32,
    /// gsc 스트림의 프로필(`--codec-profile video|large-block`) — 화면 프로필(gsc1)이면 싣지 않는다(인자가 이 필드 전과 같다). 나머지 둘은 [화면]
    /// 단계가 정한다(`capture_args::screen_codec_profile_for_step`). `threads` 와 같은 규칙으로 파서 ·
    /// `to_child_args` 와 같이 고친다.
    pub(crate) codec_profile: ScreenCodecProfile,
}

impl NativeCaptureArgs {
    /// 캡쳐 자식의 명령줄(`NATIVE_CAPTURE_ARG` 부터). `parse_native_capture_args` 의 짝이다 — 후보 조립(`capture_args`)이 쓴다.
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos", feature = "fake-agent")), allow(dead_code))]
    pub(crate) fn to_child_args(&self) -> Vec<String> {
        let source = match self.source {
            NativeCaptureSource::TestPattern => "test-pattern".to_string(),
            NativeCaptureSource::Dxgi { adapter_index, output_index } => format!("dxgi:{adapter_index}:{output_index}"),
            NativeCaptureSource::X11 { left, top, width, height } => format!("x11:{left},{top},{width}x{height}"),
            NativeCaptureSource::MacDisplay { display_id } => format!("macos:{display_id}"),
            NativeCaptureSource::PipeWire { node_id } => format!("pipewire:{node_id}"),
        };
        let mut args: Vec<String> = [
            NATIVE_CAPTURE_ARG.to_string(),
            "--source".into(),
            source,
            "--encoder".into(),
            self.encoder.name().into(),
            "--size".into(),
            format!("{}x{}", self.width, self.height),
            "--fps".into(),
            self.fps.to_string(),
            "--max-kbps".into(),
            self.max_kbps.to_string(),
        ]
        .into();
        if let Some(threads) = self.threads {
            args.extend([NATIVE_CAPTURE_THREADS_ARG.to_string(), threads.to_string()]);
        }
        if let Some(columns) = self.columns {
            args.extend([NATIVE_CAPTURE_COLUMNS_ARG.to_string(), columns.to_string()]);
        }
        if self.window_extra > 0 {
            args.extend([NATIVE_CAPTURE_WINDOW_EXTRA_ARG.to_string(), self.window_extra.to_string()]);
        }
        if let Some((value, _)) = NATIVE_CAPTURE_CODEC_PROFILES.iter().find(|(_, profile)| *profile == self.codec_profile) {
            args.extend([NATIVE_CAPTURE_CODEC_PROFILE_ARG.to_string(), value.to_string()]);
        }
        // 그리는 실행은 이 필드 전과 인자가 같다
        if self.no_cursor {
            args.push(NATIVE_CAPTURE_NO_CURSOR_ARG.into());
        }
        args
    }
}

pub(crate) fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn parse_native_capture_source(text: &str) -> Option<NativeCaptureSource> {
    if text == "test-pattern" {
        return Some(NativeCaptureSource::TestPattern);
    }
    if let Some(indexes) = text.strip_prefix("dxgi:") {
        let (adapter, output) = indexes.split_once(':')?;
        return Some(NativeCaptureSource::Dxgi { adapter_index: adapter.parse().ok()?, output_index: output.parse().ok()? });
    }
    if let Some(display_id) = text.strip_prefix("macos:") {
        return Some(NativeCaptureSource::MacDisplay { display_id: display_id.parse().ok()? });
    }
    if let Some(node_id) = text.strip_prefix("pipewire:") {
        return Some(NativeCaptureSource::PipeWire { node_id: node_id.parse().ok()? });
    }
    let rect = text.strip_prefix("x11:")?;
    let (left, rest) = rect.split_once(',')?;
    let (top, size) = rest.split_once(',')?;
    let (width, height) = parse_size(size)?;
    (width > 0 && height > 0).then_some(NativeCaptureSource::X11 { left: left.parse().ok()?, top: top.parse().ok()?, width, height })
}

/// `args` 는 `NATIVE_CAPTURE_ARG` 뒤의 인자. 모르는 인자 · 같은 인자 두 번 · 빠진 인자는 전부 거절한다.
pub(crate) fn parse_native_capture_args(args: &[String]) -> Result<NativeCaptureArgs, String> {
    let (mut source, mut encoder, mut size, mut fps, mut max_kbps, mut source_fd, mut threads, mut columns) = (None, None, None, None, None, None, None, None);
    let (mut window_extra, mut codec_profile) = (None, None);
    let mut no_cursor = false;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        // 값이 없는 유일한 인자
        if flag == NATIVE_CAPTURE_NO_CURSOR_ARG {
            if std::mem::replace(&mut no_cursor, true) {
                return Err(format!("{flag} was given twice"));
            }
            continue;
        }
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let invalid = || format!("{flag} {value:?} is not valid");
        let already = match flag.as_str() {
            "--source" => source.replace(parse_native_capture_source(value).ok_or_else(invalid)?).is_some(),
            "--encoder" => {
                let parsed = match value.as_str() {
                    "mf-hw" => NativeCaptureEncoder::MfHardware,
                    "mf-sw" => NativeCaptureEncoder::MfSoftware,
                    "vt" => NativeCaptureEncoder::VideoToolbox,
                    "gsc" => NativeCaptureEncoder::ScreenCodec,
                    _ => return Err(invalid()),
                };
                encoder.replace(parsed).is_some()
            }
            "--size" => size.replace(parse_size(value).filter(|&(w, h)| w > 0 && h > 0).ok_or_else(invalid)?).is_some(),
            "--fps" => fps.replace(value.parse::<u32>().ok().filter(|&n| n > 0).ok_or_else(invalid)?).is_some(),
            "--max-kbps" => max_kbps.replace(value.parse::<u32>().ok().filter(|&n| n > 0).ok_or_else(invalid)?).is_some(),
            // 0~2 는 표준 입출력이다(stdout 이 FLV 스트림이다).
            "--source-fd" => source_fd.replace(value.parse::<i32>().ok().filter(|&n| n >= 3).ok_or_else(invalid)?).is_some(),
            NATIVE_CAPTURE_THREADS_ARG => threads.replace(value.parse::<usize>().ok().filter(|n| (1..=NATIVE_CAPTURE_THREADS_MAX).contains(n)).ok_or_else(invalid)?).is_some(),
            NATIVE_CAPTURE_COLUMNS_ARG => columns.replace(value.parse::<usize>().ok().filter(|n| (1..=NATIVE_CAPTURE_COLUMNS_MAX).contains(n)).ok_or_else(invalid)?).is_some(),
            // 0 은 싣지 않는 값이다 — 받으면 정규형이 둘이 된다
            NATIVE_CAPTURE_WINDOW_EXTRA_ARG => window_extra.replace(value.parse::<u32>().ok().filter(|n| (1..=NATIVE_CAPTURE_WINDOW_EXTRA_MAX).contains(n)).ok_or_else(invalid)?).is_some(),
            NATIVE_CAPTURE_CODEC_PROFILE_ARG => codec_profile.replace(NATIVE_CAPTURE_CODEC_PROFILES.iter().find(|(name, _)| name == value).ok_or_else(invalid)?.1).is_some(),
            _ => return Err(format!("unknown argument: {flag}")),
        };
        if already {
            return Err(format!("{flag} was given twice"));
        }
    }
    let missing = |flag: &str| format!("{NATIVE_CAPTURE_ARG} needs {flag}");
    let (width, height) = size.ok_or_else(|| missing("--size"))?;
    let encoder = encoder.ok_or_else(|| missing("--encoder"))?;
    // H.264 의 4:2:0 은 홀수 크기를 담지 못한다. gsc 는 화소마다 담으므로 화면 크기 그대로다(뷰어가 1:1 로 그린다).
    if encoder != NativeCaptureEncoder::ScreenCodec && (width % 2 != 0 || height % 2 != 0) {
        return Err(format!("--size \"{width}x{height}\" is not valid"));
    }
    if encoder != NativeCaptureEncoder::ScreenCodec {
        if threads.is_some() {
            return Err(format!("{NATIVE_CAPTURE_THREADS_ARG} is only for the gsc encoder"));
        }
        if columns.is_some() {
            return Err(format!("{NATIVE_CAPTURE_COLUMNS_ARG} is only for the gsc encoder"));
        }
        if window_extra.is_some() {
            return Err(format!("{NATIVE_CAPTURE_WINDOW_EXTRA_ARG} is only for the gsc encoder"));
        }
        if codec_profile.is_some() {
            return Err(format!("{NATIVE_CAPTURE_CODEC_PROFILE_ARG} is only for the gsc encoder"));
        }
    }
    Ok(NativeCaptureArgs {
        source: source.ok_or_else(|| missing("--source"))?,
        encoder,
        width,
        height,
        fps: fps.ok_or_else(|| missing("--fps"))?,
        max_kbps: max_kbps.ok_or_else(|| missing("--max-kbps"))?,
        source_fd,
        no_cursor,
        threads,
        columns,
        window_extra: window_extra.unwrap_or(0),
        codec_profile: codec_profile.unwrap_or(ScreenCodecProfile::Screen),
    })
}

/// 이 캡쳐 자식 인자(`NATIVE_CAPTURE_ARG` 부터)가 gsc 실행인가 — 그 자식만 stdin 으로 장 요청을 받는다. 감독 루프 · 권한 입력 중계 · 로그온
/// 화면 경로가 각자 이것으로 stdin 파이프를 만들지 정한다(중계는 인자만 받으므로 양쪽이 같은 판정을 해야 파이프가 짝지어진다).
pub(crate) fn capture_args_take_screen_requests(args: &[String]) -> bool {
    args.split_first().is_some_and(|(mode, rest)| mode == NATIVE_CAPTURE_ARG && parse_native_capture_args(rest).is_ok_and(|parsed| parsed.encoder == NativeCaptureEncoder::ScreenCodec))
}

/// `args` 는 `NATIVE_CAPTURE_ARG` 뒤의 인자. 돌려주는 값이 종료 코드다(`CAPTURE_EXIT_*`).
pub(crate) fn run_native_capture(args: &[String]) -> i32 {
    let request = match parse_native_capture_args(args) {
        Ok(request) => request,
        Err(problem) => {
            agent_log!("capture: {problem}");
            return CAPTURE_EXIT_BAD_ARGS;
        }
    };
    // 인코더는 원본을 연 뒤에 연다(감독 루프의 `capture_exit_is_not_about_the_screen` 이 그 순서를 안다).
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos", feature = "fake-agent")), allow(unused_variables))]
    let encode = |source: &mut dyn CaptureBgraSource| match request.encoder {
        NativeCaptureEncoder::ScreenCodec => crate::screen_codec_capture::run_screen_codec_capture(source, &request, std::io::stdin(), std::io::stdout().lock()),
        _ => match open_bgra_h264_encoder(&request) {
            Ok(mut encoder) => run_bgra_capture(source, &request, encoder.as_mut(), std::io::stdout().lock()),
            Err(code) => code,
        },
    };
    match (request.source, request.encoder) {
        #[cfg(feature = "fake-agent")]
        (NativeCaptureSource::TestPattern, NativeCaptureEncoder::MfSoftware | NativeCaptureEncoder::VideoToolbox | NativeCaptureEncoder::ScreenCodec) => {
            // 벤치(`tests/bench/remote-fps.mjs`)가 장면 파일을 주면 시험 무늬 대신 그것을 띄운다
            match crate::capture_corpus::CorpusSource::from_env(request.width, request.height) {
                Some(Ok(mut corpus)) => encode(&mut corpus),
                Some(Err(code)) => code,
                None => encode(&mut crate::capture_test_pattern::TestPatternSource::new(request.width, request.height)),
            }
        }
        #[cfg(target_os = "linux")]
        (NativeCaptureSource::X11 { left, top, width, height }, NativeCaptureEncoder::ScreenCodec) => match open_x11_capture_source(left, top, width, height, &request) {
            Ok(mut source) => encode(&mut source),
            Err(code) => code,
        },
        #[cfg(target_os = "macos")]
        (NativeCaptureSource::MacDisplay { display_id }, NativeCaptureEncoder::VideoToolbox | NativeCaptureEncoder::ScreenCodec) => match crate::capture_macos::MacCaptureSource::open(display_id, &request) {
            Ok(mut source) => encode(&mut source),
            Err(code) => code,
        },
        #[cfg(target_os = "linux")]
        (NativeCaptureSource::PipeWire { node_id }, NativeCaptureEncoder::ScreenCodec) => {
            use std::os::fd::FromRawFd;
            let Some(fd) = request.source_fd else {
                agent_log!("capture: a PipeWire source needs --source-fd (the portal's PipeWire connection)");
                return CAPTURE_EXIT_BAD_ARGS;
            };
            // SAFETY: 감독 루프가 이 번호로 PipeWire 연결 하나를 물려주고(`capture_supervisor` — FD_CLOEXEC 를 내린 채) 자기 쪽 사본은
            // 닫는다. 이 프로세스에서 그 번호를 가진 것은 여기뿐이고(파서가 표준 입출력 0~2 를 거절한다) 한 번만 감싼다.
            let pipewire = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
            match crate::capture_pipewire::PipeWireCaptureSource::open(node_id, pipewire, &request) {
                Ok(mut source) => encode(&mut source),
                Err(code) => code,
            }
        }
        #[cfg(windows)]
        (NativeCaptureSource::Dxgi { adapter_index, output_index }, NativeCaptureEncoder::MfHardware) => {
            crate::capture_dxgi_windows::run_dxgi_capture_with_hardware_h264(adapter_index, output_index, &request)
        }
        #[cfg(windows)]
        (NativeCaptureSource::Dxgi { adapter_index, output_index }, NativeCaptureEncoder::MfSoftware | NativeCaptureEncoder::ScreenCodec) => {
            match crate::capture_dxgi_windows::DxgiBgraSource::open(adapter_index, output_index, &request, request.encoder == NativeCaptureEncoder::ScreenCodec) {
                Ok(mut source) => encode(&mut source),
                Err(code) => code,
            }
        }
        (source, encoder) => {
            agent_log!("capture: source {source:?} with encoder {} is not in this build", encoder.name());
            CAPTURE_EXIT_NOT_IN_THIS_BUILD
        }
    }
}

/// X11 원본을 연다 — 캡쳐 자식과 축소 화면(`capture_snapshot`)이 같이 쓴다. Err = 종료 코드(사유는 로그에 남겼다).
#[cfg(target_os = "linux")]
pub(crate) fn open_x11_capture_source(left: u32, top: u32, width: u32, height: u32, request: &NativeCaptureArgs) -> Result<crate::capture_x11::X11CaptureSource, i32> {
    // 도우미와 같은 판정으로 고른다 — 네트워크 너머의 X 서버(TCP)에는 붙지 않는다(desktop_x11.rs).
    let env = |name: &str| std::env::var(name).ok();
    let display = crate::desktop_x11::x11_display_for_session(env("DISPLAY").as_deref(), env("WAYLAND_DISPLAY").as_deref(), env("XDG_SESSION_TYPE").as_deref()).map_err(|reason| {
        agent_log!("capture: no X display to capture: {reason}");
        CAPTURE_EXIT_SOURCE_OPEN_FAILED
    })?;
    let Some(rect) = crate::capture_x11::X11CaptureRect::from_source(left, top, width, height) else {
        agent_log!("capture: {width}x{height}+{left}+{top} does not fit X coordinates");
        return Err(CAPTURE_EXIT_BAD_ARGS);
    };
    crate::capture_x11::X11CaptureSource::open(&display, rect, request)
}

/// BGRA 프레임을 내는 캡쳐 원본 — 시험 무늬 · X11 · Windows 의 CPU 경로가 구현한다.
pub(crate) trait CaptureBgraSource {
    /// `wait_until` 까지 새 그림을 기다린다.
    /// Ok(Some(bgra)) = 내보낼 크기(`--size`)의 BGRA 한 장(행 간격 = 폭 × 4), Ok(None) = 그때까지 화면이 바뀌지 않았다(아무것도 내지 않는다),
    /// Err(code) = 그 종료 코드로 캡쳐를 끝낸다.
    fn next_frame(&mut self, wait_until: std::time::Instant) -> Result<Option<&[u8]>, i32>;

    /// `next_frame` 과 같고, 그림을 내면 직전에 낸 그림 대비 바뀌었을 수 있는 8x8 블록을 `changes` 에 더한다(화면 코덱 루프가 부른다).
    /// 그것을 모르는 원본은 "모름"으로 친다 — 루프는 그 그림을 지금처럼 인코더가 다 견주게 한다.
    fn next_frame_noting_changes(&mut self, wait_until: std::time::Instant, changes: &mut crate::screen_codec_capture::ScreenChangesSinceHanded) -> Result<Option<&[u8]>, i32> {
        let frame = self.next_frame(wait_until)?;
        if frame.is_some() {
            changes.note(None);
        }
        Ok(frame)
    }

    /// 마지막으로 낸 그림이 원본에서 바뀐 시각 — 벤치의 장 기록(`CaptureFrameLog`)만 쓴다. 바뀐 때를 아는 원본(장면 묶음)만 Some.
    /// 긁기 시작한 시각으로 지연을 재면 원본이 바뀌기를 기다린 시간이 지연에 섞인다(30fps 장면이면 최대 33ms).
    fn shown_picture_changed_at(&self) -> Option<std::time::Instant> {
        None
    }

    /// 뷰어가 초기화 장을 청했다 — 다음 `next_frame` 은 원본이 바뀌지 않았어도 화면 전체를 새로 읽어 낸다. 장마다 바뀐 곳만 읽는 원본(DXGI 의
    /// GPU 변화 지도)의 거울이 어떤 까닭으로 틀어졌어도 [새로 고침]이 낫게 한다. 장마다 통째로 읽는 원본은 할 일이 없다.
    fn read_whole_next(&mut self) {}

    /// 마지막으로 내지 않은 커서 모양(input-1 1단계) — 바뀌었고 보일 때만 Some, 숨었으면 한 번 숨음 표지(`FlvCursorShape::hidden`, §10-P).
    /// 모양을 모르는 원본은 늘 None.
    fn take_cursor_shape(&mut self) -> Option<gpv_remote_core::flv::FlvCursorShape> {
        None
    }
}

/// 다음 프레임 태그 앞에 쓸 커서 모양 — 밀린 것은 버리고 최신 것 하나만 둔다. 하드웨어 경로는 인코더 이벤트 스레드가 쓰므로 나눠 쥔다.
#[derive(Clone, Default)]
pub(crate) struct CursorShapeInbox(std::sync::Arc<std::sync::Mutex<Option<gpv_remote_core::flv::FlvCursorShape>>>);

impl CursorShapeInbox {
    pub(crate) fn put(&self, shape: gpv_remote_core::flv::FlvCursorShape) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(shape);
    }

    fn take(&self) -> Option<gpv_remote_core::flv::FlvCursorShape> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// 인코더가 낸 액세스 유닛(Annex B)을 FLV 로 쓴다 — 첫 SPS/PPS 로 파일 머리 + avcC 태그를 한 번, 그 뒤로는 프레임 태그만.
/// 커서 모양은 script 태그로 프레임 태그 바로 앞, 같은 쓰기에 끼운다 — 새 실행의 첫 조각이 파일 머리로 시작한다는 계약(net 이 실행을
/// 그것으로 가른다)을 깨지 않는다.
pub(crate) struct FlvStreamWriter<W: std::io::Write> {
    output: W,
    wrote_config: bool,
    cursor_shapes: CursorShapeInbox,
}

impl<W: std::io::Write> FlvStreamWriter<W> {
    pub(crate) fn new(output: W) -> Self {
        Self { output, wrote_config: false, cursor_shapes: CursorShapeInbox::default() }
    }

    pub(crate) fn cursor_shape_inbox(&self) -> CursorShapeInbox {
        self.cursor_shapes.clone()
    }

    /// 빈 유닛(건너뛴 장)은 아무것도 쓰지 않는다. Err(code) = 그 종료 코드로 끝낸다 — 파이프가 닫힌 것은 `CAPTURE_EXIT_OK`.
    pub(crate) fn write_access_unit(&mut self, annexb: &[u8], ts_ms: u32) -> Result<(), i32> {
        use gpv_remote_core::avc::{annexb_access_unit_to_avcc, avcc_from_parameter_sets};
        use gpv_remote_core::flv::{flv_avc_config_tag, flv_avc_frame_tag, flv_file_header};
        use gpv_remote_core::wire::VIDEO_FRAME_MAX_BYTES;

        let unit = annexb_access_unit_to_avcc(annexb);
        let mut chunk = Vec::new();
        if !self.wrote_config {
            match (&unit.sps, &unit.pps) {
                (Some(sps), Some(pps)) => {
                    let Some(avcc) = avcc_from_parameter_sets(sps, pps) else {
                        agent_log!("capture: the encoder's SPS ({} bytes) and PPS ({} bytes) do not fit an avcC", sps.len(), pps.len());
                        return Err(CAPTURE_EXIT_ENCODE_FAILED);
                    };
                    chunk = flv_file_header();
                    chunk.extend(flv_avc_config_tag(&avcc));
                    self.wrote_config = true;
                }
                _ if unit.avcc_frame.is_empty() => return Ok(()),
                _ => {
                    agent_log!("capture: the encoder's first frame carries no SPS/PPS");
                    return Err(CAPTURE_EXIT_ENCODE_FAILED);
                }
            }
        }
        if unit.avcc_frame.len() > VIDEO_FRAME_MAX_BYTES {
            // net 의 FLV 파서가 이 태그에서 스트림을 끊는다 — 보내지 않고 끝내 감독 루프가 다시 띄우게 한다.
            agent_log!("capture: an encoded frame of {} bytes exceeds the {VIDEO_FRAME_MAX_BYTES} byte limit", unit.avcc_frame.len());
            return Err(CAPTURE_EXIT_ENCODE_FAILED);
        }
        if !unit.avcc_frame.is_empty() {
            if let Some(shape) = self.cursor_shapes.take() {
                match gpv_remote_core::flv::flv_cursor_shape_tag(&shape, ts_ms) {
                    Some(tag) => chunk.extend(tag),
                    None => agent_log!("capture: a cursor shape {shape:?} does not fit the tag limits; not sent"),
                }
            }
            chunk.extend(flv_avc_frame_tag(unit.keyframe, ts_ms, &unit.avcc_frame));
        }
        if chunk.is_empty() {
            return Ok(());
        }
        // Rust 의 stdout 은 파이프여도 줄 단위로 모은다 — 프레임마다 밀어내야 감독 루프의 첫 프레임 기한 안에 닿는다.
        // 쓰기가 실패하면(부모가 파이프를 닫음) 조용히 정상 끝이다.
        self.output.write_all(&chunk).and_then(|()| self.output.flush()).map_err(|_| CAPTURE_EXIT_OK)
    }
}

/// CPU 의 BGRA 를 받는 H.264 인코더 — Windows 의 MF 소프트웨어 MFT · macOS 의 VideoToolbox 가 구현하고 `run_bgra_capture` 가 쓴다.
/// 하드웨어 MFT(`h264_mf_windows`)는 GPU 텍스처를 받고 출력을 스스로 써서 모양이 달라 여기 들지 않는다.
pub(crate) trait BgraH264Encoder {
    /// `bgra` = 내보낼 크기의 BGRA 한 장(행 간격 = 폭 × 4). 돌려주는 것은 그 장의 Annex B 접근 단위 — 비어 있으면 이 장은 나가지 않았다
    /// (레이트 컨트롤이 건너뜀). `ts_ms` 는 실행 시작부터의 캡쳐 시각이다.
    fn encode_bgra(&mut self, bgra: &[u8], ts_ms: u32) -> Result<&[u8], String>;

    /// 마지막으로 `encode_bgra` 에 넣은 그림을 다시 인코딩한다(정지 직후 화질 보정 장 — `SoftwareStillRefine`).
    fn encode_last_picture(&mut self, ts_ms: u32) -> Result<&[u8], String>;
}

/// `request.encoder` 의 BGRA 인코더를 연다 — 원본을 연 뒤에 부른다. Err = 종료 코드.
/// Windows · macOS 밖에는 BGRA 를 받는 H.264 인코더가 없다 — 그 빌드에서는 모든 갈래가 `CAPTURE_EXIT_NOT_IN_THIS_BUILD` 로 끝난다.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos", feature = "fake-agent")), allow(dead_code))]
#[cfg_attr(not(any(windows, target_os = "macos")), allow(unused_variables, unreachable_code))]
fn open_bgra_h264_encoder(request: &NativeCaptureArgs) -> Result<Box<dyn BgraH264Encoder>, i32> {
    let (width, height, fps, max_kbps) = (request.width, request.height, request.fps, request.max_kbps);
    let opened: Result<Box<dyn BgraH264Encoder>, String> = match request.encoder {
        #[cfg(windows)]
        NativeCaptureEncoder::MfSoftware => crate::h264_mf_software_windows::MfSoftwareH264Encoder::open(width, height, fps, max_kbps).map(|encoder| Box::new(encoder) as _),
        #[cfg(target_os = "macos")]
        NativeCaptureEncoder::VideoToolbox => crate::h264_videotoolbox_macos::VideoToolboxH264Encoder::open(width, height, fps, max_kbps).map(|encoder| Box::new(encoder) as _),
        other => {
            agent_log!("capture: encoder {} does not take BGRA frames in this build", other.name());
            return Err(CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        }
    };
    opened.map_err(|problem| {
        agent_log!("capture: {problem}");
        CAPTURE_EXIT_ENCODER_OPEN_FAILED
    })
}

/// BGRA 원본을 `encoder` 로 인코딩해 FLV 로 낸다. 한 장을 청한 뒤 1/fps 가 지나기 전에는 다음 장을 청하지 않는다.
pub(crate) fn run_bgra_capture(source: &mut dyn CaptureBgraSource, request: &NativeCaptureArgs, encoder: &mut dyn BgraH264Encoder, output: impl std::io::Write) -> i32 {
    use std::time::{Duration, Instant};

    let mut writer = FlvStreamWriter::new(output);
    let cursor_shapes = writer.cursor_shape_inbox();
    let frame_interval = Duration::from_secs(1) / request.fps;
    let started = Instant::now();
    let mut next_request = started;
    let mut stats = CaptureLoopStats::new(started);
    let mut frame_log = CaptureFrameLog::from_env(request, started, None);
    let mut refine = SoftwareStillRefine::new(request.fps, request.max_kbps);
    loop {
        // 간격은 한 장을 청하기 시작한 시각부터 센다 — 돌아온 뒤부터 세면 긁는 시간(X11 약 5ms)만큼 주기가 늘어 30fps 요청이 27fps 가
        // 됐다(N3 실측). 한 장이 간격보다 오래 걸렸으면 밀린 장을 몰아 내지 않고 지금부터 다시 센다. 원본이 None 을 돌려줘도 다음
        // 요청은 이 시각을 기다리므로 바쁜 루프가 되지 않는다.
        let now = Instant::now();
        let request_started = if next_request > now {
            std::thread::sleep(next_request - now);
            next_request
        } else {
            now
        };
        next_request = request_started + frame_interval;
        if let Some(line) = stats.report_if_due(Instant::now()) {
            agent_log!("capture: {line}");
        }
        let capture_started = Instant::now();
        // 보정 장이 남았으면 이 눈금에서 변화를 한 번만 보고(원본이 기다리지 않게) 없으면 마지막 그림을 다시 넣는다(`SoftwareStillRefine`).
        let wait_until = if refine.wants_refine() { capture_started } else { capture_started + Duration::from_secs(1) };
        let bgra = match source.next_frame(wait_until) {
            Ok(Some(bgra)) => bgra,
            Ok(None) if refine.wants_refine() => {
                let ts_ms = started.elapsed().as_millis() as u32;
                let encode_started = Instant::now();
                let annexb = match encoder.encode_last_picture(ts_ms) {
                    Ok(annexb) => annexb,
                    Err(problem) => {
                        agent_log!("capture: {problem}");
                        return CAPTURE_EXIT_ENCODE_FAILED;
                    }
                };
                refine.on_refine_frame();
                stats.on_refine_output(annexb.len());
                // 보정 장도 FLV 로 나가 뷰어가 풀고 그린다 — 기록에서 빠지면 벤치의 세 셈(host · decoded · painted)이 어긋난다
                frame_log.on_refine_frame(ts_ms, encode_started.elapsed(), annexb.len());
                if let Err(code) = writer.write_access_unit(annexb, ts_ms) {
                    return code;
                }
                continue;
            }
            Ok(None) => {
                stats.on_unchanged();
                continue;
            }
            Err(code) => return code,
        };
        let capture_took = capture_started.elapsed();
        // FLV 타임스탬프는 32비트 ms 다 — 49일 뒤에는 되돌아간다(파서도 같은 폭이다).
        let ts_ms = started.elapsed().as_millis() as u32;
        let encode_started = Instant::now();
        let annexb = match encoder.encode_bgra(bgra, ts_ms) {
            Ok(annexb) => annexb,
            Err(problem) => {
                agent_log!("capture: {problem}");
                return CAPTURE_EXIT_ENCODE_FAILED;
            }
        };
        let encode_took = encode_started.elapsed();
        stats.on_frame(capture_took, encode_took, Some(annexb.len()));
        frame_log.on_frame(ts_ms, capture_took, encode_took, annexb.len(), None, false, source.shown_picture_changed_at(), None);
        refine.on_real_frame(annexb.len());
        if let Some(shape) = source.take_cursor_shape() {
            cursor_shapes.put(shape);
        }
        if let Err(code) = writer.write_access_unit(annexb, ts_ms) {
            return code;
        }
    }
}

/// 소프트웨어 경로의 정지 직후 보정 장 수. 2026-12-09 1080p · 1440p 글자 문서 스크롤 2초 뒤 같은 그림 반복(§8 표 8 — 그때의 소프트웨어 인코더): 상한에 눌린 조건
/// (30fps 4000k · 15fps 1500k 의 54px)은 레이트 컨트롤이 움직임 마지막 장을 건너뛰어 화면에 앞 그림이 남고, 다시 넣으면 그 그림이 나온
/// 뒤 +3.4~+6.8dB 오른다 — 마지막으로 바이트가 나온 장이 늦게는 +36장(1440p 15fps). 그 뒤는 13B 짜리 건너뛴 장뿐이다.
const SOFTWARE_STILL_REFINE_FRAMES: u32 = 40;
/// 실제 장의 출력이 장당 예산(상한 / fps)의 이 분의 일 이상이면 "눌렸다"로 본다 — 하드웨어 경로(`DXGI_STILL_REFINE_HEAVY_DIVISOR`)와 같은 기준.
const SOFTWARE_STILL_REFINE_HEAVY_DIVISOR: u64 = 4;

/// 정지 직후 화질 보정 장을 몇 장 더 넣을지(하드웨어 경로의 `DxgiStillRefine` 과 같은 규칙). BGRA 인코더는 한 장 넣고 그 장을 받으므로
/// 출력 크기를 넣은 장마다 곧바로 안다. 하드웨어와 다른 점 하나: 레이트 컨트롤이 실제 장을 건너뛰면(빈 출력) 그 그림은 뷰어에 가지 않았다 — 눌린 것으로 보고
/// 채운다. 보정 장의 출력은 아무리 커도 채우지 않고, 가벼운 실제 장(깜빡이는 커서)은 남은 수를 그대로 둔다.
#[derive(Debug)]
pub(crate) struct SoftwareStillRefine {
    remaining: u32,
    heavy_bytes: usize,
}

impl SoftwareStillRefine {
    pub(crate) fn new(fps: u32, max_kbps: u32) -> Self {
        let frame_budget = u64::from(max_kbps) * 1000 / 8 / u64::from(fps.max(1));
        Self { remaining: 0, heavy_bytes: (frame_budget / SOFTWARE_STILL_REFINE_HEAVY_DIVISOR) as usize }
    }

    pub(crate) fn on_real_frame(&mut self, bytes: usize) {
        if bytes == 0 || bytes >= self.heavy_bytes {
            self.remaining = SOFTWARE_STILL_REFINE_FRAMES;
        }
    }

    pub(crate) fn on_refine_frame(&mut self) {
        self.remaining = self.remaining.saturating_sub(1);
    }

    pub(crate) fn wants_refine(&self) -> bool {
        self.remaining > 0
    }
}

/// 하드웨어 루프의 다음 캡쳐 시각. 눈금은 고정 간격으로 나아간다 — 잡은 시각부터 다시 세면 장마다 잡기 + 인코딩(1~2ms)만큼 주기가
/// 밀려 60Hz 화면에서 몇 장에 한 번씩 수직 동기를 건너뛰었다(2026-12-08 실사용 로그: 1080p 60fps 요청이 54~57fps). 한 간격 넘게
/// 늦었을 때만(멈춘 화면 · 느린 인코더 뒤) 잡은 시각부터 다시 센다 — 밀린 장을 몰아 내지 않는다.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn next_capture_due(due: std::time::Instant, captured_at: std::time::Instant, frame_interval: std::time::Duration) -> std::time::Instant {
    if captured_at > due + frame_interval {
        captured_at + frame_interval
    } else {
        due + frame_interval
    }
}

/// 원격이 "느리다"를 호스트 쪽에서 가르는 숫자(2026-12-03 — AnyDesk 보다 느리다는 사용자 보고). 낸 장 수(fps)가 요청 fps 에
/// 못 미치면 긁기 · 인코딩이 병목이고, 다 내는데 뷰어가 느리면 망 · 뷰어 쪽이다. 화면이 안 바뀐 장은 따로 센다.
const CAPTURE_STATS_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

pub(crate) struct CaptureLoopStats {
    since: std::time::Instant,
    frames: u32,
    unchanged: u32,
    /// 하드웨어 루프의 정지 직후 화질 보정 장(같은 그림을 다시 넣은 장) — 낸 장(fps)에 섞지 않는다.
    refine: u32,
    capture_total: std::time::Duration,
    capture_max: std::time::Duration,
    encode_total: std::time::Duration,
    encode_max: std::time::Duration,
    /// 하드웨어 인코더는 출력을 직접 쓴다 — 그 경로에서는 None.
    bytes: Option<u64>,
}

impl CaptureLoopStats {
    pub(crate) fn new(since: std::time::Instant) -> Self {
        Self { since, frames: 0, unchanged: 0, refine: 0, capture_total: Default::default(), capture_max: Default::default(), encode_total: Default::default(), encode_max: Default::default(), bytes: None }
    }

    pub(crate) fn on_unchanged(&mut self) {
        self.unchanged += 1;
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn on_refine(&mut self) {
        self.refine += 1;
    }

    /// 소프트웨어 루프의 보정 장 — 그 경로는 출력 바이트를 알아 kbps 에 넣는다(하드웨어는 `on_refine`).
    pub(crate) fn on_refine_output(&mut self, bytes: usize) {
        self.refine += 1;
        self.bytes = Some(self.bytes.unwrap_or(0) + bytes as u64);
    }

    pub(crate) fn on_frame(&mut self, capture: std::time::Duration, encode: std::time::Duration, bytes: Option<usize>) {
        self.frames += 1;
        self.capture_total += capture;
        self.capture_max = self.capture_max.max(capture);
        self.encode_total += encode;
        self.encode_max = self.encode_max.max(encode);
        if let Some(bytes) = bytes {
            self.bytes = Some(self.bytes.unwrap_or(0) + bytes as u64);
        }
    }

    /// 주기가 찼으면 한 줄을 돌려주고 새로 센다. 한 장도 안 낸 주기(화면이 멈춰 있음)는 알리지 않는다 — 보정 장만 나간 주기도 그렇다:
    /// 보정 장은 실제 변화 장 뒤 1초 남짓에만 나가므로 그런 주기는 움직임이 주기 끝에 멎었을 때뿐이고, 그 수는 앞 주기의 숫자로 충분하다.
    pub(crate) fn report_if_due(&mut self, now: std::time::Instant) -> Option<String> {
        let elapsed = now.saturating_duration_since(self.since);
        if elapsed < CAPTURE_STATS_INTERVAL {
            return None;
        }
        let line = (self.frames > 0).then(|| {
            let secs = elapsed.as_secs_f64();
            let avg_ms = |total: std::time::Duration| total.as_secs_f64() * 1000.0 / f64::from(self.frames);
            format!(
                "stats {:.1}s: sent {:.1} fps ({} frames, {} unchanged), grab avg {:.1} ms max {:.1} ms, encode avg {:.1} ms max {:.1} ms, {}{}",
                secs,
                f64::from(self.frames) / secs,
                self.frames,
                self.unchanged,
                avg_ms(self.capture_total),
                self.capture_max.as_secs_f64() * 1000.0,
                avg_ms(self.encode_total),
                self.encode_max.as_secs_f64() * 1000.0,
                self.bytes.map_or_else(|| "kbps unknown".to_owned(), |bytes| format!("{:.0} kbps", bytes as f64 * 8.0 / secs / 1000.0)),
                if self.refine > 0 { format!(", {} refine", self.refine) } else { String::new() },
            )
        });
        *self = Self::new(now);
        line
    }
}

/// 원격 초당 장 수 벤치(`tests/bench/remote-fps.mjs`)가 흉내 낼 PC 의 논리 프로세서 수(가짜 도우미 빌드에서만 읽는다).
#[cfg(feature = "fake-agent")]
const FAKE_LOGICAL_CPUS_ENV: &str = "GPV_REMOTE_FAKE_LOGICAL_CPUS";
/// 같은 벤치의 장마다 기록이 갈 폴더 — 캡쳐 자식마다 `capture-<pid>.jsonl`.
#[cfg(feature = "fake-agent")]
const FAKE_FRAME_LOG_ENV: &str = "GPV_REMOTE_FAKE_FRAME_LOG";

/// 인코더 스레드 수를 정하는 곳은 전부 이것을 본다. Windows 의 `available_parallelism` 은 프로세스 선호도를 보지 않는다(GetSystemInfo) —
/// 벤치가 호스트 프로세스를 코어 4개에 묶어도 이 PC 의 24코어 몫으로 스레드를 띄워 서로 다툰다(코어보다 많으면 파면 진행이 크게
/// 느려진다 — `gpv_screen_codec` 의 `ScreenEncoder::new_with_columns` 주석, 2026-12-17). 그래서 벤치는 흉내 낼 PC 의 수를 따로 준다.
pub(crate) fn host_logical_cpus() -> usize {
    #[cfg(feature = "fake-agent")]
    if let Some(cpus) = std::env::var(FAKE_LOGICAL_CPUS_ENV).ok().and_then(|text| text.trim().parse::<usize>().ok()).filter(|cpus| (1..=1024).contains(cpus)) {
        return cpus;
    }
    std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
}

/// 벤치용 장마다 한 줄(JSON) — 10초 묶음(`CaptureLoopStats`)으로는 분포를 못 본다. 가짜 도우미 빌드에서 `GPV_REMOTE_FAKE_FRAME_LOG` 를
/// 줬을 때만 열린다. 출하 빌드에서는 늘 비어 있다. 화면 내용은 적지 않는다 — 시각 · 크기 · 바이트 수만(§11.6).
/// 쓰기가 실패하면 한 번 알리고 기록만 그만둔다 — 벤치의 기록 때문에 캡쳐가 멈추면 안 된다.
pub(crate) struct CaptureFrameLog {
    file: Option<std::fs::File>,
    /// FLV 타임스탬프 0 — `chg` 를 같은 기준(ms)으로 적는다.
    started: std::time::Instant,
}

impl CaptureFrameLog {
    /// 첫 줄은 이 실행의 인자와 시각 기준 — `startUnixMs` 는 `started`(FLV 타임스탬프 0)의 유닉스 시각(ms)이다. 같은 PC 의 뷰어가
    /// `performance.timeOrigin + performance.now()` 와 빼서 캡쳐 → 그리기 지연을 잰다.
    #[cfg_attr(not(feature = "fake-agent"), allow(unused_variables))]
    pub(crate) fn from_env(request: &NativeCaptureArgs, started: std::time::Instant, threads: Option<usize>) -> Self {
        #[cfg(feature = "fake-agent")]
        if let Some(dir) = std::env::var_os(FAKE_FRAME_LOG_ENV) {
            let path = std::path::Path::new(&dir).join(format!("capture-{}.jsonl", std::process::id()));
            let start_unix_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64() * 1000.0) - started.elapsed().as_secs_f64() * 1000.0;
            let head = serde_json::json!({
                "encoder": request.encoder.name(), "width": request.width, "height": request.height, "fps": request.fps,
                "maxKbps": request.max_kbps, "threads": threads, "logicalCpus": host_logical_cpus(), "startUnixMs": start_unix_ms,
            });
            let file = match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                Ok(file) => Some(file),
                Err(error) => {
                    agent_log!("capture: the frame log {} could not be opened: {error}", path.display());
                    None
                }
            };
            let mut log = Self { file, started };
            log.write_line(&head.to_string());
            return log;
        }
        Self { file: None, started }
    }

    /// `ts_ms` = 그 장의 FLV 타임스탬프. H.264 루프는 긁은 뒤, gsc 루프는 긁기 전에 찍는다 — 벤치가 `grab` 으로 맞춘다.
    /// `changed` = 원본에서 그 그림이 바뀐 시각(`shown_picture_changed_at`) — `chg`(started 기준 ms)로 적고, 벤치는 지연을 여기서 잰다.
    /// `window` = 그 장을 내기 직전 요청의 창(`up_to − drawn`, gsc 만) — 벤치가 "요청 창이 막는가"를 가른다.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_frame(&mut self, ts_ms: u32, grab: std::time::Duration, encode: std::time::Duration, bytes: usize, quality: Option<u8>, reset: bool, changed: Option<std::time::Instant>, window: Option<u32>) {
        if self.file.is_none() {
            return;
        }
        let quality = quality.map_or_else(|| "null".to_owned(), |quality| quality.to_string());
        let changed = changed.map_or_else(|| "null".to_owned(), |at| format!("{:.3}", at.saturating_duration_since(self.started).as_secs_f64() * 1000.0));
        let window = window.map_or_else(|| "null".to_owned(), |window| window.to_string());
        self.write_line(&format!(
            r#"{{"ts":{ts_ms},"grab":{:.3},"enc":{:.3},"bytes":{bytes},"q":{quality},"reset":{reset},"chg":{changed},"win":{window}}}"#,
            grab.as_secs_f64() * 1000.0,
            encode.as_secs_f64() * 1000.0
        ));
    }

    /// 소프트웨어 경로의 정지 보정 장 — 원본은 그대로고 마지막 그림을 다시 넣었다. 긁지 않았으니 `grab` 0, 바뀐 때가 없으니 `chg` null.
    pub(crate) fn on_refine_frame(&mut self, ts_ms: u32, encode: std::time::Duration, bytes: usize) {
        if self.file.is_none() {
            return;
        }
        self.write_line(&format!(r#"{{"ts":{ts_ms},"grab":0,"enc":{:.3},"bytes":{bytes},"q":null,"reset":false,"chg":null,"refine":true}}"#, encode.as_secs_f64() * 1000.0));
    }

    fn write_line(&mut self, line: &str) {
        use std::io::Write;
        let Some(file) = self.file.as_mut() else { return };
        // 한 줄 = 쓰기 한 번 — 감독 루프가 자식을 죽여도 쓴 줄은 남는다(버퍼에 들고 있지 않는다)
        if let Err(error) = file.write_all(format!("{line}\n").as_bytes()) {
            agent_log!("capture: the frame log stopped: {error}");
            self.file = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(feature = "fake-agent", any(windows, target_os = "macos")))]
    use std::io::{self, Write};
    #[cfg(all(feature = "fake-agent", any(windows, target_os = "macos")))]
    use std::time::{Duration, Instant};

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_frame_log_carries_when_the_picture_changed_and_marks_refine_frames() {
        use std::time::{Duration, Instant};
        let path = std::env::temp_dir().join(format!("gpv-frame-log-test-{}.jsonl", std::process::id()));
        let started = Instant::now();
        let mut log = CaptureFrameLog { file: Some(std::fs::File::create(&path).unwrap()), started };
        log.on_frame(40, Duration::from_millis(3), Duration::from_millis(7), 900, Some(60), false, Some(started + Duration::from_micros(33_333)), Some(3));
        log.on_frame(80, Duration::from_millis(3), Duration::from_millis(7), 900, None, true, None, None);
        log.on_refine_frame(120, Duration::from_millis(2), 40);
        drop(log);
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(lines[0]["chg"].as_f64(), Some(33.333));
        assert_eq!((lines[0]["q"].as_u64(), lines[0]["refine"].as_bool(), lines[0]["win"].as_u64()), (Some(60), None, Some(3)));
        assert!(lines[1]["chg"].is_null() && lines[1]["reset"] == true && lines[1]["win"].is_null());
        assert_eq!((lines[2]["ts"].as_u64(), lines[2]["grab"].as_f64(), lines[2]["refine"].as_bool()), (Some(120), Some(0.0), Some(true)));
        assert!(lines[2]["chg"].is_null());
    }

    #[test]
    fn capture_stats_report_once_per_interval_and_skip_still_screens() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut stats = CaptureLoopStats::new(start);
        for _ in 0..100 {
            stats.on_frame(Duration::from_millis(5), Duration::from_millis(15), Some(12_500));
        }
        stats.on_unchanged();
        assert_eq!(stats.report_if_due(start + Duration::from_secs(9)), None);
        let line = stats.report_if_due(start + CAPTURE_STATS_INTERVAL).unwrap();
        assert!(line.contains("sent 10.0 fps (100 frames, 1 unchanged)") && line.contains("grab avg 5.0 ms") && line.contains("encode avg 15.0 ms") && line.ends_with("1000 kbps"), "{line}");
        // 멈춘 화면의 주기는 알리지 않는다
        stats.on_unchanged();
        assert_eq!(stats.report_if_due(start + CAPTURE_STATS_INTERVAL * 2), None);
        // 보정 장은 낸 장에 섞지 않고 끝에 따로 적는다
        stats.on_frame(Duration::from_millis(1), Duration::from_millis(2), None);
        for _ in 0..60 {
            stats.on_refine();
        }
        let line = stats.report_if_due(start + CAPTURE_STATS_INTERVAL * 3).unwrap();
        assert!(line.contains("sent 0.1 fps (1 frames, 0 unchanged)") && line.ends_with("kbps unknown, 60 refine"), "{line}");
        // 보정 장만 나간 주기도 알리지 않는다
        stats.on_refine();
        assert_eq!(stats.report_if_due(start + CAPTURE_STATS_INTERVAL * 4), None);
    }

    #[test]
    fn software_still_refine_follows_only_heavy_or_skipped_real_frames() {
        // 30fps 4000k: 장당 16666B, 문턱 4166B
        let mut refine = SoftwareStillRefine::new(30, 4_000);
        assert!(!refine.wants_refine(), "nothing before the first frame");
        // 가벼운 실제 장(깜빡이는 커서)은 채우지 않는다
        refine.on_real_frame(400);
        assert!(!refine.wants_refine());
        // 레이트 컨트롤이 건너뛴 실제 장 → 그 그림이 뷰어에 없다, 채운다
        refine.on_real_frame(0);
        assert!(refine.wants_refine());
        // 무거운 실제 장 → 다시 가득, 그 뒤 가벼운 실제 장은 남은 수를 그대로 둔다
        refine.on_refine_frame();
        refine.on_real_frame(4_166);
        refine.on_real_frame(1_000);
        let mut sent = 0;
        while refine.wants_refine() {
            // 보정 장의 출력 크기는 규칙에 들어가지 않는다 — 몇 장이든 정해진 수만큼만
            refine.on_refine_frame();
            sent += 1;
        }
        assert_eq!(sent, SOFTWARE_STILL_REFINE_FRAMES);
        refine.on_refine_frame();
        assert!(!refine.wants_refine(), "does not wrap below zero");
        // 15fps 1500k: 장당 12500B, 문턱 3125B
        let mut refine = SoftwareStillRefine::new(15, 1_500);
        refine.on_real_frame(3_124);
        assert!(!refine.wants_refine());
        refine.on_real_frame(3_125);
        assert!(refine.wants_refine());
    }

    #[test]
    fn the_capture_due_time_keeps_its_grid_unless_a_whole_interval_late() {
        use std::time::{Duration, Instant};
        let interval = Duration::from_secs(1) / 60;
        let start = Instant::now();
        // 제때 · 조금 늦게 잡았다 → 눈금 그대로
        assert_eq!(next_capture_due(start, start, interval), start + interval);
        assert_eq!(next_capture_due(start, start + Duration::from_millis(2), interval), start + interval);
        // 꼭 한 간격 늦음까지는 눈금 그대로다(다음 눈금 = 지금 — 곧바로 다음 장을 잡는다)
        assert_eq!(next_capture_due(start, start + interval, interval), start + interval);
        // 한 간격 넘게 늦었다(멈춘 화면 뒤) → 잡은 시각부터 다시
        let late = start + interval + Duration::from_millis(1);
        assert_eq!(next_capture_due(start, late, interval), late + interval);
        // 60장을 장마다 2ms 늦게 잡아도 밀림이 쌓이지 않는다
        let mut due = start;
        for _ in 0..59 {
            due = next_capture_due(due, due + Duration::from_millis(2), interval);
        }
        assert_eq!(due, start + interval * 59);
    }

    #[test]
    fn arguments_round_trip_through_the_child_command_line() {
        let requests = [
            NativeCaptureArgs { source: NativeCaptureSource::TestPattern, encoder: NativeCaptureEncoder::MfSoftware, width: 1280, height: 720, fps: 30, max_kbps: 4000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: ScreenCodecProfile::Screen },
            NativeCaptureArgs {
                source: NativeCaptureSource::Dxgi { adapter_index: 1, output_index: 2 },
                encoder: NativeCaptureEncoder::MfHardware,
                width: 2560,
                height: 1080,
                fps: 60,
                max_kbps: 8000,
                source_fd: None,
                no_cursor: false,
                threads: None,
                columns: None,
                window_extra: 0,
                codec_profile: ScreenCodecProfile::Screen,
            },
            NativeCaptureArgs {
                source: NativeCaptureSource::X11 { left: 1920, top: 0, width: 2560, height: 1440 },
                encoder: NativeCaptureEncoder::ScreenCodec,
                width: 1280,
                height: 720,
                fps: 15,
                max_kbps: 1500,
                source_fd: None,
                no_cursor: true,
                threads: Some(4),
                columns: Some(2),
                window_extra: 1,
                codec_profile: ScreenCodecProfile::Video,
            },
            NativeCaptureArgs { source: NativeCaptureSource::MacDisplay { display_id: 69734662 }, encoder: NativeCaptureEncoder::ScreenCodec, width: 2560, height: 1662, fps: 60, max_kbps: 8000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: ScreenCodecProfile::Screen },
            NativeCaptureArgs { source: NativeCaptureSource::PipeWire { node_id: 63 }, encoder: NativeCaptureEncoder::ScreenCodec, width: 1600, height: 900, fps: 60, max_kbps: 8000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: ScreenCodecProfile::Screen },
            NativeCaptureArgs { source: NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 0 }, encoder: NativeCaptureEncoder::MfSoftware, width: 2560, height: 1440, fps: 30, max_kbps: 4000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: ScreenCodecProfile::Screen },
            NativeCaptureArgs { source: NativeCaptureSource::MacDisplay { display_id: 1 }, encoder: NativeCaptureEncoder::VideoToolbox, width: 2218, height: 1440, fps: 30, max_kbps: 8000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: ScreenCodecProfile::Screen },
            // gsc 는 홀수 크기를 그대로 받는다
            NativeCaptureArgs { source: NativeCaptureSource::Dxgi { adapter_index: 0, output_index: 1 }, encoder: NativeCaptureEncoder::ScreenCodec, width: 1366, height: 767, fps: 60, max_kbps: 8000, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: ScreenCodecProfile::Screen },
        ];
        for request in requests {
            let line = request.to_child_args();
            assert_eq!(line[0], NATIVE_CAPTURE_ARG);
            assert_eq!(parse_native_capture_args(&line[1..]), Ok(request), "{line:?}");
        }
        assert_eq!(
            requests[1].to_child_args().join(" "),
            "--capture --source dxgi:1:2 --encoder mf-hw --size 2560x1080 --fps 60 --max-kbps 8000"
        );
        assert_eq!(requests[2].to_child_args()[2], "x11:1920,0,2560x1440");
        // gsc 의 스레드 몫 · 기둥 수 · 요청 창 보정 · 스트림 프로필은 상한 뒤 · `--no-cursor` 앞이다 — SYSTEM 캡쳐의 정규형 검사가 이 자리를 본다
        assert_eq!(requests[2].to_child_args().join(" "), "--capture --source x11:1920,0,2560x1440 --encoder gsc --size 1280x720 --fps 15 --max-kbps 1500 --threads 4 --columns 2 --window-extra 1 --codec-profile video --no-cursor");
        // 커서를 그리지 않는 실행(§10-P)만 끝에 값 없는 인자가 붙는다 — 어디에 와도 읽는다
        assert_eq!(requests[2].to_child_args().last().map(String::as_str), Some("--no-cursor"));
        assert_eq!(parse_native_capture_args(&args("--no-cursor --source test-pattern --encoder mf-sw --size 1280x720 --fps 30 --max-kbps 4000")), Ok(NativeCaptureArgs { no_cursor: true, ..requests[0] }));
        assert_eq!(requests[3].to_child_args()[2], "macos:69734662");
        assert_eq!(requests[4].to_child_args()[2], "pipewire:63");
        assert_eq!(requests[5].to_child_args().join(" "), "--capture --source dxgi:0:0 --encoder mf-sw --size 2560x1440 --fps 30 --max-kbps 4000");
        assert_eq!(requests[6].to_child_args().join(" "), "--capture --source macos:1 --encoder vt --size 2218x1440 --fps 30 --max-kbps 8000");
        assert_eq!(requests[7].to_child_args().join(" "), "--capture --source dxgi:0:1 --encoder gsc --size 1366x767 --fps 60 --max-kbps 8000");
        // 순서는 상관없다
        assert_eq!(parse_native_capture_args(&args("--fps 30 --max-kbps 4000 --size 1280x720 --encoder mf-sw --source test-pattern")), Ok(requests[0]));
        // 물려받은 fd 는 감독 루프가 띄울 때 끝에 붙인다 — 조립한 줄에는 없다
        assert!(!requests.iter().any(|request| request.to_child_args().iter().any(|arg| arg == "--source-fd")));
        let mut line = requests[4].to_child_args();
        line.extend(["--source-fd".to_string(), "7".to_string()]);
        assert_eq!(parse_native_capture_args(&line[1..]), Ok(NativeCaptureArgs { source_fd: Some(7), ..requests[4] }));
    }

    #[test]
    fn bad_arguments_are_refused_with_the_reason() {
        const FULL: [(&str, &str); 5] = [("--source", "test-pattern"), ("--encoder", "mf-sw"), ("--size", "1280x720"), ("--fps", "30"), ("--max-kbps", "4000")];
        let line_with = |flag: &str, value: &str| -> Vec<String> {
            FULL.iter().flat_map(|&(name, default)| [name, if name == flag { value } else { default }]).map(str::to_string).collect()
        };
        let refused = |line: &[String]| parse_native_capture_args(line).unwrap_err();
        assert_eq!(refused(&line_with("", "")[2..]), "--capture needs --source");
        assert_eq!(refused(&[line_with("", ""), args("--fps 60")].concat()), "--fps was given twice");
        assert_eq!(refused(&[line_with("", ""), args("--verbose 1")].concat()), "unknown argument: --verbose");
        assert_eq!(refused(&[line_with("", ""), args("--fps")].concat()), "--fps needs a value");
        assert_eq!(refused(&[line_with("", ""), args("--source-fd 5 --source-fd 6")].concat()), "--source-fd was given twice");
        assert_eq!(refused(&[line_with("", ""), args("--no-cursor --no-cursor")].concat()), "--no-cursor was given twice");
        // 스레드 몫은 gsc 만 받는다 · 1 ~ 64 · 한 번
        assert_eq!(refused(&[line_with("", ""), args("--threads 4")].concat()), "--threads is only for the gsc encoder");
        let gsc = line_with("--encoder", "gsc");
        assert_eq!(parse_native_capture_args(&[gsc.clone(), args("--threads 64")].concat()).map(|parsed| parsed.threads), Ok(Some(64)));
        assert_eq!(parse_native_capture_args(&gsc).map(|parsed| parsed.threads), Ok(None));
        assert_eq!(refused(&[gsc.clone(), args("--threads 3 --threads 4")].concat()), "--threads was given twice");
        for threads in ["0", "65", "-1", "x"] {
            assert_eq!(refused(&[gsc.clone(), args(&format!("--threads {threads}"))].concat()), format!("--threads {threads:?} is not valid"));
        }
        // 기둥 수도 gsc 만 · 1 ~ 4 · 한 번
        assert_eq!(refused(&[line_with("", ""), args("--columns 2")].concat()), "--columns is only for the gsc encoder");
        assert_eq!(parse_native_capture_args(&[gsc.clone(), args("--columns 4")].concat()).map(|parsed| parsed.columns), Ok(Some(4)));
        assert_eq!(parse_native_capture_args(&gsc).map(|parsed| parsed.columns), Ok(None));
        assert_eq!(refused(&[gsc.clone(), args("--columns 2 --columns 2")].concat()), "--columns was given twice");
        for columns in ["0", "5", "-1", "x"] {
            assert_eq!(refused(&[gsc.clone(), args(&format!("--columns {columns}"))].concat()), format!("--columns {columns:?} is not valid"));
        }
        // 요청 창 보정도 gsc 만 · 1 ~ 3(0 은 싣지 않는 값) · 한 번
        assert_eq!(refused(&[line_with("", ""), args("--window-extra 1")].concat()), "--window-extra is only for the gsc encoder");
        assert_eq!(parse_native_capture_args(&[gsc.clone(), args("--window-extra 3")].concat()).map(|parsed| parsed.window_extra), Ok(3));
        assert_eq!(parse_native_capture_args(&gsc).map(|parsed| parsed.window_extra), Ok(0));
        assert_eq!(refused(&[gsc.clone(), args("--window-extra 1 --window-extra 1")].concat()), "--window-extra was given twice");
        for extra in ["0", "4", "-1", "x"] {
            assert_eq!(refused(&[gsc.clone(), args(&format!("--window-extra {extra}"))].concat()), format!("--window-extra {extra:?} is not valid"));
        }
        // 스트림 프로필도 gsc 만 · 값은 둘(화면 프로필은 싣지 않는 값) · 한 번
        assert_eq!(refused(&[line_with("", ""), args("--codec-profile video")].concat()), "--codec-profile is only for the gsc encoder");
        for (value, profile) in [("video", ScreenCodecProfile::Video), ("large-block", ScreenCodecProfile::LargeBlock)] {
            let line = [gsc.clone(), args(&format!("--codec-profile {value}"))].concat();
            let parsed = parse_native_capture_args(&line).unwrap();
            assert_eq!((parsed.codec_profile, &parsed.to_child_args()[1..]), (profile, &line[..]));
        }
        assert_eq!(parse_native_capture_args(&gsc).map(|parsed| parsed.codec_profile), Ok(ScreenCodecProfile::Screen));
        assert_eq!(refused(&[gsc.clone(), args("--codec-profile video --codec-profile video")].concat()), "--codec-profile was given twice");
        for profile in ["screen", "Video", "1", "gsc2", "gsc3", "largeBlock"] {
            assert_eq!(refused(&[gsc.clone(), args(&format!("--codec-profile {profile}"))].concat()), format!("--codec-profile {profile:?} is not valid"));
        }
        // 0 · 1 · 2 는 표준 입출력이다 — 그것을 PipeWire 연결로 읽으면 프레임 스트림이 깨진다
        for fd in ["2", "-1", "x"] {
            assert_eq!(refused(&[line_with("", ""), args(&format!("--source-fd {fd}"))].concat()), format!("--source-fd {fd:?} is not valid"));
        }
        for (flag, value) in [
            ("--size", "1281x720"),
            ("--size", "1280x719"),
            ("--size", "0x720"),
            ("--size", "1280"),
            ("--fps", "0"),
            ("--max-kbps", "-5"),
            ("--encoder", "x264"),
            ("--source", "dxgi:1"),
            ("--source", "x11:0,0,0x720"),
            ("--source", "screen"),
            ("--source", "macos:main"),
            ("--source", "pipewire:"),
        ] {
            assert_eq!(refused(&line_with(flag, value)), format!("{flag} {value:?} is not valid"));
        }
    }

    #[test]
    fn sources_this_build_lacks_end_with_their_own_code() {
        let line = |source: &str, encoder: &str| args(&format!("--source {source} --encoder {encoder} --size 640x360 --fps 30 --max-kbps 1500"));
        // Windows 에서는 화면을 잡는다(그 시험은 capture_supervisor.rs 의 #[ignore]) — 여기서는 없는 어댑터로 여는 데서 끝나는 것만 본다.
        #[cfg(not(windows))]
        for encoder in ["mf-hw", "mf-sw"] {
            assert_eq!(run_native_capture(&line("dxgi:0:0", encoder)), CAPTURE_EXIT_NOT_IN_THIS_BUILD, "{encoder}");
        }
        #[cfg(windows)]
        for encoder in ["mf-hw", "mf-sw", "gsc"] {
            assert_eq!(run_native_capture(&line("dxgi:99:0", encoder)), CAPTURE_EXIT_SOURCE_OPEN_FAILED, "{encoder}");
        }
        #[cfg(not(windows))]
        assert_eq!(run_native_capture(&line("dxgi:0:0", "gsc")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        // Linux 에서는 화면을 잡는다(그 시험은 tests/x11_capture_process.rs) — 여기서 부르면 테스트의 stdout 에 FLV 를 쏟는다.
        #[cfg(not(target_os = "linux"))]
        assert_eq!(run_native_capture(&line("x11:0,0,640x360", "gsc")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        // macOS 에서는 없는 디스플레이 번호로 여는 데서 끝난다(화면을 잡는 시험은 capture_macos.rs)
        #[cfg(target_os = "macos")]
        for encoder in ["gsc", "vt"] {
            assert_eq!(run_native_capture(&line("macos:4294967290", encoder)), CAPTURE_EXIT_SOURCE_OPEN_FAILED, "{encoder}");
        }
        #[cfg(not(target_os = "macos"))]
        for encoder in ["gsc", "vt"] {
            assert_eq!(run_native_capture(&line("macos:1", encoder)), CAPTURE_EXIT_NOT_IN_THIS_BUILD, "{encoder}");
        }
        // VideoToolbox 는 macOS 에만 있다 — 다른 OS 의 원본과는 묶이지 않는다
        assert_eq!(run_native_capture(&line("dxgi:0:0", "vt")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        // Linux 에서는 물려받은 PipeWire 연결 없이는 띄우지 않는다(화면을 잡는 시험은 desktop_wayland.rs 의 #[ignore])
        #[cfg(target_os = "linux")]
        assert_eq!(run_native_capture(&line("pipewire:63", "gsc")), CAPTURE_EXIT_BAD_ARGS);
        #[cfg(not(target_os = "linux"))]
        assert_eq!(run_native_capture(&line("pipewire:63", "gsc")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        assert_eq!(run_native_capture(&line("test-pattern", "mf-hw")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        #[cfg(not(feature = "fake-agent"))]
        for encoder in ["gsc", "mf-sw", "vt"] {
            assert_eq!(run_native_capture(&line("test-pattern", encoder)), CAPTURE_EXIT_NOT_IN_THIS_BUILD, "{encoder}");
        }
        // 소프트웨어 MFT 는 Windows 에만 · VideoToolbox 는 macOS 에만 있다 — 시험 무늬를 연 뒤 인코더를 열 때 끝난다(stdout 에는 아무것도 쓰지 않는다)
        #[cfg(all(feature = "fake-agent", not(windows)))]
        assert_eq!(run_native_capture(&line("test-pattern", "mf-sw")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        #[cfg(all(feature = "fake-agent", not(target_os = "macos")))]
        assert_eq!(run_native_capture(&line("test-pattern", "vt")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        assert_eq!(run_native_capture(&args("--source test-pattern")), CAPTURE_EXIT_BAD_ARGS);
    }

    /// 부모가 `frames` 장을 받은 뒤 파이프를 닫는다.
    #[cfg(all(feature = "fake-agent", any(windows, target_os = "macos")))]
    struct ClosingPipe {
        written: Vec<u8>,
        writes_left: usize,
    }

    #[cfg(all(feature = "fake-agent", any(windows, target_os = "macos")))]
    impl Write for ClosingPipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.writes_left == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.writes_left -= 1;
            self.written.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// H.264 인코더가 BGRA 를 받는 OS(Windows · macOS)에서만 — Linux 에는 H.264 인코더가 없다.
    #[cfg(all(feature = "fake-agent", any(windows, target_os = "macos")))]
    #[test]
    fn the_test_pattern_streams_flv_the_viewer_accepts_until_the_pipe_closes() {
        #[cfg(windows)]
        the_test_pattern_streams_flv_through(NativeCaptureEncoder::MfSoftware);
        #[cfg(target_os = "macos")]
        the_test_pattern_streams_flv_through(NativeCaptureEncoder::VideoToolbox);
    }

    #[cfg(all(feature = "fake-agent", any(windows, target_os = "macos")))]
    fn the_test_pattern_streams_flv_through(encoder: NativeCaptureEncoder) {
        use gpv_remote_core::avc::{avc_stream_shape, check_avcc_frame_carries_no_parameter_sets};
        use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
        const FPS: u32 = 30;
        let (width, height) = (640, 360);
        let request = NativeCaptureArgs { source: NativeCaptureSource::TestPattern, encoder, width, height, fps: FPS, max_kbps: 1500, source_fd: None, no_cursor: false, threads: None, columns: None, window_extra: 0, codec_profile: ScreenCodecProfile::Screen };
        let mut source = crate::capture_test_pattern::TestPatternSource::new(width, height);
        let mut pipe = ClosingPipe { written: Vec::new(), writes_left: 10 };
        let started = Instant::now();
        let mut encoder = open_bgra_h264_encoder(&request).unwrap();
        assert_eq!(run_bgra_capture(&mut source, &request, encoder.as_mut(), &mut pipe), CAPTURE_EXIT_OK);
        // 열 번의 쓰기는 fps 간격이다 — 인코더가 낼 수 있는 만큼 쏟아내지 않는다
        assert!(started.elapsed() >= Duration::from_millis(9 * 1000 / u64::from(FPS) - 20), "{:?}: {:?}", request.encoder, started.elapsed());

        let mut parser = FlvVideoParser::new();
        parser.feed(&pipe.written);
        let mut items = Vec::new();
        while let Some(item) = parser.next_item().unwrap() {
            items.push(item);
        }
        let FlvVideoItem::AvcConfig(avcc) = &items[0] else { panic!("the first tag is not the avcC: {:?}", items[0]) };
        let shape = avc_stream_shape(avcc).unwrap();
        assert_eq!((shape.picture.width, shape.picture.height), (width, height));
        // 커서 모양은 첫 프레임 바로 앞에 한 번만 온다
        assert!(items[1] == FlvVideoItem::CursorShape(crate::capture_test_pattern::test_pattern_cursor_shape()), "{:?}", items[1]);
        let frames: Vec<_> = items[2..].iter().map(|item| match item {
            FlvVideoItem::Frame { keyframe, ts_ms, data } => (*keyframe, *ts_ms, data),
            FlvVideoItem::AvcConfig(_) | FlvVideoItem::ScreenConfig(_) => panic!("a second stream head"),
            FlvVideoItem::CursorShape(_) => panic!("a second cursor shape"),
        }).collect();
        assert!(frames.len() >= 9, "{:?}: {} frames", request.encoder, frames.len());
        assert!(frames[0].0 && frames[1..].iter().all(|frame| !frame.0), "{:?}: only the first frame is an IDR", request.encoder);
        assert!(frames.windows(2).all(|pair| pair[0].1 < pair[1].1), "timestamps go up");
        for (_, _, data) in &frames {
            check_avcc_frame_carries_no_parameter_sets(data, shape.nal_length_bytes).unwrap();
        }
    }

    /// 쓰기가 늘 실패하는 출력 — 부모가 파이프를 닫은 뒤.
    struct BrokenOutput;

    impl std::io::Write for BrokenOutput {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_flv_writer_writes_the_head_once_skips_empty_units_and_ends_quietly_on_a_closed_pipe() {
        use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
        // SPS · PPS · IDR 조각 하나, 그리고 SPS/PPS 없는 P 조각
        let idr: &[u8] = &[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0xda, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00];
        let p_frame: &[u8] = &[0, 0, 0, 1, 0x41, 0x9a, 0x02, 0x04];
        let mut writer = FlvStreamWriter::new(Vec::new());
        assert_eq!(writer.write_access_unit(&[], 0), Ok(()));
        assert!(writer.output.is_empty(), "an empty unit before the head writes nothing");
        assert_eq!(writer.write_access_unit(idr, 0), Ok(()));
        assert_eq!(&writer.output[..3], b"FLV");
        let after_head = writer.output.len();
        assert_eq!(writer.write_access_unit(&[], 33), Ok(()));
        assert_eq!(writer.output.len(), after_head, "an empty unit writes nothing");
        assert_eq!(writer.write_access_unit(p_frame, 33), Ok(()));
        let mut parser = FlvVideoParser::new();
        parser.feed(&writer.output);
        let (mut configs, mut frames) = (0, 0);
        while let Some(item) = parser.next_item().unwrap() {
            match item {
                FlvVideoItem::AvcConfig(_) | FlvVideoItem::ScreenConfig(_) => configs += 1,
                FlvVideoItem::Frame { .. } => frames += 1,
                FlvVideoItem::CursorShape(shape) => panic!("no shape was offered: {shape:?}"),
            }
        }
        assert_eq!((configs, frames), (1, 2), "avcC once, then one tag per non-empty unit");
        assert_eq!(FlvStreamWriter::new(BrokenOutput).write_access_unit(idr, 0), Err(CAPTURE_EXIT_OK));
    }

    #[test]
    fn a_cursor_shape_waits_for_the_head_and_a_frame_and_only_the_latest_goes_out() {
        use gpv_remote_core::flv::{flv_chunk_starts_new_file, FlvCursorShape, FlvVideoItem, FlvVideoParser};
        let idr: &[u8] = &[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0xda, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00];
        let p_frame: &[u8] = &[0, 0, 0, 1, 0x41, 0x9a, 0x02, 0x04];
        let shape = |hot_x: u16| FlvCursorShape { width: 2, height: 2, hot_x, hot_y: 0, rgba: vec![255; 16] };
        let mut writer = FlvStreamWriter::new(Vec::new());
        let inbox = writer.cursor_shape_inbox();
        inbox.put(shape(0));
        inbox.put(shape(1));
        assert_eq!(writer.write_access_unit(&[], 0), Ok(()));
        assert!(writer.output.is_empty(), "no shape tag before the file head");
        assert_eq!(writer.write_access_unit(idr, 0), Ok(()));
        // 새 실행의 첫 쓰기는 여전히 파일 머리로 시작한다 — net 이 실행을 그것으로 가른다
        assert!(flv_chunk_starts_new_file(&writer.output));
        assert_eq!(writer.write_access_unit(&[], 33), Ok(()));
        // 틀린 모양은 쓰지 않고 다음 프레임은 그대로 나간다
        inbox.put(FlvCursorShape { width: 200, ..shape(0) });
        assert_eq!(writer.write_access_unit(p_frame, 33), Ok(()));
        let mut parser = FlvVideoParser::new();
        parser.feed(&writer.output);
        let mut kinds = Vec::new();
        while let Some(item) = parser.next_item().unwrap() {
            kinds.push(match item {
                FlvVideoItem::AvcConfig(_) => "avcC".to_string(),
                FlvVideoItem::ScreenConfig(_) => "screen header".to_string(),
                FlvVideoItem::Frame { .. } => "frame".to_string(),
                FlvVideoItem::CursorShape(got) => format!("shape hot {}", got.hot_x),
            });
        }
        assert_eq!(kinds, ["avcC", "shape hot 1", "frame", "frame"]);
    }

    /// 얼린 계약: 진짜 캡쳐 길은 스트림 프로필을 [화면] 단계 함수(`capture_args::screen_codec_profile_for_step`) 하나로만 정하고, 측정용 프로필
    /// 강제(환경 변수)는 가짜 도우미 빌드에만 있다. 도우미 소스(시험 모듈 · 시험 전용 파일 밖)에서 `ScreenCodecProfile::Video` 는 그 함수와 캡쳐 자식이
    /// `--codec-profile` 의 값을 읽는 표(SYSTEM 캡쳐 중계가 그 인자를 받아야 하므로 모든 빌드에 있다) 둘뿐이고(큰 블록 프로필은 그 밖에 단계의 모양이
    /// 읽는다), 인자 이름 문자열도 이 파일의 상수 하나뿐이며(문자열로 인자를 이어 붙이는 길도 막는다), 환경 변수 이름은 가짜 도우미 전용 모듈 밖에 없고, 그 모듈의 강제 함수를 부르는 줄은
    /// 바로 윗줄이 fake-agent 의 cfg 다. 기본 피처에서도 돌도록 이 모듈에 둔다.
    #[test]
    fn the_real_capture_path_takes_its_profile_from_the_screen_step_alone() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let lib = std::fs::read_to_string(src.join("lib.rs")).unwrap();
        let lines: Vec<&str> = lib.lines().map(str::trim).collect();
        let gate = |module: &str| lines.iter().position(|line| *line == format!("mod {module};")).map(|at| lines[at - 1]);
        assert_eq!(gate("capture_corpus"), Some("#[cfg(feature = \"fake-agent\")]"));
        assert_eq!(gate("screen_codec_vector_export"), Some("#[cfg(test)]"));
        // 조각으로 둔다 — 이 시험 모듈은 세지 않지만 이름이 통째로 검색에 걸리지 않게
        let [video, large_block] = ["Video", "LargeBlock"].map(|profile| ["ScreenCodecProfile", profile].join("::"));
        let forcer = ["fake_forced_screen_codec_profile", "("].concat();
        let step_function = ["screen_codec_profile_for_step", "("].concat();
        let switch = ["GPV_REMOTE_FAKE_", "SCREEN_CODEC_PROFILE"].concat();
        let argument = ["\"--codec", "-profile\""].concat();
        // 단계 함수의 나머지 입력(뷰어가 gsc2 · gsc3 을 알렸는가)은 `CaptureStart.screen_codec_video` · `screen_codec_large_block` 그대로만 흐른다 — 다른
        // 이름의 환경 변수 · 값이 섞이면(`|| …` · 덮어쓰기 · 지역 변수로 갈아 끼우기) 아래 모양 밖이라 빨개진다
        let fields = [("video", "VIDEO"), ("large_block", "LARGE_BLOCK")].map(|(name, steps)| {
            let field = ["viewer_accepts", "_", name].concat();
            let shapes = [
                format!("{field}: bool"),
                format!("{field}: screen_codec_{name}"),
                format!("{field}: false"),
                format!("{field});"),
                format!("{field}, screen_codec.viewer_accepts_"),
                format!("{field} && SCREEN_CODEC_{steps}_STEPS.contains(&profile)"),
            ];
            (field, shapes)
        });
        let step_call = format!("let codec_profile = {step_function}screen_codec.profile, screen_codec.{}, screen_codec.{});", fields[0].0, fields[1].0);
        let mut field_sites = [Vec::new(), Vec::new()];
        let (mut video_sites, mut large_block_sites, mut argument_sites, mut switch_sites, mut step_calls, mut forcer_sites) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0);
        for entry in std::fs::read_dir(&src).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // `*_tests.rs` 는 부모 모듈이 #[cfg(test)] 로 싣는 시험만 담은 파일이다
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "capture_corpus.rs" || name == "screen_codec_vector_export.rs" {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let file_lines: Vec<&str> = source.lines().collect();
            // 시험 모듈은 파일 끝에 모여 있다 — 첫 최상위 시험 모듈(윗줄이 test 의 cfg)부터는 세지 않는다
            let production = (1..file_lines.len())
                .find(|&at| (file_lines[at].starts_with("mod ") || file_lines[at].starts_with("pub(crate) mod ")) && file_lines[at].ends_with('{') && file_lines[at - 1].contains("test"))
                .unwrap_or(file_lines.len());
            for (index, line) in file_lines[..production].iter().enumerate() {
                let site = format!("{name}:{}", index + 1);
                if line.contains(&video) {
                    video_sites.push(site.clone());
                }
                if line.contains(&large_block) {
                    large_block_sites.push(site.clone());
                }
                if line.contains(&argument) {
                    argument_sites.push(site.clone());
                }
                if line.contains(&switch) {
                    switch_sites.push(site.clone());
                }
                if line.contains(&step_function) && !line.contains("fn ") {
                    assert_eq!(line.trim(), step_call, "{site} feeds the step function something other than the stored plan");
                    step_calls.push(site.clone());
                }
                for ((field, shapes), sites) in fields.iter().zip(&mut field_sites) {
                    for (at, _) in line.match_indices(field) {
                        assert!(shapes.iter().any(|shape| line[at..].starts_with(shape.as_str())), "{site} uses the viewer's announcement in an unexpected way: {}", line.trim());
                        sites.push(site.clone());
                    }
                }
                if line.contains(&forcer) {
                    forcer_sites += 1;
                    assert_eq!(file_lines[index - 1].trim(), "#[cfg(feature = \"fake-agent\")]", "{site} forces a stream profile outside the fake-agent feature");
                }
            }
        }
        video_sites.sort();
        assert_eq!(video_sites.iter().map(|site| site.split(':').next().unwrap()).collect::<Vec<_>>(), ["capture_args.rs", "native_capture.rs"], "{video_sites:?}");
        assert!(!large_block_sites.is_empty() && large_block_sites.iter().all(|site| ["capture_args.rs", "native_capture.rs"].contains(&site.split(':').next().unwrap())), "{large_block_sites:?}");
        assert!(switch_sites.is_empty(), "the measurement switch leaked out of the fake-agent module: {switch_sites:?}");
        assert!(include_str!("capture_corpus.rs").contains(&switch), "the switch moved — update this test");
        assert_eq!(step_calls.iter().map(|site| site.split(':').next().unwrap()).collect::<Vec<_>>(), ["session_guard.rs"], "{step_calls:?}");
        assert_eq!(argument_sites.len(), 1, "{argument_sites:?}");
        let (argument_file, argument_line) = argument_sites[0].split_once(':').unwrap();
        assert_eq!(argument_file, "native_capture.rs", "{argument_sites:?}");
        let definition = ["const NATIVE_CAPTURE_CODEC_PROFILE_ARG: &str = ", &argument, ";"].concat();
        assert_eq!(include_str!("native_capture.rs").lines().nth(argument_line.parse::<usize>().unwrap() - 1), Some(definition.as_str()));
        assert!(forcer_sites > 0, "nothing calls the measurement switch — update this test");
        assert!(field_sites.iter().all(|sites| sites.len() >= 5), "the viewer's announcement moved — update this test: {field_sites:?}");
    }
}
