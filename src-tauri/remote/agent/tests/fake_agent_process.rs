//! 실제 프로세스 시험. 이 바이너리가 자기 자신을 `--child --fake` 도우미로 다시 띄우고, 그 도우미가 또 자기 자신을
//! `--capture --source test-pattern` 캡쳐 자식으로 띄운다 — 화면을 잡지 않고 입력을 주입하지 않으므로 사용자에게 보이는 것이 없고,
//! ffmpeg 도 필요 없다. 시나리오 둘만 `--fake` 없이(출하되는 실행 경로) 띄운다 — 토큰 검사 모드, 그리고
//! 잠자코 있는 캡쳐 자식으로 · 입력 없이 · 유인 세션으로 돌아 화면을 잡지도 입력을 넣지도 PC 를 잠그지도 않는 세션 하나.
//!
//! 프로세스가 사라졌는지는 **살아 있을 때 받아 둔 PID** 로 잰다 — 부모가 죽은 뒤에 "이 부모의 자식"을 세면 정의상 0 이다.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
use gpv_remote_core::local_frame::{
    decode_local_json_body, encode_local_json_frame, encode_local_version_frame, parse_local_frame_prefix, AgentToNetMessage, LocalFrameKind, LocalHandshake,
    NetToAgentMessage, AGENT_ELEVATED_TOKEN_CHECK_ARG, LOCAL_FRAME_PREFIX_BYTES,
};
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::{RemoteDisplay, RemoteDisplayMode, RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission, RemoteScreenProfile, RemoteSessionEndReason};
use serde_json::json;

const TEST_APP_VERSION: &str = "0.0.0-test";
/// 가짜 호스트는 그 OS 의 실제 호스트를 본뜬다 — H.264 후보(소프트웨어 MFT)는 Windows 에만 있고, 그 밖에서는 화면 코덱(stc)으로 청한다.
const FAKE_HOST_HAS_H264: bool = cfg!(windows);
/// 가짜 도우미에 이 환경 변수를 주면 그것이 띄우는 캡쳐 자식(이 바이너리의 `--capture`)이 "화면이 멈춰 아무것도 쓰지 않는
/// 캡쳐 자식" 역을 한다 — 환경 변수는 도우미에서 캡쳐 자식으로 물려 내려간다.
const SILENT_CAPTURE_CHILD_ENV: &str = "GPV_FAKE_AGENT_PROCESS_SILENT_CAPTURE";
const STEP_TIMEOUT: Duration = Duration::from_secs(20);
/// 단언이 기다리는 1초보다 훨씬 길어야 판별이 된다. 단언이 실패해 남더라도 이만큼 뒤에는 스스로 끝난다.
const SILENT_CAPTURE_TOOL_LIFETIME: Duration = Duration::from_secs(30);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--capture") if std::env::var_os(SILENT_CAPTURE_CHILD_ENV).is_some() => {
            std::thread::sleep(SILENT_CAPTURE_TOOL_LIFETIME);
            return;
        }
        Some("--child") | Some("--capture") | Some(AGENT_ELEVATED_TOKEN_CHECK_ARG) => std::process::exit(gpv_remote_agent::run_remote_agent(TEST_APP_VERSION, args)),
        Some("--stand-in-net") => stand_in_net(Path::new(&args[1])),
        _ => {}
    }
    the_token_check_mode_answers_with_its_exit_code_and_nothing_else();
    the_real_backend_lists_displays_without_capturing_or_locking();
    a_capture_child_without_a_first_frame_is_killed_at_the_deadline();
    a_backlog_of_capture_restarts_does_not_delay_session_end();
    // macOS 에는 캡쳐 자식을 도우미와 같이 죽게 하는 수단이 없다(capture_supervisor.rs) — 쓰지 않는 자식은 남는다.
    if cfg!(target_os = "macos") {
        println!("SKIPPED the_capture_child_dies_with_a_killed_agent(silent child): macOS cannot bind a child to its parent's lifetime");
    } else {
        the_capture_child_dies_with_a_killed_agent(CaptureChild::Silent, "silent-child", 0);
    }
    closing_the_link_stops_capture_then_ends_the_session();
    a_killed_net_still_gets_keys_released_and_the_desktop_locked();
    the_capture_child_dies_with_a_killed_agent(CaptureChild::TestPattern, "test-pattern", 5);
    clipboard_text_crosses_a_fake_control_session();
    a_screen_codec_capture_sends_only_what_the_viewer_asked_for();
    a_screen_profile_shapes_the_screen_codec_run_of_a_real_capture_child();
    the_screen_step_picks_the_stream_profile_and_the_switch_only_forces_it();
    #[cfg(feature = "remote-fault-injection")]
    {
        injected_screen_codec_faults_take_the_supervisors_recovery_paths();
        println!("fake_agent_process: 13 scenarios passed (with fault injection)");
    }
    #[cfg(not(feature = "remote-fault-injection"))]
    println!("fake_agent_process: 12 scenarios passed (fault injection not compiled: --features remote-fault-injection runs one more)");
}

