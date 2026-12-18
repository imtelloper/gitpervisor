//! 호스트 net ↔ 도우미 링크(설계서 §8.5). net 은 화면도 입력도 만지지 못하고, 그 일은 전부 이 링크 너머에서 일어난다.
//!
//! 링크는 읽는 쪽·쓰는 쪽 스트림 한 쌍일 뿐이다 — 제품에서는 자식 프로세스의 stdio, 통합 테스트에서는 메모리 파이프.
//! 도우미가 넘기는 영상은 캡쳐 자식 stdout 의 FLV 조각 그대로이고, 여기서 실행(run) 단위의 avcC·프레임으로 가른다.

use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use gpv_remote_core::flv::{flv_chunk_starts_new_file, FlvCursorShape, FlvError, FlvVideoItem, FlvVideoParser};
use gpv_remote_core::local_frame::{split_local_view_video_body, AgentToNetMessage, LocalFrameKind, NetToAgentMessage, AGENT_ELEVATED_TOKEN_CHECK_ARG, AGENT_EXIT_ELEVATED_TOKEN};
use gpv_remote_core::wire::RemoteSessionEndReason;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::remote_frame_io::{decode_local_json_message, local_json_frame, read_local_frame, write_message_frame};

/// 도우미의 세션 종료 정리(눌린 키 해제 → 캡쳐 자식 kill + wait → 화면 유지 해제 → 잠금 → 확인)를 기다리는 기한.
/// 넘기면 링크를 닫는다 — 도우미는 링크가 끊겨도 같은 정리를 스스로 한다(§11.1).
pub const AGENT_SESSION_END_TIMEOUT_MS: u64 = 3_000;
/// 링크를 닫은 뒤 도우미가 그 정리를 마치고 스스로 끝나기를 기다리는 기한. 위 기한에 이어서 따로 잰다: 같은 기한을 다시 쓰면
/// 보고가 늦은 도우미는 링크가 닫히는 순간 kill 되어, 눌린 키 해제가 돌 틈이 없다(T17). 도우미의 주 스레드가 가장 오래
/// 묶이는 캡쳐 정지 대기(2초 — agent 의 `CAPTURE_STOP_TIMEOUT_MS`)보다 길어야 한다.
pub const AGENT_EXIT_AFTER_LINK_CLOSE_TIMEOUT_MS: u64 = 3_000;
const AGENT_EVENT_QUEUE: usize = 64;

pub type AgentLinkReader = Box<dyn AsyncRead + Send + Unpin>;
pub type AgentLinkWriter = Box<dyn AsyncWrite + Send + Unpin>;

pub struct HostAgentChild {
    pub process: tokio::process::Child,
    pub exe: PathBuf,
}

pub struct HostAgentLink {
    pub reader: AgentLinkReader,
    pub writer: AgentLinkWriter,
    /// None = 이 net 이 도우미 프로세스를 쥐지 않았다 — 메모리 링크(테스트) · 로그온 모드(서비스가 띄우고, 종료를 기다려 판단하는 것도
    /// 서비스다 — remote-logon-screen §4.1 ②). 그때 세션 끝(`end_agent_session`)은 링크만 닫고 기다리지 않는다.
    pub child: Option<HostAgentChild>,
}

pub type HostAgentLaunch = Pin<Box<dyn Future<Output = io::Result<HostAgentLink>> + Send>>;

/// 세션이 시작될 때마다 불린다. future 인 이유: 로그온 모드는 서비스 왕복(도우미 요청 → 파이프 이름)을 기다린다(검토 I3).
/// 자식 모드는 곧바로 띄우고 끝난 future 를 돌려준다.
pub type HostAgentLauncher = Arc<dyn Fn() -> HostAgentLaunch + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostAgentCommandLine {
    pub agent_exe: PathBuf,
    #[cfg(feature = "local-test-relay")]
    pub fake_input_log: Option<PathBuf>,
}

