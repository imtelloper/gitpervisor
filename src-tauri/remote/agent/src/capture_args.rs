//! 캡쳐 자식의 인자 조립(설계서 §6.1·§6.2). 순수 함수만 둔다 — 스폰은 `capture_supervisor` 가 한다.
//!
//! 지금 있는 후보는 가짜 모드의 testsrc2 하나다. OS 별 실제 후보는 M1b 가 `CaptureEncoderCandidate` 에 변형을,
//! `capture_child_args` 에 분기를 더한다(Windows 는 M0 실측대로 ddagrab `dup_frames=1` — 추측으로 미리 써 두지 않는다).

/// 캡쳐 도구가 stderr 에 진행 표시를 쏟지 않고 stdin 을 읽지 않게 한다.
const CAPTURE_TOOL_QUIET_ARGS: [&str; 5] = ["-hide_banner", "-loglevel", "warning", "-nostats", "-nostdin"];
/// 모든 후보의 꼬리. `-bf 0` 이면 FLV 태그 순서가 곧 화면 순서라 net 이 태그를 그대로 프레임으로 가른다(§6.3).
/// `no_duration_filesize`: 되감을 수 없는 stdout 에 길이를 고쳐 쓰려다 내는 종료 경고를 없앤다.
const CAPTURE_FLV_TO_STDOUT_ARGS: [&str; 7] = ["-bf", "0", "-f", "flv", "-flvflags", "no_duration_filesize", "pipe:1"];

pub(crate) const FAKE_CAPTURE_WIDTH: u32 = 1280;
pub(crate) const FAKE_CAPTURE_HEIGHT: u32 = 720;
const FAKE_CAPTURE_FPS: u32 = 30;

/// 후보 하나 = 캡쳐 자식의 인자 한 벌. 시도 순서는 `DesktopBackend::capture_child_specs` 가 정한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureEncoderCandidate {
    /// 화면을 잡지 않는 lavfi testsrc2 → libx264(가짜 모드).
    FakeTestPattern,
}

impl CaptureEncoderCandidate {
    /// `HostNotice { encoderFallback }.detail` 과 로그에 싣는 이름.
    pub(crate) fn encoder_name(self) -> &'static str {
        match self {
            Self::FakeTestPattern => "libx264",
        }
    }
}

pub(crate) fn capture_child_args(candidate: CaptureEncoderCandidate) -> Vec<String> {
    let source_and_encoder = match candidate {
        CaptureEncoderCandidate::FakeTestPattern => fake_test_pattern_args(),
    };
    let quiet = CAPTURE_TOOL_QUIET_ARGS.iter().map(|arg| arg.to_string());
    let flv_to_stdout = CAPTURE_FLV_TO_STDOUT_ARGS.iter().map(|arg| arg.to_string());
    quiet.chain(source_and_encoder).chain(flv_to_stdout).collect()
}

fn fake_test_pattern_args() -> Vec<String> {
    // -re: lavfi 입력은 시계가 없어서, 이것이 없으면 인코더가 낼 수 있는 만큼(초당 수백 장) 쏟아낸다.
    let source = format!("testsrc2=size={FAKE_CAPTURE_WIDTH}x{FAKE_CAPTURE_HEIGHT}:rate={FAKE_CAPTURE_FPS}");
    ["-re", "-f", "lavfi", "-i", &source, "-c:v", "libx264", "-preset", "veryfast", "-tune", "zerolatency", "-pix_fmt", "yuv420p"]
        .iter()
        .map(|arg| arg.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_option(args: &[String], name: &str, value: &str) -> bool {
        args.windows(2).any(|pair| pair[0] == name && pair[1] == value)
    }

    #[test]
    fn fake_capture_writes_low_delay_flv_to_stdout() {
        let args = capture_child_args(CaptureEncoderCandidate::FakeTestPattern);
        assert!(has_option(&args, "-f", "flv"), "{args:?}");
        assert!(has_option(&args, "-bf", "0"), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
        assert!(has_option(&args, "-i", "testsrc2=size=1280x720:rate=30"), "{args:?}");
        assert!(has_option(&args, "-c:v", "libx264") && has_option(&args, "-tune", "zerolatency"), "{args:?}");
        assert!(args.iter().any(|arg| arg == "-re"), "{args:?}");
        // 화면을 잡는 입력이 섞여 들어오면 e2e 가 개발자의 화면을 내보낸다
        assert!(!args.iter().any(|arg| ["ddagrab", "gdigrab", "avfoundation", "x11grab"].iter().any(|grab| arg.contains(grab))), "{args:?}");
        assert_eq!(CaptureEncoderCandidate::FakeTestPattern.encoder_name(), "libx264");
    }
}