/// 결함 주입(피처 `remote-fault-injection`, 도우미 src/capture_fault_injection.rs)이 실제 프로세스에서 감독의 복구 갈래를 태우고, 갈래마다 앱 로그의
/// `[screen-codec] host …` 줄이 남는다. 주입은 도우미에 준 환경 변수가 캡쳐 자식(이 바이너리의 `--capture` · 시험 무늬 · stc)으로 물려 내려가 걸린다.
#[cfg(feature = "remote-fault-injection")]
fn injected_screen_codec_faults_take_the_supervisors_recovery_paths() {
    use gpv_screen_codec::ScreenDecoder;
    let fallback_encoder = |outputs: &[AgentOutput]| match outputs.last() {
        Some(AgentOutput::Message(AgentToNetMessage::Notice(RemoteHostNotice { detail: Some(encoder), .. }))) => encoder.clone(),
        other => panic!("the outputs do not end with an encoder fallback: {other:?}"),
    };

    // 장을 낸 뒤 죽는 stc 자식: 같은 stc 를 200ms 뒤 다시 띄우기를 끝없이 되풀이한다 — 첫 장이 연속 실패 수를 0 으로 되돌려
    // (EncoderFallback::on_first_frame) 다음 후보로도, 세션 끝으로도 가지 않는다. 지금 동작을 적어 둔 것이다(바꾸면 이 단언을 고친다).
    let mut exits = 0;
    let (outputs, log) = FaultedScreenCodecSession::run("stc-exit@1:101", |message| {
        exits += usize::from(matches!(message, AgentToNetMessage::CaptureExited { .. }));
        exits == 6
    });
    let messages: Vec<&AgentToNetMessage> = outputs.iter().filter_map(|output| if let AgentOutput::Message(message) = output { Some(message) } else { None }).collect();
    assert_eq!(messages, [&AgentToNetMessage::CaptureExited { code: Some(101) }; 6], "{outputs:?}");
    // 끝날 때마다 새 실행이 FLV 머리(새 스트림 머리 · 초기화 장)부터 다시 오고, 세션은 산다(끝 메시지가 없다)
    let runs = outputs.split(|output| matches!(output, AgentOutput::Message(_))).take(6).collect::<Vec<_>>();
    assert!(runs.iter().all(|run| matches!(run, [AgentOutput::Video(chunk)] if chunk.starts_with(b"FLV"))), "a run did not start again from the FLV header: {outputs:?}");
    // H.264 후보가 뒤에 있으면 stc 는 연속 2번, 마지막 후보면 5번까지 버틴다
    let allowed = if FAKE_HOST_HAS_H264 { 2 } else { 5 };
    assert!(count_lines(&log, &format!("[screen-codec] host capture-failed encoder=stc ended=exited exit=101 then=retry-same 1/{allowed} in 200 ms")) >= 6, "{log:#?}");
    assert_eq!(count_lines(&log, "then=next-candidate"), 0, "{log:#?}");

    // 인코더를 못 연 stc 자식: 장을 낸 적이 없어 곧바로 다음 후보로
    if FAKE_HOST_HAS_H264 {
        let (outputs, log) = FaultedScreenCodecSession::run("stc-open-fail", |message| matches!(message, AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, .. })));
        assert!(matches!(outputs[..], [AgentOutput::Message(AgentToNetMessage::CaptureExited { code: Some(24) }), AgentOutput::Message(_)]), "{outputs:?}");
        let next = fallback_encoder(&outputs);
        assert_eq!(count_lines(&log, &format!("[screen-codec] host capture-failed encoder=stc ended=exited exit=24 then=next-candidate encoder={next}")), 1, "{log:#?}");
    } else {
        // 다음 후보가 없다(H.264 없는 호스트) — 같은 stc 를 물러나며 다시 띄우다 원인을 알리고 포기해 세션을 끝낸다
        let (outputs, log) = FaultedScreenCodecSession::run("stc-open-fail", |message| matches!(message, AgentToNetMessage::SessionEnded { .. }));
        println!("  fault stc-open-fail without a next candidate: {:?}", outputs.last());
        assert!(matches!(outputs.last(), Some(AgentOutput::Message(AgentToNetMessage::SessionEnded { .. }))), "{outputs:?}");
        let gave_up = AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::CaptureGaveUp, detail: Some("stc exit 24 (encoder did not open)".into()) });
        assert!(outputs.iter().any(|output| matches!(output, AgentOutput::Message(message) if *message == gave_up)), "{outputs:?}");
        assert_eq!(count_lines(&log, "then=next-candidate"), 0, "{log:#?}");
        assert_eq!(count_lines(&log, "[screen-codec] host capture-failed encoder=stc ended=exited exit=24 then=end-session"), 1, "{log:#?}");
    }

    // 띄우지 못한 stc 자식: 인코더 탓이 아니라 다시 하지 않고 포기한다 — 이 끝에는 `[screen-codec]` 꼬리표가 없다(감독이 인코더 탓으로 세지 않는다)
    let (outputs, log) = FaultedScreenCodecSession::run("stc-spawn-fail", |message| matches!(message, AgentToNetMessage::CaptureExited { .. }));
    assert!(matches!(outputs[..], [AgentOutput::Message(AgentToNetMessage::CaptureExited { code: None })]), "{outputs:?}");
    assert_eq!(count_lines(&log, "capture gave up: the capture child"), 1, "{log:#?}");
    assert_eq!(count_lines(&log, "[screen-codec]"), 0, "{log:#?}");

    // 첫 장을 뒤집어 낸 자식: 진짜 디코더가 그 장을 거절한다(뷰어에서는 `decode-failed` 로 센다)
    let session = FaultedScreenCodecSession::start("stc-corrupt@1");
    let mut parser = FlvVideoParser::new();
    let mut decoder = None;
    let refused = 'frames: loop {
        if let AgentOutput::Video(chunk) = session.agent.next_output() {
            parser.feed(&chunk);
            while let Some(item) = parser.next_item().expect("the agent's video frames are not FLV") {
                match item {
                    FlvVideoItem::ScreenConfig(header) => decoder = Some(ScreenDecoder::new(&header).expect("the stream header is not stc1")),
                    FlvVideoItem::Frame { data, .. } => break 'frames decoder.as_mut().expect("a frame came before the stream header").decode(&data),
                    FlvVideoItem::CursorShape(_) | FlvVideoItem::AvcConfig(_) => {}
                }
            }
        }
    };
    println!("  fault stc-corrupt@1: the decoder says {refused:?}");
    assert!(refused.is_err(), "the corrupted first frame decoded");
    session.finish();

    // 첫 장 뒤에 잠든 자식: 지금의 감독은 이것을 못 잡는다(첫 장 기한은 첫 장까지만 본다) — 잡게 되면 이 단언을 바꾼다
    let session = FaultedScreenCodecSession::start("stc-hang@1");
    loop {
        if let AgentOutput::Video(_) = session.agent.next_output() {
            break;
        }
    }
    let quiet = session.agent.from_agent.recv_timeout(Duration::from_secs(3));
    assert!(!matches!(quiet, Ok(AgentOutput::Message(AgentToNetMessage::CaptureExited { .. }))), "the supervisor now notices a hung stc child: {quiet:?}");
    session.finish();
}

#[cfg(feature = "remote-fault-injection")]
fn count_lines(log: &[String], needle: &str) -> usize {
    log.iter().filter(|line| line.contains(needle)).count()
}

/// stc 를 청한 보기 세션 하나 — 도우미에 결함 주입 환경 변수를 준다.
#[cfg(feature = "remote-fault-injection")]
struct FaultedScreenCodecSession {
    agent: AgentUnderTest,
    _input_log: HarnessInputLog,
}

#[cfg(feature = "remote-fault-injection")]
impl FaultedScreenCodecSession {
    fn start(fault: &str) -> Self {
        let input_log = HarnessInputLog::new(&format!("fault-{}", fault.replace(['@', ':'], "-")));
        let mut fake_agent = Command::new(std::env::current_exe().unwrap());
        // 이름은 도우미의 capture_fault_injection::CAPTURE_FAULT_ENV(크레이트 밖에 내보내지 않는다)
        fake_agent.args(["--child", "--fake", "--fake-input-log"]).arg(&input_log.0).env("GPV_REMOTE_FAULT", fault);
        let mut agent = AgentUnderTest::spawn(&mut fake_agent);
        agent.send(&NetToAgentMessage::SessionStart { label: "harness".into(), permission: RemotePermission::View, unattended: false });
        agent.send(&NetToAgentMessage::CaptureStart { display_id: 0, rung: 2, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false });
        assert_eq!(agent.next_message(), AgentToNetMessage::LockSupport { can_lock: true });
        assert!(matches!(agent.next_message(), AgentToNetMessage::Displays { .. }));
        Self { agent, _input_log: input_log }
    }

