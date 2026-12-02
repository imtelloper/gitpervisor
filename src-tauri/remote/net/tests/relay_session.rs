//! 릴레이를 지나는 통합 테스트(설계서 §12.3 ①). 제품이 쓰는 유일한 경로 — `RelayMode::Custom` 으로 호스트의 릴레이에서
//! 만나는 길 — 를 실제 QUIC 위에서 잰다. 릴레이는 127.0.0.1 임시 포트의 테스트 릴레이, GUI 와 도우미는 메모리 파이프다:
//! 호스트·뷰어 net 은 제품과 같은 진입 함수(`run_host_net` · `run_viewer_net`)로 돌고, 테스트는 GUI 와 도우미 자리에서
//! 제품과 같은 프레임을 주고받는다. 화면을 잡거나 입력을 주입하는 코드는 여기에 없다.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpv_remote_core::flv::{FlvVideoItem, FlvVideoParser};
use gpv_remote_core::host_address::encode_viewer_id;
use gpv_remote_core::host_control_messages::{
    GuiToHostNetMessage, HostControlFailure, HostControlFailureCode, HostControlReply, HostControlRequest, HostNetToGuiMessage, RemoteApprovalDecision, RemoteAuditEvent,
    RemoteHostApprovalRequest, RemoteHostConfigPatch, RemoteHostSession, RemoteHostStatus, RemoteRelayState,
};
use gpv_remote_core::local_frame::{
    encode_local_version_frame, encode_local_video_frame, AgentToNetMessage, GuiToViewerNetMessage, LocalFrameKind, NetToAgentMessage, RemoteViewerDisconnectReason,
    RemoteViewerLinkState, ViewerNetToGuiMessage,
};
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::{
    decode_video_frame_meta, HostToViewerMessage, RemoteDeniedReason, RemoteDisplay, RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemoteOs, RemotePermission,
    RemoteSessionEndReason, RemoteVideoStreamHeader, ViewerToHostMessage, CLIPBOARD_TEXT_MAX_BYTES, REMOTE_ALPN, REMOTE_WIRE_MINOR,
};
use gpv_remote_net::host::HOST_CONNECTIONS_PER_DEVICE_MAX;
use gpv_remote_net::host_agent_link::{HostAgentLauncher, HostAgentLink};
use gpv_remote_net::host_audit::AUDIT_KIND_CONNECTION_LIMIT_REFUSED;
use gpv_remote_net::host_peers::{HOST_CONFIG_FILE_NAME, HOST_KEY_FILE_NAME, HOST_PID_FILE_NAME};
use gpv_remote_net::host_runtime::{run_host_net, HostNetOptions, HostRelayOverride, HOST_CONCURRENT_CONNECTIONS_MAX};
use gpv_remote_net::net_endpoint::{bind_remote_endpoint, load_or_create_secret_key_file, RelayCertificateTrust, VIEWER_ACCEPTS_VIDEO_STREAMS_MAX};
use gpv_remote_net::remote_frame_io::{decode_local_json_message, local_json_frame, open_local_link, read_control_message, read_local_frame, write_control_message, write_frame_bytes};
use gpv_remote_net::viewer::{run_viewer_net, ViewerNetOptions, VIEWER_HOST_NOTICES_PER_WINDOW_MAX};
use gpv_remote_net::{REMOTE_NET_EXIT_OK, REMOTE_NET_EXIT_VERSION_MISMATCH};
use iroh::{RelayMap, RelayUrl};
use tokio::io::DuplexStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const APP_VERSION: &str = "9.9.9-test";
const STEP_TIMEOUT: Duration = Duration::from_secs(20);
const PIPE_BYTES: usize = 1024 * 1024;
/// `remote/core` 의 고정 파일: 320x240@10, avcC 42바이트 + 프레임 8개(기대값은 ffprobe 로 읽은 것 — core/src/flv.rs).
const FLV_FIXTURE: &[u8] = include_bytes!("../../core/tests/fixtures/testsrc2_x264_8frames.flv");
const FLV_FIXTURE_FRAMES: [(bool, u32, usize); 8] = [(true, 0, 5954), (false, 100, 2617), (false, 200, 2745), (false, 300, 2706), (true, 400, 6452), (false, 500, 2403), (false, 600, 2507), (false, 700, 2457)];
const FAKE_DISPLAY_ID: u32 = 7;

async fn within<T>(what: &str, future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(STEP_TIMEOUT, future).await.unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// 테스트마다 따로 쓰는 폴더. 끝나면(실패해도) 지운다 — 이 테스트가 만든 경로만.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("gpv-rnet-it-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("scratch dir {} was not removed: {e}", self.0.display());
        }
    }
}

/// 한 방향 파이프: 쓰는 쪽을 놓으면 읽는 쪽이 EOF 를 본다(자식의 stdin·stdout 과 같다).
fn pipe() -> (DuplexStream, DuplexStream) {
    tokio::io::duplex(PIPE_BYTES)
}

struct TestRelay {
    relay_map: RelayMap,
    url: RelayUrl,
    _server: iroh_relay::server::Server,
}

impl TestRelay {
    async fn start() -> Self {
        let (relay_map, url, server) = iroh::test_utils::run_relay_server().await.unwrap();
        Self { relay_map, url, _server: server }
    }

    /// QAD(UDP)를 끈 릴레이 — 이 프로세스의 UDP 소켓을 세는 테스트가 쓴다.
    #[cfg(windows)]
    async fn start_without_udp() -> Self {
        let (relay_map, url, server) = iroh::test_utils::run_relay_server_with(false).await.unwrap();
        Self { relay_map, url, _server: server }
    }

    fn host_override(&self) -> HostRelayOverride {
        HostRelayOverride { relay_map: self.relay_map.clone(), relay_urls: vec![self.url.to_string()] }
    }
}

/// 도우미 자리. 호스트 net 이 세션을 시작하며 "띄우면" 이 끝이 테스트로 넘어온다.
struct FakeAgent {
    from_net: DuplexStream,
    to_net: DuplexStream,
}

fn fake_agent_launcher() -> (HostAgentLauncher, mpsc::UnboundedReceiver<FakeAgent>) {
    let (launched_tx, launched_rx) = mpsc::unbounded_channel();
    let launcher: HostAgentLauncher = Arc::new(move || {
        let (net_writer, agent_reader) = pipe();
        let (agent_writer, net_reader) = pipe();
        launched_tx.send(FakeAgent { from_net: agent_reader, to_net: agent_writer }).map_err(|_| std::io::Error::other("test is gone"))?;
        Ok(HostAgentLink { reader: Box::new(net_reader), writer: Box::new(net_writer), child: None })
    });
    (launcher, launched_rx)
}

impl FakeAgent {
    async fn launched(launches: &mut mpsc::UnboundedReceiver<FakeAgent>) -> Self {
        let mut agent = within("the agent to be launched", launches.recv()).await.expect("launcher is alive");
        within("the agent link version exchange", open_local_link(&mut agent.from_net, &mut agent.to_net, APP_VERSION)).await.unwrap();
        agent
    }

    /// 링크가 닫혔으면 None.
    async fn next(&mut self) -> Option<NetToAgentMessage> {
        let (kind, body) = within("a message for the agent", read_local_frame(&mut self.from_net)).await.unwrap()?;
        assert_eq!(kind, LocalFrameKind::Json);
        Some(decode_local_json_message(&body).unwrap())
    }

    async fn send(&mut self, message: AgentToNetMessage) {
        write_frame_bytes(&mut self.to_net, &local_json_frame(&message).unwrap()).await.unwrap();
    }

    /// 캡쳐 자식 하나의 stdout — 첫 조각은 파일 머리부터, 나머지는 4KiB 씩.
    async fn send_capture_output(&mut self, flv: &[u8]) {
        for chunk in flv.chunks(4096) {
            write_frame_bytes(&mut self.to_net, &encode_local_video_frame(chunk).unwrap()).await.unwrap();
        }
    }

    /// 세션 종료 정리를 마쳤다고 답한다.
    async fn finish_session(&mut self, expected_reason: RemoteSessionEndReason) {
        assert_eq!(self.next().await, Some(NetToAgentMessage::SessionEnd { reason: expected_reason }));
        self.send(AgentToNetMessage::SessionEnded { locked: false, reason: expected_reason }).await;
        assert_eq!(self.next().await, None, "net 은 세션이 끝나면 도우미 링크를 닫는다");
    }
}

/// GUI 자리(호스트 쪽).
struct HostGui {
    to_net: Option<DuplexStream>,
    from_net: DuplexStream,
    next_id: u32,
    events: VecDeque<HostNetToGuiMessage>,
    net: JoinHandle<i32>,
}