// 출하 빌드에는 인자가 `--child` 하나뿐이다 — 가짜 도우미의 기록 파일만 명령줄에서 온다.
#[cfg_attr(not(feature = "local-test-relay"), allow(unused_variables))]
pub fn child_agent_args(command_line: &HostAgentCommandLine) -> Vec<OsString> {
    #[cfg(feature = "local-test-relay")]
    if let Some(log) = &command_line.fake_input_log {
        return vec!["--child".into(), "--fake".into(), "--fake-input-log".into(), log.clone().into_os_string()];
    }
    vec!["--child".into()]
}

pub fn child_agent_launcher(command_line: HostAgentCommandLine) -> HostAgentLauncher {
    Arc::new(move || Box::pin(std::future::ready(start_child_agent(&command_line))))
}

fn start_child_agent(command_line: &HostAgentCommandLine) -> io::Result<HostAgentLink> {
    let mut command = tokio::process::Command::new(&command_line.agent_exe);
    command.args(child_agent_args(command_line)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    // net 은 콘솔 없이 떠 있다 — 플래그가 없으면 Windows 가 도우미에게 새 콘솔 창을 띄워 준다
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut process = command.spawn()?;
    match (process.stdout.take(), process.stdin.take()) {
        (Some(stdout), Some(stdin)) => Ok(HostAgentLink { reader: Box::new(stdout), writer: Box::new(stdin), child: Some(HostAgentChild { process, exe: command_line.agent_exe.clone() }) }),
        _ => Err(io::Error::other(format!("agent {} started without stdio pipes", command_line.agent_exe.display()))),
    }
}

/// "이 토큰으로 자식 모드를 띄워도 되는가"에 대한 도우미의 답(설계서 §7.5 마지막 문단).
#[derive(Debug, PartialEq, Eq)]
pub enum HostTokenCheck {
    NotElevated,
    /// 관리자 권한으로 떠 있다 — 도우미가 넣는 입력이 승격 창에도 닿게 된다.
    Elevated,
    /// 답을 듣지 못했다(로그에 적을 이유).
    Unanswered(String),
}

pub fn host_token_check_from_agent_exit(exit_code: Option<i32>) -> HostTokenCheck {
    match exit_code {
        Some(0) => HostTokenCheck::NotElevated,
        Some(AGENT_EXIT_ELEVATED_TOKEN) => HostTokenCheck::Elevated,
        Some(other) => HostTokenCheck::Unanswered(format!("the agent answered the token check with exit code {other}")),
        None => HostTokenCheck::Unanswered("the agent was killed before it answered the token check".to_string()),
    }
}

/// net 은 OS API 를 부르지 않는다(이 크레이트는 unsafe 를 금지한다) — 토큰을 읽을 수 있는 도우미에게 묻는다. 도우미는 net 의
/// 자식이라 같은 토큰을 물려받으므로 그 답이 곧 이 프로세스의 답이다. 시작할 때 한 번, 런타임을 띄우기 전에 부른다(블로킹).
pub fn ask_agent_whether_token_is_elevated(agent_exe: &Path) -> HostTokenCheck {
    let mut command = std::process::Command::new(agent_exe);
    command.arg(AGENT_ELEVATED_TOKEN_CHECK_ARG).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match command.status() {
        Ok(status) => host_token_check_from_agent_exit(status.code()),
        Err(e) => HostTokenCheck::Unanswered(format!("agent {} could not be run for the token check: {e}", agent_exe.display())),
    }
}

pub enum HostAgentEvent {
    Message(AgentToNetMessage),
    /// 캡쳐 자식 stdout 의 조각.
    Video(Vec<u8>),
    /// 보조 화면(`view` ≥ 1) 캡쳐 자식 stdout 의 조각.
    ViewVideo { view: u8, chunk: Vec<u8> },
}

/// 도우미가 보낸 프레임을 채널로 옮긴다. 링크가 끝나거나 깨지면 채널이 닫힌다 — 받는 쪽은 그것을 도우미의 죽음으로 본다.
/// 받는 쪽이 놓으면(세션이 끝남) 읽는 쪽도 곧바로 놓는다: 로그온 모드의 파이프는 읽기 · 쓰기가 한 핸들이라 둘 다 놓아야 닫히고,
/// 그래야 도우미가 stdin EOF 로 정리를 시작한다.
pub fn spawn_agent_frame_reader(mut reader: AgentLinkReader) -> mpsc::Receiver<HostAgentEvent> {
    let (events_tx, events_rx) = mpsc::channel(AGENT_EVENT_QUEUE);
    tokio::spawn(async move {
        loop {
            let frame = tokio::select! {
                frame = read_local_frame(&mut reader) => frame,
                () = events_tx.closed() => break,
            };
            let event = match frame {
                Ok(Some((LocalFrameKind::Video, chunk))) => HostAgentEvent::Video(chunk),
                Ok(Some((LocalFrameKind::ViewVideo, body))) => match split_local_view_video_body(&body) {
                    Some((view, chunk)) => HostAgentEvent::ViewVideo { view, chunk: chunk.to_vec() },
                    None => {
                        eprintln!("remote-net: agent sent a view video frame without a view number");
                        break;
                    }
                },
                Ok(Some((LocalFrameKind::Json, body))) => match decode_local_json_message(&body) {
                    Ok(message) => HostAgentEvent::Message(message),
                    Err(e) => {
                        eprintln!("remote-net: agent sent a message this build does not know: {e}");
                        break;
                    }
                },
                Ok(None) => break,
                Err(e) => {
                    eprintln!("remote-net: agent link read failed: {e}");
                    break;
                }
            };
            if events_tx.send(event).await.is_err() {
                break;
            }
        }
    });
    events_rx
}

/// 도우미가 링크를 읽지 않으면 기한 뒤 오류다 — 부르는 쪽은 그것을 도우미의 죽음으로 다룬다.
pub async fn send_to_agent(writer: &mut AgentLinkWriter, message: &NetToAgentMessage) -> io::Result<()> {
    write_message_frame(writer, &local_json_frame(message)?).await
}

/// 세션을 끝낸다: `SessionEnd` → 도우미의 `SessionEnded` 를 기다림 → 링크를 닫음 → 프로세스 종료를 기다림. 앞의 둘과 뒤의 하나가
/// 기한을 따로 쓴다(`AGENT_SESSION_END_TIMEOUT_MS` · `AGENT_EXIT_AFTER_LINK_CLOSE_TIMEOUT_MS`).
/// `reason` 이 None 이면 도우미가 이미 스스로 세션을 끝내고 보고했다 — 다시 묻지 않는다(도우미는 정리를 한 번만 보고한다).
/// 돌려주는 것은 도우미가 보고한 잠금 여부(보고 없이 끝났으면 None).
pub async fn end_agent_session(mut writer: AgentLinkWriter, events: &mut mpsc::Receiver<HostAgentEvent>, child: Option<HostAgentChild>, reason: Option<RemoteSessionEndReason>) -> Option<bool> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(AGENT_SESSION_END_TIMEOUT_MS);
    let mut locked = None;
    let asked = match reason {
        Some(reason) => send_to_agent(&mut writer, &NetToAgentMessage::SessionEnd { reason }).await.map(|()| true),
        None => Ok(false),
    };
    match asked {
        Ok(false) => {}
        Ok(true) => {
            let wait_for_report = async {
                while let Some(event) = events.recv().await {
                    if let HostAgentEvent::Message(AgentToNetMessage::SessionEnded { locked: reported, .. }) = event {
                        return Some(reported);
                    }
                }
                None
            };
            match tokio::time::timeout_at(deadline, wait_for_report).await {
                Ok(reported) => locked = reported,
                Err(_) => eprintln!("remote-net: agent did not report its session cleanup within {AGENT_SESSION_END_TIMEOUT_MS}ms"),
            }
        }
        // 이미 죽은 도우미 — 정리는 도우미의 종료 경로가 한 것이다
        Err(e) => eprintln!("remote-net: could not tell the agent the session ended: {e}"),
    }
    drop(writer);
    // child 가 None 이면 기다릴 프로세스가 없다(메모리 링크 · 로그온 모드 — 서비스가 기다린다)
    if let Some(HostAgentChild { mut process, exe }) = child {
        if tokio::time::timeout(Duration::from_millis(AGENT_EXIT_AFTER_LINK_CLOSE_TIMEOUT_MS), process.wait()).await.is_err() {
            eprintln!("remote-net: agent {} did not exit after its link closed, killing it", exe.display());
            if let Err(e) = process.kill().await {
                eprintln!("remote-net: killing agent {} failed: {e}", exe.display());
            }
        }
    }
    locked
}