    /// `until` 에 맞는 메시지까지의 출력(영상 · 메시지)과, 세션을 닫은 뒤까지의 도우미 로그(캡쳐 자식의 stderr 포함).
    fn run(fault: &str, mut until: impl FnMut(&AgentToNetMessage) -> bool) -> (Vec<AgentOutput>, Vec<String>) {
        let session = Self::start(fault);
        let mut outputs = Vec::new();
        loop {
            match session.agent.next_output() {
                AgentOutput::Version(_) => {}
                AgentOutput::Message(message) => {
                    let done = until(&message);
                    outputs.push(AgentOutput::Message(message));
                    if done {
                        break;
                    }
                }
                // 장마다 하나가 아니라 첫 장 앞의 한 번만 남긴다 — 단언은 "장이 끝보다 먼저 왔나"만 본다
                AgentOutput::Video(chunk) => {
                    if !matches!(outputs.last(), Some(AgentOutput::Video(_))) {
                        outputs.push(AgentOutput::Video(chunk));
                    }
                }
            }
        }
        (outputs, session.finish())
    }

    fn finish(mut self) -> Vec<String> {
        self.agent.to_agent = None;
        assert_eq!(self.agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
        // 도우미가 끝나 stderr 가 닫히면 읽는 스레드가 채널을 닫는다
        let mut log = Vec::new();
        while let Ok(line) = self.agent.agent_log_lines.recv_timeout(STEP_TIMEOUT) {
            log.push(line);
        }
        log
    }
}

/// 뷰어가 stc1 을 풀 수 있으면(`CaptureStart.screen_codec`) 캡쳐 자식은 stc 로 돌고, 장은 요청한 만큼만 나간다(계약 §1): 요청 없이 첫 화면의
/// 띠들(`SCREEN_FIRST_SCREEN_STRIPS`) → 멈춤 → `ScreenRequest` 만큼 → `ScreenReset` 에 초기화 장 하나(나누지 않는다). 요청은 도우미 → 캡쳐 자식의 stdin 으로 가는 실제 파이프를 지난다.
fn a_screen_codec_capture_sends_only_what_the_viewer_asked_for() {
    use gpv_screen_codec::ScreenDecoder;
    let input_log = HarnessInputLog::new("screen-codec");
    let mut fake_agent = Command::new(std::env::current_exe().unwrap());
    fake_agent.args(["--child", "--fake", "--fake-input-log"]).arg(&input_log.0);
    let mut agent = AgentUnderTest::spawn(&mut fake_agent);
    agent.send(&NetToAgentMessage::SessionStart { label: "harness".into(), permission: RemotePermission::View, unattended: false });
    agent.send(&NetToAgentMessage::CaptureStart { display_id: 0, rung: 2, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false });
    assert_eq!(agent.next_message(), AgentToNetMessage::LockSupport { can_lock: true });
    assert!(matches!(agent.next_message(), AgentToNetMessage::Displays { .. }));
    let capture_child = WatchedProcess::open(agent.capture_child_pid());

    let mut parser = FlvVideoParser::new();
    let mut decoder: Option<ScreenDecoder> = None;
    // 장이 더 오지 않을 때까지(조용한 0.6초) 읽는다. 돌려주는 것은 (그동안 온 장마다 초기화 장인가, 스트림 크기)
    let mut frames_until_quiet = |agent: &AgentUnderTest| -> (Vec<bool>, (u32, u32)) {
        let mut resets = Vec::new();
        while let Ok(output) = agent.from_agent.recv_timeout(Duration::from_millis(600)) {
            let AgentOutput::Video(chunk) = output else { panic!("a message came during the capture: {output:?}") };
            parser.feed(&chunk);
            while let Some(item) = parser.next_item().expect("the agent's video frames are not FLV") {
                match item {
                    FlvVideoItem::ScreenConfig(header) => {
                        assert!(decoder.is_none(), "a second stream header in one run");
                        decoder = Some(ScreenDecoder::new(&header).expect("the stream header is not stc1"));
                    }
                    FlvVideoItem::Frame { keyframe, data, .. } => {
                        let decoder = decoder.as_mut().expect("a frame came before the stream header");
                        decoder.decode(&data).unwrap_or_else(|problem| panic!("frame {} does not decode: {problem}", resets.len()));
                        resets.push(keyframe);
                    }
                    FlvVideoItem::CursorShape(_) => {}
                    FlvVideoItem::AvcConfig(_) => panic!("a screen codec run sent an avcC"),
                }
            }
        }
        let size = decoder.as_ref().expect("no stream header came").size();
        (resets, (size.width, size.height))
    };
    // 품질 단(2)과 상관없이 시험 무늬 크기 그대로다
    assert_eq!(frames_until_quiet(&agent), (vec![true, false, false, false], (1280, 720)), "the first screen in strips without a request");
    agent.send(&NetToAgentMessage::ScreenRequest { view: 0, drawn: 4, up_to: 7, viewer_ms: 0 });
    assert_eq!(frames_until_quiet(&agent).0, [false, false, false], "the frames after drawn 4, up to 7");
    agent.send(&NetToAgentMessage::ScreenReset { view: 0 });
    assert_eq!(frames_until_quiet(&agent).0, [true], "the frame after a reset");

    agent.send(&NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
    // stdin 을 닫으면 자식이 스스로 끝으로 가므로 거두기 전에 끝났을 수도 있다(0)
    assert!(matches!(agent.next_message(), AgentToNetMessage::CaptureExited { code: None | Some(0) }));
    assert_eq!(agent.next_message(), AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ViewerLeft });
    agent.to_agent = None;
    assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
    assert!(capture_child.exits_within(Duration::ZERO), "the capture child outlived an agent that exited normally");
}

/// [화면] 단계(`CaptureStart.screen_profile`)가 실제 캡쳐 자식까지 닿는다: 1920x1080 가짜 화면을 느린 회선으로 청하면 768x432 · 기둥 둘 ·
/// 초당 20장 상한의 stc 실행이 오고 장이 풀린다. 시험 무늬는 요청 크기로 그리므로 축소기(D3D11 · 면적 평균)는 지나지 않는다 — 인자 · 스트림
/// 머리까지를 잰다(축소 화질은 capture_frame_scale 시험과 실기).
fn a_screen_profile_shapes_the_screen_codec_run_of_a_real_capture_child() {
    use gpv_screen_codec::ScreenDecoder;
    let input_log = HarnessInputLog::new("screen-profile");
    let mut fake_agent = Command::new(std::env::current_exe().unwrap());
    fake_agent.args(["--child", "--fake", "--fake-input-log"]).arg(&input_log.0).env("GPV_REMOTE_FAKE_CAPTURE_SIZE", "1920x1080");
    let mut agent = AgentUnderTest::spawn(&mut fake_agent);
    agent.send(&NetToAgentMessage::SessionStart { label: "harness".into(), permission: RemotePermission::View, unattended: false });
    agent.send(&NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::SlowLink, screen_codec_video: false, screen_codec_large_block: false });
    assert_eq!(agent.next_message(), AgentToNetMessage::LockSupport { can_lock: true });
    assert!(matches!(agent.next_message(), AgentToNetMessage::Displays { .. }));