impl HostGui {
    async fn start(state_dir: &Path, relay: HostRelayOverride, agent_launcher: HostAgentLauncher) -> Self {
        let (mut to_net, net_reader) = pipe();
        let (net_writer, mut from_net) = pipe();
        let options = HostNetOptions { app_version: APP_VERSION.into(), state_dir: state_dir.to_path_buf(), agent_launcher, relay_override: Some(relay) };
        let net = tokio::spawn(run_host_net(options, net_reader, net_writer));
        within("the host GUI link version exchange", open_local_link(&mut from_net, &mut to_net, APP_VERSION)).await.unwrap();
        Self { to_net: Some(to_net), from_net, next_id: 0, events: VecDeque::new(), net }
    }

    async fn read(&mut self) -> HostNetToGuiMessage {
        let (kind, body) = within("a message from the host net", read_local_frame(&mut self.from_net)).await.unwrap().expect("host net closed its GUI link");
        assert_eq!(kind, LocalFrameKind::Json);
        decode_local_json_message(&body).unwrap()
    }

    async fn request(&mut self, request: HostControlRequest) -> Result<HostControlReply, HostControlFailure> {
        self.next_id += 1;
        let frame = local_json_frame(&GuiToHostNetMessage { id: self.next_id, request }).unwrap();
        write_frame_bytes(self.to_net.as_mut().unwrap(), &frame).await.unwrap();
        loop {
            match self.read().await {
                HostNetToGuiMessage::Response { id, result } if id == self.next_id => return result,
                event => self.events.push_back(event),
            }
        }
    }

    /// 이미 받아 둔 것부터 훑어 처음 맞는 이벤트를 꺼낸다. 앞선 것들은 버린다.
    async fn event<T>(&mut self, what: &str, mut pick: impl FnMut(&HostNetToGuiMessage) -> Option<T>) -> T {
        loop {
            let message = match self.events.pop_front() {
                Some(message) => message,
                None => self.read().await,
            };
            assert!(!matches!(message, HostNetToGuiMessage::Response { .. }), "응답이 요청 없이 왔다 ({what})");
            if let Some(picked) = pick(&message) {
                return picked;
            }
        }
    }

    async fn status(&mut self) -> RemoteHostStatus {
        match self.request(HostControlRequest::Status).await {
            Ok(HostControlReply::Status { status }) => status,
            other => panic!("Status 요청에 다른 답: {other:?}"),
        }
    }

    async fn audit(&mut self) -> Vec<RemoteAuditEvent> {
        match self.request(HostControlRequest::AuditTail { limit: 100 }).await {
            Ok(HostControlReply::Audit { entries }) => entries.into_iter().map(|entry| entry.event).collect(),
            other => panic!("AuditTail 요청에 다른 답: {other:?}"),
        }
    }

    async fn enable_and_wait_until_listening(&mut self) -> String {
        assert_eq!(self.request(HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { enabled: Some(true), relay_urls: None } }).await, Ok(HostControlReply::Done));
        within("the host to reach its relay", async {
            while !self.status().await.listening {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        match self.request(HostControlRequest::Address).await {
            Ok(HostControlReply::Address { address }) => address.address.expect("켜진 호스트는 주소를 답한다"),
            other => panic!("Address 요청에 다른 답: {other:?}"),
        }
    }

    /// GUI 가 끝난다(stdin EOF) → net 이 정상 종료한다.
    async fn quit(mut self) -> i32 {
        drop(self.to_net.take());
        within("the host net to exit", self.net).await.unwrap()
    }
}

enum ViewerOutput {
    Message(ViewerNetToGuiMessage),
    Video { keyframe: bool, ts_ms: u32, avcc: Vec<u8> },
}

/// GUI 자리(뷰어 쪽).
struct ViewerGui {
    to_net: DuplexStream,
    from_net: DuplexStream,
    net: JoinHandle<i32>,
}

impl ViewerGui {
    async fn start(key_file: &Path) -> Self {
        let (mut to_net, net_reader) = pipe();
        let (net_writer, mut from_net) = pipe();
        let options = ViewerNetOptions { app_version: APP_VERSION.into(), key_file: key_file.to_path_buf(), relay_trust: RelayCertificateTrust::AnyCertificate };
        let net = tokio::spawn(run_viewer_net(options, net_reader, net_writer));
        within("the viewer GUI link version exchange", open_local_link(&mut from_net, &mut to_net, APP_VERSION)).await.unwrap();
        Self { to_net, from_net, net }
    }

    async fn connect(key_file: &Path, host_address: &str, want: RemotePermission) -> Self {
        let mut viewer = Self::start(key_file).await;
        viewer.send(GuiToViewerNetMessage::Start { host: host_address.into(), want, max_width: 3840, max_height: 2160, viewer_key: None }).await;
        assert!(viewer.next_state().await == RemoteViewerLinkState::Connecting);
        viewer
    }

    async fn send(&mut self, message: GuiToViewerNetMessage) {
        write_frame_bytes(&mut self.to_net, &local_json_frame(&message).unwrap()).await.unwrap();
    }

    async fn next(&mut self) -> ViewerOutput {
        let (kind, body) = within("output of the viewer net", read_local_frame(&mut self.from_net)).await.unwrap().expect("viewer net closed its GUI link");
        match kind {
            LocalFrameKind::Json => ViewerOutput::Message(decode_local_json_message(&body).unwrap()),
            LocalFrameKind::Video => {
                let (keyframe, ts_ms) = decode_video_frame_meta([body[0], body[1], body[2], body[3], body[4]]);
                ViewerOutput::Video { keyframe, ts_ms, avcc: body[5..].to_vec() }
            }
        }
    }

    /// 다음 `State`. 그 사이의 경로 갱신은 건너뛴다.
    async fn next_state(&mut self) -> RemoteViewerLinkState {
        loop {
            match self.next().await {
                ViewerOutput::Message(ViewerNetToGuiMessage::State { state }) => return state,
                ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. }) => {}
                ViewerOutput::Message(other) => panic!("State 를 기다리는데 {other:?}"),
                ViewerOutput::Video { .. } => panic!("State 를 기다리는데 영상 프레임이 왔다"),
            }
        }
    }

    /// 끊길 때까지 읽어 그 사유를 낸다(그 사이의 영상·경로는 건너뛴다).
    async fn disconnect_reason(&mut self) -> RemoteViewerDisconnectReason {
        loop {
            if let ViewerOutput::Message(ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason } }) = self.next().await {
                return reason;
            }
        }
    }

    /// 새 실행의 머리와 그 프레임 `frame_count` 개.
    async fn video_run(&mut self, frame_count: usize) -> (RemoteVideoStreamHeader, Vec<(bool, u32, usize)>) {
        let header = loop {
            match self.next().await {
                ViewerOutput::Message(ViewerNetToGuiMessage::VideoHeader(header)) => break header,
                ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. }) => {}
                ViewerOutput::Message(other) => panic!("영상 머리를 기다리는데 {other:?}"),
                ViewerOutput::Video { .. } => panic!("머리보다 프레임이 먼저 왔다"),
            }
        };
        let mut frames = Vec::new();
        while frames.len() < frame_count {
            match self.next().await {
                ViewerOutput::Video { keyframe, ts_ms, avcc } => frames.push((keyframe, ts_ms, avcc.len())),
                ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. }) => {}
                ViewerOutput::Message(other) => panic!("프레임을 기다리는데 {other:?}"),
            }
        }
        (header, frames)
    }

    async fn exit_code(self) -> i32 {
        within("the viewer net to exit", self.net).await.unwrap()
    }
}

fn viewer_id_of_key_file(key_file: &Path) -> String {
    encode_viewer_id(load_or_create_secret_key_file(key_file).unwrap().public().as_bytes())
}

/// 호스트 주소 문자열의 호스트를 그 릴레이로 부르는 주소.
fn host_addr_on_relay(host_address: &str, relay: &TestRelay) -> iroh::EndpointAddr {
    let host_id = iroh::EndpointId::from_bytes(&gpv_remote_core::host_address::decode_host_address(host_address).unwrap().endpoint_id).unwrap();
    iroh::EndpointAddr::new(host_id).with_relay_url(relay.url.clone())
}

/// 제품의 뷰어 net 을 거치지 않는 맨 엔드포인트(구성은 뷰어와 같다) — 규약대로 굴지 않는 상대의 자리.
async fn bare_viewer_endpoint(key_file: &Path, relay: &TestRelay) -> iroh::Endpoint {
    bind_remote_endpoint(load_or_create_secret_key_file(key_file).unwrap(), relay.relay_map.clone(), false, RelayCertificateTrust::AnyCertificate).await.unwrap()
}

/// 기한 안에 끝나지 않으면 true — 상대가 그 스트림을 열 한도를 주지 않았다.
async fn stays_blocked<T>(opening: impl std::future::Future<Output = T>) -> bool {
    tokio::time::timeout(Duration::from_millis(500), opening).await.is_err()
}