/// 도우미가 청하지 않은 `SessionEnded` 에 실어 보낸 사유를 세션의 종료 사유로 옮긴다. 도우미는 뷰어를 모른다 — 도우미가 말하는
/// "링크 끊김"은 net ↔ 도우미 링크이고(읽지 못한 프레임), 세션으로 보면 캡쳐를 잃은 것이다. 뷰어 쪽 사유(`connectionLost` ·
/// `viewerLeft`)를 그대로 쓰면 아직 붙어 있는 뷰어에 `Bye` 를 보내지 않고 끊게 된다.
pub fn session_end_reason_reported_by_agent(reported: RemoteSessionEndReason) -> RemoteSessionEndReason {
    match reported {
        RemoteSessionEndReason::ConnectionLost | RemoteSessionEndReason::ViewerLeft => RemoteSessionEndReason::CaptureFailed,
        agent_side => agent_side,
    }
}

// Debug 를 달지 않는다 — 프레임 바이트(화면 내용)가 로그로 나갈 길을 만들지 않는다(§11.6).
#[derive(Clone, PartialEq, Eq)]
pub enum CaptureRunItem {
    /// 새 인코더 실행의 avcC — 새 영상 스트림의 머리가 된다.
    RunStarted { avcc: Vec<u8> },
    /// 자체 화면 코덱 실행이 시작됐다 — 코덱의 스트림 머리.
    ScreenRunStarted { stream_header: Vec<u8> },
    Frame { keyframe: bool, ts_ms: u32, data: Vec<u8> },
    /// 캡쳐 자식이 끼운 커서 모양(input-1 1단계) — 영상 스트림으로는 가지 않는다(세션이 제어 스트림으로 보낸다).
    CursorShape(FlvCursorShape),
    /// 이 실행의 FLV 가 깨졌다. 다시 맞출 경계가 없으므로 다음 실행까지 버린다.
    RunBroken(FlvError),
}