    let mut parser = FlvVideoParser::new();
    let (mut header, mut decoded) = (None, 0);
    while decoded < 2 {
        let AgentOutput::Video(chunk) = agent.next_output() else { continue };
        parser.feed(&chunk);
        while let Some(item) = parser.next_item().expect("the agent's video frames are not FLV") {
            match item {
                FlvVideoItem::ScreenConfig(bytes) => header = Some((ScreenDecoder::new(&bytes).expect("the stream header is not stc1"), bytes)),
                FlvVideoItem::Frame { data, .. } => {
                    let (decoder, _) = header.as_mut().expect("a frame came before the stream header");
                    decoder.decode(&data).unwrap_or_else(|problem| panic!("frame {decoded} does not decode: {problem}"));
                    decoded += 1;
                }
                FlvVideoItem::CursorShape(_) => {}
                FlvVideoItem::AvcConfig(_) => panic!("a screen codec run sent an avcC"),
            }
        }
    }
    let (decoder, bytes) = header.unwrap();
    // 머리 9번째 바이트가 기둥 수다(screen_columns.rs)
    assert_eq!((decoder.size().width, decoder.size().height, bytes[8]), (768, 432, 2), "the slow link run");

    agent.send(&NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
    loop {
        if let AgentOutput::Message(AgentToNetMessage::SessionEnded { .. }) = agent.next_output() {
            break;
        }
    }
    agent.to_agent = None;
    assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
    let mut log = Vec::new();
    while let Ok(line) = agent.agent_log_lines.recv_timeout(STEP_TIMEOUT) {
        log.push(line);
    }
    assert!(log.iter().any(|line| line.contains("capture: screen codec 768x432, at most 20 fps, 2 columns")), "{log:#?}");
}

/// 스트림 프로필은 [화면] 단계가 정한다 — 스위치 없이 부드럽게는 stc2, 느린 회선은 stc3(그 이름을 모르는 뷰어에게는 stc2), 글자 우선 · 선명은 stc1 이다.
/// 뷰어가 알리지 않은 이름(`CaptureStart.screen_codec_video` · `screen_codec_large_block` 꺼짐)은 어느 단계 · 스위치에서도 나오지 않는다. 측정용 강제:
/// `screen` 은 얼린 단계도 stc1, `video` · `large-block` 은 글자 우선 밖을 stc2 · stc3 으로.
fn the_screen_step_picks_the_stream_profile_and_the_switch_only_forces_it() {
    use gpv_screen_codec::screen_stream_codec_name;
    // 둘째 칸 = 뷰어가 아는 가장 새 이름
    let cases = [
        (None, "stc3", RemoteScreenProfile::VideoSmooth, "stc2"),
        (None, "stc3", RemoteScreenProfile::SlowLink, "stc3"),
        (None, "stc3", RemoteScreenProfile::VideoSharp, "stc1"),
        (None, "stc3", RemoteScreenProfile::TextFirst, "stc1"),
        (None, "stc2", RemoteScreenProfile::VideoSmooth, "stc2"),
        (None, "stc2", RemoteScreenProfile::SlowLink, "stc2"),
        (None, "stc1", RemoteScreenProfile::VideoSmooth, "stc1"),
        (None, "stc1", RemoteScreenProfile::SlowLink, "stc1"),
        (Some("screen"), "stc3", RemoteScreenProfile::VideoSmooth, "stc1"),
        (Some("screen"), "stc3", RemoteScreenProfile::SlowLink, "stc1"),
        (Some("video"), "stc3", RemoteScreenProfile::VideoSharp, "stc2"),
        (Some("video"), "stc3", RemoteScreenProfile::SlowLink, "stc2"),
        (Some("video"), "stc1", RemoteScreenProfile::VideoSharp, "stc1"),
        (Some("video"), "stc3", RemoteScreenProfile::TextFirst, "stc1"),
        (Some("large-block"), "stc3", RemoteScreenProfile::VideoSharp, "stc3"),
        (Some("large-block"), "stc3", RemoteScreenProfile::SlowLink, "stc3"),
        (Some("large-block"), "stc2", RemoteScreenProfile::VideoSharp, "stc1"),
        (Some("large-block"), "stc3", RemoteScreenProfile::TextFirst, "stc1"),
    ];
    for (index, (switch, newest, profile, want)) in cases.into_iter().enumerate() {
        let input_log = HarnessInputLog::new(&format!("video-profile-{index}"));
        let mut fake_agent = Command::new(std::env::current_exe().unwrap());
        fake_agent.args(["--child", "--fake", "--fake-input-log"]).arg(&input_log.0);
        match switch {
            Some(value) => fake_agent.env("GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE", value),
            None => fake_agent.env_remove("GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE"),
        };
        let mut agent = AgentUnderTest::spawn(&mut fake_agent);
        agent.send(&NetToAgentMessage::SessionStart { label: "harness".into(), permission: RemotePermission::View, unattended: false });
        agent.send(&NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: profile, screen_codec_video: newest != "stc1", screen_codec_large_block: newest == "stc3" });
        let mut parser = FlvVideoParser::new();
        let header = 'header: loop {
            let AgentOutput::Video(chunk) = agent.next_output() else { continue };
            parser.feed(&chunk);
            while let Some(item) = parser.next_item().expect("the agent's video frames are not FLV") {
                match item {
                    FlvVideoItem::ScreenConfig(bytes) => break 'header bytes,
                    // PC 가 바쁘면 stc 자식이 첫 장 기한(2초)을 넘겨 H.264 로 내려간다 — 그 뒤로는 stc 머리가 오지 않는다(2026-12-27 에 끝없이 기다렸다)
                    FlvVideoItem::AvcConfig(_) => panic!("case {index}: the run fell back to H.264 before its first stc frame"),
                    _ => {}
                }
            }
        };
        assert_eq!(screen_stream_codec_name(&header), Ok(want), "case {index}: switch {switch:?}, the viewer knows up to {newest}, {profile:?}");
        agent.send(&NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
        loop {
            if let AgentOutput::Message(AgentToNetMessage::SessionEnded { .. }) = agent.next_output() {
                break;
            }
        }
        agent.to_agent = None;
        assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
    }
}