fn peer_add(viewer_id: &str, name: &str, allow_control: bool) -> HostControlRequest {
    HostControlRequest::PeerAdd { viewer_id: viewer_id.into(), name: name.into(), allow_control }
}

/// 켜진 호스트 하나와, 그 호스트에 "desk" 로 등록된 뷰어 키.
struct PairedHost {
    dir: ScratchDir,
    relay: TestRelay,
    host: HostGui,
    agents: mpsc::UnboundedReceiver<FakeAgent>,
    host_address: String,
    viewer_key_file: PathBuf,
    viewer_id: String,
}

impl PairedHost {
    async fn start(label: &str, allow_control: bool) -> Self {
        Self::start_on(TestRelay::start().await, label, allow_control).await
    }

    async fn start_on(relay: TestRelay, label: &str, allow_control: bool) -> Self {
        let dir = ScratchDir::new(label);
        let (launcher, agents) = fake_agent_launcher();
        let mut host = HostGui::start(&dir.0.join("remote-host"), relay.host_override(), launcher).await;
        let viewer_key_file = dir.0.join("remote-viewer.key");
        let viewer_id = viewer_id_of_key_file(&viewer_key_file);
        assert!(matches!(host.request(peer_add(&viewer_id, "desk", allow_control)).await, Ok(HostControlReply::Peer { .. })));
        let host_address = host.enable_and_wait_until_listening().await;
        Self { dir, relay, host, agents, host_address, viewer_key_file, viewer_id }
    }

    async fn approval_request(&mut self) -> RemoteHostApprovalRequest {
        self.host.event("an approval request", |event| match event {
            HostNetToGuiMessage::ApprovalChanged { request: Some(request) } => Some(request.clone()),
            _ => None,
        })
        .await
    }

    /// 뷰어가 붙고 → 승인 창에 `decision` 을 누르고 → 도우미가 떠서 디스플레이를 알리고 → 뷰어가 Connected 를 받고 → 캡쳐가 시작되기까지.
    async fn session(&mut self, want: RemotePermission, decision: RemoteApprovalDecision) -> (ViewerGui, FakeAgent, RemoteHostSession) {
        self.session_deciding(want, decision, false).await
    }

    async fn session_deciding(&mut self, want: RemotePermission, decision: RemoteApprovalDecision, remember: bool) -> (ViewerGui, FakeAgent, RemoteHostSession) {
        let mut viewer = ViewerGui::connect(&self.viewer_key_file, &self.host_address, want).await;
        assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
        let request = self.approval_request().await;
        assert_eq!((request.viewer_id.as_str(), request.name.as_str(), request.want), (self.viewer_id.as_str(), "desk", want));
        assert_eq!(self.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision, remember }).await, Ok(HostControlReply::Done));
        self.session_comes_up(viewer).await
    }

    /// 세션이 섰다는 이벤트부터 → 도우미가 떠서 디스플레이를 알리고 → 뷰어가 Connected 를 받고 → 캡쳐가 시작되기까지.
    async fn session_comes_up(&mut self, mut viewer: ViewerGui) -> (ViewerGui, FakeAgent, RemoteHostSession) {
        let session = self.host.event("the session to start", |event| match event {
            HostNetToGuiMessage::SessionChanged { session: Some(session) } => Some(session.clone()),
            _ => None,
        })
        .await;

        let mut agent = FakeAgent::launched(&mut self.agents).await;
        assert_eq!(agent.next().await, Some(NetToAgentMessage::SessionStart { label: "desk".into(), permission: session.permission, unattended: false }));
        // 캡쳐는 HelloAck 뒤에만 시작한다: 디스플레이 목록을 보내기 전에는 CaptureStart 가 오지 않는다
        let displays = vec![RemoteDisplay { id: 3, width: 1280, height: 1024, primary: false }, RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true }];
        agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("libx264\u{202E}".into()) })).await;
        agent.send(AgentToNetMessage::Displays { displays: displays.clone(), capture_display_id: None }).await;
        let connected = viewer.next_state().await;
        let expected_notices = vec![RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("libx264".into()) }];
        assert!(connected == RemoteViewerLinkState::Connected { minor: 0, permission: session.permission, host_os: RemoteOs::current(), displays, notices: expected_notices });
        assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160 }));
        (viewer, agent, session)
    }
}

