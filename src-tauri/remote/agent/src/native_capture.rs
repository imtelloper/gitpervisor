//! 캡쳐 자식의 `--capture` 모드(DOCS/remote-native-capture-design.md §2 · §4): 원본에서 한 장 → H.264 → stdout 에 FLV.
//! 감독 루프(`capture_supervisor`)가 ffmpeg 자리에 도우미 자신을 이 모드로 띄운다 — stdout 계약은 ffmpeg 때와 같다(머리 9B →
//! avcC 태그 → 영상 태그 …). stderr 에는 사유 한 줄만 쓴다. 화면 내용 · 픽셀은 어디에도 찍지 않는다(본 설계서 §11.6).
//!
//! 지금 도는 조합은 `test-pattern` + `openh264`(가짜 모드)뿐이다. `dxgi:` · `x11:` · `mf-hw` 는 인자로는 읽지만 N2 · N3 가 채울
//! 때까지 `CAPTURE_EXIT_NOT_IN_THIS_BUILD` 로 끝난다.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeCaptureSource {
    /// 화면을 잡지 않는 코드 그림(`capture_test_pattern`).
    TestPattern,
    /// DXGI 어댑터 · 출력 번호(`displays_windows` 의 열거 순서).
    Dxgi { adapter_index: u32, output_index: u32 },
    /// X11 루트 창 좌표의 모니터 사각형.
    X11 { left: u32, top: u32, width: u32, height: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeCaptureEncoder {
    OpenH264,
    /// Media Foundation 하드웨어 H.264 MFT(N2).
    MfHardware,
}

impl NativeCaptureEncoder {
    /// `--encoder` 의 값이자 `HostNotice { encoderFallback }.detail` 과 로그에 싣는 이름.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::OpenH264 => "openh264",
            Self::MfHardware => "mf-hw",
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
}

impl NativeCaptureArgs {
    /// 캡쳐 자식의 명령줄(`NATIVE_CAPTURE_ARG` 부터). `parse_native_capture_args` 의 짝이다. 지금은 가짜 모드만 조립한다 —
    /// N2 · N3 의 Windows · X11 후보도 이것으로 조립한다.
    #[cfg_attr(not(feature = "fake-agent"), allow(dead_code))]
    pub(crate) fn to_child_args(&self) -> Vec<String> {
        let source = match self.source {
            NativeCaptureSource::TestPattern => "test-pattern".to_string(),
            NativeCaptureSource::Dxgi { adapter_index, output_index } => format!("dxgi:{adapter_index}:{output_index}"),
            NativeCaptureSource::X11 { left, top, width, height } => format!("x11:{left},{top},{width}x{height}"),
        };
        [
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
        .into()
    }
}

fn parse_size(text: &str) -> Option<(u32, u32)> {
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
    let rect = text.strip_prefix("x11:")?;
    let (left, rest) = rect.split_once(',')?;
    let (top, size) = rest.split_once(',')?;
    let (width, height) = parse_size(size)?;
    (width > 0 && height > 0).then_some(NativeCaptureSource::X11 { left: left.parse().ok()?, top: top.parse().ok()?, width, height })
}

/// `args` 는 `NATIVE_CAPTURE_ARG` 뒤의 인자. 모르는 인자 · 같은 인자 두 번 · 빠진 인자는 전부 거절한다.
pub(crate) fn parse_native_capture_args(args: &[String]) -> Result<NativeCaptureArgs, String> {
    let (mut source, mut encoder, mut size, mut fps, mut max_kbps) = (None, None, None, None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let invalid = || format!("{flag} {value:?} is not valid");
        let already = match flag.as_str() {
            "--source" => source.replace(parse_native_capture_source(value).ok_or_else(invalid)?).is_some(),
            "--encoder" => {
                let parsed = match value.as_str() {
                    "openh264" => NativeCaptureEncoder::OpenH264,
                    "mf-hw" => NativeCaptureEncoder::MfHardware,
                    _ => return Err(invalid()),
                };
                encoder.replace(parsed).is_some()
            }
            // 4:2:0 은 홀수 크기를 담지 못한다.
            "--size" => size.replace(parse_size(value).filter(|&(w, h)| w > 0 && h > 0 && w % 2 == 0 && h % 2 == 0).ok_or_else(invalid)?).is_some(),
            "--fps" => fps.replace(value.parse::<u32>().ok().filter(|&n| n > 0).ok_or_else(invalid)?).is_some(),
            "--max-kbps" => max_kbps.replace(value.parse::<u32>().ok().filter(|&n| n > 0).ok_or_else(invalid)?).is_some(),
            _ => return Err(format!("unknown argument: {flag}")),
        };
        if already {
            return Err(format!("{flag} was given twice"));
        }
    }
    let missing = |flag: &str| format!("{NATIVE_CAPTURE_ARG} needs {flag}");
    let (width, height) = size.ok_or_else(|| missing("--size"))?;
    Ok(NativeCaptureArgs {
        source: source.ok_or_else(|| missing("--source"))?,
        encoder: encoder.ok_or_else(|| missing("--encoder"))?,
        width,
        height,
        fps: fps.ok_or_else(|| missing("--fps"))?,
        max_kbps: max_kbps.ok_or_else(|| missing("--max-kbps"))?,
    })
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
    match (request.source, request.encoder) {
        #[cfg(feature = "fake-agent")]
        (NativeCaptureSource::TestPattern, NativeCaptureEncoder::OpenH264) => {
            let mut encoder = match crate::h264_openh264::OpenH264ScreenEncoder::open(request.width, request.height, request.fps, request.max_kbps) {
                Ok(encoder) => encoder,
                Err(problem) => {
                    agent_log!("capture: {problem}");
                    return CAPTURE_EXIT_ENCODER_OPEN_FAILED;
                }
            };
            let mut source = crate::capture_test_pattern::TestPatternSource::new(request.width, request.height);
            stream_frames_as_flv(&mut source, &mut encoder, request.fps, &mut std::io::stdout().lock())
        }
        (source, encoder) => {
            agent_log!("capture: source {source:?} with encoder {} is not in this build", encoder.name());
            CAPTURE_EXIT_NOT_IN_THIS_BUILD
        }
    }
}

/// fps 간격으로 한 장씩 인코딩해 FLV 로 쓴다. 첫 SPS/PPS 로 파일 머리 + avcC 태그를 한 번 쓰고, 그 뒤로는 프레임 태그만 —
/// 건너뛴 장(빈 출력)은 태그를 쓰지 않는다. 쓰기가 실패하면(부모가 파이프를 닫음) 조용히 `CAPTURE_EXIT_OK` 로 끝난다.
/// 원본은 지금 시험 무늬 하나다 — N2 · N3 의 원본이 들어올 때 받는 모양을 넓힌다.
#[cfg(feature = "fake-agent")]
fn stream_frames_as_flv(
    source: &mut crate::capture_test_pattern::TestPatternSource,
    encoder: &mut crate::h264_openh264::OpenH264ScreenEncoder,
    fps: u32,
    output: &mut impl std::io::Write,
) -> i32 {
    use std::time::{Duration, Instant};

    use gpv_remote_core::avc::{annexb_access_unit_to_avcc, avcc_from_parameter_sets};
    use gpv_remote_core::flv::{flv_avc_config_tag, flv_avc_frame_tag, flv_file_header};
    use gpv_remote_core::wire::VIDEO_FRAME_MAX_BYTES;

    let frame_interval = Duration::from_secs(1) / fps;
    let started = Instant::now();
    let mut next_frame_at = started;
    let mut wrote_config = false;
    loop {
        let now = Instant::now();
        if next_frame_at > now {
            std::thread::sleep(next_frame_at - now);
        }
        // 한 장이 간격보다 오래 걸렸으면 밀린 장을 몰아 내지 않고 지금부터 다시 센다.
        next_frame_at = (next_frame_at + frame_interval).max(Instant::now());
        // FLV 타임스탬프는 32비트 ms 다 — 49일 뒤에는 되돌아간다(파서도 같은 폭이다).
        let ts_ms = started.elapsed().as_millis() as u32;
        let unit = match encoder.encode_bgra(source.next_frame(), ts_ms) {
            Ok(annexb) => annexb_access_unit_to_avcc(annexb),
            Err(problem) => {
                agent_log!("capture: {problem}");
                return CAPTURE_EXIT_ENCODE_FAILED;
            }
        };
        let mut chunk = Vec::new();
        if !wrote_config {
            match (&unit.sps, &unit.pps) {
                (Some(sps), Some(pps)) => {
                    let Some(avcc) = avcc_from_parameter_sets(sps, pps) else {
                        agent_log!("capture: the encoder's SPS ({} bytes) and PPS ({} bytes) do not fit an avcC", sps.len(), pps.len());
                        return CAPTURE_EXIT_ENCODE_FAILED;
                    };
                    chunk = flv_file_header();
                    chunk.extend(flv_avc_config_tag(&avcc));
                    wrote_config = true;
                }
                _ if unit.avcc_frame.is_empty() => continue,
                _ => {
                    agent_log!("capture: the encoder's first frame carries no SPS/PPS");
                    return CAPTURE_EXIT_ENCODE_FAILED;
                }
            }
        }
        if unit.avcc_frame.len() > VIDEO_FRAME_MAX_BYTES {
            // net 의 FLV 파서가 이 태그에서 스트림을 끊는다 — 보내지 않고 끝내 감독 루프가 다시 띄우게 한다.
            agent_log!("capture: an encoded frame of {} bytes exceeds the {VIDEO_FRAME_MAX_BYTES} byte limit", unit.avcc_frame.len());
            return CAPTURE_EXIT_ENCODE_FAILED;
        }
        if !unit.avcc_frame.is_empty() {
            chunk.extend(flv_avc_frame_tag(unit.keyframe, ts_ms, &unit.avcc_frame));
        }
        if chunk.is_empty() {
            continue;
        }
        // Rust 의 stdout 은 파이프여도 줄 단위로 모은다 — 프레임마다 밀어내야 감독 루프의 첫 프레임 기한 안에 닿는다.
        if output.write_all(&chunk).and_then(|()| output.flush()).is_err() {
            return CAPTURE_EXIT_OK;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "fake-agent")]
    use std::io::{self, Write};
    #[cfg(feature = "fake-agent")]
    use std::time::{Duration, Instant};

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn arguments_round_trip_through_the_child_command_line() {
        let requests = [
            NativeCaptureArgs { source: NativeCaptureSource::TestPattern, encoder: NativeCaptureEncoder::OpenH264, width: 1280, height: 720, fps: 30, max_kbps: 4000 },
            NativeCaptureArgs {
                source: NativeCaptureSource::Dxgi { adapter_index: 1, output_index: 2 },
                encoder: NativeCaptureEncoder::MfHardware,
                width: 2560,
                height: 1080,
                fps: 60,
                max_kbps: 8000,
            },
            NativeCaptureArgs {
                source: NativeCaptureSource::X11 { left: 1920, top: 0, width: 2560, height: 1440 },
                encoder: NativeCaptureEncoder::OpenH264,
                width: 1280,
                height: 720,
                fps: 15,
                max_kbps: 1500,
            },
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
        // 순서는 상관없다
        assert_eq!(parse_native_capture_args(&args("--fps 30 --max-kbps 4000 --size 1280x720 --encoder openh264 --source test-pattern")), Ok(requests[0]));
    }

    #[test]
    fn bad_arguments_are_refused_with_the_reason() {
        const FULL: [(&str, &str); 5] = [("--source", "test-pattern"), ("--encoder", "openh264"), ("--size", "1280x720"), ("--fps", "30"), ("--max-kbps", "4000")];
        let line_with = |flag: &str, value: &str| -> Vec<String> {
            FULL.iter().flat_map(|&(name, default)| [name, if name == flag { value } else { default }]).map(str::to_string).collect()
        };
        let refused = |line: &[String]| parse_native_capture_args(line).unwrap_err();
        assert_eq!(refused(&line_with("", "")[2..]), "--capture needs --source");
        assert_eq!(refused(&[line_with("", ""), args("--fps 60")].concat()), "--fps was given twice");
        assert_eq!(refused(&[line_with("", ""), args("--verbose 1")].concat()), "unknown argument: --verbose");
        assert_eq!(refused(&[line_with("", ""), args("--fps")].concat()), "--fps needs a value");
        for (flag, value) in [
            ("--size", "1281x720"),
            ("--size", "0x720"),
            ("--size", "1280"),
            ("--fps", "0"),
            ("--max-kbps", "-5"),
            ("--encoder", "x264"),
            ("--source", "dxgi:1"),
            ("--source", "x11:0,0,0x720"),
            ("--source", "screen"),
        ] {
            assert_eq!(refused(&line_with(flag, value)), format!("{flag} {value:?} is not valid"));
        }
    }

    #[test]
    fn sources_this_build_lacks_end_with_their_own_code() {
        let line = |source: &str, encoder: &str| args(&format!("--source {source} --encoder {encoder} --size 640x360 --fps 30 --max-kbps 1500"));
        assert_eq!(run_native_capture(&line("dxgi:0:0", "mf-hw")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        assert_eq!(run_native_capture(&line("x11:0,0,640x360", "openh264")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        assert_eq!(run_native_capture(&line("test-pattern", "mf-hw")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        #[cfg(not(feature = "fake-agent"))]
        assert_eq!(run_native_capture(&line("test-pattern", "openh264")), CAPTURE_EXIT_NOT_IN_THIS_BUILD);
        assert_eq!(run_native_capture(&args("--source test-pattern")), CAPTURE_EXIT_BAD_ARGS);
    }

    /// 부모가 `frames` 장을 받은 뒤 파이프를 닫는다.
    #[cfg(feature = "fake-agent")]
    struct ClosingPipe {
        written: Vec<u8>,
        writes_left: usize,
    }

    #[cfg(feature = "fake-agent")]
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

    #[cfg(feature = "fake-agent")]
    #[test]
    fn the_test_pattern_streams_flv_the_viewer_accepts_until_the_pipe_closes() {
        use gpv_remote_core::avc::{avc_stream_shape, check_avcc_frame_carries_no_parameter_sets};
        use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
        const FPS: u32 = 30;
        let (width, height) = (640, 360);
        let mut encoder = crate::h264_openh264::OpenH264ScreenEncoder::open(width, height, FPS, 1500).unwrap();
        let mut source = crate::capture_test_pattern::TestPatternSource::new(width, height);
        let mut pipe = ClosingPipe { written: Vec::new(), writes_left: 10 };
        let started = Instant::now();
        assert_eq!(stream_frames_as_flv(&mut source, &mut encoder, FPS, &mut pipe), CAPTURE_EXIT_OK);
        // 열 번의 쓰기는 fps 간격이다 — 인코더가 낼 수 있는 만큼 쏟아내지 않는다
        assert!(started.elapsed() >= Duration::from_millis(9 * 1000 / u64::from(FPS) - 20), "{:?}", started.elapsed());

        let mut parser = FlvVideoParser::new();
        parser.feed(&pipe.written);
        let mut items = Vec::new();
        while let Some(item) = parser.next_item().unwrap() {
            items.push(item);
        }
        let FlvVideoItem::AvcConfig(avcc) = &items[0] else { panic!("the first tag is not the avcC: {:?}", items[0]) };
        let shape = avc_stream_shape(avcc).unwrap();
        assert_eq!((shape.picture.width, shape.picture.height), (width, height));
        let frames: Vec<_> = items[1..].iter().map(|item| match item {
            FlvVideoItem::Frame { keyframe, ts_ms, data } => (*keyframe, *ts_ms, data),
            FlvVideoItem::AvcConfig(_) => panic!("a second avcC"),
        }).collect();
        assert!(frames.len() >= 9, "{} frames", frames.len());
        assert!(frames[0].0 && frames[1..].iter().all(|frame| !frame.0), "only the first frame is an IDR");
        assert!(frames.windows(2).all(|pair| pair[0].1 < pair[1].1), "timestamps go up");
        for (_, _, data) in &frames {
            check_avcc_frame_carries_no_parameter_sets(data, shape.nal_length_bytes).unwrap();
        }
    }
}