/// 제어 세션의 클립보드 스레드가 실제 프로세스에서 양쪽으로 돈다(§7.7). 가짜 클립보드라 이 PC 의 클립보드는 건드리지 않는다 —
/// 호스트의 "복사"는 환경 변수로 주고, 넣은 것은 가짜 입력 기록에 한 줄로 남는다.
fn clipboard_text_crosses_a_fake_control_session() {
    let input_log = HarnessInputLog::new("clipboard");
    let mut fake_agent = Command::new(std::env::current_exe().unwrap());
    fake_agent.args(["--child", "--fake", "--fake-input-log"]).arg(&input_log.0).env(gpv_remote_agent::FAKE_AGENT_HOST_CLIPBOARD_ENV, "copied on the host 한글");
    let mut agent = AgentUnderTest::spawn(&mut fake_agent);
    agent.send(&NetToAgentMessage::SessionStart { label: "harness".into(), permission: RemotePermission::Control, unattended: false });
    assert_eq!(agent.next_message(), AgentToNetMessage::LockSupport { can_lock: true });
    assert!(matches!(agent.next_message(), AgentToNetMessage::Displays { .. }));
    assert_eq!(agent.next_message(), AgentToNetMessage::ClipboardText { text: Redacted::new("copied on the host 한글".into()) });

    agent.send(&NetToAgentMessage::ClipboardText { text: Redacted::new("from the viewer\r\n".into()) });
    wait_for_input_log_lines(&input_log.0, 2);
    assert_eq!(input_log.lines()[1], json!({ "marker": "clipboardText", "text": "from the viewer\r\n" }));

    agent.to_agent = None;
    // 넣은 것을 되돌려 보내지 않았다 — 링크를 닫은 뒤의 메시지는 세션 종료뿐이다
    assert_eq!(agent.next_message(), AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ConnectionLost });
    assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
}

/// 호스트 net 이 시작할 때 묻는 모드(`--elevated-token-check`). 이 시험은 관리자 권한 없이 돈다 — 답은 "띄워도 된다"(0)이고,
/// 세션 링크를 열지 않으므로 stdout 에는 `Version` 프레임조차 쓰지 않는다. 승격된 토큰의 답(7)은 여기서 만들 수 없다(UAC 가 필요하다).
fn the_token_check_mode_answers_with_its_exit_code_and_nothing_else() {
    let answered = Command::new(std::env::current_exe().unwrap()).arg(AGENT_ELEVATED_TOKEN_CHECK_ARG).stdin(Stdio::null()).output().unwrap();
    assert_eq!(answered.status.code(), Some(gpv_remote_agent::AGENT_EXIT_OK), "stderr: {}", String::from_utf8_lossy(&answered.stderr));
    assert!(answered.stdout.is_empty(), "the token check wrote {} bytes to stdout", answered.stdout.len());
}

/// `--fake` 없이 띄운 도우미 — 출하되는 실행 경로다. 이 PC 의 실제 디스플레이를 세고 실제 백엔드대로 도우미 자신(이 바이너리)을
/// 캡쳐 자식으로 띄우지만, 그 자식은 `SILENT_CAPTURE_CHILD_ENV` 로 화면을 잡지 않고 잠자코 있는 역이다(실제 화면 캡쳐는
/// capture_supervisor.rs 의 `#[ignore]` 시험). 입력은 한 건도 보내지 않는다(**`Inject` 를 더하지 마라 — 이 도우미는 실제 키보드 ·
/// 마우스에 넣는다**).
/// **유인 · 보기 전용 세션이어야 한다**: 무인으로 바꾸면 세션이 끝날 때 도우미가 이 PC 를 잠근다.
fn the_real_backend_lists_displays_without_capturing_or_locking() {
    let mut agent = AgentUnderTest::spawn(Command::new(std::env::current_exe().unwrap()).arg("--child").env(SILENT_CAPTURE_CHILD_ENV, "1"));
    agent.send(&NetToAgentMessage::SessionStart { label: "M1b automated test".into(), permission: RemotePermission::View, unattended: false });
    // 실제 백엔드는 세션 동안 1초마다 이 PC 의 데스크톱을 잰다 — 시험 도중 화면이 잠기면(또는 느린 회차라 1초를 넘기면) 그 알림이 낀다
    let mut agent = SkippingControlReachNotices(agent);
    assert!(matches!(agent.next_message(), AgentToNetMessage::LockSupport { .. }), "the first message of a session is not LockSupport");
    let AgentToNetMessage::Displays { displays, .. } = agent.next_message() else { panic!("the second message of a session is not Displays") };
    println!("  real-backend: {} displays {displays:?}", displays.len());
    let no_display = AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::NoDisplay, detail: None });
    match displays.iter().find(|display| display.primary) {
        Some(primary) => {
            assert_eq!(displays.iter().filter(|display| display.primary).count(), 1, "{displays:?}");
            assert!(displays.iter().enumerate().all(|(index, display)| display.id == index as u32 && display.width >= 2 && display.height >= 2), "{displays:?}");
            // Linux 호스트에는 H.264 인코더가 없다 — 화면 코덱을 푸는 뷰어여야 후보(stc 하나)가 생겨 캡쳐 자식이 뜬다
            agent.send(&NetToAgentMessage::CaptureStart { display_id: primary.id, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: cfg!(target_os = "linux"), screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false });
            // 캡쳐 자식은 도우미 자신이다(여기서는 조용한 대역) — 따로 넘겨받는 실행 파일이 없다
            let silent_child = WatchedProcess::open(agent.0.capture_child_pid());
            // 첫 프레임 기한(2초) 전에 세션을 끝낸다 — 정리가 돌던 캡쳐 자식을 거둔 뒤에 끝을 알린다
            agent.send(&NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
            assert_eq!(agent.next_message(), AgentToNetMessage::CaptureExited { code: None });
            assert!(silent_child.exits_within(Duration::ZERO), "CaptureExited was sent while the capture child was still running");
        }
        // 실제 백엔드가 없는 OS, 또는 모니터가 없는 기계
        None => {
            assert!(displays.is_empty(), "{displays:?}");
            assert_eq!(agent.next_message(), no_display);
            agent.send(&NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false });
            assert_eq!(agent.next_message(), no_display);
            assert_eq!(agent.next_message(), AgentToNetMessage::CaptureExited { code: None });
            agent.send(&NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
        }
    }
    assert_eq!(agent.next_message(), AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ViewerLeft });
    let mut agent = agent.0;
    agent.to_agent = None;
    assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
}

/// 실제 백엔드의 도우미가 데스크톱 상태에 따라 끼워 보내는 알림(보안 화면 · 풀림)을 건너뛰고 읽는다.
struct SkippingControlReachNotices(AgentUnderTest);

impl SkippingControlReachNotices {
    fn next_message(&self) -> AgentToNetMessage {
        loop {
            match self.0.next_message() {
                AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::SecureDesktop | RemoteHostNoticeKind::ControlRestored, .. }) => {}
                message => return message,
            }
        }
    }

    fn send(&mut self, message: &NetToAgentMessage) {
        self.0.send(message);
    }
}