fn sample_input() -> Vec<RemoteInputEvent> {
    vec![
        RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false },
        RemoteInputEvent::Move { x: 32_000, y: 65_535 },
        RemoteInputEvent::Key { code: "NotAKey".into(), down: true, repeat: false },
        RemoteInputEvent::Button { n: 0, down: true },
        RemoteInputEvent::Wheel { dx: 0, dy: -120 },
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disabled_host_opens_nothing_but_still_answers_its_gui() {
    let dir = ScratchDir::new("disabled");
    let state_dir = dir.0.join("remote-host");
    let relay = TestRelay::start().await;
    let (launcher, _agents) = fake_agent_launcher();
    let mut host = HostGui::start(&state_dir, relay.host_override(), launcher).await;

    let status = host.status().await;
    assert_eq!((status.enabled, status.listening, status.session, status.pending_approval, status.error), (false, false, None, None, None));
    // 켠 적이 없으면 호스트 키도 주소도 없다
    assert!(!state_dir.join(HOST_KEY_FILE_NAME).exists() && !state_dir.join(HOST_CONFIG_FILE_NAME).exists());
    assert!(matches!(host.request(HostControlRequest::Address).await, Ok(HostControlReply::Address { address }) if address.address.is_none() && address.allowlist_line.is_none()));
    assert_eq!(host.request(HostControlRequest::Peers).await, Ok(HostControlReply::Peers { peers: vec![] }));
    assert_eq!(host.request(HostControlRequest::Unknown).await.unwrap_err().code, HostControlFailureCode::Unsupported);
    assert!(state_dir.join(HOST_PID_FILE_NAME).exists());

    // 켜면 키가 생기고 릴레이에 붙는다. 주소에는 테스트 릴레이의 URL 이 실린다
    let viewer_id = viewer_id_of_key_file(&dir.0.join("remote-viewer.key"));
    host.request(peer_add(&viewer_id, "desk", true)).await.unwrap();
    let address = host.enable_and_wait_until_listening().await;
    let decoded = gpv_remote_core::host_address::decode_host_address(&address).unwrap();
    assert_eq!(decoded.relay_urls, vec![relay.url.to_string()]);
    assert_eq!(decoded.endpoint_id, *load_or_create_secret_key_file(&state_dir.join(HOST_KEY_FILE_NAME)).unwrap().public().as_bytes());
    let status = host.status().await;
    assert_eq!((status.enabled, status.listening, status.relay, status.error), (true, true, RemoteRelayState::Connected, None));
    host.event("a status change once listening", |event| matches!(event, HostNetToGuiMessage::StatusChanged { status } if status.listening).then_some(())).await;
    let Ok(HostControlReply::Address { address }) = host.request(HostControlRequest::Address).await else { panic!("Address 요청이 실패했다") };
    let allowlist = address.allowlist_line.unwrap();
    assert!(allowlist.starts_with("access.allowlist = [\"") && allowlist.matches('"').count() == 4, "{allowlist}");

    // 끄면 상태가 내려가고, 다시 떠도 꺼진 채다(정본은 host.json)
    assert_eq!(host.request(HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { enabled: Some(false), relay_urls: None } }).await, Ok(HostControlReply::Done));
    let status = host.status().await;
    assert_eq!((status.enabled, status.listening), (false, false));
    assert_eq!(host.audit().await[..3], [RemoteAuditEvent::HostDisabled, RemoteAuditEvent::HostEnabled, RemoteAuditEvent::PeerAdded { name: "desk".into(), viewer_id, allow_control: true }]);
    assert_eq!(host.quit().await, REMOTE_NET_EXIT_OK);
    assert!(!state_dir.join(HOST_PID_FILE_NAME).exists(), "정상 종료하면 pid 파일을 지운다");

    let (launcher, _agents) = fake_agent_launcher();
    let mut host = HostGui::start(&state_dir, relay.host_override(), launcher).await;
    let status = host.status().await;
    assert_eq!((status.enabled, status.listening), (false, false));
    assert_eq!(host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_control_session_carries_video_out_and_input_in() {
    let mut paired = PairedHost::start("control", true).await;
    let (mut viewer, mut agent, session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    assert_eq!((session.permission, session.name.as_str(), session.viewer_id.as_str()), (RemotePermission::Control, "desk", paired.viewer_id.as_str()));
    assert_eq!(paired.host.status().await.session.map(|live| live.session_id), Some(session.session_id.clone()));

    // 도우미가 넘긴 FLV 가 뷰어 쪽에 머리 하나와 프레임 여덟 개로 도착한다
    agent.send_capture_output(FLV_FIXTURE).await;
    let (header, frames) = viewer.video_run(8).await;
    assert_eq!((header.run_id, header.display_id, header.width, header.height, header.fps, header.rung), (1, FAKE_DISPLAY_ID, 320, 240, 10, 0));
    assert_eq!(header.avcc_bytes().unwrap().len(), 42);
    assert_eq!(frames, FLV_FIXTURE_FRAMES);

    // 뷰어의 입력이 도우미에 Inject 로 도착한다 — 표에 없는 키는 호스트 net 이 걸러 낸다
    viewer.send(GuiToViewerNetMessage::Input { events: Redacted::new(sample_input()) }).await;
    let mut injectable = sample_input();
    injectable.remove(2);
    assert!(agent.next().await == Some(NetToAgentMessage::Inject { events: Redacted::new(injectable) }));
    viewer.send(GuiToViewerNetMessage::ReleaseAll).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ReleaseAll));

    // 세션 중에는 권한을 올리는 변경이 잠긴다. 내리는 변경은 된다
    let other_viewer = viewer_id_of_key_file(&paired.dir.0.join("other-viewer.key"));
    assert_eq!(paired.host.request(peer_add(&other_viewer, "laptop", true)).await.unwrap_err().code, HostControlFailureCode::Busy);
    let relay_change = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { enabled: None, relay_urls: Some(vec!["https://other-relay.example.com".into()]) } };
    assert_eq!(paired.host.request(relay_change).await.unwrap_err().code, HostControlFailureCode::Busy);
    let rename = HostControlRequest::PeerUpdate { viewer_id: paired.viewer_id.clone(), name: "desk (study)".into(), allow_control: true, auto_approve: false };
    assert!(matches!(paired.host.request(rename).await, Ok(HostControlReply::Peer { peer }) if peer.name == "desk (study)" && peer.last_connected_at_ms.is_some()));

    // 뷰어가 떠난다: 도우미는 세션 종료를 받고, 뷰어 net 은 사유를 알린 뒤 0 으로 끝난다
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Stopped);
    assert_eq!(viewer.exit_code().await, REMOTE_NET_EXIT_OK);
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;

    // 제어 세션이 끝난 직후에도 잠금은 남는다(10분)
    assert_eq!(paired.host.request(peer_add(&other_viewer, "laptop", true)).await.unwrap_err().code, HostControlFailureCode::Busy);
    let audit = paired.host.audit().await;
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { name, permission: RemotePermission::Control, reason: RemoteSessionEndReason::ViewerLeft, path: Some(_), .. } if name == "desk"), "{:?}", audit[0]);
    assert!(audit.contains(&RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: paired.viewer_id.clone(), permission: RemotePermission::Control, auto_approved: false }));
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remembered_control_approval_lets_the_next_connection_in_without_asking() {
    let mut paired = PairedHost::start("auto-approve", true).await;
    let (mut viewer, mut agent, first) = paired.session_deciding(RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    assert_eq!(first.permission, RemotePermission::Control);
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Stopped);
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let peers = paired.host.request(HostControlRequest::Peers).await;
    assert!(matches!(&peers, Ok(HostControlReply::Peers { peers }) if peers[0].auto_approve), "{peers:?}");

    // 다음 접속은 아무도 승인하지 않는데 Connected 까지 간다(승인 요청이 섰다면 세션이 서지 않아 시간 초과다).
    // 뷰어는 바뀐 것이 없다 — 늘 하던 대로 승인 대기를 거쳐 곧바로 연결된다
    let mut viewer = ViewerGui::connect(&paired.viewer_key_file, &paired.host_address, RemotePermission::Control).await;
    assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let (mut viewer, mut agent, second) = paired.session_comes_up(viewer).await;
    assert_eq!(second.permission, RemotePermission::Control);
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let audit = paired.host.audit().await;
    assert!(audit.contains(&RemoteAuditEvent::PeerUpdated { name: "desk".into(), viewer_id: paired.viewer_id.clone(), allow_control: true, auto_approve: true }), "{audit:?}");
    assert!(audit.contains(&RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: paired.viewer_id.clone(), permission: RemotePermission::Control, auto_approved: false }));
    assert!(audit.contains(&RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: paired.viewer_id.clone(), permission: RemotePermission::Control, auto_approved: true }));
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_only_session_forwards_no_input_to_the_agent() {
    // 제어를 허용한 기기가 제어를 청했어도, 승인 창에서 "보기만"을 누르면 보기다
    let mut paired = PairedHost::start("view", true).await;
    let (mut viewer, mut agent, session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::View).await;
    assert_eq!(session.permission, RemotePermission::View);

    viewer.send(GuiToViewerNetMessage::Input { events: Redacted::new(sample_input()) }).await;
    viewer.send(GuiToViewerNetMessage::ReleaseAll).await;
    viewer.send(GuiToViewerNetMessage::Input { events: Redacted::new(sample_input()) }).await;
    // 같은 스트림으로 뒤따라 보낸 Pause 는 도우미에 닿는다 — 그 앞에 Inject 도 ReleaseAll 도 없었다
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Stopped);
    // 보기 전용 세션은 10분 잠금을 남기지 않는다
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let other_viewer = viewer_id_of_key_file(&paired.dir.0.join("other-viewer.key"));
    assert!(paired.host.request(peer_add(&other_viewer, "laptop", true)).await.is_ok());
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 다음 제어 메시지(경로 갱신은 건너뛴다).
async fn next_viewer_message(viewer: &mut ViewerGui) -> ViewerNetToGuiMessage {
    loop {
        match viewer.next().await {
            ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. }) => {}
            ViewerOutput::Message(message) => return message,
            ViewerOutput::Video { .. } => panic!("제어 메시지를 기다리는데 영상 프레임이 왔다"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn clipboard_text_crosses_a_control_session_both_ways() {
    let mut paired = PairedHost::start("clipboard", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;

    // 뷰어 → 호스트 net → 도우미
    viewer.send(GuiToViewerNetMessage::ClipboardText { text: Redacted::new("복사한 줄 1\r\n2".into()) }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ClipboardText { text: Redacted::new("복사한 줄 1\r\n2".into()) }));
    // 상한을 넘는 것은 뷰어 net 이 보내지 않는다 — 세션은 그대로이고 뒤따른 메시지가 먼저 닿는다
    viewer.send(GuiToViewerNetMessage::ClipboardText { text: Redacted::new("a".repeat(CLIPBOARD_TEXT_MAX_BYTES + 1)) }).await;
    viewer.send(GuiToViewerNetMessage::ReleaseAll).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ReleaseAll));

    // 도우미 → 호스트 net → 뷰어
    agent.send(AgentToNetMessage::ClipboardText { text: Redacted::new("copied on the host".into()) }).await;
    assert_eq!(next_viewer_message(&mut viewer).await, ViewerNetToGuiMessage::ClipboardText { text: Redacted::new("copied on the host".into()) });

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Stopped);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_only_session_carries_no_clipboard_either_way() {
    let mut paired = PairedHost::start("clipboard-view", true).await;
    let (mut viewer, mut agent, session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::View).await;
    assert_eq!(session.permission, RemotePermission::View);

    // 뷰어 net 이 보내지 않는다 — 뒤따른 Pause 가 도우미에 먼저 닿는다
    viewer.send(GuiToViewerNetMessage::ClipboardText { text: Redacted::new("local secret".into()) }).await;
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    // 도우미가 (잘못) 보내도 호스트 net 이 뷰어로 넘기지 않는다 — 뒤따른 알림이 먼저 닿는다
    agent.send(AgentToNetMessage::ClipboardText { text: Redacted::new("host secret".into()) }).await;
    agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None })).await;
    assert_eq!(next_viewer_message(&mut viewer).await, ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None }));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 보기 전용 세션의 뷰어가 (뷰어 net 을 거치지 않고) 클립보드를 보내도 호스트 net 이 도우미로 넘기지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn the_host_drops_clipboard_text_a_view_only_viewer_sends_on_the_wire() {
    let mut paired = PairedHost::start("clipboard-raw", true).await;
    let endpoint = bare_viewer_endpoint(&paired.viewer_key_file, &paired.relay).await;
    let conn = within("the raw viewer to connect", endpoint.connect(host_addr_on_relay(&paired.host_address, &paired.relay), REMOTE_ALPN)).await.unwrap();
    let (mut control_tx, _control_rx) = conn.open_bi().await.unwrap();
    write_control_message(&mut control_tx, &ViewerToHostMessage::Hello { minor: REMOTE_WIRE_MINOR, want: RemotePermission::View, max_width: 3840, max_height: 2160 }).await.unwrap();
    let approval = paired.approval_request().await;
    paired.host.request(HostControlRequest::SessionDecide { request_id: approval.request_id, decision: RemoteApprovalDecision::View, remember: false }).await.unwrap();
    let mut agent = FakeAgent::launched(&mut paired.agents).await;
    assert!(matches!(agent.next().await, Some(NetToAgentMessage::SessionStart { permission: RemotePermission::View, .. })));
    agent.send(AgentToNetMessage::Displays { displays: vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 320, height: 240, primary: true }], capture_display_id: None }).await;
    // CaptureStart 는 HelloAck 뒤에 온다 — 여기부터 호스트는 세션 루프에서 뷰어 메시지를 읽는다
    assert!(matches!(agent.next().await, Some(NetToAgentMessage::CaptureStart { .. })));

    write_control_message(&mut control_tx, &ViewerToHostMessage::ClipboardText { text: Redacted::new("smuggled".into()) }).await.unwrap();
    write_control_message(&mut control_tx, &ViewerToHostMessage::Pause).await.unwrap();
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));

    write_control_message(&mut control_tx, &ViewerToHostMessage::Bye { reason: RemoteSessionEndReason::ViewerLeft }).await.unwrap();
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    endpoint.close().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_is_not_paired_is_refused_before_any_application_byte() {
    let mut paired = PairedHost::start("unpaired", true).await;
    let stranger_key_file = paired.dir.0.join("stranger.key");
    let mut stranger = ViewerGui::connect(&stranger_key_file, &paired.host_address, RemotePermission::Control).await;
    // 핸드셰이크 전에 거절된다: 뷰어는 승인 대기에도 가지 못하고, 호스트는 승인 창도 도우미도 띄우지 않는다
    assert!(stranger.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::UnknownToHost });
    assert_eq!(stranger.exit_code().await, REMOTE_NET_EXIT_OK);

    // QUIC 수준에서도 본다: 연결이 서지 않으므로 제어 스트림을 열 연결이 없다 — 앱 데이터는 0바이트다
    let stranger_key = load_or_create_secret_key_file(&stranger_key_file).unwrap();
    let endpoint = gpv_remote_net::net_endpoint::bind_remote_endpoint(stranger_key, paired.relay.relay_map.clone(), false, RelayCertificateTrust::AnyCertificate).await.unwrap();
    let host_id = iroh::EndpointId::from_bytes(&gpv_remote_core::host_address::decode_host_address(&paired.host_address).unwrap().endpoint_id).unwrap();
    let refused = within("the host to refuse", endpoint.connect(iroh::EndpointAddr::new(host_id).with_relay_url(paired.relay.url.clone()), gpv_remote_core::wire::REMOTE_ALPN)).await;
    let error = refused.err().expect("미등록 키의 접속이 성립했다").to_string();
    assert!(error.contains("refused"), "{error}");
    endpoint.close().await;

    let status = paired.host.status().await;
    assert_eq!((status.pending_approval, status.session), (None, None));
    assert!(paired.agents.try_recv().is_err(), "미등록 키에 도우미가 떴다");
    assert!(paired.host.events.iter().all(|event| !matches!(event, HostNetToGuiMessage::ApprovalChanged { .. } | HostNetToGuiMessage::SessionChanged { .. })));
    // 기록에는 건수 한 줄만 남는다
    assert!(matches!(paired.host.audit().await[0], RemoteAuditEvent::UnknownKeyRefused { count } if count >= 2), "두 번의 시도가 건수로 남아야 한다");
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_peer_ends_its_session_at_once_and_locks_it_out() {
    let mut paired = PairedHost::start("remove", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;

    // 삭제는 내리는 변경이라 세션 중에도 된다
    assert_eq!(paired.host.request(HostControlRequest::PeerRemove { viewer_id: paired.viewer_id.clone() }).await, Ok(HostControlReply::Done));
    agent.finish_session(RemoteSessionEndReason::PeerRemoved).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::PeerRemoved });
    assert_eq!(viewer.exit_code().await, REMOTE_NET_EXIT_OK);
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let audit = paired.host.audit().await;
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::PeerRemoved, .. }), "{:?}", audit[0]);
    assert_eq!(audit[1], RemoteAuditEvent::PeerRemoved { name: "desk".into(), viewer_id: paired.viewer_id.clone() });

    // 같은 키로 다시 붙으면 미등록 키다
    let mut again = ViewerGui::connect(&paired.viewer_key_file, &paired.host_address, RemotePermission::Control).await;
    assert!(again.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::UnknownToHost });
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_the_host_off_ends_the_session() {
    let mut paired = PairedHost::start("off", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;

    // 끄기 요청은 세션 정리가 끝난 뒤에 답한다 — 그동안 도우미는 제 할 일을 한다
    let turn_off = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { enabled: Some(false), relay_urls: None } };
    let (turned_off, ()) = tokio::join!(paired.host.request(turn_off), agent.finish_session(RemoteSessionEndReason::HostDisabled));
    assert_eq!(turned_off, Ok(HostControlReply::Done));
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostDisabled });
    let status = paired.host.status().await;
    assert_eq!((status.enabled, status.listening, status.session), (false, false, None));
    let audit = paired.host.audit().await;
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::HostDisabled, .. }), "{:?}", audit[0]);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 이 프로세스가 가진 UDP 끝점 수 — OS 에 묻는다(M0 W2 와 같은 방법).
#[cfg(windows)]
fn udp_sockets_of_this_process() -> usize {
    let script = format!("@(Get-NetUDPEndpoint -OwningProcess {} -ErrorAction SilentlyContinue).Count", std::process::id());
    let output = std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
    String::from_utf8_lossy(&output.stdout).trim().parse().unwrap_or_else(|_| panic!("UDP 끝점 수를 읽지 못했다: {output:?}"))
}