/// 도우미가 넘긴 FLV 조각을 실행 단위로 가른다. 실행의 경계는 FLV 파일 머리다(`flv_chunk_starts_new_file`) —
/// 도우미는 캡쳐 자식의 stdout 을 읽은 그대로 한 프레임씩 넘기므로 새 자식의 첫 조각은 늘 머리로 시작한다.
#[derive(Default)]
pub struct CaptureRunSplitter {
    /// None = 다음 실행의 머리가 올 때까지 버리는 중.
    run: Option<CaptureRunParse>,
}

struct CaptureRunParse {
    parser: FlvVideoParser,
    config_seen: bool,
}

impl CaptureRunSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 캡쳐를 멈추거나 다시 띄우라고 한 뒤에 부른다 — 그 명령보다 먼저 파이프에 들어와 있던 옛 실행의 조각을 버린다.
    pub fn discard_until_next_run(&mut self) {
        self.run = None;
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<CaptureRunItem> {
        if flv_chunk_starts_new_file(chunk) {
            self.run = Some(CaptureRunParse { parser: FlvVideoParser::new(), config_seen: false });
        }
        let Some(run) = &mut self.run else { return Vec::new() };
        run.parser.feed(chunk);
        let mut items = Vec::new();
        loop {
            match run.parser.next_item() {
                Ok(None) => break,
                Ok(Some(FlvVideoItem::AvcConfig(avcc))) => {
                    run.config_seen = true;
                    items.push(CaptureRunItem::RunStarted { avcc });
                }
                Ok(Some(FlvVideoItem::ScreenConfig(stream_header))) => {
                    run.config_seen = true;
                    items.push(CaptureRunItem::ScreenRunStarted { stream_header });
                }
                // avcC 보다 먼저 온 프레임은 디코더가 풀 수 없다
                Ok(Some(FlvVideoItem::Frame { keyframe, ts_ms, data })) if run.config_seen => items.push(CaptureRunItem::Frame { keyframe, ts_ms, data }),
                Ok(Some(FlvVideoItem::Frame { .. })) => {}
                Ok(Some(FlvVideoItem::CursorShape(shape))) => items.push(CaptureRunItem::CursorShape(shape)),
                Err(e) => {
                    items.push(CaptureRunItem::RunBroken(e));
                    self.run = None;
                    break;
                }
            }
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLV_FIXTURE: &[u8] = include_bytes!("../../core/tests/fixtures/testsrc2_x264_8frames.flv");

    /// 첫 조각은 파일 머리부터(자식 stdout 의 첫 읽기), 나머지는 `chunk_len` 씩.
    fn feed_run(splitter: &mut CaptureRunSplitter, chunk_len: usize) -> Vec<CaptureRunItem> {
        FLV_FIXTURE.chunks(chunk_len).flat_map(|chunk| splitter.feed(chunk)).collect()
    }

    fn frame_count(items: &[CaptureRunItem]) -> usize {
        items.iter().filter(|item| matches!(item, CaptureRunItem::Frame { .. })).count()
    }

    #[test]
    fn each_capture_run_yields_its_own_avcc_then_frames() {
        let mut splitter = CaptureRunSplitter::new();
        let first = feed_run(&mut splitter, 4096);
        assert!(matches!(&first[0], CaptureRunItem::RunStarted { avcc } if avcc.len() == 42));
        assert_eq!((first.len(), frame_count(&first)), (9, 8));
        assert!(matches!(first[1], CaptureRunItem::Frame { keyframe: true, ts_ms: 0, .. }));
        assert!(matches!(first[8], CaptureRunItem::Frame { keyframe: false, ts_ms: 700, .. }));

        // 도우미가 캡쳐를 다시 띄웠다(감독 루프) — 알림 없이도 머리에서 새 실행이 시작된다
        let second = feed_run(&mut splitter, 1000);
        assert!(second == first);
        // 앞 실행이 태그 중간에서 끊겼어도(다섯째 프레임은 20,785바이트에서 끝난다) 다음 실행은 온전하다
        assert_eq!(frame_count(&splitter.feed(&FLV_FIXTURE[..20_000])), 4);
        assert!(feed_run(&mut splitter, 4096) == first);
    }

    #[test]
    fn chunks_of_an_abandoned_run_are_dropped_until_the_next_run_begins() {
        let mut splitter = CaptureRunSplitter::new();
        // 실행이 시작되기 전의 조각(머리가 아닌 것)은 버린다
        assert!(splitter.feed(&FLV_FIXTURE[13..5_000]).is_empty());
        assert_eq!(frame_count(&splitter.feed(&FLV_FIXTURE[..20_000])), 4);
        // CaptureStop 을 보낸 뒤: 파이프에 남아 있던 옛 실행의 나머지는 프레임이 되지 않는다
        splitter.discard_until_next_run();
        assert!(splitter.feed(&FLV_FIXTURE[20_000..]).is_empty());
        assert_eq!(feed_run(&mut splitter, 4096).len(), 9);
    }

    #[test]
    fn a_broken_run_is_reported_once_and_then_ignored() {
        let mut splitter = CaptureRunSplitter::new();
        let mut broken = FLV_FIXTURE[..13].to_vec();
        broken.extend([0x7f; 32]);
        assert!(splitter.feed(&broken) == vec![CaptureRunItem::RunBroken(FlvError::UnknownTagType(0x7f))]);
        assert!(splitter.feed(&FLV_FIXTURE[13..]).is_empty());
        assert_eq!(feed_run(&mut splitter, 4096).len(), 9);
    }

    #[test]
    fn a_cursor_shape_tag_comes_out_as_its_own_item_not_a_frame() {
        use gpv_remote_core::flv::flv_cursor_shape_tag;
        let shape = FlvCursorShape { width: 1, height: 1, hot_x: 0, hot_y: 0, rgba: vec![0, 0, 0, 255] };
        let mut flv = FLV_FIXTURE.to_vec();
        flv.extend(flv_cursor_shape_tag(&shape, 800).unwrap());
        let mut splitter = CaptureRunSplitter::new();
        let items: Vec<CaptureRunItem> = flv.chunks(4096).flat_map(|chunk| splitter.feed(chunk)).collect();
        assert!(matches!(&items[0], CaptureRunItem::RunStarted { .. }));
        assert_eq!((items.len(), frame_count(&items)), (10, 8));
        assert!(items[9] == CaptureRunItem::CursorShape(shape));
    }

    #[test]
    fn agent_is_started_as_a_child() {
        let plain = HostAgentCommandLine {
            agent_exe: "agent".into(),
            #[cfg(feature = "local-test-relay")]
            fake_input_log: None,
        };
        // 캡쳐 자식은 도우미 자신이다 — 넘겨줄 캡쳐 도구 경로가 없다(N4)
        assert_eq!(child_agent_args(&plain), ["--child"]);
        #[cfg(feature = "local-test-relay")]
        assert_eq!(child_agent_args(&HostAgentCommandLine { fake_input_log: Some("in.jsonl".into()), ..plain }), ["--child", "--fake", "--fake-input-log", "in.jsonl"]);
    }

    #[test]
    fn a_reason_the_agent_reports_ends_the_session_as_the_agents_own_failure() {
        // 캡쳐 포기 · 종료 신호 · 패닉 · 옛 도우미의 배너 [끊기](hostStopped) · 배너를 지키지 못함은 도우미가 말한 그대로 간다 —
        // 뷰어는 그 사유의 Bye 를 받는다
        let agent_sides = [
            RemoteSessionEndReason::CaptureFailed,
            RemoteSessionEndReason::HostShutdown,
            RemoteSessionEndReason::Unknown,
            RemoteSessionEndReason::HostStopped,
            RemoteSessionEndReason::BannerLost,
            RemoteSessionEndReason::HostConsentTimedOut,
        ];
        for agent_side in agent_sides {
            assert_eq!(session_end_reason_reported_by_agent(agent_side), agent_side);
        }
        // 뷰어 쪽 사유는 도우미가 알 수 없는 것이다 — 그대로 쓰면 세션 루프가 "뷰어는 이미 없다"로 읽어 Bye 를 건너뛴다
        for viewer_side in [RemoteSessionEndReason::ConnectionLost, RemoteSessionEndReason::ViewerLeft] {
            assert_eq!(session_end_reason_reported_by_agent(viewer_side), RemoteSessionEndReason::CaptureFailed);
        }
    }

    #[tokio::test]
    async fn ending_a_session_waits_for_the_agents_cleanup_report() {
        // 방향마다 파이프 하나 — 자식의 stdin·stdout 처럼, 쓰는 쪽을 놓으면 읽는 쪽이 EOF 를 본다
        let (net_write, mut agent_read) = tokio::io::duplex(4096);
        let (mut agent_write, net_read) = tokio::io::duplex(4096);
        let mut events = spawn_agent_frame_reader(Box::new(net_read));
        let fake_agent = tokio::spawn(async move {
            let (_, body) = read_local_frame(&mut agent_read).await.unwrap().unwrap();
            let received: NetToAgentMessage = decode_local_json_message(&body).unwrap();
            // 정리 도중에 흘러나온 영상 조각이 보고보다 먼저 온다
            write_message_frame(&mut agent_write, &gpv_remote_core::local_frame::encode_local_video_frame(&[1, 2, 3]).unwrap()).await.unwrap();
            write_message_frame(&mut agent_write, &local_json_frame(&AgentToNetMessage::SessionEnded { locked: true, reason: RemoteSessionEndReason::PeerRemoved }).unwrap()).await.unwrap();
            // net 이 링크를 닫는 것까지 본다
            assert!(read_local_frame(&mut agent_read).await.unwrap().is_none());
            received
        });
        let locked = end_agent_session(Box::new(net_write), &mut events, None, Some(RemoteSessionEndReason::PeerRemoved)).await;
        assert_eq!(locked, Some(true));
        assert_eq!(fake_agent.await.unwrap(), NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::PeerRemoved });
    }

    /// 보고 기한을 넘긴 도우미도 링크가 닫히면 스스로 정리하고 끝난다(§11.1) — 그 시간을 주지 않고 곧바로 kill 하면 눌린 키
    /// 해제가 돌지 못한다(T17). 도우미 자리의 프로세스는 `SessionEnd` 에 답하지 않고, stdin 이 닫히면 1초쯤 뒤 흔적을 남기고 끝난다.
    #[tokio::test]
    async fn an_agent_that_missed_the_report_deadline_still_gets_time_to_finish_after_its_link_closes() {
        let dir = crate::host_peers::scratch_state_dir("agent-late-cleanup");
        let mut stand_in = if cfg!(windows) {
            let system_root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
            let mut command = tokio::process::Command::new(system_root.join("System32").join("cmd.exe"));
            // sort 는 stdin 이 닫힐 때까지 읽는다 → ping 두 번(약 1초) → 흔적
            command.args(["/C", r"%SystemRoot%\System32\sort.exe >NUL & %SystemRoot%\System32\ping.exe -n 2 127.0.0.1 >NUL & echo done>cleanup-finished"]);
            command
        } else {
            let mut command = tokio::process::Command::new("/bin/sh");
            command.args(["-c", "cat >/dev/null; sleep 1; echo done > cleanup-finished"]);
            command
        };
        let mut process = stand_in.current_dir(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let (stdin, stdout) = (process.stdin.take().unwrap(), process.stdout.take().unwrap());
        let mut events = spawn_agent_frame_reader(Box::new(stdout));
        let child = HostAgentChild { process, exe: "stand-in agent".into() };

        let started = std::time::Instant::now();
        let locked = end_agent_session(Box::new(stdin), &mut events, Some(child), Some(RemoteSessionEndReason::ViewerLeft)).await;
        assert_eq!(locked, None);
        assert!(started.elapsed() >= Duration::from_millis(AGENT_SESSION_END_TIMEOUT_MS), "보고를 기한까지 기다리지 않았다: {:?}", started.elapsed());
        assert!(dir.join("cleanup-finished").exists(), "링크를 닫자마자 도우미를 끝냈다 — 스스로 정리할 시간이 없었다");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_agent_is_given_up_on_at_the_deadline() {
        let (net_write, agent_read) = tokio::io::duplex(4096);
        let (agent_write, net_read) = tokio::io::duplex(4096);
        let mut events = spawn_agent_frame_reader(Box::new(net_read));
        let started = tokio::time::Instant::now();
        let locked = end_agent_session(Box::new(net_write), &mut events, None, Some(RemoteSessionEndReason::HostStopped)).await;
        assert_eq!(locked, None);
        assert_eq!(started.elapsed(), Duration::from_millis(AGENT_SESSION_END_TIMEOUT_MS));
        drop((agent_read, agent_write));

        // 도우미가 이미 스스로 끝냈으면 묻지도 기다리지도 않는다
        let (net_write, mut agent_read) = tokio::io::duplex(4096);
        let (_agent_write, net_read) = tokio::io::duplex(4096);
        let mut events = spawn_agent_frame_reader(Box::new(net_read));
        let started = tokio::time::Instant::now();
        assert_eq!(end_agent_session(Box::new(net_write), &mut events, None, None).await, None);
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert!(read_local_frame(&mut agent_read).await.unwrap().is_none(), "묻는 프레임 없이 링크만 닫혀야 한다");
    }
}