/// 뷰어가 캡쳐 재시작을 쏟아부은 뒤 세션이 끝난다. 밀린 재시작을 하나씩 다 하면(자식 kill + spawn 2,000번) net 이 정리를
/// 기다리는 3초(`AGENT_SESSION_END_TIMEOUT_MS`)를 넘겨 도우미가 강제 종료되고, 눌린 키가 그대로 남는다(T17).
fn a_backlog_of_capture_restarts_does_not_delay_session_end() {
    const NET_WAITS_FOR_SESSION_END: Duration = Duration::from_secs(3);
    let input_log = HarnessInputLog::new("restart-backlog");
    let mut agent = AgentUnderTest::start_session(CaptureChild::Silent, &input_log.0);
    agent.send(&control_left_down());
    wait_for_input_log_lines(&input_log.0, 2);

    let mut restarts_then_end = Vec::new();
    for _ in 0..2_000 {
        restarts_then_end.extend(encode_local_json_frame(&NetToAgentMessage::CaptureStop).unwrap());
        restarts_then_end.extend(encode_local_json_frame(&NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: !FAKE_HOST_HAS_H264, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }).unwrap());
    }
    restarts_then_end.extend(encode_local_json_frame(&NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft }).unwrap());
    let asked_at = Instant::now();
    agent.to_agent.as_mut().unwrap().write_all(&restarts_then_end).unwrap();
    let session_ended = loop {
        match agent.from_agent.recv_timeout(NET_WAITS_FOR_SESSION_END.saturating_sub(asked_at.elapsed())) {
            Ok(AgentOutput::Message(AgentToNetMessage::SessionEnded { locked, reason })) => break Some((locked, reason)),
            Ok(_) => {}
            // 기한이 지났거나 도우미가 stdout 을 닫았다.
            Err(_) => break None,
        }
    };
    println!("  restart-backlog: waited {:?} for SessionEnded behind 2,000 capture restarts", asked_at.elapsed());
    assert_eq!(session_ended, Some((true, RemoteSessionEndReason::ViewerLeft)), "the session cleanup was not reported within 3 s");
    assert_eq!(
        input_log.lines(),
        [
            json!({ "marker": "sessionStart", "label": "harness", "permission": "control", "unattended": true }),
            json!({ "t": "key", "code": "ControlLeft", "down": true, "repeat": false }),
            json!({ "marker": "releaseAll", "released": [{ "t": "key", "code": "ControlLeft", "down": false, "repeat": false }] }),
            json!({ "marker": "sessionEnd", "reason": "viewerLeft" }),
            json!({ "marker": "lockRequested" }),
        ]
    );
    agent.to_agent = None;
    assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
}

/// 인코더를 못 열고도 끝나지 않는 캡쳐 도구(M0 V2 의 amf) 역 — 종료를 기다리지 않고 첫 프레임 기한에 죽여야 한다.
fn a_capture_child_without_a_first_frame_is_killed_at_the_deadline() {
    let input_log = HarnessInputLog::new("first-frame-deadline");
    let mut agent = AgentUnderTest::start_session(CaptureChild::Silent, &input_log.0);
    let silent_child = WatchedProcess::open(agent.capture_child_pid());
    let spawned_at = Instant::now();
    let exit_code = loop {
        if let AgentOutput::Message(AgentToNetMessage::CaptureExited { code }) = agent.next_output() {
            break code;
        }
    };
    let killed_after = spawned_at.elapsed();
    println!("  first-frame-deadline: silent capture child ended {killed_after:?} after it was spawned");
    assert_eq!(exit_code, None, "the silent child ended by itself");
    assert!(killed_after >= Duration::from_millis(1_900) && killed_after < Duration::from_secs(5), "{killed_after:?}");
    assert!(silent_child.exits_within(Duration::ZERO), "CaptureExited was sent while the capture child was still running");

    // 감독 루프는 재시도 대기 중이거나 자식을 다시 띄웠다 — 링크를 닫으면 어느 쪽이든 거두고 끝난다.
    agent.to_agent = None;
    assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
}

/// 가짜 도우미가 띄우는 캡쳐 자식이 무엇을 하는가.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureChild {
    /// 시험 무늬를 낸다(제품의 가짜 모드 그대로 — Windows 는 소프트웨어 MFT 의 H.264, 그 밖은 stc).
    TestPattern,
    /// 아무것도 쓰지 않고 `SILENT_CAPTURE_TOOL_LIFETIME` 동안 산다.
    Silent,
}

#[derive(Debug)]
enum AgentOutput {
    Version(String),
    Message(AgentToNetMessage),
    Video(Vec<u8>),
}

/// 테스트가 net 역을 하며 띄운 도우미. 실패로 풀려도 남기지 않는다.
struct AgentUnderTest {
    process: Child,
    to_agent: Option<ChildStdin>,
    /// 도우미 stdout 의 프레임 — 도우미가 stdout 을 닫으면 채널도 닫힌다.
    from_agent: mpsc::Receiver<AgentOutput>,
    agent_log_lines: mpsc::Receiver<String>,
}

impl Drop for AgentUnderTest {
    fn drop(&mut self) {
        // 이미 끝난 도우미에는 아무 일도 하지 않는다.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl AgentUnderTest {
    /// 가짜 도우미를 띄우고 무인 제어 세션과 캡쳐를 시작시킨다. 캡쳐 자식은 도우미 자신이다(가짜 모드는 시험 무늬).
    fn start_session(capture_child: CaptureChild, input_log: &Path) -> Self {
        let mut fake_agent = Command::new(std::env::current_exe().unwrap());
        fake_agent.args(["--child", "--fake", "--fake-input-log"]).arg(input_log);
        if capture_child == CaptureChild::Silent {
            fake_agent.env(SILENT_CAPTURE_CHILD_ENV, "1");
        }
        let mut agent = Self::spawn(&mut fake_agent);
        agent.send(&NetToAgentMessage::SessionStart { label: "harness".into(), permission: RemotePermission::Control, unattended: true });
        agent.send(&NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: !FAKE_HOST_HAS_H264, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false });
        agent
    }

    /// 도우미를 띄우고 `Version` 을 보낸다.
    fn spawn(agent_command: &mut Command) -> Self {
        let mut process = agent_command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let (frames, from_agent) = mpsc::channel();
        let mut agent_stdout = process.stdout.take().unwrap();
        std::thread::spawn(move || {
            while let Some(frame) = read_agent_frame(&mut agent_stdout) {
                if frames.send(frame).is_err() {
                    break;
                }
            }
        });
        let (log_lines, agent_log_lines) = mpsc::channel();
        let agent_stderr = BufReader::new(process.stderr.take().unwrap());
        std::thread::spawn(move || {
            for line in agent_stderr.lines().map_while(Result::ok) {
                eprintln!("    [agent] {line}");
                if log_lines.send(line).is_err() {
                    break;
                }
            }
        });
        let mut agent = Self { to_agent: process.stdin.take(), process, from_agent, agent_log_lines };
        agent.to_agent.as_mut().unwrap().write_all(&encode_local_version_frame(TEST_APP_VERSION).unwrap()).unwrap();
        agent
    }

    /// 다음 JSON 메시지(영상 · `Version` 은 넘긴다).
    fn next_message(&self) -> AgentToNetMessage {
        loop {
            if let AgentOutput::Message(message) = self.next_output() {
                return message;
            }
        }
    }