/// "끔 = UDP 소켓 0개"(§9.4). `Endpoint::close()` 만으로는 소켓이 닫히지 않고 핸들이 전부 놓여야 닫힌다(M0 W2) —
/// 세션 태스크가 `Connection` 하나만 쥐고 남아도 이 수가 0 이 되지 않는다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "counts every UDP socket of the test process, so it must run alone: cargo test --features local-test-relay --test relay_session -- --ignored"]
async fn turning_the_host_off_leaves_no_udp_socket_behind() {
    assert_eq!(udp_sockets_of_this_process(), 0, "릴레이가 UDP 를 열었으면 아래 단언이 무의미하다");
    let mut paired = PairedHost::start_on(TestRelay::start_without_udp().await, "udp", true).await;
    let while_listening = udp_sockets_of_this_process();
    assert!(while_listening > 0, "켜진 호스트의 UDP 소켓이 보이지 않는다 — 세는 방법이 틀렸다");

    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    assert!(udp_sockets_of_this_process() > while_listening, "뷰어 엔드포인트의 소켓이 더해져야 한다");
    let turn_off = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { enabled: Some(false), relay_urls: None } };
    let (turned_off, ()) = tokio::join!(paired.host.request(turn_off), agent.finish_session(RemoteSessionEndReason::HostDisabled));
    assert_eq!(turned_off, Ok(HostControlReply::Done));
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostDisabled });
    assert_eq!(viewer.exit_code().await, REMOTE_NET_EXIT_OK);

    // 호스트는 꺼졌고 뷰어 net 은 끝났다 — 두 엔드포인트의 소켓이 전부 사라져야 한다
    let mut left = udp_sockets_of_this_process();
    for _ in 0..10 {
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        left = udp_sockets_of_this_process();
    }
    assert_eq!(left, 0, "끈 뒤에도 UDP 소켓이 남았다");
    // 꺼진 채로 떠 있는 동안에도 0 이다(stdin 은 열려 있고 요청에는 답한다)
    assert!(!paired.host.status().await.enabled);
    assert_eq!(udp_sockets_of_this_process(), 0);
    let state_dir = paired.dir.0.join("remote-host");
    let relay = paired.relay.host_override();
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);

    // 꺼진 설정으로 새로 뜬 호스트는 엔드포인트를 만들지 않는다
    let (launcher, _agents) = fake_agent_launcher();
    let mut host = HostGui::start(&state_dir, relay, launcher).await;
    assert!(!host.status().await.enabled);
    assert_eq!(udp_sockets_of_this_process(), 0);
    assert_eq!(host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn quitting_the_gui_ends_the_session_and_waits_for_the_agent() {
    let mut paired = PairedHost::start("quit", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    let state_dir = paired.dir.0.join("remote-host");
    let (exit_code, ()) = tokio::join!(paired.host.quit(), agent.finish_session(RemoteSessionEndReason::HostShutdown));
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostShutdown });
    // GUI 가 없어도 종료 사유는 기록에 남았다
    let log = std::fs::read_to_string(state_dir.join("audit.log")).unwrap();
    assert!(log.lines().last().unwrap().contains(r#""kind":"sessionEnded""#) && log.lines().last().unwrap().contains(r#""reason":"hostShutdown""#), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_then_resume_starts_a_new_run_with_its_own_header() {
    let mut paired = PairedHost::start("resume", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    agent.send_capture_output(FLV_FIXTURE).await;
    let (first, frames) = viewer.video_run(8).await;
    assert_eq!((first.run_id, frames.len()), (1, 8));

    // 디코더가 죽었을 때 뷰어가 하는 일: Pause → Resume. 호스트는 캡쳐를 멈췄다가 다시 띄운다
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    viewer.send(GuiToViewerNetMessage::Resume).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160 }));
    // 새 캡쳐 자식의 출력 = 새 실행: 머리(새 run_id)와 키프레임부터 다시 온다
    agent.send_capture_output(FLV_FIXTURE).await;
    let (second, frames) = viewer.video_run(8).await;
    assert_eq!((second.run_id, second.width, second.height), (2, 320, 240));
    assert_eq!(frames, FLV_FIXTURE_FRAMES);
    assert!(frames[0].0, "새 실행의 첫 프레임은 키프레임이다");

    // 도우미의 감독 루프가 캡쳐를 다시 띄운 경우(알림 없이 새 파일 머리)도 새 실행이다
    agent.send(AgentToNetMessage::CaptureExited { code: Some(1) }).await;
    agent.send_capture_output(FLV_FIXTURE).await;
    assert_eq!(viewer.video_run(8).await.0.run_id, 3);

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_monitor_change_reaches_the_viewer_and_the_next_runs_carry_the_new_display_number() {
    let mut paired = PairedHost::start("monitors", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    agent.send_capture_output(FLV_FIXTURE).await;
    assert_eq!(viewer.video_run(8).await.0.display_id, FAKE_DISPLAY_ID);

    // 도우미가 본 것: 출력이 줄어 잡던 디스플레이가 0번이 됐다. 목록을 알리고 캡쳐를 스스로 다시 띄운다(§11.3)
    let fewer = vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true }];
    agent.send(AgentToNetMessage::Displays { displays: fewer.clone(), capture_display_id: Some(0) }).await;
    agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::DisplayMoved, detail: None })).await;
    // 제어와 영상은 다른 QUIC 스트림이라 둘 사이의 순서는 없다 — 새 캡쳐 출력은 제어 메시지를 다 읽은 뒤에 보낸다
    let mut next_message = async || loop {
        match viewer.next().await {
            ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. }) => {}
            ViewerOutput::Message(message) => break message,
            ViewerOutput::Video { .. } => panic!("디스플레이 목록 · 알림보다 영상 프레임이 먼저 왔다"),
        }
    };
    // 툴바의 모니터 선택이 새 머리를 기다리지 않게 번호도 같이 간다
    assert_eq!(next_message().await, ViewerNetToGuiMessage::Displays { displays: fewer.clone(), capture_display_id: Some(0) });
    assert_eq!(next_message().await, ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::DisplayMoved, detail: None }));
    agent.send(AgentToNetMessage::CaptureExited { code: None }).await;
    agent.send_capture_output(FLV_FIXTURE).await;
    let (header, _) = viewer.video_run(8).await;
    assert_eq!((header.run_id, header.display_id), (2, 0));
    // net 이 다시 띄우는 캡쳐(사다리 · Resume)도 새 번호를 싣는다
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    viewer.send(GuiToViewerNetMessage::Resume).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160 }));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_agent_gives_up_or_dies_ends_as_capture_failed() {
    let mut paired = PairedHost::start("agent-fail", true).await;
    // 도우미가 스스로 세션을 끝냈다(마지막 인코더 후보까지 실패 — §6.9): 사유가 뷰어에 가고, net 은 다시 묻지 않고 링크만 닫는다
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("openh264".into()) })).await;
    agent.send(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::CaptureFailed }).await;
    assert_eq!(agent.next().await, None);
    assert!(matches!(viewer.next().await, ViewerOutput::Message(ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some(ref detail) })) if detail == "openh264"));
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::CaptureFailed });
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;

    // 사유는 net 이 추정하지 않고 도우미가 보낸 것을 쓴다(종료 신호를 받은 도우미 = hostShutdown)
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    agent.send(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::HostShutdown }).await;
    assert_eq!(agent.next().await, None);
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostShutdown });
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;

    // 도우미가 죽었다(링크가 끊겼다)
    let (mut viewer, agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    drop(agent);
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::CaptureFailed });
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let audit = paired.host.audit().await;
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::CaptureFailed, .. }), "{:?}", audit[0]);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// FLV 한 벌: 파일 머리 + avcC 태그 + 프레임 태그들.
fn flv_with(avcc: &[u8], frames: &[&[u8]]) -> Vec<u8> {
    fn video_tag(first_byte: u8, avc_packet_type: u8, body: &[u8]) -> Vec<u8> {
        let data_len = (5 + body.len()) as u32;
        let len = data_len.to_be_bytes();
        let mut tag = vec![9, len[1], len[2], len[3], 0, 0, 0, 0, 0, 0, 0, first_byte, avc_packet_type, 0, 0, 0];
        tag.extend_from_slice(body);
        tag.extend_from_slice(&(11 + data_len).to_be_bytes());
        tag
    }
    let mut flv = b"FLV\x01\x01\x00\x00\x00\x09\x00\x00\x00\x00".to_vec();
    flv.extend(video_tag(0x17, 0, avcc));
    for frame in frames {
        flv.extend(video_tag(0x17, 1, frame));
    }
    flv
}