    fn send(&mut self, message: &NetToAgentMessage) {
        self.to_agent.as_mut().unwrap().write_all(&encode_local_json_frame(message).unwrap()).unwrap();
    }

    fn next_output(&self) -> AgentOutput {
        self.from_agent.recv_timeout(STEP_TIMEOUT).expect("the agent wrote nothing for 20 s or closed its stdout")
    }

    fn capture_child_pid(&self) -> u32 {
        loop {
            let line = self.agent_log_lines.recv_timeout(STEP_TIMEOUT).expect("the agent never logged its capture child's pid");
            if let Some(pid) = line.split("capture child spawned pid=").nth(1).and_then(|rest| rest.split(' ').next()) {
                return pid.parse().unwrap();
            }
        }
    }

    /// 프레임 태그 `count` 개가 올 때까지 읽는다. 돌려주는 값은 (코덱, 첫 프레임부터 마지막 프레임까지 걸린 시간). stc 실행은 청한 만큼만
    /// 오므로 장을 받을 때마다 뷰어처럼 다음 장을 청한다.
    fn read_video_frames(&mut self, count: usize) -> (String, Duration) {
        use gpv_remote_core::wire::SCREEN_FRAMES_IN_FLIGHT_MAX;
        let mut parser = FlvVideoParser::new();
        let mut codec = None;
        let mut frame_arrivals = Vec::new();
        while frame_arrivals.len() < count {
            if let AgentOutput::Video(flv_chunk) = self.next_output() {
                parser.feed(&flv_chunk);
                while let Some(item) = parser.next_item().expect("the agent's video frames are not FLV") {
                    match item {
                        FlvVideoItem::AvcConfig(config) => {
                            assert!(FAKE_HOST_HAS_H264, "the fake capture sent H.264 on a host without an H.264 candidate");
                            codec = Some(gpv_remote_core::avc::avc_codec_string(&config).unwrap());
                        }
                        FlvVideoItem::ScreenConfig(_) => {
                            assert!(!FAKE_HOST_HAS_H264, "the fake capture sent a screen codec header nobody asked for");
                            codec = Some(gpv_screen_codec::SCREEN_CODEC_NAME.to_string());
                        }
                        FlvVideoItem::Frame { keyframe, .. } => {
                            assert!(codec.is_some(), "a frame came before the stream head");
                            assert!(keyframe || !frame_arrivals.is_empty(), "the first frame is not a keyframe");
                            frame_arrivals.push(Instant::now());
                            if !FAKE_HOST_HAS_H264 {
                                let drawn = frame_arrivals.len() as u32;
                                self.send(&NetToAgentMessage::ScreenRequest { view: 0, drawn, up_to: drawn + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 0 });
                            }
                        }
                        // 시험 무늬는 첫 프레임 앞에 커서 모양을 한 번 끼운다
                        FlvVideoItem::CursorShape(_) => assert!(frame_arrivals.is_empty(), "a cursor shape came after the first frame"),
                    }
                }
            }
        }
        (codec.unwrap(), frame_arrivals[count - 1] - frame_arrivals[0])
    }

    fn exit_code(&mut self) -> i32 {
        let give_up_at = Instant::now() + STEP_TIMEOUT;
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status.code().expect("the agent was killed by a signal");
            }
            assert!(Instant::now() < give_up_at, "the agent did not exit within 20 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn read_agent_frame(agent_stdout: &mut impl Read) -> Option<AgentOutput> {
    let mut prefix = [0u8; LOCAL_FRAME_PREFIX_BYTES];
    agent_stdout.read_exact(&mut prefix).ok()?;
    let (kind, body_len) = parse_local_frame_prefix(prefix).expect("the agent wrote a broken frame");
    let mut body = vec![0u8; body_len];
    agent_stdout.read_exact(&mut body).ok()?;
    Some(match kind {
        LocalFrameKind::Video => AgentOutput::Video(body),
        LocalFrameKind::ViewVideo => panic!("the agent sent an extra view's video, but no test here opens one"),
        LocalFrameKind::Json => match decode_local_json_body::<LocalHandshake>(&body) {
            Ok(LocalHandshake::Version { app }) => AgentOutput::Version(app),
            Err(_) => AgentOutput::Message(decode_local_json_body(&body).expect("the agent wrote a message this test does not know")),
        },
    })
}

/// 테스트가 끝나면(실패해도) 지우는 가짜 입력 기록 파일.
struct HarnessInputLog(PathBuf);

impl HarnessInputLog {
    fn new(scenario: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-agent-process-{}-{scenario}.jsonl", std::process::id()));
        // 지난 실행이 남긴 것이 없으면 지울 것도 없다.
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn lines(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(&self.0).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }
}

impl Drop for HarnessInputLog {
    fn drop(&mut self) {
        // 도우미가 한 줄도 적기 전에 실패했으면 파일이 없다.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 도우미가 기록 파일에 `count` 줄을 적을 때까지 기다린다. 입력을 보낸 직후에 세션을 끝내면 그 입력은 처리되지 않을 수
/// 있다 — 도우미는 세션의 끝을 본 순간 줄 서 있던 입력을 넘긴다.
fn wait_for_input_log_lines(input_log: &Path, count: usize) {
    let give_up_at = Instant::now() + STEP_TIMEOUT;
    loop {
        // 도우미가 첫 줄을 적기 전에는 파일이 없다.
        let lines = std::fs::read_to_string(input_log).map_or(0, |text| text.matches('\n').count());
        if lines >= count {
            return;
        }
        assert!(Instant::now() < give_up_at, "the fake input log has {lines} lines after 20 s, expected {count}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 살아 있을 때 잡아 둔 프로세스. Windows 는 핸들을 쥐고 있어 그 PID 가 다른 프로세스로 재사용되지 않는다.
struct WatchedProcess {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    pid: u32,
}

impl WatchedProcess {
    #[cfg(windows)]
    fn open(pid: u32) -> Self {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!handle.is_null(), "process {pid} is not running: {}", std::io::Error::last_os_error());
        Self { handle }
    }

    #[cfg(windows)]
    fn exits_within(&self, timeout: Duration) -> bool {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        unsafe { WaitForSingleObject(self.handle, timeout.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    #[cfg(unix)]
    fn open(pid: u32) -> Self {
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0, "process {pid} is not running");
        Self { pid }
    }

    #[cfg(unix)]
    fn exits_within(&self, timeout: Duration) -> bool {
        let give_up_at = Instant::now() + timeout;
        loop {
            if unsafe { libc::kill(self.pid as libc::pid_t, 0) } != 0 {
                return true;
            }
            if Instant::now() >= give_up_at {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(windows)]
impl Drop for WatchedProcess {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
    }
}

fn control_left_down() -> NetToAgentMessage {
    NetToAgentMessage::Inject { events: Redacted::new(vec![RemoteInputEvent::Key { code: "ControlLeft".into(), down: true, repeat: false }]) }
}

/// 무인 세션에서 Ctrl 을 누른 채 끝났을 때 기록 파일에 남아야 하는 것.
fn expected_unattended_session_log() -> Vec<serde_json::Value> {
    vec![
        json!({ "marker": "sessionStart", "label": "harness", "permission": "control", "unattended": true }),
        json!({ "t": "key", "code": "ControlLeft", "down": true, "repeat": false }),
        json!({ "marker": "releaseAll", "released": [{ "t": "key", "code": "ControlLeft", "down": false, "repeat": false }] }),
        json!({ "marker": "sessionEnd", "reason": "connectionLost" }),
        json!({ "marker": "lockRequested" }),
    ]
}

fn closing_the_link_stops_capture_then_ends_the_session() {
    let input_log = HarnessInputLog::new("link-closed");
    let mut agent = AgentUnderTest::start_session(CaptureChild::TestPattern, &input_log.0);
    assert!(matches!(agent.next_output(), AgentOutput::Version(version) if version == TEST_APP_VERSION));
    // 가짜 모니터는 해상도 메뉴(1280×720 · 640×360)를 싣는다
    let expected_displays = vec![RemoteDisplay { id: 0, width: 1280, height: 720, primary: true, modes: vec![RemoteDisplayMode { width: 1280, height: 720 }, RemoteDisplayMode { width: 640, height: 360 }] }];
    assert!(matches!(agent.next_output(), AgentOutput::Message(AgentToNetMessage::LockSupport { can_lock: true })));
    assert!(matches!(agent.next_output(), AgentOutput::Message(AgentToNetMessage::Displays { displays, .. }) if displays == expected_displays));
    let capture_child = WatchedProcess::open(agent.capture_child_pid());

    let (codec, thirty_frames_took) = agent.read_video_frames(31);
    println!("  link-closed: codec {codec}, 30 frame intervals in {thirty_frames_took:?}");
    // 후보의 fps(H.264 30 · stc 60)로 흐른다 — 인코더가 낼 수 있는 만큼 쏟아내는 것이 아니다
    assert!(thirty_frames_took >= Duration::from_millis(if FAKE_HOST_HAS_H264 { 700 } else { 400 }), "{thirty_frames_took:?}");

    agent.send(&control_left_down());
    wait_for_input_log_lines(&input_log.0, 2);
    agent.to_agent = None;
    let mut closing_messages = Vec::new();
    while let Ok(output) = agent.from_agent.recv_timeout(STEP_TIMEOUT) {
        match output {
            AgentOutput::Message(message) => closing_messages.push(message),
            // CaptureExited 가 그 실행의 끝이다 — 뒤에 영상이 더 오면 net 의 FLV 파서가 깨진다
            AgentOutput::Video(_) => assert!(closing_messages.is_empty(), "video came after {closing_messages:?}"),
            AgentOutput::Version(_) => panic!("a second version frame"),
        }
    }
    // stc 자식은 장 요청 파이프가 닫히면 스스로 끝으로 가므로 거두기 전에 끝났을 수도 있다(0)
    assert!(
        matches!(closing_messages[..], [AgentToNetMessage::CaptureExited { code: None | Some(0) }, AgentToNetMessage::SessionEnded { locked: true, reason: gpv_remote_core::wire::RemoteSessionEndReason::ConnectionLost }]),
        "{closing_messages:?}"
    );
    assert_eq!(agent.exit_code(), gpv_remote_agent::AGENT_EXIT_OK);
    assert!(capture_child.exits_within(Duration::ZERO), "the capture child outlived an agent that exited normally");
    assert_eq!(input_log.lines(), expected_unattended_session_log());
}

/// `--stand-in-net <input log>`: net 역을 하는 중간 프로세스. 세션을 열어 두고 PID 들을 알린 뒤 죽기를 기다린다.
fn stand_in_net(input_log: &Path) -> ! {
    let mut agent = AgentUnderTest::start_session(CaptureChild::TestPattern, input_log);
    let capture_child_pid = agent.capture_child_pid();
    agent.read_video_frames(5);
    agent.send(&control_left_down());
    wait_for_input_log_lines(input_log, 2);
    println!("{} {capture_child_pid}", agent.process.id());
    // 도우미의 출력을 계속 비운다 — 테스트가 이 프로세스를 죽일 때까지. 도우미가 먼저 끝났으면 그것이 실패다.
    while agent.from_agent.recv().is_ok() {}
    std::process::exit(1)
}

fn a_killed_net_still_gets_keys_released_and_the_desktop_locked() {
    let input_log = HarnessInputLog::new("net-killed");
    let mut net = Command::new(std::env::current_exe().unwrap())
        .arg("--stand-in-net")
        .arg(&input_log.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pids_line = String::new();
    BufReader::new(net.stdout.take().unwrap()).read_line(&mut pids_line).unwrap();
    let pids: Vec<u32> = pids_line.split_whitespace().map(|pid| pid.parse().unwrap()).collect();
    let [agent_pid, capture_child_pid] = pids[..] else {
        // 중간 프로세스가 PID 를 알리기 전에 죽었다 — 그 이유는 위의 stderr 에 있다.
        let _ = net.kill();
        panic!("the stand-in net printed {pids_line:?} instead of two pids");
    };
    let (agent, capture_child) = (WatchedProcess::open(agent_pid), WatchedProcess::open(capture_child_pid));

    // net 이 죽으면 도우미의 stdin · stdout · stderr 가 한꺼번에 끊긴다.
    let killed_at = Instant::now();
    net.kill().unwrap();
    net.wait().unwrap();
    assert!(agent.exits_within(STEP_TIMEOUT), "the agent outlived its net");
    println!("  net-killed: agent gone {:?} after its net was killed", killed_at.elapsed());
    assert!(capture_child.exits_within(Duration::ZERO), "the capture child outlived the agent");
    assert_eq!(input_log.lines(), expected_unattended_session_log());
}

/// `CaptureChild::Silent` 쪽이 판별력이 있다 — 프레임을 쓰는 자식은 묶어 두지 않아도 다음 프레임에서 깨진 파이프를 만나
/// 곧 끝난다(M0 V7: 잡 없이 98ms / 정지 화면 13초 이상).
fn the_capture_child_dies_with_a_killed_agent(capture_child: CaptureChild, scenario: &str, frames_before_kill: usize) {
    let input_log = HarnessInputLog::new(&format!("agent-killed-{scenario}"));
    let mut agent = AgentUnderTest::start_session(capture_child, &input_log.0);
    let capture_child = WatchedProcess::open(agent.capture_child_pid());
    if frames_before_kill > 0 {
        agent.read_video_frames(frames_before_kill);
    }

    let killed_at = Instant::now();
    agent.process.kill().unwrap();
    assert!(capture_child.exits_within(Duration::from_secs(1)), "the {scenario} capture child was still running 1 s after its agent was killed");
    println!("  agent-killed({scenario}): capture child gone {:?} after the agent was killed", killed_at.elapsed());
    // 정리할 틈 없이 죽었다 — 기록은 세션 시작에서 멈춰 있다
    assert_eq!(input_log.lines().len(), 1);
}