fn fixture_avcc() -> Vec<u8> {
    let mut parser = FlvVideoParser::new();
    parser.feed(FLV_FIXTURE);
    match parser.next_item() {
        Ok(Some(FlvVideoItem::AvcConfig(avcc))) => avcc,
        _ => panic!("고정 파일의 첫 항목이 avcC 가 아니다"),
    }
}

async fn viewer_disconnects_on(label: &str, hostile_capture_output: Vec<u8>) {
    let mut paired = PairedHost::start(label, true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    // 먼저 정상 실행 하나 — 끊기는 것이 "영상이 처음부터 안 돼서"가 아님을 보인다
    agent.send_capture_output(FLV_FIXTURE).await;
    assert_eq!(viewer.video_run(8).await.1, FLV_FIXTURE_FRAMES);
    agent.send_capture_output(&hostile_capture_output).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::ProtocolViolation);
    assert_eq!(viewer.exit_code().await, REMOTE_NET_EXIT_OK);
    // 호스트 쪽에서는 뷰어가 말없이 사라진 것이다
    agent.finish_session(RemoteSessionEndReason::ConnectionLost).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_larger_than_the_viewer_declared_disconnects_the_viewer() {
    // 8192x4320 의 avcC(core/src/avc.rs 의 벡터) — 뷰어가 선언한 3840x2160 과 절대 상한을 둘 다 넘는다
    let wide_avcc: Vec<u8> = (0..82).step_by(2).map(|i| u8::from_str_radix(&"0142c03cffe1001a6742c03cda0020000876c0440000030004000003007a3c2010a801000468ce0fc8"[i..i + 2], 16).unwrap()).collect();
    viewer_disconnects_on("too-wide", flv_with(&wide_avcc, &[&[0, 0, 0, 1, 0x65]])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frame_that_smuggles_a_parameter_set_disconnects_the_viewer() {
    // 설정은 320x240 그대로인데 프레임 안에 SPS 를 끼웠다 — 디코더는 이것으로 해상도를 바꾼다(M0 V4)
    viewer_disconnects_on("smuggled-sps", flv_with(&fixture_avcc(), &[&[0, 0, 0, 2, 0x65, 0x88], &[0, 0, 0, 1, 0x41, 0, 0, 0, 2, 0x67, 0x42]])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_request_reaches_the_viewer_and_cannot_be_repeated_at_once() {
    let mut paired = PairedHost::start("deny", true).await;
    // 거절
    let mut viewer = ViewerGui::connect(&paired.viewer_key_file, &paired.host_address, RemotePermission::Control).await;
    assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let request = paired.approval_request().await;
    assert!(request.allow_control && request.first_control_approval);
    assert_eq!(paired.host.status().await.pending_approval, Some(request.clone()), "상태 조회만으로 승인 창을 되살릴 수 있어야 한다");
    assert_eq!(paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id.clone(), decision: RemoteApprovalDecision::Reject, remember: false }).await, Ok(HostControlReply::Done));
    assert!(viewer.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Denied { reason: RemoteDeniedReason::Rejected } });
    paired.host.event("the approval to be cleared", |event| matches!(event, HostNetToGuiMessage::ApprovalChanged { request: None }).then_some(())).await;
    // 이미 처리된 요청을 다시 누르면 없는 요청이다
    let late = paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::View, remember: false }).await;
    assert_eq!(late.unwrap_err().code, HostControlFailureCode::NotFound);

    // 거절 직후의 재시도는 승인 창을 다시 띄우지 못한다
    let mut retry = ViewerGui::connect(&paired.viewer_key_file, &paired.host_address, RemotePermission::Control).await;
    assert!(retry.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    assert!(retry.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Denied { reason: RemoteDeniedReason::Rejected } });
    assert_eq!(paired.host.status().await.pending_approval, None);
    assert!(paired.agents.try_recv().is_err(), "거절된 접속에 도우미가 떴다");
    // 거절·승인 대기는 접속 시각을 남기지 않는다
    assert!(matches!(paired.host.request(HostControlRequest::Peers).await, Ok(HostControlReply::Peers { peers }) if peers.len() == 1 && peers[0].last_connected_at_ms.is_none()));
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_device_is_told_busy_and_a_waiting_viewer_can_leave() {
    let mut paired = PairedHost::start("busy", true).await;
    let second_key_file = paired.dir.0.join("second-viewer.key");
    assert!(paired.host.request(peer_add(&viewer_id_of_key_file(&second_key_file), "laptop", false)).await.is_ok());

    // 승인을 기다리던 뷰어가 그만두면 승인 창이 내려간다
    let mut waiting = ViewerGui::connect(&paired.viewer_key_file, &paired.host_address, RemotePermission::View).await;
    assert!(waiting.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    paired.approval_request().await;
    waiting.send(GuiToViewerNetMessage::Stop).await;
    assert!(waiting.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Stopped });
    paired.host.event("the approval to be withdrawn", |event| matches!(event, HostNetToGuiMessage::ApprovalChanged { request: None }).then_some(())).await;

    // 제어를 꺼 둔 기기에 "제어 허용"을 누르면 net 이 거절하고, 요청은 남는다
    let mut laptop = ViewerGui::connect(&second_key_file, &paired.host_address, RemotePermission::Control).await;
    assert!(laptop.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let request = paired.approval_request().await;
    assert!(!request.allow_control);
    let refused = paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id.clone(), decision: RemoteApprovalDecision::Control, remember: false }).await;
    assert_eq!(refused.unwrap_err().code, HostControlFailureCode::PermissionDenied);
    assert_eq!(paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::View, remember: false }).await, Ok(HostControlReply::Done));
    let mut agent = FakeAgent::launched(&mut paired.agents).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::SessionStart { label: "laptop".into(), permission: RemotePermission::View, unattended: false }));
    agent.send(AgentToNetMessage::Displays { displays: vec![], capture_display_id: None }).await;
    assert!(matches!(laptop.next_state().await, RemoteViewerLinkState::Connected { permission: RemotePermission::View, .. }));
    // 디스플레이 목록이 비어 있으면 0번으로 시작한다
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160 }));

    // 세션이 있는 동안 온 다른 기기는 busy — 승인 창도 뜨지 않는다
    let mut desk = ViewerGui::connect(&paired.viewer_key_file, &paired.host_address, RemotePermission::View).await;
    assert!(desk.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    assert!(desk.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Denied { reason: RemoteDeniedReason::Busy } });
    assert_eq!(paired.host.status().await.pending_approval, None);

    // 호스트에서 [끊기]: 다른 세션 id 로는 아무 일도 없고, 맞는 id 면 끊긴다
    let session_id = paired.host.status().await.session.unwrap().session_id;
    assert_eq!(paired.host.request(HostControlRequest::SessionStop { session_id: "s-stale".into() }).await, Ok(HostControlReply::Done));
    assert!(paired.host.status().await.session.is_some());
    assert_eq!(paired.host.request(HostControlRequest::SessionStop { session_id }).await, Ok(HostControlReply::Done));
    agent.finish_session(RemoteSessionEndReason::HostStopped).await;
    assert!(laptop.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostStopped });
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_device_cannot_take_every_connection_slot() {
    let mut paired = PairedHost::start("slots", true).await;
    let laptop_key_file = paired.dir.0.join("laptop-viewer.key");
    assert!(paired.host.request(peer_add(&viewer_id_of_key_file(&laptop_key_file), "laptop", false)).await.is_ok());

    // desk 가 Hello 없이 연결만 쥔다 — 호스트는 연결마다 Hello 기한(5초)까지 자리를 내준다
    let hoarder = bare_viewer_endpoint(&paired.viewer_key_file, &paired.relay).await;
    let host_addr = host_addr_on_relay(&paired.host_address, &paired.relay);
    let mut attempts = tokio::task::JoinSet::new();
    for _ in 0..HOST_CONCURRENT_CONNECTIONS_MAX {
        let (hoarder, host_addr) = (hoarder.clone(), host_addr.clone());
        attempts.spawn(async move { hoarder.connect(host_addr, REMOTE_ALPN).await });
    }
    let held: Vec<_> = within("the hoarded connections", attempts.join_all()).await.into_iter().filter_map(Result::ok).collect();
    assert_eq!(held.len(), HOST_CONNECTIONS_PER_DEVICE_MAX, "기기 하나가 쥔 연결 수");

    // 그동안에도 다른 기기는 승인 요청까지 간다
    let mut laptop = ViewerGui::connect(&laptop_key_file, &paired.host_address, RemotePermission::View).await;
    assert!(laptop.next_state().await == RemoteViewerLinkState::AwaitingApproval, "한 기기가 쥔 연결 때문에 다른 기기가 밀려났다");
    assert_eq!(paired.approval_request().await.name, "laptop");
    laptop.send(GuiToViewerNetMessage::Stop).await;
    assert!(laptop.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::Stopped });

    // 한도에 걸린 접속은 어느 기기가 몇 번이었는지 기록에 남는다. GUI 타입에 아직 없는 줄이라 조회(= 쌓인 건수를 내린다) 뒤 파일에서 본다
    paired.host.audit().await;
    let log = std::fs::read_to_string(paired.dir.0.join("remote-host").join("audit.log")).unwrap();
    let refused = HOST_CONCURRENT_CONNECTIONS_MAX - HOST_CONNECTIONS_PER_DEVICE_MAX;
    let counted = format!(r#""kind":"{AUDIT_KIND_CONNECTION_LIMIT_REFUSED}","name":"desk","viewerId":"{}","count":{refused}}}"#, paired.viewer_id);
    assert!(log.lines().any(|line| line.ends_with(&counted)), "{log}");
    drop(held);
    hoarder.close().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_side_lets_the_other_open_only_the_streams_a_session_uses() {
    let dir = ScratchDir::new("streams");
    let relay = TestRelay::start().await;
    let host_key = load_or_create_secret_key_file(&dir.0.join(HOST_KEY_FILE_NAME)).unwrap();
    let host_addr = iroh::EndpointAddr::new(host_key.public()).with_relay_url(relay.url.clone());
    let host = bind_remote_endpoint(host_key, relay.relay_map.clone(), true, RelayCertificateTrust::AnyCertificate).await.unwrap();
    let viewer = bare_viewer_endpoint(&dir.0.join("remote-viewer.key"), &relay).await;
    let accept = async { host.accept().await.expect("the host endpoint is open").await.expect("the handshake completes") };
    let (on_host, on_viewer) = within("the two endpoints to connect", async { tokio::join!(accept, viewer.connect(host_addr, REMOTE_ALPN)) }).await;
    let on_viewer = on_viewer.unwrap();

    // 뷰어 → 호스트: 제어 스트림 하나뿐
    let _control = within("the control stream", on_viewer.open_bi()).await.unwrap();
    assert!(stays_blocked(on_viewer.open_bi()).await, "호스트가 두 번째 양방향 스트림을 받아 준다");
    assert!(stays_blocked(on_viewer.open_uni()).await, "호스트가 뷰어의 단방향 스트림을 받아 준다");
    // 호스트 → 뷰어: 영상 실행의 단방향 스트림뿐. 앞 실행의 reset 을 뷰어가 읽기 전에 새 실행이 열리는 만큼만
    assert!(stays_blocked(on_host.open_bi()).await, "뷰어가 호스트의 양방향 스트림을 받아 준다");
    let mut video_runs = Vec::new();
    for _ in 0..VIEWER_ACCEPTS_VIDEO_STREAMS_MAX {
        video_runs.push(within("a video run stream", on_host.open_uni()).await.unwrap());
    }
    assert!(stays_blocked(on_host.open_uni()).await, "뷰어가 영상 스트림을 한도보다 많이 받아 준다");
    viewer.close().await;
    host.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_flood_restarts_the_capture_at_most_once_a_second() {
    let mut paired = PairedHost::start("resume-flood", true).await;
    // 보기만 승인받은 뷰어도 Resume 은 보낼 수 있다
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    let flood_started = Instant::now();
    for _ in 0..50 {
        viewer.send(GuiToViewerNetMessage::Resume).await;
    }
    viewer.send(GuiToViewerNetMessage::Stop).await;
    let mut capture_starts = 0;
    let after_the_flood = loop {
        match agent.next().await {
            Some(NetToAgentMessage::CaptureStart { .. }) => capture_starts += 1,
            Some(NetToAgentMessage::CaptureStop) => {}
            other => break other,
        }
    };
    assert_eq!(after_the_flood, Some(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft }));
    assert!(capture_starts <= 1 + flood_started.elapsed().as_secs(), "Resume 50개가 캡쳐를 {capture_starts}번 다시 띄웠다");
    agent.send(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ViewerLeft }).await;
    assert_eq!(agent.next().await, None);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_floods_notices_is_disconnected_by_the_viewer() {
    let mut paired = PairedHost::start("notice-flood", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    // 도우미의 통지는 그대로 HostNotice 로 나간다 — 이 호스트가 알림을 쏟아붓는 호스트의 자리다
    for _ in 0..=VIEWER_HOST_NOTICES_PER_WINDOW_MAX {
        agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None })).await;
    }
    // 뷰어의 GUI 로는 상한까지만 가고, 그다음 알림에서 뷰어가 규약 위반으로 끊는다
    let mut shown = 0;
    let reason = loop {
        match viewer.next().await {
            ViewerOutput::Message(ViewerNetToGuiMessage::Notice(_)) => shown += 1,
            ViewerOutput::Message(ViewerNetToGuiMessage::State { state: RemoteViewerLinkState::Disconnected { reason } }) => break reason,
            _ => {}
        }
    };
    assert_eq!(shown, VIEWER_HOST_NOTICES_PER_WINDOW_MAX);
    assert!(reason == RemoteViewerDisconnectReason::ProtocolViolation);
    // 인사 없이 끊겼으므로 호스트에게는 끊긴 연결이다
    agent.finish_session(RemoteSessionEndReason::ConnectionLost).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_viewer_that_grants_no_video_stream_does_not_jam_the_video_queue() {
    let mut paired = PairedHost::start("no-video-stream", true).await;
    // 규약 밖의 뷰어: 단방향 스트림 한도를 0 으로 준다 — 호스트의 open_uni 는 끝나지 않는다
    let stingy = iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .secret_key(load_or_create_secret_key_file(&paired.viewer_key_file).unwrap())
        .relay_mode(iroh::RelayMode::Custom(paired.relay.relay_map.clone()))
        .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
        .transport_config(iroh::endpoint::QuicTransportConfig::builder().max_concurrent_uni_streams(0u32.into()).build())
        .bind()
        .await
        .unwrap();
    let conn = within("the stingy viewer to connect", stingy.connect(host_addr_on_relay(&paired.host_address, &paired.relay), REMOTE_ALPN)).await.unwrap();
    let (mut control_tx, mut control_rx) = conn.open_bi().await.unwrap();
    // 뷰어가 선언한 상자는 절대 상한(7680×4320)으로 잘려 도우미까지 간다
    write_control_message(&mut control_tx, &ViewerToHostMessage::Hello { minor: REMOTE_WIRE_MINOR, want: RemotePermission::View, max_width: 1280, max_height: u32::MAX }).await.unwrap();
    let request = paired.approval_request().await;
    assert_eq!(paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::View, remember: false }).await, Ok(HostControlReply::Done));
    let mut agent = FakeAgent::launched(&mut paired.agents).await;
    assert!(matches!(agent.next().await, Some(NetToAgentMessage::SessionStart { .. })));
    agent.send(AgentToNetMessage::Displays { displays: vec![], capture_display_id: None }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1280, max_height: 4320 }));

    // 캡쳐 자식이 죽고 다시 뜨기를 되풀이한다(도우미의 감독 루프). 실행마다 머리 1 + 프레임 8 이 송신 대기에 선다 —
    // 20회면 180개로 대기 120칸을 넘는다
    for _ in 0..20 {
        agent.send_capture_output(FLV_FIXTURE).await;
        // 실행이 살아 있는 동안 쓰기 태스크가 그 스트림을 열러 가야 한다. 곧바로 CaptureExited 를 보내면 쓰기 태스크가 깨기 전에
        // 실행이 죽어 open_uni 를 부르지도 않고 넘어간다 — 그러면 open_uni 가 영영 기다리는 코드에서도 이 테스트가 초록이다(실측)
        tokio::time::sleep(Duration::from_millis(20)).await;
        agent.send(AgentToNetMessage::CaptureExited { code: Some(1) }).await;
    }
    // 도우미의 통지는 영상 조각과 같은 줄로 호스트에 들어간다 — 이것이 뷰어에 닿았으면 호스트는 위의 조각을 전부 처리했다
    agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None })).await;
    within("the notice that trails the capture output", async {
        loop {
            let message = read_control_message::<_, HostToViewerMessage>(&mut control_rx).await.unwrap().expect("the host closed the control stream");
            if matches!(message, HostToViewerMessage::HostNotice(_)) {
                break;
            }
        }
    })
    .await;
    // 죽은 실행은 스트림을 기다리지 않고 버려져야 한다: 대기가 차서 "캡쳐를 다시 띄워라"가 도우미에 가는 일이 없고,
    // 뷰어가 떠나면 다음 메시지가 곧 세션 종료다
    write_control_message(&mut control_tx, &ViewerToHostMessage::Bye { reason: RemoteSessionEndReason::ViewerLeft }).await.unwrap();
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    stingy.close().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 호스트의 ID 만 받는 릴레이 — 공식 iroh-relay 의 `access.allowlist` 와 같은 판정.
#[derive(Debug)]
struct OnlyThisEndpoint(iroh::EndpointId);

impl iroh_relay::server::AccessControl for OnlyThisEndpoint {
    async fn on_connect(&self, request: &iroh_relay::server::ClientRequest) -> iroh_relay::server::Access {
        if request.endpoint_id() == self.0 {
            iroh_relay::server::Access::Allow
        } else {
            iroh_relay::server::Access::Deny { reason: None }
        }
    }

    fn on_disconnect(&self, _endpoint_id: iroh::EndpointId, _connection_id: iroh_relay::server::ConnectionId) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_refuses_the_viewer_is_told_apart_from_an_unknown_device() {
    let dir = ScratchDir::new("allowlist");
    let state_dir = dir.0.join("remote-host");
    // 릴레이 allowlist 에 넣을 호스트 ID 가 먼저 있어야 한다
    let host_id = load_or_create_secret_key_file(&state_dir.join(HOST_KEY_FILE_NAME)).unwrap().public();
    let (relay_map, url, _server) = iroh::test_utils::run_relay_server_with_access(true, Arc::new(OnlyThisEndpoint(host_id))).await.unwrap();
    let (launcher, _agents) = fake_agent_launcher();
    let mut host = HostGui::start(&state_dir, HostRelayOverride { relay_map, relay_urls: vec![url.to_string()] }, launcher).await;
    let viewer_key_file = dir.0.join("remote-viewer.key");
    host.request(peer_add(&viewer_id_of_key_file(&viewer_key_file), "desk", true)).await.unwrap();
    let host_address = host.enable_and_wait_until_listening().await;

    // 호스트에는 등록돼 있지만 릴레이가 받아 주지 않는다 → "호스트가 모른다"가 아니라 "릴레이가 거절했다"
    let mut viewer = ViewerGui::connect(&viewer_key_file, &host_address, RemotePermission::View).await;
    assert!(viewer.next_state().await == RemoteViewerLinkState::Disconnected { reason: RemoteViewerDisconnectReason::RelayRefused });
    assert_eq!(viewer.exit_code().await, REMOTE_NET_EXIT_OK);
    assert_eq!(host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_links_with_another_app_version_are_not_served() {
    let dir = ScratchDir::new("version");
    let relay = TestRelay::start().await;
    let (launcher, _agents) = fake_agent_launcher();
    let (mut to_net, net_reader) = pipe();
    let (net_writer, _from_net) = pipe();
    let options = HostNetOptions { app_version: APP_VERSION.into(), state_dir: dir.0.join("remote-host"), agent_launcher: launcher, relay_override: Some(relay.host_override()) };
    let host = tokio::spawn(run_host_net(options, net_reader, net_writer));
    write_frame_bytes(&mut to_net, &encode_local_version_frame("0.0.1-other").unwrap()).await.unwrap();
    assert_eq!(within("the host net to exit", host).await.unwrap(), REMOTE_NET_EXIT_VERSION_MISMATCH);
    // 버전이 다른 GUI 를 위해서는 상태 폴더도 만들지 않는다
    assert!(!dir.0.join("remote-host").exists());

    let (mut to_net, net_reader) = pipe();
    let (net_writer, _from_net) = pipe();
    let options = ViewerNetOptions { app_version: APP_VERSION.into(), key_file: dir.0.join("remote-viewer.key"), relay_trust: RelayCertificateTrust::AnyCertificate };
    let viewer = tokio::spawn(run_viewer_net(options, net_reader, net_writer));
    write_frame_bytes(&mut to_net, &encode_local_version_frame("0.0.1-other").unwrap()).await.unwrap();
    assert_eq!(within("the viewer net to exit", viewer).await.unwrap(), REMOTE_NET_EXIT_VERSION_MISMATCH);
    assert!(!dir.0.join("remote-viewer.key").exists());
}
