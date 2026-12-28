//! 릴레이를 지나는 통합 테스트(설계서 §12.3 ①). 제품이 쓰는 유일한 경로 — `RelayMode::Custom` 으로 호스트의 릴레이에서
//! 만나는 길 — 를 실제 QUIC 위에서 잰다. 릴레이는 127.0.0.1 임시 포트의 테스트 릴레이, GUI 와 도우미는 메모리 파이프다:
//! 호스트·뷰어 net 은 제품과 같은 진입 함수(`run_host_net` · `run_viewer_net`)로 돌고, 테스트는 GUI 와 도우미 자리에서
//! 제품과 같은 프레임을 주고받는다. 화면을 잡거나 입력을 주입하는 코드는 여기에 없다.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpv_remote_core::display_restore_file::{parse_display_restore_file, DISPLAY_RESTORE_FILE_NAME};
use gpv_remote_core::flv::{flv_cursor_shape_tag, flv_file_header, flv_screen_config_tag, flv_screen_frame_tag, FlvCursorShape, FlvVideoItem, FlvVideoParser};
use gpv_remote_core::file_wire::{
    FileDownloadHead, FileRpcOk, FileRpcOp, FileRpcReply, FileStreamOpen, FileUploadReply, FileWireEntryKind, FileWireError, FileWireErrorCode, FILE_LIST_PAGE_MAX_ENTRIES,
    FILE_STREAM_HEAD_MAX_BYTES,
};
use gpv_remote_core::host_address::encode_viewer_id;
use gpv_remote_core::host_control_messages::{
    GuiToHostNetMessage, HostControlFailure, HostControlFailureCode, HostControlReply, HostControlRequest, HostNetToGuiMessage, RemoteApprovalDecision, RemoteAuditEvent,
    RemoteHostApprovalRequest, RemoteHostConfigPatch, RemoteHostDisplayModeChange, RemoteHostSession, RemoteHostStatus, RemoteRelayState,
};
use gpv_remote_core::local_frame::{
    encode_local_version_frame, encode_local_video_frame, encode_local_view_video_frame, AgentToNetMessage, FileDownloadResume, FileTransferResult, GuiToViewerNetMessage, LocalFrameKind, NetToAgentMessage,
    RemoteViewerDisconnectReason, RemoteViewerLinkState, ViewerNetToGuiMessage,
};
use gpv_remote_core::redacted::Redacted;
use gpv_remote_core::wire::{
    decode_video_frame_meta, HostToViewerMessage, RemoteDeniedReason, RemoteDisplay, RemoteDisplayMode, RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemoteOs, RemotePermission,
    RemoteScreenProfile, RemoteSessionEndReason, RemoteVideoStreamHeader, ViewerToHostMessage, CLIPBOARD_TEXT_MAX_BYTES, REMOTE_ALPN, REMOTE_WIRE_MINOR,
};
use gpv_remote_net::host::{HOST_CAPTURE_RESTART_MIN_INTERVAL_MS, HOST_CONNECTIONS_PER_DEVICE_MAX};
use gpv_remote_net::host_agent_link::{HostAgentLauncher, HostAgentLink};
use gpv_remote_net::host_audit::AUDIT_KIND_CONNECTION_LIMIT_REFUSED;
use gpv_remote_net::host_display_restore::HostDisplayRestorer;
use gpv_remote_net::host_file_audit::HOST_FILE_AUDIT_FILE_NAME;
use gpv_remote_net::host_files::HostFileTrash;
use gpv_remote_net::host_peers::{HOST_CONFIG_FILE_NAME, HOST_KEY_FILE_NAME, HOST_PID_FILE_NAME};
use gpv_remote_net::host_runtime::{run_host_net, HostNetOptions, HostRelayOverride, HOST_CONCURRENT_CONNECTIONS_MAX};
use gpv_remote_net::net_endpoint::{bind_remote_endpoint, load_or_create_secret_key_file, RelayCertificateTrust, VIEWER_ACCEPTS_VIDEO_STREAMS_MAX};
use gpv_remote_net::remote_frame_io::{
    decode_local_json_message, local_json_frame, open_local_link, read_control_message, read_local_frame, read_wire_message_within, write_control_message, write_frame_bytes,
    write_wire_message_within,
};
use gpv_remote_net::viewer::{run_viewer_net, ViewerNetOptions, VIEWER_HOST_NOTICES_PER_WINDOW_MAX};
use gpv_remote_net::{REMOTE_NET_EXIT_OK, REMOTE_NET_EXIT_VERSION_MISMATCH};
use iroh::{RelayMap, RelayUrl};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const APP_VERSION: &str = "9.9.9-test";
/// 가장 긴 단계(로그온 모드에서 사라진 도우미를 기다리는 30초 — `LOGON_AGENT_LOSS_GRACE_MS`)보다 길어야 한다. 20초일 때는 그 사이 다른 알림이 와야만 통과했다.
const STEP_TIMEOUT: Duration = Duration::from_secs(45);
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

/// 도우미 자리. 호스트 net 이 세션을 시작하며 "띄우면" 이 끝이 테스트로 넘어온다(로그온 모드는 서비스가 만든 파이프의 서버 쪽).
struct FakeAgent {
    from_net: Box<dyn AsyncRead + Send + Unpin>,
    to_net: Box<dyn AsyncWrite + Send + Unpin>,
}

fn fake_agent_launcher() -> (HostAgentLauncher, mpsc::UnboundedReceiver<FakeAgent>) {
    let (launched_tx, launched_rx) = mpsc::unbounded_channel();
    let launcher: HostAgentLauncher = Arc::new(move || {
        let (net_writer, agent_reader) = pipe();
        let (agent_writer, net_reader) = pipe();
        let launched = launched_tx
            .send(FakeAgent { from_net: Box::new(agent_reader), to_net: Box::new(agent_writer) })
            .map(|()| HostAgentLink { reader: Box::new(net_reader), writer: Box::new(net_writer), child: None })
            .map_err(|_| std::io::Error::other("test is gone"));
        Box::pin(std::future::ready(launched))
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

    /// 보조 화면 `view` 의 캡쳐 자식 stdout — `send_capture_output` 과 같은 조각을 `ViewVideo` 로.
    async fn send_view_capture_output(&mut self, view: u8, flv: &[u8]) {
        for chunk in flv.chunks(4096) {
            write_frame_bytes(&mut self.to_net, &encode_local_view_video_frame(view, chunk).unwrap()).await.unwrap();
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
    /// 호스트가 휴지통으로 보낸 경로 — 가짜 휴지통이 적는다(이 PC 의 휴지통은 건드리지 않는다).
    trashed: Arc<Mutex<Vec<PathBuf>>>,
    /// 호스트가 해상도 복구(§8-N)를 돌린 때마다 그 순간의 복구 파일 내용 — 가짜 되돌리기가 적는다(이 PC 의 화면은 건드리지 않는다).
    display_restores: Arc<Mutex<Vec<Vec<u8>>>>,
}

/// 해상도 복구 파일의 이름 · 해상도.
fn display_restore_entries(bytes: &[u8]) -> Vec<(String, u32, u32)> {
    parse_display_restore_file(bytes).unwrap().into_iter().map(|entry| (entry.device, entry.width, entry.height)).collect()
}

impl HostGui {
    /// 가짜 도우미는 어느 OS 에서나 H.264 를 내므로 호스트도 H.264 가 있다고 친다.
    async fn start(state_dir: &Path, relay: HostRelayOverride, agent_launcher: HostAgentLauncher) -> Self {
        Self::start_hosting(state_dir, relay, agent_launcher, true).await
    }

    /// `host_has_h264` = 이 호스트에 H.264 인코더가 있다고 칠지 — 거짓이면 Linux 호스트처럼 자체 화면 코덱을 모르는 뷰어를 거절한다.
    async fn start_hosting(state_dir: &Path, relay: HostRelayOverride, agent_launcher: HostAgentLauncher, host_has_h264: bool) -> Self {
        let (mut to_net, net_reader) = pipe();
        let (net_writer, mut from_net) = pipe();
        let trashed = Arc::new(Mutex::new(Vec::new()));
        let recorder = trashed.clone();
        let fake_trash: HostFileTrash = Arc::new(move |paths: &[PathBuf]| {
            recorder.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(paths);
            Ok(())
        });
        let display_restores = Arc::new(Mutex::new(Vec::new()));
        let restores = display_restores.clone();
        let display_restorer: HostDisplayRestorer = Arc::new(move |path: &Path| {
            restores.lock().unwrap_or_else(|e| e.into_inner()).push(std::fs::read(path)?);
            Ok(())
        });
        let options = HostNetOptions {
            app_version: APP_VERSION.into(),
            state_dir: state_dir.to_path_buf(),
            agent_launcher,
            display_restorer,
            relay_override: Some(relay),
            file_trash_override: Some(fake_trash),
            host_has_h264_override: Some(host_has_h264),
        };
        let net = tokio::spawn(run_host_net(options, net_reader, net_writer));
        within("the host GUI link version exchange", open_local_link(&mut from_net, &mut to_net, APP_VERSION)).await.unwrap();
        Self { to_net: Some(to_net), from_net, next_id: 0, events: VecDeque::new(), net, trashed, display_restores }
    }

    fn display_restores(&self) -> Vec<Vec<u8>> {
        self.display_restores.lock().unwrap_or_else(|e| e.into_inner()).clone()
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
        assert_eq!(self.request(HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(true), relay_urls: None } }).await, Ok(HostControlReply::Done));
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
    /// `view` 0 = 주 화면(`Video`), 1 이상 = 보조 화면(`ViewVideo`).
    Video { view: u8, keyframe: bool, ts_ms: u32, avcc: Vec<u8> },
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
        Self::connect_handover(key_file, host_address, want, false).await
    }

    /// `handover` = 로그온 화면 인계 뒤의 다시 걸기(`Start.handover`).
    async fn connect_handover(key_file: &Path, host_address: &str, want: RemotePermission, handover: bool) -> Self {
        Self::connect_with(key_file, host_address, want, handover, false).await
    }

    /// `hide_video_cursor` = 창의 커서 선택이 "원격 모양"이다(`Start.hide_video_cursor`, 원격 도입 설계서 §10-P).
    async fn connect_with(key_file: &Path, host_address: &str, want: RemotePermission, handover: bool, hide_video_cursor: bool) -> Self {
        Self::connect_starting(key_file, GuiToViewerNetMessage::Start { host: host_address.into(), want, max_width: 3840, max_height: 2160, viewer_key: None, handover, hide_video_cursor, screen_codec: false, h264_fallback: false, screen_profile: RemoteScreenProfile::TextFirst }).await
    }

    async fn connect_starting(key_file: &Path, start: GuiToViewerNetMessage) -> Self {
        let mut viewer = Self::start(key_file).await;
        viewer.send(start).await;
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
                ViewerOutput::Video { view: 0, keyframe, ts_ms, avcc: body[5..].to_vec() }
            }
            LocalFrameKind::ViewVideo => {
                let (keyframe, ts_ms) = decode_video_frame_meta([body[1], body[2], body[3], body[4], body[5]]);
                ViewerOutput::Video { view: body[0], keyframe, ts_ms, avcc: body[6..].to_vec() }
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

    /// 주 화면 새 실행의 머리와 그 프레임 `frame_count` 개.
    async fn video_run(&mut self, frame_count: usize) -> (RemoteVideoStreamHeader, Vec<(bool, u32, usize)>) {
        self.video_run_of(0, frame_count).await
    }

    /// 화면 `view` 의 새 실행 — 그 사이 다른 화면의 머리 · 프레임이 오면 실패다.
    async fn video_run_of(&mut self, view: u8, frame_count: usize) -> (RemoteVideoStreamHeader, Vec<(bool, u32, usize)>) {
        let header = loop {
            match self.next().await {
                ViewerOutput::Message(ViewerNetToGuiMessage::VideoHeader(header)) => break header,
                ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. } | ViewerNetToGuiMessage::LinkHealth { .. }) => {}
                ViewerOutput::Message(other) => panic!("영상 머리를 기다리는데 {other:?}"),
                ViewerOutput::Video { .. } => panic!("머리보다 프레임이 먼저 왔다"),
            }
        };
        assert_eq!(header.view, view, "다른 화면의 머리가 왔다");
        let mut frames = Vec::new();
        while frames.len() < frame_count {
            match self.next().await {
                ViewerOutput::Video { view: from, keyframe, ts_ms, avcc } if from == view => frames.push((keyframe, ts_ms, avcc.len())),
                ViewerOutput::Video { view: from, .. } => panic!("화면 {view} 의 프레임을 기다리는데 화면 {from} 의 것이 왔다"),
                ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. } | ViewerNetToGuiMessage::LinkHealth { .. }) => {}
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
    bind_remote_endpoint(load_or_create_secret_key_file(key_file).unwrap(), relay.relay_map.clone(), false, false, RelayCertificateTrust::AnyCertificate).await.unwrap()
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
        Self::start_hosting(relay, label, allow_control, true).await
    }

    async fn start_hosting(relay: TestRelay, label: &str, allow_control: bool, host_has_h264: bool) -> Self {
        let dir = ScratchDir::new(label);
        let (launcher, agents) = fake_agent_launcher();
        let mut host = HostGui::start_hosting(&dir.0.join("remote-host"), relay.host_override(), launcher, host_has_h264).await;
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
        self.session_comes_up(viewer, false).await
    }

    /// 세션이 섰다는 이벤트부터 → 도우미가 떠서 디스플레이를 알리고 → 뷰어가 Connected 를 받고 → 캡쳐가 시작되기까지.
    /// `auto_approved` = 승인 창 없이 선 세션이라 뷰어가 받을 `Connected.auto_approved`.
    async fn session_comes_up(&mut self, viewer: ViewerGui, auto_approved: bool) -> (ViewerGui, FakeAgent, RemoteHostSession) {
        self.session_comes_up_locking(viewer, auto_approved, false).await
    }

    /// `agent_can_lock` = 도우미가 세션 시작에 "잠글 수 있다"(`LockSupport`)고 알린다 — 뷰어의 `Connected.can_lock` 은 제어 세션일 때만 선다.
    async fn session_comes_up_locking(&mut self, viewer: ViewerGui, auto_approved: bool, agent_can_lock: bool) -> (ViewerGui, FakeAgent, RemoteHostSession) {
        self.session_comes_up_capturing(viewer, auto_approved, agent_can_lock, true).await
    }

    /// `video_cursor` = 첫 `CaptureStart.cursor` 로 기대하는 값(§10-P — 제어 세션의 뷰어가 숨김을 청했으면 false).
    async fn session_comes_up_capturing(&mut self, viewer: ViewerGui, auto_approved: bool, agent_can_lock: bool, video_cursor: bool) -> (ViewerGui, FakeAgent, RemoteHostSession) {
        let first_capture = NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: video_cursor, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false };
        self.session_comes_up_starting(viewer, auto_approved, agent_can_lock, first_capture).await
    }

    /// 화면 코덱을 알린 제품 뷰어 net 의 보기 전용 세션 — 첫 캡쳐는 화면 코덱을 청한다.
    async fn screen_codec_session(&mut self) -> (ViewerGui, FakeAgent) {
        let start = GuiToViewerNetMessage::Start {
            host: self.host_address.clone(),
            want: RemotePermission::View,
            max_width: 3840,
            max_height: 2160,
            viewer_key: None,
            handover: false,
            hide_video_cursor: false,
            screen_codec: true,
            h264_fallback: false,
            screen_profile: RemoteScreenProfile::TextFirst,
        };
        let mut viewer = ViewerGui::connect_starting(&self.viewer_key_file, start).await;
        assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
        let request = self.approval_request().await;
        assert_eq!(self.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::View, remember: false }).await, Ok(HostControlReply::Done));
        // 보기 전용 세션도 화면 코덱을 받는다 — 단 0 · boost 없이
        // 제품 뷰어는 동영상 · 큰 블록 프로필의 이름(stc2 · stc3)도 알린다 — 화면 코덱을 먼저 청하는 실행에 실린다
        let screen_capture = NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: true, screen_codec_large_block: true };
        let (viewer, agent, _session) = self.session_comes_up_starting(viewer, false, false, screen_capture).await;
        (viewer, agent)
    }

    /// `first_capture` = 세션이 선 뒤 도우미가 받는 첫 `CaptureStart`.
    async fn session_comes_up_starting(&mut self, mut viewer: ViewerGui, auto_approved: bool, agent_can_lock: bool, first_capture: NetToAgentMessage) -> (ViewerGui, FakeAgent, RemoteHostSession) {
        let session = self.host.event("the session to start", |event| match event {
            HostNetToGuiMessage::SessionChanged { session: Some(session) } => Some(session.clone()),
            _ => None,
        })
        .await;

        let mut agent = FakeAgent::launched(&mut self.agents).await;
        assert_eq!(agent.next().await, Some(NetToAgentMessage::SessionStart { label: "desk".into(), permission: session.permission, unattended: false }));
        // 캡쳐는 HelloAck 뒤에만 시작한다: 디스플레이 목록을 보내기 전에는 CaptureStart 가 오지 않는다
        let displays = vec![RemoteDisplay { id: 3, width: 1280, height: 1024, primary: false, modes: Vec::new() }, RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
        agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("libx264\u{202E}".into()) })).await;
        if agent_can_lock {
            agent.send(AgentToNetMessage::LockSupport { can_lock: true }).await;
        }
        agent.send(AgentToNetMessage::Displays { displays: displays.clone(), capture_display_id: None }).await;
        let connected = viewer.next_state().await;
        let expected_notices = vec![RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("libx264".into()) }];
        // 제품의 뷰어 net 은 늘 파일을 청한다 — 되는지는 권한이 정한다
        let files = session.permission == RemotePermission::Control;
        let can_lock = agent_can_lock && session.permission == RemotePermission::Control;
        assert!(connected == RemoteViewerLinkState::Connected { minor: REMOTE_WIRE_MINOR, app: Some(APP_VERSION.into()), permission: session.permission, host_os: RemoteOs::current(), displays, notices: expected_notices, files, auto_approved, can_lock });
        assert_eq!(agent.next().await, Some(first_capture));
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
    assert_eq!(host.request(HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(false), relay_urls: None } }).await, Ok(HostControlReply::Done));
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
    let relay_change = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: None, relay_urls: Some(vec!["https://other-relay.example.com".into()]) } };
    assert_eq!(paired.host.request(relay_change).await.unwrap_err().code, HostControlFailureCode::Busy);
    let rename = HostControlRequest::PeerUpdate { viewer_id: paired.viewer_id.clone(), name: "desk (study)".into(), allow_control: true, auto_approve: false, logon_access: None };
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
    assert!(audit.contains(&RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: paired.viewer_id.clone(), permission: RemotePermission::Control, auto_approved: false, files: true }));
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
    // 바로 접속 세션이라는 것이 뷰어까지 간다(자동 재접속의 근거 — 앞의 승인 창 세션은 false 였다)
    let (mut viewer, mut agent, second) = paired.session_comes_up(viewer, true).await;
    assert_eq!(second.permission, RemotePermission::Control);
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let audit = paired.host.audit().await;
    assert!(audit.contains(&RemoteAuditEvent::PeerUpdated { name: "desk".into(), viewer_id: paired.viewer_id.clone(), allow_control: true, auto_approve: true }), "{audit:?}");
    assert!(audit.contains(&RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: paired.viewer_id.clone(), permission: RemotePermission::Control, auto_approved: false, files: true }));
    assert!(audit.contains(&RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: paired.viewer_id.clone(), permission: RemotePermission::Control, auto_approved: true, files: true }));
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

/// 다음 제어 메시지(경로 갱신 · 1초 주기 연결 상태는 건너뛴다 — 부하로 1초 넘게 기다리는 회차에 LinkHealth 가 끼어들어 빨개졌다).
async fn next_viewer_message(viewer: &mut ViewerGui) -> ViewerNetToGuiMessage {
    loop {
        match viewer.next().await {
            ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. } | ViewerNetToGuiMessage::LinkHealth { .. }) => {}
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
    write_control_message(&mut control_tx, &ViewerToHostMessage::Hello { minor: REMOTE_WIRE_MINOR, app: None, want: RemotePermission::View, max_width: 3840, max_height: 2160, want_files: false, hide_video_cursor: false, screen_codecs: Vec::new(), video_mode: false, screen_codec_views: false, screen_profile: None }).await.unwrap();
    let approval = paired.approval_request().await;
    paired.host.request(HostControlRequest::SessionDecide { request_id: approval.request_id, decision: RemoteApprovalDecision::View, remember: false }).await.unwrap();
    let mut agent = FakeAgent::launched(&mut paired.agents).await;
    assert!(matches!(agent.next().await, Some(NetToAgentMessage::SessionStart { permission: RemotePermission::View, .. })));
    agent.send(AgentToNetMessage::Displays { displays: vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 320, height: 240, primary: true, modes: Vec::new() }], capture_display_id: None }).await;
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
    let endpoint = gpv_remote_net::net_endpoint::bind_remote_endpoint(stranger_key, paired.relay.relay_map.clone(), false, false, RelayCertificateTrust::AnyCertificate).await.unwrap();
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
    let turn_off = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(false), relay_urls: None } };
    let (turned_off, ()) = tokio::join!(paired.host.request(turn_off), agent.finish_session(RemoteSessionEndReason::HostDisabled));
    assert_eq!(turned_off, Ok(HostControlReply::Done));
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostDisabled });
    let status = paired.host.status().await;
    assert_eq!((status.enabled, status.listening, status.session), (false, false, None));
    let audit = paired.host.audit().await;
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::HostDisabled, .. }), "{:?}", audit[0]);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 로그온 화면 인계(remote-logon-screen-design.md §4.5): 서비스 net 이 Bye 를 보낸 뒤 사용자 net 은 늦게 선다 — 그 사이 뷰어의 Initial 은
/// 릴레이에서 버려진다. 다이얼 하나로 버티면 재전송이 PTO 지수 백오프로 벌어져(실측: 시작 뒤 4.4 · 7.6 · 11.8초) 8초 남짓에 선
/// 호스트에 11.8초에야 닿는다(호스트가 선 뒤 3~3.5초). 인계 다시 걸기는 앞 10초 동안 다이얼을 2초마다 새로 걸어 2초 안에 붙고, 버린
/// 다이얼들이 호스트의 기기당 연결 한도나 세션(Busy)을 남기지 않아 그대로 승인 · 세션까지 간다.
#[tokio::test(flavor = "multi_thread")]
async fn a_handover_reconnect_reaches_a_host_that_comes_up_late_within_seconds() {
    let mut paired = PairedHost::start("handover-late", true).await;
    let set_enabled = |enabled| HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(enabled), relay_urls: None } };
    assert_eq!(paired.host.request(set_enabled(false)).await, Ok(HostControlReply::Done));

    let mut viewer = ViewerGui::connect_handover(&paired.viewer_key_file, &paired.host_address, RemotePermission::View, true).await;
    // 한 다이얼의 재전송(7.6초)이 지난 뒤에 선다 — 그 다음 재전송(11.8초)까지의 공백이 이 테스트가 재는 것이다
    tokio::time::sleep(Duration::from_millis(8_000)).await;
    // 같은 키 파일이라 같은 주소로 다시 선다 — 인계 뒤의 사용자 net 과 같다
    assert_eq!(paired.host.enable_and_wait_until_listening().await, paired.host_address);
    let host_up = Instant::now();
    let request = paired.approval_request().await;
    let waited = host_up.elapsed();
    assert!(waited < Duration::from_millis(2_500), "호스트가 선 뒤 {waited:?} 만에야 접속이 닿았다");
    assert_eq!(paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::View, remember: false }).await, Ok(HostControlReply::Done));
    assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let (mut viewer, mut agent, _session) = paired.session_comes_up(viewer, false).await;

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Stopped);
    // 조회가 쌓인 거절 건수를 파일로 내린다
    paired.host.audit().await;
    let log = std::fs::read_to_string(paired.dir.0.join("remote-host").join("audit.log")).unwrap();
    assert!(!log.contains(AUDIT_KIND_CONNECTION_LIMIT_REFUSED), "버린 다이얼이 기기당 연결 한도에 걸렸다: {log}");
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
    let turn_off = HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(false), relay_urls: None } };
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
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));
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

/// 자체 화면 코덱 실행 하나의 캡쳐 자식 출력 — 파일 머리 · 스트림 머리 · 장 `frames` 개(첫 장이 초기화 장, 16ms 간격). 장은 실제 인코더로
/// 만든다(가로 띠가 한 칸씩 내려간다). 돌려주는 것은 출력과 장마다 `(초기화, ts, 바이트)`.
fn screen_codec_capture_output(width: u32, height: u32, frames: usize) -> (Vec<u8>, Vec<u8>, Vec<(bool, u32, usize)>) {
    screen_codec_capture_output_of(gpv_screen_codec::ScreenCodecProfile::Screen, width, height, frames)
}

fn screen_codec_capture_output_of(profile: gpv_screen_codec::ScreenCodecProfile, width: u32, height: u32, frames: usize) -> (Vec<u8>, Vec<u8>, Vec<(bool, u32, usize)>) {
    use gpv_screen_codec::{screen_codec_columns, EncodedScreenFrame, ScreenEncoder};
    let mut encoder = ScreenEncoder::new_with_profile(width, height, 1, screen_codec_columns(width, height), profile).unwrap();
    let stream_header = encoder.stream_header();
    let mut output = flv_file_header();
    output.extend(flv_screen_config_tag(&stream_header));
    let mut expected = Vec::new();
    let mut encoded = Vec::new();
    for index in 0..frames {
        let mut bgra = vec![0x30u8; (width * height * 4) as usize];
        let row_bytes = (width * 4) as usize;
        bgra[index * 8 * row_bytes..(index * 8 + 8) * row_bytes].fill(0xe0);
        let kind = encoder.encode_bgra(&bgra, &mut encoded).unwrap();
        assert_eq!(kind == EncodedScreenFrame::Reset, index == 0, "장 {index}: {kind:?}");
        let ts_ms = index as u32 * 16;
        output.extend(flv_screen_frame_tag(kind == EncodedScreenFrame::Reset, ts_ms, &encoded));
        expected.push((kind == EncodedScreenFrame::Reset, ts_ms, encoded.len()));
    }
    (output, stream_header, expected)
}

/// 계약 §1 · §3: 알린 뷰어는 화면 코덱 실행을 받고, 장은 뷰어가 청한 만큼만 · 잘려서 도우미로 가는 요청으로 당긴다. 초기화는 1초에 한 번,
/// [동영상 모드]는 H.264 를 먼저(화면 코덱은 마지막 후보로) 청해 다시 띄운다.
#[tokio::test(flavor = "multi_thread")]
async fn a_screen_codec_run_is_pulled_by_the_viewer_and_video_mode_falls_back_to_h264() {
    use gpv_remote_net::host::HOST_SCREEN_RESET_MIN_INTERVAL_MS;
    use gpv_remote_core::wire::SCREEN_FRAMES_IN_FLIGHT_MAX;
    let mut paired = PairedHost::start("screen-codec", false).await;
    let (mut viewer, mut agent) = paired.screen_codec_session().await;

    // 캡쳐 자식은 요청 없이 몇 장(`SCREEN_FRAMES_WITHOUT_REQUEST`)을 먼저 낸다 — 여기서는 두 장을 넘긴다. 머리는 avcc 없이 스트림 머리를 싣고,
    // 크기는 그 머리에서 읽은 것이다
    let (output, stream_header, frames) = screen_codec_capture_output(320, 240, 4);
    let frame_tags_start = flv_file_header().len() + flv_screen_config_tag(&stream_header).len();
    let tag_len = |index: usize| flv_screen_frame_tag(false, 0, &vec![0; frames[index].2]).len();
    let two_frames = frame_tags_start + tag_len(0) + tag_len(1);
    agent.send_capture_output(&output[..two_frames]).await;
    let (header, got) = viewer.video_run(2).await;
    assert_eq!((header.run_id, header.width, header.height, header.rung, header.boost, header.avcc.as_str()), (1, 320, 240, 0, false, ""));
    let screen = header.screen.expect("화면 코덱 실행의 머리");
    assert_eq!((screen.codec.as_str(), screen.stream_header_bytes().unwrap()), ("stc1", stream_header));
    assert_eq!(got, frames[..2]);

    // 요청은 넘긴 장(2)에 맞춰 잘린다: 그린 수 ≤ 2, 청한 끝 ≤ 2 + 8. 지난 실행의 요청 · 같은 요청은 도우미에 가지 않는다
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 1, drawn: 1, up_to: 1_000, viewer_ms: 7 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenRequest { view: 0, drawn: 1, up_to: 2 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 7 }));
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 9, drawn: 2, up_to: 4, viewer_ms: 7 }).await;
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 1, drawn: 1, up_to: 3, viewer_ms: 7 }).await;
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 1, drawn: 5, up_to: 7, viewer_ms: 7 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenRequest { view: 0, drawn: 2, up_to: 2 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 7 }));

    // 초기화: 첫 것은 곧바로, 1초 안에 거듭 온 것은 하나로 묶여 간격이 찬 뒤에
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenReset { view: 0 }));
    let first_reset = Instant::now();
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenReset { view: 0 }));
    let waited = first_reset.elapsed();
    assert!(waited >= Duration::from_millis(HOST_SCREEN_RESET_MIN_INTERVAL_MS - 100), "두 번째 초기화가 {waited:?} 만에 갔다");
    // 그 사이 셋째 초기화는 없었다 — 다음에 도우미가 받는 것은 장이 늘어 넓어진 요청이다
    agent.send_capture_output(&output[two_frames..]).await;
    let mut later = Vec::new();
    while later.len() < 2 {
        match viewer.next().await {
            ViewerOutput::Video { view: 0, keyframe, ts_ms, avcc } => later.push((keyframe, ts_ms, avcc.len())),
            ViewerOutput::Video { view, .. } => panic!("보조 화면 {view} 의 프레임이 왔다"),
            ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. }) => {}
            ViewerOutput::Message(other) => panic!("장을 기다리는데 {other:?}"),
        }
    }
    assert_eq!(later, frames[2..]);
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 1, drawn: 4, up_to: 6, viewer_ms: 7 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenRequest { view: 0, drawn: 4, up_to: 2 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 7 }));

    // [동영상 모드]: H.264 를 먼저 청해 다시 띄운다(화면 코덱은 H.264 후보가 다 실패했을 때의 마지막 후보다). 이 호스트는 H.264 가 떠
    // 다음 번호를 받는다
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: true }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: true, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));
    agent.send_capture_output(FLV_FIXTURE).await;
    let (h264, got) = viewer.video_run(8).await;
    assert_eq!((h264.run_id, h264.width, h264.height, h264.screen.is_none()), (2, 320, 240, true));
    assert_eq!(got, FLV_FIXTURE_FRAMES);
    // H.264 실행에는 화면 코덱 요청이 뜻이 없다 — 도우미에 가지 않는다(다음에 받는 것은 끝내기다)
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 2, drawn: 1, up_to: 3, viewer_ms: 7 }).await;
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 2 }).await;
    // 끄면 다시 화면 코덱으로
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: false }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: true, screen_codec_large_block: true }));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 동영상 프로필(stc2) · 큰 블록 프로필(stc3): 그 이름을 알린 제품 뷰어는 그 실행을 받고, 이름이 실행 머리에서 나온다. 그 이름을 알리지 않은 뷰어(stc1 만,
/// 또는 stc2 까지 알린 뷰어)에게는 어떤 [화면] 단계에서도 도우미에 청하지 않고(`screenCodecVideo` · `screenCodecLargeBlock` 없음),
/// 도우미가 내더라도 호스트가 버린다 — 뒤이은 stc1 실행은 그대로 간다.
#[tokio::test(flavor = "multi_thread")]
async fn a_profile_run_goes_only_to_a_viewer_that_announced_it() {
    use gpv_screen_codec::{ScreenCodecProfile, SCREEN_CODEC_LARGE_BLOCK_NAME, SCREEN_CODEC_NAME, SCREEN_CODEC_VIDEO_NAME};
    the_profile_run_goes_only_to_a_viewer_that_announced_it("screen-codec-stc2", ScreenCodecProfile::Video, SCREEN_CODEC_VIDEO_NAME, &[SCREEN_CODEC_NAME]).await;
    the_profile_run_goes_only_to_a_viewer_that_announced_it("screen-codec-stc3", ScreenCodecProfile::LargeBlock, SCREEN_CODEC_LARGE_BLOCK_NAME, &[SCREEN_CODEC_NAME, SCREEN_CODEC_VIDEO_NAME]).await;
}

/// `older` = 이 이름을 모르는 뷰어가 알리는 이름들.
async fn the_profile_run_goes_only_to_a_viewer_that_announced_it(test_name: &str, profile: gpv_screen_codec::ScreenCodecProfile, name: &str, older: &[&str]) {
    let mut paired = PairedHost::start(test_name, false).await;
    let (mut viewer, mut agent) = paired.screen_codec_session().await;
    let (output, stream_header, frames) = screen_codec_capture_output_of(profile, 320, 240, 2);
    agent.send_capture_output(&output).await;
    let (header, got) = viewer.video_run(2).await;
    let screen = header.screen.expect("a screen codec run");
    assert_eq!((screen.codec.as_str(), screen.stream_header_bytes().unwrap()), (name, stream_header));
    assert_eq!(got, frames);
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;

    let hello = ViewerToHostMessage::Hello {
        minor: REMOTE_WIRE_MINOR,
        app: None,
        want: RemotePermission::View,
        max_width: 3840,
        max_height: 2160,
        want_files: false,
        hide_video_cursor: false,
        screen_codecs: older.iter().map(|name| name.to_string()).collect(),
        video_mode: false,
        screen_codec_views: true,
        screen_profile: Some(RemoteScreenProfile::SlowLink),
    };
    let without_the_profile = |screen_profile| NetToAgentMessage::CaptureStart {
        display_id: FAKE_DISPLAY_ID,
        rung: 0,
        max_width: 3840,
        max_height: 2160,
        boost: false,
        cursor: true,
        screen_codec: true,
        screen_codec_last: false,
        screen_profile,
        screen_codec_video: older.contains(&gpv_screen_codec::SCREEN_CODEC_VIDEO_NAME),
        screen_codec_large_block: false,
    };
    let displays = vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
    let (mut raw, first_capture) = RawSession::start_sending(&mut paired, RemoteApprovalDecision::View, &hello, displays).await;
    assert_eq!(first_capture, Some(without_the_profile(RemoteScreenProfile::SlowLink)));
    raw.agent.send_capture_output(&output).await;
    let dropped = tokio::time::timeout(Duration::from_millis(1_500), raw.conn.accept_uni()).await;
    assert!(dropped.is_err(), "a {name} run reached a viewer that only knows {older:?}");
    let (stc1, _, _) = screen_codec_capture_output(320, 240, 2);
    raw.agent.send_capture_output(&stc1).await;
    within("the stc1 run to reach the viewer", raw.conn.accept_uni()).await.unwrap();
    // 나머지 단계에서도 그 프로필을 청하지 않는다
    for step in [RemoteScreenProfile::TextFirst, RemoteScreenProfile::VideoSharp, RemoteScreenProfile::VideoSmooth, RemoteScreenProfile::SlowLink] {
        write_control_message(&mut raw.control_tx, &ViewerToHostMessage::VideoMode { on: false, screen_profile: Some(step) }).await.unwrap();
        assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::CaptureStop), "{step:?}");
        assert_eq!(raw.agent.next().await, Some(without_the_profile(step)), "{step:?}");
    }
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 넘긴 초기화 장을 뷰어가 아직 그리지 않았으면 초기화 요청을 도우미에 넘기지 않는다(4K · 2Mbps 의 5초 재청구가 화면 전체 장을 더 쌓지 않게).
/// 걸렀는지는 뒤따른 요청이 먼저 닿는 것으로 본다 — 제어 스트림은 순서대로 처리된다.
#[tokio::test(flavor = "multi_thread")]
async fn a_screen_reset_waits_until_the_reset_frame_on_its_way_is_drawn() {
    use gpv_remote_core::wire::SCREEN_FRAMES_IN_FLIGHT_MAX;
    use gpv_remote_net::host::HOST_SCREEN_RESET_MIN_INTERVAL_MS;
    let mut paired = PairedHost::start("screen-reset-in-flight", false).await;
    let (mut viewer, mut agent) = paired.screen_codec_session().await;
    let (output, _, frames) = screen_codec_capture_output(320, 240, 2);
    agent.send_capture_output(&output).await;
    assert_eq!(viewer.video_run(2).await.1, frames);
    let pulled = |drawn| Some(NetToAgentMessage::ScreenRequest { view: 0, drawn, up_to: 2 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 1 });

    // 실행의 첫 장(초기화 장)을 아직 그리지 않았다 — 걸러진다
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 1, drawn: 1, up_to: 1_000, viewer_ms: 1 }).await;
    assert_eq!(agent.next().await, pulled(1));
    // 그린 뒤의 것은 따른다
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenReset { view: 0 }));
    let followed_at = Instant::now();

    // 도우미가 그 요청에 초기화 장(셋째 장)으로 답했다. 간격이 지난 뒤에도 뷰어가 그 장을 그리기 전의 재청구는 걸러진다
    agent.send_capture_output(&flv_screen_frame_tag(true, 99, &[7; 40])).await;
    loop {
        match viewer.next().await {
            ViewerOutput::Video { view: 0, keyframe, .. } => break assert!(keyframe),
            ViewerOutput::Video { view, .. } => panic!("보조 화면 {view} 의 프레임이 왔다"),
            ViewerOutput::Message(_) => {}
        }
    }
    tokio::time::sleep(Duration::from_millis(HOST_SCREEN_RESET_MIN_INTERVAL_MS + 100).saturating_sub(followed_at.elapsed())).await;
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 1, drawn: 2, up_to: 1_000, viewer_ms: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenRequest { view: 0, drawn: 2, up_to: 3 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 1 }));
    // 그 장에서 풀기가 실패해도 뷰어는 그 장을 그린 수에 넣은 뒤 다시 청한다 — 막히지 않는다
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 1, drawn: 3, up_to: 1_000, viewer_ms: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenRequest { view: 0, drawn: 3, up_to: 3 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 1 }));
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenReset { view: 0 }));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 화면 코덱을 청했는데 도우미가 H.264 로 내려갔다(stc 캡쳐 자식이 안 뜬다) — 그 세션은 다시 띄울 때 stc 를 청하지 않고, [동영상 모드]를
/// 바꿔도 다시 띄우지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_agent_fell_back_to_h264_stops_asking_for_the_screen_codec() {
    let mut paired = PairedHost::start("screen-codec-fallback", false).await;
    let capture = |screen_codec| NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: screen_codec, screen_codec_large_block: screen_codec };
    let (mut viewer, mut agent) = paired.screen_codec_session().await;
    agent.send_capture_output(FLV_FIXTURE).await;
    let (header, _) = viewer.video_run(8).await;
    assert!(header.screen.is_none());

    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    viewer.send(GuiToViewerNetMessage::Resume).await;
    assert_eq!(agent.next().await, Some(capture(false)));
    // 이미 H.264 다 — 다시 띄우지 않는다(다음에 도우미가 받는 것은 끝내기다)
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: true }).await;
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: false }).await;
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 알리지 않은 뷰어(옛 창 · 이 필드 전의 뷰어 net)에게는 화면 코덱을 청하지 않고, 도우미가 그래도 보낸 화면 코덱 실행은 뷰어에 닿지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_viewer_that_did_not_announce_the_screen_codec_only_ever_gets_h264() {
    let mut paired = PairedHost::start("screen-codec-unannounced", false).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    let (output, _, _) = screen_codec_capture_output(320, 240, 2);
    agent.send_capture_output(&output).await;
    agent.send_capture_output(FLV_FIXTURE).await;
    let (header, frames) = viewer.video_run(8).await;
    assert_eq!((header.run_id, header.screen.is_none(), header.avcc_bytes().unwrap().len()), (1, true, 42));
    assert_eq!(frames, FLV_FIXTURE_FRAMES);
    // [동영상 모드]를 바꿔도 이미 H.264 다 — 다시 띄우지 않고, 다시 띄울 때도 화면 코덱을 마지막 후보로도 청하지 않는다
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: true }).await;
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    viewer.send(GuiToViewerNetMessage::Resume).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// H.264 후보가 다 실패하는 호스트(H.264 인코더가 없는 Linux · Windows N 판)에서 [동영상 모드]를 켰다 — 주 화면 · 보조 화면 모두 화면 코덱을 마지막
/// 후보로 청하고, 도우미가 낸 그 실행이 뷰어에 닿아 화면이 이어진다(당김도 그 실행으로 간다). 그 뒤로 이 세션은 [동영상 모드]여도 화면 코덱을
/// 먼저 청하고, 토글은 다시 띄우지 않는다(어느 쪽이든 화면 코덱이다).
#[tokio::test(flavor = "multi_thread")]
async fn video_mode_on_a_host_without_h264_keeps_the_screen_on_the_screen_codec() {
    use gpv_remote_core::wire::SCREEN_FRAMES_IN_FLIGHT_MAX;
    let mut paired = PairedHost::start("video-mode-no-h264", false).await;
    let main_start = |screen_codec, screen_codec_last| NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec, screen_codec_last, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: screen_codec, screen_codec_large_block: screen_codec };
    let view_start = |screen_codec, screen_codec_last| NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 3, rung: 0, max_width: 3840, max_height: 2160, screen_codec, screen_codec_last, screen_profile: RemoteScreenProfile::TextFirst };
    let (mut viewer, mut agent) = paired.screen_codec_session().await;
    let (output, _, frames) = screen_codec_capture_output(320, 240, 2);
    agent.send_capture_output(&output).await;
    assert_eq!(viewer.video_run(2).await.0.run_id, 1);

    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: true }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(agent.next().await, Some(main_start(false, true)));
    viewer.send(GuiToViewerNetMessage::OpenView { view: 1, display_id: 3 }).await;
    assert_eq!(agent.next().await, Some(view_start(false, true)));

    // 도우미: H.264 후보가 하나씩 실패하고(끝 · 내려감 알림) 마지막 후보인 화면 코덱이 떴다
    agent.send(AgentToNetMessage::CaptureExited { code: Some(3) }).await;
    agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("stc".into()) })).await;
    loop {
        match viewer.next().await {
            ViewerOutput::Message(ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some(detail) })) => break assert_eq!(detail, "stc"),
            ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. } | ViewerNetToGuiMessage::LinkHealth { .. }) => {}
            ViewerOutput::Message(other) => panic!("내려감 알림을 기다리는데 {other:?}"),
            ViewerOutput::Video { view, .. } => panic!("내려감 알림을 기다리는데 화면 {view} 의 프레임이 왔다"),
        }
    }
    agent.send_capture_output(&output).await;
    let (header, got) = viewer.video_run(2).await;
    assert_eq!((header.run_id, header.screen.is_some(), header.rung, got.as_slice()), (2, true, 0, &frames[..]));
    agent.send_view_capture_output(1, &output).await;
    let (view_header, view_got) = viewer.video_run_of(1, 2).await;
    assert_eq!((view_header.run_id, view_header.screen.is_some(), view_got), (1, true, frames));
    // 그 실행은 당겨진다 — 화면 코덱 실행으로 받아들였다
    viewer.send(GuiToViewerNetMessage::ScreenRequest { view: 0, run_id: 2, drawn: 1, up_to: 1_000, viewer_ms: 5 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenRequest { view: 0, drawn: 1, up_to: 2 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 5 }));

    // 토글은 다시 띄우지 않는다 — 다음에 도우미가 받는 것은 일시정지의 멈춤이다
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: false }).await;
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: true }).await;
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    // [동영상 모드]인 채로 다시 띄우면 이제 화면 코덱이 먼저다 — 실패할 H.264 후보를 매번 먼저 띄우지 않는다
    viewer.send(GuiToViewerNetMessage::Resume).await;
    assert_eq!(agent.next().await, Some(main_start(true, false)));
    // 창이 다시 붙은 보조 화면도
    viewer.send(GuiToViewerNetMessage::OpenView { view: 1, display_id: 3 }).await;
    assert_eq!(next_agent_messages(&mut agent, 2).await, [NetToAgentMessage::ViewCaptureStop { view: 1 }, view_start(true, false)]);
    // 안전망(동영상 모드)이 켜진 채라도 [화면] 단계가 바뀌면 두 화면 모두 그 단계로 다시 띄운다 — 어느 쪽이든 화면 코덱이다
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::VideoSmooth, h264_fallback: true }).await;
    let messages = next_agent_messages(&mut agent, 4).await;
    let main_smooth = NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::VideoSmooth, screen_codec_video: true, screen_codec_large_block: true };
    let view_smooth = NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 3, rung: 0, max_width: 3840, max_height: 2160, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::VideoSmooth };
    assert!(stops_before_start(&messages, &NetToAgentMessage::CaptureStop, &main_smooth), "{messages:?}");
    assert!(stops_before_start(&messages, &NetToAgentMessage::ViewCaptureStop { view: 1 }, &view_smooth), "{messages:?}");

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 다음 `n` 개의 도우미 메시지 — 화면마다 미룬 시작(1초 관문)이 경로 틱에 나가 화면끼리의 순서가 바뀔 수 있는 자리에서 쓴다.
async fn next_agent_messages(agent: &mut FakeAgent, n: usize) -> Vec<NetToAgentMessage> {
    let mut messages = Vec::new();
    for _ in 0..n {
        messages.push(agent.next().await.expect("the agent link closed"));
    }
    messages
}

/// 멈춤이 그 화면의 시작보다 먼저 왔다.
fn stops_before_start(messages: &[NetToAgentMessage], stop: &NetToAgentMessage, start: &NetToAgentMessage) -> bool {
    let at = |wanted: &NetToAgentMessage| messages.iter().position(|message| message == wanted);
    matches!((at(stop), at(start)), (Some(stop), Some(start)) if stop < start)
}

/// 보조 화면(모니터를 새 창으로)도 화면 코덱으로 온다: 당김 · 초기화는 화면 번호로 그 중계에만 가고(두 화면 모두 실행 1 이어도 섞이지 않는다),
/// [동영상 모드]는 두 화면 모두 H.264 로, 같은 모니터로 다시 온 `OpenView`(창이 다시 붙음)는 새 실행, 닫았다 같은 번호로 다시 연 창도 영상을 받는다.
#[tokio::test(flavor = "multi_thread")]
async fn an_extra_view_gets_the_screen_codec_and_is_pulled_on_its_own() {
    use gpv_remote_core::wire::SCREEN_FRAMES_IN_FLIGHT_MAX;
    use gpv_remote_net::host::HOST_SCREEN_RESET_MIN_INTERVAL_MS;
    let mut paired = PairedHost::start("screen-codec-view", false).await;
    let (mut viewer, mut agent) = paired.screen_codec_session().await;
    let (output, stream_header, frames) = screen_codec_capture_output(320, 240, 2);
    agent.send_capture_output(&output).await;
    assert_eq!(viewer.video_run(2).await.0.run_id, 1);

    // 세션의 도우미는 모니터 3 · 7(주) 을 알렸다 — 주 화면이 7 을 잡고 있다
    let view_start = |screen_codec| NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 3, rung: 0, max_width: 3840, max_height: 2160, screen_codec, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst };
    let view_stop = NetToAgentMessage::ViewCaptureStop { view: 1 };
    viewer.send(GuiToViewerNetMessage::OpenView { view: 1, display_id: 3 }).await;
    assert_eq!(agent.next().await, Some(view_start(true)));
    agent.send_view_capture_output(1, &output).await;
    let (header, got) = viewer.video_run_of(1, 2).await;
    assert_eq!((header.run_id, header.display_id, header.avcc.as_str()), (1, 3, ""));
    let screen = header.screen.expect("보조 화면의 화면 코덱 실행 머리");
    assert_eq!((screen.codec.as_str(), screen.stream_header_bytes().unwrap()), ("stc1", stream_header));
    assert_eq!(got, frames);

    // 당김: 같은 요청이 두 화면에 각각 한 번씩 간다 — 보조 화면 요청이 주 화면 누계를 올렸다면 주 화면 것은 "같은 요청"으로 버려진다.
    // 열지 않은 화면(2)의 것은 어디에도 가지 않는다
    let pull = |view| GuiToViewerNetMessage::ScreenRequest { view, run_id: 1, drawn: 1, up_to: 1_000, viewer_ms: 3 };
    let pulled = |view| Some(NetToAgentMessage::ScreenRequest { view, drawn: 1, up_to: 2 + SCREEN_FRAMES_IN_FLIGHT_MAX, viewer_ms: 3 });
    viewer.send(pull(1)).await;
    assert_eq!(agent.next().await, pulled(1));
    viewer.send(pull(2)).await;
    viewer.send(pull(0)).await;
    assert_eq!(agent.next().await, pulled(0));

    // 초기화 간격도 화면마다 — 보조 화면의 첫 초기화 바로 뒤에도 주 화면의 첫 초기화는 곧바로 간다. 보조 화면의 거듭된 초기화는
    // 그 중계의 간격이 찬 뒤에 깨어 나간다
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 1, run_id: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenReset { view: 1 }));
    let first_reset = Instant::now();
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 0, run_id: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenReset { view: 0 }));
    viewer.send(GuiToViewerNetMessage::ScreenReset { view: 1, run_id: 1 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ScreenReset { view: 1 }));
    let waited = first_reset.elapsed();
    assert!(waited >= Duration::from_millis(HOST_SCREEN_RESET_MIN_INTERVAL_MS - 100), "보조 화면의 두 번째 초기화가 {waited:?} 만에 갔다");

    // [동영상 모드]는 세션의 모든 화면에 — 켜면 둘 다 H.264 먼저(화면 코덱은 마지막 후보), 끄면 둘 다 화면 코덱으로 다시 띄운다
    let main_start = |screen_codec, screen_codec_last| NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec, screen_codec_last, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: screen_codec, screen_codec_large_block: screen_codec };
    let view_start_video_mode = NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 3, rung: 0, max_width: 3840, max_height: 2160, screen_codec: false, screen_codec_last: true, screen_profile: RemoteScreenProfile::TextFirst };
    for on in [true, false] {
        viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::TextFirst, h264_fallback: on }).await;
        let messages = next_agent_messages(&mut agent, 4).await;
        assert!(stops_before_start(&messages, &NetToAgentMessage::CaptureStop, &main_start(!on, on)), "동영상 모드 {on}: {messages:?}");
        let view_started = if on { view_start_video_mode.clone() } else { view_start(true) };
        assert!(stops_before_start(&messages, &view_stop, &view_started), "동영상 모드 {on}: {messages:?}");
    }

    // 창이 다시 붙었다(같은 모니터로 다시 온 `OpenView`) — 새 디코더가 그릴 수 있게 새 실행을 띄운다
    viewer.send(GuiToViewerNetMessage::OpenView { view: 1, display_id: 3 }).await;
    assert_eq!(next_agent_messages(&mut agent, 2).await, [view_stop.clone(), view_start(true)]);
    agent.send_view_capture_output(1, &output).await;
    assert_eq!(viewer.video_run_of(1, 2).await.0.run_id, 2);

    // 닫고 같은 번호로 다시 연다 — 뷰어 net 은 그 화면의 지난 번호 이하 실행을 버리므로 새 중계는 번호를 이어 센다
    viewer.send(GuiToViewerNetMessage::CloseView { view: 1 }).await;
    assert_eq!(agent.next().await, Some(view_stop));
    viewer.send(GuiToViewerNetMessage::OpenView { view: 1, display_id: 3 }).await;
    assert_eq!(agent.next().await, Some(view_start(true)));
    agent.send_view_capture_output(1, &output).await;
    let (reopened, got) = viewer.video_run_of(1, 2).await;
    assert_eq!((reopened.run_id, reopened.screen.is_some(), got), (3, true, frames));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// [화면] 단계: Hello 에 실린 단계로 첫 실행이 뜨고, 단계를 바꾸면 새 실행(멈춤 → 그 단계의 시작)으로, 같은 단계는 다시 띄우지 않는다. 보조 화면은
/// 열 때 주 화면의 단계를 물려받고 단계가 바뀌면 같이 다시 뜬다. 안전망(`h264Fallback`)은 H.264 를 먼저 청하고 단계를 싣지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_screen_profile_restarts_the_screen_codec_run_and_reaches_extra_views() {
    let mut paired = PairedHost::start("screen-profile", false).await;
    let main_start = |screen_codec, screen_codec_last, screen_profile| NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec, screen_codec_last, screen_profile, screen_codec_video: screen_codec, screen_codec_large_block: screen_codec };
    let view_start = |screen_codec, screen_codec_last, screen_profile| NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 3, rung: 0, max_width: 3840, max_height: 2160, screen_codec, screen_codec_last, screen_profile };
    let view_stop = NetToAgentMessage::ViewCaptureStop { view: 1 };
    let start = GuiToViewerNetMessage::Start {
        host: paired.host_address.clone(),
        want: RemotePermission::View,
        max_width: 3840,
        max_height: 2160,
        viewer_key: None,
        handover: false,
        hide_video_cursor: false,
        screen_codec: true,
        h264_fallback: false,
        screen_profile: RemoteScreenProfile::VideoSmooth,
    };
    let mut viewer = ViewerGui::connect_starting(&paired.viewer_key_file, start).await;
    assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let request = paired.approval_request().await;
    assert_eq!(paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::View, remember: false }).await, Ok(HostControlReply::Done));
    // ① Hello 의 단계로 첫 실행
    let (mut viewer, mut agent, _session) = paired.session_comes_up_starting(viewer, false, false, main_start(true, false, RemoteScreenProfile::VideoSmooth)).await;

    // ② 단계를 바꾸면 새 실행 ③ 같은 단계를 또 보내면 아무것도 가지 않는다(다음에 도우미가 받는 것은 보조 화면의 시작이다)
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::VideoSharp, h264_fallback: false }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(agent.next().await, Some(main_start(true, false, RemoteScreenProfile::VideoSharp)));
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::VideoSharp, h264_fallback: false }).await;
    // ④ 보조 화면은 주 화면의 단계로 연다
    viewer.send(GuiToViewerNetMessage::OpenView { view: 1, display_id: 3 }).await;
    assert_eq!(agent.next().await, Some(view_start(true, false, RemoteScreenProfile::VideoSharp)));
    // 단계가 바뀌면 두 화면 모두
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::SlowLink, h264_fallback: false }).await;
    let messages = next_agent_messages(&mut agent, 4).await;
    assert!(stops_before_start(&messages, &NetToAgentMessage::CaptureStop, &main_start(true, false, RemoteScreenProfile::SlowLink)), "{messages:?}");
    assert!(stops_before_start(&messages, &view_stop, &view_start(true, false, RemoteScreenProfile::SlowLink)), "{messages:?}");
    // 안전망: H.264 를 먼저, 단계는 싣지 않는다. 단계를 다시 고르면(안전망을 풂) 그 단계의 화면 코덱으로 돌아온다
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::SlowLink, h264_fallback: true }).await;
    let messages = next_agent_messages(&mut agent, 4).await;
    assert!(stops_before_start(&messages, &NetToAgentMessage::CaptureStop, &main_start(false, true, RemoteScreenProfile::TextFirst)), "{messages:?}");
    assert!(stops_before_start(&messages, &view_stop, &view_start(false, true, RemoteScreenProfile::TextFirst)), "{messages:?}");
    viewer.send(GuiToViewerNetMessage::ScreenProfile { profile: RemoteScreenProfile::VideoSmooth, h264_fallback: false }).await;
    let messages = next_agent_messages(&mut agent, 4).await;
    assert!(stops_before_start(&messages, &NetToAgentMessage::CaptureStop, &main_start(true, false, RemoteScreenProfile::VideoSmooth)), "{messages:?}");
    assert!(stops_before_start(&messages, &view_stop, &view_start(true, false, RemoteScreenProfile::VideoSmooth)), "{messages:?}");

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 단계를 모르는 뷰어(minor < 2)의 와이어: Hello · `VideoMode` 에 단계가 없다 — 글자 우선으로 뜨고, `VideoMode { on: true }` 는 지금처럼
/// H.264 먼저 · 화면 코덱은 꼬리다. 모르는 단계 이름(더 새 뷰어)은 글자 우선이라 다시 띄울 것이 없다.
#[tokio::test(flavor = "multi_thread")]
async fn a_viewer_without_screen_profiles_keeps_the_old_video_mode_and_unknown_profiles_read_as_text_first() {
    let mut paired = PairedHost::start("screen-profile-old-viewer", false).await;
    let hello = ViewerToHostMessage::Hello {
        minor: 1,
        app: None,
        want: RemotePermission::View,
        max_width: 3840,
        max_height: 2160,
        want_files: false,
        hide_video_cursor: false,
        screen_codecs: vec![gpv_screen_codec::SCREEN_CODEC_NAME.to_string()],
        video_mode: false,
        screen_codec_views: true,
        screen_profile: None,
    };
    let main_start = |screen_codec, screen_codec_last| NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec, screen_codec_last, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false };
    let displays = vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
    let (mut raw, first_capture) = RawSession::start_sending(&mut paired, RemoteApprovalDecision::View, &hello, displays).await;
    assert_eq!(first_capture, Some(main_start(true, false)));
    // 더 새 뷰어의 모르는 단계 — 글자 우선과 같아 다시 띄우지 않는다. 다시 띄우면 멈춤이 곧바로 간다(시작만 관문에 걸린다) — 그것이 오지
    // 않는지 관문 간격을 넘겨 본다. 이어지는 [동영상 모드]만으로는 가려지지 않는다: 그쪽도 멈춤 하나 · 시작 하나다
    write_control_message(&mut raw.control_tx, &serde_json::json!({ "type": "VideoMode", "on": false, "screenProfile": "videoUltra" })).await.unwrap();
    let quiet = tokio::time::timeout(Duration::from_millis(HOST_CAPTURE_RESTART_MIN_INTERVAL_MS + 500), raw.agent.next()).await;
    assert!(quiet.is_err(), "an unknown screen setting must not restart the capture: {quiet:?}");
    // 옛 뷰어의 [동영상 모드]
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::VideoMode { on: true, screen_profile: None }).await.unwrap();
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(raw.agent.next().await, Some(main_start(false, true)));
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 주 화면 코덱은 알리고 `screenCodecViews` 는 싣지 않은 뷰어에게는 보조 화면을 H.264 로 청한다 — 그 표시가 생기기 전의 뷰어는 보조 화면의
/// 화면 코덱 실행을 받으면 세션을 통째로 끊었다.
#[tokio::test(flavor = "multi_thread")]
async fn a_viewer_that_did_not_announce_views_gets_h264_on_its_extra_views() {
    let mut paired = PairedHost::start("screen-codec-old-viewer", false).await;
    let hello = ViewerToHostMessage::Hello {
        minor: REMOTE_WIRE_MINOR,
        app: None,
        want: RemotePermission::View,
        max_width: 3840,
        max_height: 2160,
        want_files: false,
        hide_video_cursor: false,
        screen_codecs: vec![gpv_screen_codec::SCREEN_CODEC_NAME.to_string()],
        video_mode: false,
        screen_codec_views: false,
        screen_profile: None,
    };
    let displays = vec![RemoteDisplay { id: 3, width: 1280, height: 1024, primary: false, modes: Vec::new() }, RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
    let (mut raw, first_capture) = RawSession::start_sending(&mut paired, RemoteApprovalDecision::View, &hello, displays).await;
    assert_eq!(first_capture, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: true, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::OpenView { view: 1, display_id: 3 }).await.unwrap();
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 3, rung: 0, max_width: 3840, max_height: 2160, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst }));
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// v0.30.0 · v0.29.0 · v0.28.0 뷰어가 새 호스트에 붙는다 — 판으로 거절하지 않고, 호스트는 자기 minor 와 앱 판을 알리며 화면은 H.264 로 간다:
/// 앞의 둘은 화면 코덱을 옛 이름(gsc1 · gsc2)으로만 알리고 v0.28.0 은 알리지 않는다. 그래서 v0.30.0 이 고른 [화면] 단계도 싣지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_viewer_connects_over_h264_and_hears_the_hosts_own_minor_and_app() {
    let mut paired = PairedHost::start("old-viewers", false).await;
    let displays = vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
    for (minor, app, screen_codecs) in [(2, Some("0.30.0"), vec!["gsc1", "gsc2"]), (0, None, vec!["gsc1"]), (0, None, vec![])] {
        let hello = ViewerToHostMessage::Hello {
            minor,
            app: app.map(str::to_string),
            want: RemotePermission::View,
            max_width: 3840,
            max_height: 2160,
            want_files: false,
            hide_video_cursor: false,
            screen_codecs: screen_codecs.into_iter().map(str::to_string).collect(),
            video_mode: false,
            screen_codec_views: minor == 2,
            screen_profile: (minor == 2).then_some(RemoteScreenProfile::VideoSmooth),
        };
        let (raw, first_capture) = RawSession::start_sending(&mut paired, RemoteApprovalDecision::View, &hello, displays.clone()).await;
        assert_eq!(raw.host_version, (REMOTE_WIRE_MINOR, Some(APP_VERSION.to_string())));
        assert_eq!(first_capture, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));
        raw.end().await;
    }
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// H.264 인코더가 없는 호스트(Linux)에 이 판의 화면 코덱 이름을 모르는 뷰어(v0.30.0 까지 — 옛 이름 gsc1 · gsc2 를 알리거나 아무것도 알리지
/// 않는다)가 오면 `Hello` 에서 `peerOutdated` 로 거절한다 — 승인 창도 도우미도 없고, 접속 기록에 그 기기가 남는다. v0.29.0 까지가 이 사유를
/// "모르는 사유"로 읽는 것은 wire.rs 의 `old_viewers_and_hosts_still_read_each_other` 가 잰다. 알리는 이름만 지금 것으로 바꾼 같은 Hello 는 들어온다.
#[tokio::test(flavor = "multi_thread")]
async fn an_outdated_viewer_a_host_without_h264_cannot_serve_is_refused_and_audited() {
    let mut paired = PairedHost::start_hosting(TestRelay::start().await, "outdated-viewer", false, false).await;
    let v030_hello = |screen_codecs: &[&str]| ViewerToHostMessage::Hello {
        minor: 2,
        app: Some("0.30.0".into()),
        want: RemotePermission::View,
        max_width: 3840,
        max_height: 2160,
        want_files: false,
        hide_video_cursor: false,
        screen_codecs: screen_codecs.iter().map(|name| name.to_string()).collect(),
        video_mode: false,
        screen_codec_views: true,
        screen_profile: Some(RemoteScreenProfile::TextFirst),
    };
    let endpoint = bare_viewer_endpoint(&paired.viewer_key_file, &paired.relay).await;
    let conn = within("the v0.30 viewer to connect", endpoint.connect(host_addr_on_relay(&paired.host_address, &paired.relay), REMOTE_ALPN)).await.unwrap();
    let (mut control_tx, mut control_rx) = conn.open_bi().await.unwrap();
    write_control_message(&mut control_tx, &v030_hello(&["gsc1", "gsc2"])).await.unwrap();
    let answer = within("the host's answer", read_control_message::<_, HostToViewerMessage>(&mut control_rx)).await.unwrap();
    assert_eq!(answer, Some(HostToViewerMessage::Denied { reason: RemoteDeniedReason::PeerOutdated }));
    endpoint.close().await;
    assert!(paired.host.events.iter().all(|event| !matches!(event, HostNetToGuiMessage::ApprovalChanged { .. } | HostNetToGuiMessage::SessionChanged { .. })), "거절한 접속에 승인 창이 떴다");
    assert!(paired.agents.try_recv().is_err(), "거절한 접속에 도우미가 떴다");
    let audit = paired.host.audit().await;
    assert!(audit.iter().any(|event| matches!(event, RemoteAuditEvent::PeerOutdatedRefused { name, viewer_id } if name == "desk" && *viewer_id == paired.viewer_id)), "{audit:?}");

    // 화면 코덱을 아는 뷰어는 같은 호스트에 들어와 화면 코덱을 받는다 — 거절은 판이 아니라 능력으로 한다
    let displays = vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
    let (raw, first_capture) = RawSession::start_sending(&mut paired, RemoteApprovalDecision::View, &v030_hello(&[gpv_screen_codec::SCREEN_CODEC_NAME]), displays).await;
    assert!(matches!(first_capture, Some(NetToAgentMessage::CaptureStart { screen_codec: true, .. })), "{first_capture:?}");
    raw.end().await;
    let (mut viewer, mut agent) = paired.screen_codec_session().await;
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
    let fewer = vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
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
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_agent_gives_up_or_dies_ends_as_capture_failed() {
    let mut paired = PairedHost::start("agent-fail", true).await;
    // 도우미가 스스로 세션을 끝냈다(마지막 인코더 후보까지 실패 — §6.9): 사유가 뷰어에 가고, net 은 다시 묻지 않고 링크만 닫는다
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::View, RemoteApprovalDecision::View).await;
    agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some("h264_mf_sw".into()) })).await;
    agent.send(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::CaptureFailed }).await;
    assert_eq!(agent.next().await, None);
    assert!(matches!(viewer.next().await, ViewerOutput::Message(ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::EncoderFallback, detail: Some(ref detail) })) if detail == "h264_mf_sw"));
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

// ── 원격 모니터 해상도 바꾸기(원격 도입 설계서 §8-N) ─────────────────────────────────────────────────────────────────────────────

const FAKE_DISPLAY_DEVICE: &str = "DISPLAY-7";

fn display_mode(width: u32, height: u32) -> RemoteDisplayMode {
    RemoteDisplayMode { width, height }
}

/// 뷰어가 1600×900 을 고르고 → 도우미가 바꿨다고 알리고 → 호스트 패널에 "1920×1080 → 1600×900" 이 서고 → 복구 파일에 처음 값이 적히기까지.
async fn change_the_fake_display_mode(paired: &mut PairedHost, viewer: &mut ViewerGui, agent: &mut FakeAgent) {
    viewer.send(GuiToViewerNetMessage::SetDisplayMode { display_id: FAKE_DISPLAY_ID, width: 1600, height: 900 }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::SetDisplayMode { display_id: FAKE_DISPLAY_ID, width: 1600, height: 900 }));
    agent.send(AgentToNetMessage::DisplayModeChanged { display_id: FAKE_DISPLAY_ID, device: FAKE_DISPLAY_DEVICE.into(), from: display_mode(1920, 1080), to: display_mode(1600, 900) }).await;
    let shown = paired
        .host
        .event("the session line to show the new mode", |event| match event {
            HostNetToGuiMessage::SessionChanged { session: Some(session) } => session.display_mode,
            _ => None,
        })
        .await;
    assert_eq!(shown, RemoteHostDisplayModeChange { from: display_mode(1920, 1080), to: display_mode(1600, 900) });
    let file = paired.dir.0.join("remote-host").join(DISPLAY_RESTORE_FILE_NAME);
    assert_eq!(display_restore_entries(&std::fs::read(&file).unwrap()), [(FAKE_DISPLAY_DEVICE.to_string(), 1920, 1080)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_display_mode_change_is_shown_audited_and_left_to_the_agent_that_restores_it() {
    let mut paired = PairedHost::start("display-mode", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    change_the_fake_display_mode(&mut paired, &mut viewer, &mut agent).await;
    let failed = ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::DisplayModeFailed, detail: None });
    // 알린 적 없는 모니터 · 3초 안의 거듭된 요청은 도우미에 가지 않고 실패로 돌아온다
    viewer.send(GuiToViewerNetMessage::SetDisplayMode { display_id: 99, width: 1600, height: 900 }).await;
    assert_eq!(next_viewer_message(&mut viewer).await, failed);
    viewer.send(GuiToViewerNetMessage::SetDisplayMode { display_id: FAKE_DISPLAY_ID, width: 1280, height: 1024 }).await;
    assert_eq!(next_viewer_message(&mut viewer).await, failed);
    let audit = paired.host.audit().await;
    assert!(
        matches!(&audit[0], RemoteAuditEvent::DisplayModeChanged { name, from, to, .. } if name == "desk" && *from == display_mode(1920, 1080) && *to == display_mode(1600, 900)),
        "{:?}",
        audit[0]
    );

    // 도우미가 끝 정리를 마쳤다고 답했다 = 정리가 되돌렸다 — net 은 파일만 지우고 되돌리기를 돌리지 않는다. 위의 두 요청이 도우미에 갔다면
    // finish_session 이 SessionEnd 대신 그것을 받아 빨개진다
    end_product_session(&mut paired, viewer, agent).await;
    assert!(!paired.dir.0.join("remote-host").join(DISPLAY_RESTORE_FILE_NAME).exists());
    assert!(paired.host.display_restores().is_empty());
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_restores_display_modes_when_the_agent_dies_without_answering() {
    let mut paired = PairedHost::start("display-mode-agent-died", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    change_the_fake_display_mode(&mut paired, &mut viewer, &mut agent).await;
    // 도우미가 SessionEnded 없이 죽었다(강제 종료) — 끝 정리가 돌지 않았으니 net 이 복구 파일로 되돌린다
    drop(agent);
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::CaptureFailed });
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let restores = paired.host.display_restores();
    assert_eq!(restores.len(), 1, "the display restore ran {} times", restores.len());
    assert_eq!(display_restore_entries(&restores[0]), [(FAKE_DISPLAY_DEVICE.to_string(), 1920, 1080)]);
    assert!(!paired.dir.0.join("remote-host").join(DISPLAY_RESTORE_FILE_NAME).exists());
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_only_session_cannot_change_the_display_mode() {
    let mut paired = PairedHost::start("display-mode-view", true).await;
    let (mut viewer, mut agent, session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::View).await;
    assert_eq!(session.permission, RemotePermission::View);
    // 뷰어 net 이 보내지 않는다 — 뒤따른 Pause 가 도우미에 먼저 닿는다
    viewer.send(GuiToViewerNetMessage::SetDisplayMode { display_id: FAKE_DISPLAY_ID, width: 1600, height: 900 }).await;
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    end_product_session(&mut paired, viewer, agent).await;
    assert!(paired.host.display_restores().is_empty());
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_display_restore_file_left_by_a_dead_host_is_restored_when_the_host_starts_again() {
    let dir = ScratchDir::new("display-restore-leftover");
    let state_dir = dir.0.join("remote-host");
    std::fs::create_dir_all(&state_dir).unwrap();
    let leftover = br#"{"displays":[{"device":"DISPLAY-7","width":1920,"height":1080}]}"#;
    std::fs::write(state_dir.join(DISPLAY_RESTORE_FILE_NAME), leftover).unwrap();
    let relay = TestRelay::start().await;
    let (launcher, _agents) = fake_agent_launcher();
    let mut host = HostGui::start(&state_dir, relay.host_override(), launcher).await;
    // 남은 파일은 GUI 요청을 받기 전에 되돌린다 — 첫 답이 오면 끝나 있다
    host.status().await;
    assert_eq!(host.display_restores(), [leftover.to_vec()]);
    assert!(!state_dir.join(DISPLAY_RESTORE_FILE_NAME).exists());
    assert_eq!(host.quit().await, REMOTE_NET_EXIT_OK);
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
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));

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
    let host = bind_remote_endpoint(host_key, relay.relay_map.clone(), true, false, RelayCertificateTrust::AnyCertificate).await.unwrap();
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

/// 다음 제어 메시지 — 영상(머리 · 프레임) · 경로 · 연결 상태는 건너뛴다. 커서 모양은 제어 스트림, 프레임은 영상 스트림이라 둘의 순서는 섞인다.
async fn next_viewer_message_amid_video(viewer: &mut ViewerGui) -> ViewerNetToGuiMessage {
    loop {
        match viewer.next().await {
            ViewerOutput::Message(ViewerNetToGuiMessage::Path { .. } | ViewerNetToGuiMessage::LinkHealth { .. } | ViewerNetToGuiMessage::VideoHeader(_)) | ViewerOutput::Video { .. } => {}
            ViewerOutput::Message(message) => return message,
        }
    }
}

fn cursor_shape_with(seed: u8) -> FlvCursorShape {
    FlvCursorShape { width: 2, height: 2, hot_x: 1, hot_y: 0, rgba: [seed, 0, 0, 255].repeat(4) }
}

/// 캡쳐 자식이 지금 실행에 끼워 쓰는 커서 모양 태그(input-1 1단계) — 파일 머리가 아니므로 같은 실행이 이어진다.
async fn send_cursor_shape(agent: &mut FakeAgent, shape: &FlvCursorShape) {
    agent.send_capture_output(&flv_cursor_shape_tag(shape, 900).unwrap()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_control_session_gets_cursor_shapes_with_pixels_once_per_shape() {
    let mut paired = PairedHost::start("cursor-shape", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    agent.send_capture_output(FLV_FIXTURE).await;
    // 모양 둘을 잇달아 — 첫째는 곧바로, 둘째는 초당 상한(100ms 간격)을 지나 간다
    send_cursor_shape(&mut agent, &cursor_shape_with(1)).await;
    send_cursor_shape(&mut agent, &cursor_shape_with(2)).await;
    let mut ids = Vec::new();
    for seed in [1, 2] {
        let ViewerNetToGuiMessage::CursorShape { id, image: Some(image), hidden: false } = next_viewer_message_amid_video(&mut viewer).await else { panic!("모양 {seed} 가 픽셀과 함께 오지 않았다") };
        assert_eq!((image.w, image.h, image.hot_x, image.hot_y), (2, 2, 1, 0));
        assert_eq!(image.rgba_bytes(), Some(cursor_shape_with(seed).rgba));
        ids.push(id);
    }
    assert_ne!(ids[0], ids[1]);
    // 이미 보낸 모양으로 돌아가면 id 만 간다(뷰어가 캐시했다)
    send_cursor_shape(&mut agent, &cursor_shape_with(1)).await;
    assert!(next_viewer_message_amid_video(&mut viewer).await == ViewerNetToGuiMessage::CursorShape { id: ids[0], image: None, hidden: false });
    // 숨은 커서(§10-P)는 픽셀 없이 가고, 숨기 전과 같은 모양이 다시 와도 간다(뷰어는 점으로 바꿔 두었다)
    send_cursor_shape(&mut agent, &FlvCursorShape::hidden()).await;
    let ViewerNetToGuiMessage::CursorShape { image: None, hidden: true, .. } = next_viewer_message_amid_video(&mut viewer).await else { panic!("숨음이 오지 않았다") };
    send_cursor_shape(&mut agent, &cursor_shape_with(1)).await;
    assert!(next_viewer_message_amid_video(&mut viewer).await == ViewerNetToGuiMessage::CursorShape { id: ids[0], image: None, hidden: false });
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_only_session_gets_no_cursor_shape_on_the_wire() {
    // 제품의 뷰어 net 도 보기 전용 세션의 모양을 버린다 — 호스트가 보내지 않는지는 와이어를 직접 읽어야 보인다
    let mut paired = PairedHost::start("cursor-shape-view", true).await;
    let mut raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::View, false).await;
    raw.agent.send_capture_output(FLV_FIXTURE).await;
    send_cursor_shape(&mut raw.agent, &cursor_shape_with(1)).await;
    // 도우미 링크는 한 줄이라 호스트는 모양 태그를 이 알림보다 먼저 본다 — 모양을 보냈다면 알림보다 먼저 닿았다
    let notice = RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None };
    raw.agent.send(AgentToNetMessage::Notice(notice.clone())).await;
    let message = raw.next_host_message("the notice after the cursor shape").await;
    assert!(message == HostToViewerMessage::HostNotice(notice), "{message:?}");
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

fn capture_start_with_cursor(cursor: bool) -> Option<NetToAgentMessage> {
    Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false })
}

/// 원격 도입 설계서 §10-P: 제어 세션의 "원격 모양" 뷰어는 첫 캡처부터 커서 없는 영상을 받고, 도중에 바꾸면 새 값으로 다시 띄우고,
/// 보기 전용으로 낮추면 다시 그린다.
#[tokio::test(flavor = "multi_thread")]
async fn a_control_viewer_that_hides_the_video_cursor_gets_it_hidden_from_the_first_capture_and_drawn_again_when_lowered() {
    let mut paired = PairedHost::start("video-cursor", true).await;
    let mut viewer = ViewerGui::connect_with(&paired.viewer_key_file, &paired.host_address, RemotePermission::Control, false, true).await;
    assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let request = paired.approval_request().await;
    assert_eq!(paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::Control, remember: false }).await, Ok(HostControlReply::Done));
    let (mut viewer, mut agent, session) = paired.session_comes_up_capturing(viewer, false, false, false).await;

    // 같은 값은 다시 띄우지 않는다 — 다음 메시지가 그 뒤의 바꾸기가 낸 CaptureStop 이면 첫 캡처 시작도 한 번뿐이었다
    viewer.send(GuiToViewerNetMessage::VideoCursor { on: false }).await;
    viewer.send(GuiToViewerNetMessage::VideoCursor { on: true }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(agent.next().await, capture_start_with_cursor(true));
    viewer.send(GuiToViewerNetMessage::VideoCursor { on: false }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(agent.next().await, capture_start_with_cursor(false));

    // 낮춘 뷰어는 포인터를 쓰지 않는다 — 키를 뗀 뒤 그리는 캡처로 다시 띄운다
    assert_eq!(paired.host.request(HostControlRequest::SessionDowngrade { session_id: session.session_id.clone() }).await, Ok(HostControlReply::Done));
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ReleaseAll));
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    assert_eq!(agent.next().await, capture_start_with_cursor(true));
    // 낮춘 뒤의 바꾸기는 도우미에 닿지 않는다 — 다음에 오는 것은 세션 끝이다
    viewer.send(GuiToViewerNetMessage::VideoCursor { on: false }).await;
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 보기 전용 세션은 뷰어가 숨김을 청해도 영상에 커서를 그린다(§10-P) — 제품의 뷰어 net 은 보기 전용 접속에 싣지 않으므로, 제어를 청했다가
/// 보기 전용으로 승인된 뷰어 · 규약대로 굴지 않는 뷰어의 자리를 와이어로 잰다.
#[tokio::test(flavor = "multi_thread")]
async fn a_view_only_session_draws_the_video_cursor_even_when_the_viewer_asks_to_hide_it() {
    let mut paired = PairedHost::start("video-cursor-view", true).await;
    let (mut raw, first_capture) = RawSession::start_with_hello(&mut paired, RemotePermission::Control, RemoteApprovalDecision::View, false, true).await;
    assert_eq!(first_capture, capture_start_with_cursor(true));
    // 세션 도중의 숨김도 버린다 — 같은 스트림으로 뒤따른 Pause 가 먼저 닿는다
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::VideoCursor { on: false }).await.unwrap();
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::Pause).await.unwrap();
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::CaptureStop));
    raw.end().await;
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
    write_control_message(&mut control_tx, &ViewerToHostMessage::Hello { minor: REMOTE_WIRE_MINOR, app: None, want: RemotePermission::View, max_width: 1280, max_height: u32::MAX, want_files: false, hide_video_cursor: false, screen_codecs: Vec::new(), video_mode: false, screen_codec_views: false, screen_profile: None }).await.unwrap();
    let request = paired.approval_request().await;
    assert_eq!(paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::View, remember: false }).await, Ok(HostControlReply::Done));
    let mut agent = FakeAgent::launched(&mut paired.agents).await;
    assert!(matches!(agent.next().await, Some(NetToAgentMessage::SessionStart { .. })));
    agent.send(AgentToNetMessage::Displays { displays: vec![], capture_display_id: None }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 1280, max_height: 4320, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));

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
    let options = HostNetOptions {
        app_version: APP_VERSION.into(),
        state_dir: dir.0.join("remote-host"),
        agent_launcher: launcher,
        display_restorer: Arc::new(|_: &Path| Ok(())),
        relay_override: Some(relay.host_override()),
        file_trash_override: None,
        host_has_h264_override: None,
    };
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

// ── 파일 전송(DOCS/remote-file-transfer-design.md §10 의 net 통합 시험) ─────────────────────────────────────────────────────────

/// 같은 바이트인지 재기 쉬운 결정적 내용 — 압축되지 않고, 어긋난 자리가 있으면 비교가 잡는다.
fn file_test_bytes(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 폴더 안의 `.gpv-part` 이름들.
fn part_files_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.ends_with(".gpv-part")).collect()
}

async fn until_no_part_file_in(dir: &Path, what: &str) {
    within(what, async {
        while !part_files_in(dir).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// 파일 RPC 하나를 보내고 그 답을 받는다(그 사이의 경로 갱신 · 진행 통지는 건너뛴다).
async fn file_rpc(viewer: &mut ViewerGui, id: u32, request: FileRpcOp) -> FileRpcReply {
    viewer.send(GuiToViewerNetMessage::FileRpc { id, request }).await;
    loop {
        match next_viewer_message(viewer).await {
            ViewerNetToGuiMessage::FileRpcReply { id: answered, reply } if answered == id => return reply,
            ViewerNetToGuiMessage::FileTransferProgress { .. } => {}
            other => panic!("파일 RPC {id} 의 답을 기다리는데 {other:?}"),
        }
    }
}

fn rpc_error_code(reply: FileRpcReply) -> FileWireErrorCode {
    match reply {
        FileRpcReply::Err(FileWireError { code, .. }) => code,
        FileRpcReply::Ok(ok) => panic!("거절돼야 하는데 통과했다: {ok:?}"),
    }
}

/// 전송의 끝과 그 사이에 받은 진행 통지 수.
async fn file_transfer_end(viewer: &mut ViewerGui, transfer_id: u32) -> (FileTransferResult, usize) {
    let mut progress = 0;
    loop {
        match next_viewer_message(viewer).await {
            ViewerNetToGuiMessage::FileTransferProgress { transfer_id: id, .. } if id == transfer_id => progress += 1,
            ViewerNetToGuiMessage::FileTransferEnded { transfer_id: id, result } if id == transfer_id => return (result, progress),
            other => panic!("전송 {transfer_id} 의 끝을 기다리는데 {other:?}"),
        }
    }
}

/// 전송의 첫 진행 통지 — 바이트가 흐르기 시작했다.
async fn file_transfer_first_progress(viewer: &mut ViewerGui, transfer_id: u32) {
    loop {
        match next_viewer_message(viewer).await {
            ViewerNetToGuiMessage::FileTransferProgress { transfer_id: id, .. } if id == transfer_id => return,
            other => panic!("전송 {transfer_id} 의 진행을 기다리는데 {other:?}"),
        }
    }
}

async fn end_product_session(paired: &mut PairedHost, mut viewer: ViewerGui, mut agent: FakeAgent) {
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Stopped);
    assert_eq!(viewer.exit_code().await, REMOTE_NET_EXIT_OK);
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
}

/// 파일 감사 기록의 (op, path, bytes, ok).
fn file_audit_lines(paired: &PairedHost) -> Vec<(String, String, Option<u64>, bool)> {
    let text = std::fs::read_to_string(paired.dir.0.join("remote-host").join(HOST_FILE_AUDIT_FILE_NAME)).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .map(|line| {
            assert_eq!(line["viewerId"].as_str(), Some(paired.viewer_id.as_str()));
            (line["op"].as_str().unwrap().to_string(), line["path"].as_str().unwrap().to_string(), line["bytes"].as_u64(), line["ok"].as_bool().unwrap())
        })
        .collect()
}

/// 제품의 뷰어 net 을 거치지 않고 붙은 세션(규약대로 굴지 않는 뷰어의 자리). `HelloAck` 까지 받고, 그 `files` 를 돌려준다.
struct RawSession {
    endpoint: iroh::Endpoint,
    conn: iroh::endpoint::Connection,
    control_tx: iroh::endpoint::SendStream,
    agent: FakeAgent,
    files: bool,
    /// 호스트가 `HelloAck` 에 실은 (`minor`, `app`).
    host_version: (u16, Option<String>),
    /// HelloAck 뒤에 호스트가 보낸 제어 메시지 — 비우는 태스크가 넣는다(호스트의 쓰기가 막히지 않게 끝없이 받는다).
    host_messages: mpsc::UnboundedReceiver<HostToViewerMessage>,
}

impl RawSession {
    async fn start(paired: &mut PairedHost, want: RemotePermission, decision: RemoteApprovalDecision, want_files: bool) -> Self {
        Self::start_with_hello(paired, want, decision, want_files, false).await.0
    }

    /// `hide_video_cursor` = `Hello.hide_video_cursor`(§10-P). 둘째 값은 호스트가 도우미에 보낸 첫 `CaptureStart`.
    async fn start_with_hello(paired: &mut PairedHost, want: RemotePermission, decision: RemoteApprovalDecision, want_files: bool, hide_video_cursor: bool) -> (Self, Option<NetToAgentMessage>) {
        let hello = ViewerToHostMessage::Hello { minor: REMOTE_WIRE_MINOR, app: None, want, max_width: 3840, max_height: 2160, want_files, hide_video_cursor, screen_codecs: Vec::new(), video_mode: false, screen_codec_views: false, screen_profile: None };
        let displays = vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 320, height: 240, primary: true, modes: Vec::new() }];
        Self::start_sending(paired, decision, &hello, displays).await
    }

    /// `hello` 를 그대로 보내고 도우미는 `displays` 를 알린다. 둘째 값은 호스트가 도우미에 보낸 첫 `CaptureStart`.
    async fn start_sending(paired: &mut PairedHost, decision: RemoteApprovalDecision, hello: &ViewerToHostMessage, displays: Vec<RemoteDisplay>) -> (Self, Option<NetToAgentMessage>) {
        let endpoint = bare_viewer_endpoint(&paired.viewer_key_file, &paired.relay).await;
        let conn = within("the raw viewer to connect", endpoint.connect(host_addr_on_relay(&paired.host_address, &paired.relay), REMOTE_ALPN)).await.unwrap();
        let (mut control_tx, mut control_rx) = conn.open_bi().await.unwrap();
        write_control_message(&mut control_tx, hello).await.unwrap();
        let approval = paired.approval_request().await;
        paired.host.request(HostControlRequest::SessionDecide { request_id: approval.request_id, decision, remember: false }).await.unwrap();
        let mut agent = FakeAgent::launched(&mut paired.agents).await;
        assert!(matches!(agent.next().await, Some(NetToAgentMessage::SessionStart { .. })));
        agent.send(AgentToNetMessage::Displays { displays, capture_display_id: None }).await;
        let (files, host_version) = within("the HelloAck", async {
            loop {
                match read_control_message::<_, HostToViewerMessage>(&mut control_rx).await.unwrap().expect("the host closed the control stream") {
                    HostToViewerMessage::HelloAck { files, minor, app, .. } => break (files, (minor, app)),
                    _ => {}
                }
            }
        })
        .await;
        let first_capture = agent.next().await;
        assert!(matches!(first_capture, Some(NetToAgentMessage::CaptureStart { .. })));
        // 읽는 쪽은 놓는다 — 호스트의 쓰기가 막히지 않게 끝까지 비우는 태스크로 넘긴다
        let (host_messages_tx, host_messages) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok(Some(message)) = read_control_message::<_, HostToViewerMessage>(&mut control_rx).await {
                // 받는 테스트가 끝났으면 버린다 — 비우는 일은 계속한다
                let _test_gone = host_messages_tx.send(message);
            }
        });
        (Self { endpoint, conn, control_tx, agent, files, host_version, host_messages }, first_capture)
    }

    /// 호스트의 다음 제어 메시지 — Ping · Pong 은 건너뛴다.
    async fn next_host_message(&mut self, what: &str) -> HostToViewerMessage {
        within(what, async {
            loop {
                match self.host_messages.recv().await.expect("the host closed the control stream") {
                    HostToViewerMessage::Ping { .. } | HostToViewerMessage::Pong { .. } => {}
                    message => return message,
                }
            }
        })
        .await
    }

    async fn end(mut self) {
        write_control_message(&mut self.control_tx, &ViewerToHostMessage::Bye { reason: RemoteSessionEndReason::ViewerLeft }).await.unwrap();
        self.agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
        self.endpoint.close().await;
    }

    /// Bye 없이 연결을 닫는다(망이 끊긴 자리). 열린 파일 스트림은 **이것을 부른 뒤에** 놓아야 한다 — 이 QUIC 구현은 SendStream 의 drop 을
    /// finish 로 처리해서, 먼저 놓으면 호스트가 "짧게 끝난 올리기"로 읽는다.
    async fn lose_link(mut self) {
        self.conn.close(iroh::endpoint::VarInt::from_u32(0), b"link lost");
        self.agent.finish_session(RemoteSessionEndReason::ConnectionLost).await;
        self.endpoint.close().await;
    }

    /// upload 스트림을 열고 머리를 보내 시작 응답까지 받는다.
    async fn begin_upload(&self, dir: &Path, name: &str, size: u64) -> (iroh::endpoint::SendStream, iroh::endpoint::RecvStream) {
        let (send, recv, offset) = self.begin_upload_resumable(dir, name, size, None, false).await;
        assert_eq!(offset, 0);
        (send, recv)
    }

    /// `resume` 을 실은 upload 머리(§12) — 시작 응답의 `offset` 을 같이 돌려준다.
    async fn begin_upload_resumable(&self, dir: &Path, name: &str, size: u64, mtime_ms: Option<i64>, resume: bool) -> (iroh::endpoint::SendStream, iroh::endpoint::RecvStream, u64) {
        let (mut send, mut recv) = within("an upload stream to open", self.conn.open_bi()).await.unwrap();
        let head = FileStreamOpen::Upload { dir: path_text(dir), name: name.into(), size, mtime_ms, mode: None, overwrite: false, resume };
        write_wire_message_within(&mut send, &head, FILE_STREAM_HEAD_MAX_BYTES).await.unwrap();
        let start = within("the upload start reply", read_wire_message_within::<_, FileUploadReply>(&mut recv, FILE_STREAM_HEAD_MAX_BYTES)).await.unwrap();
        let Some(FileUploadReply::Ok { offset }) = start else { panic!("올리기가 시작되지 않았다: {start:?}") };
        (send, recv, offset)
    }

    /// 머리부터 끝 응답까지 올리기 하나 — 시작 응답의 `offset` 뒤부터 보낸다. 그 `offset` 을 돌려준다.
    async fn upload_resumable(&self, dir: &Path, name: &str, bytes: &[u8], mtime_ms: i64) -> u64 {
        let (mut send, mut recv, offset) = self.begin_upload_resumable(dir, name, bytes.len() as u64, Some(mtime_ms), true).await;
        send.write_all(&bytes[offset as usize..]).await.unwrap();
        send.finish().unwrap();
        let end = within("the upload end reply", read_wire_message_within::<_, FileUploadReply>(&mut recv, FILE_STREAM_HEAD_MAX_BYTES)).await.unwrap();
        assert_eq!(end, Some(FileUploadReply::Ok { offset: 0 }), "{name}");
        offset
    }
}

fn set_file_mtime_ms(path: &Path, mtime_ms: i64) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_millis(mtime_ms as u64)).unwrap();
}

fn file_mtime_ms_of(path: &Path) -> i64 {
    std::fs::metadata(path).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// 링크인 조각 — 이 PC 가 링크를 못 만들면(Windows 의 개발자 모드 · 관리자 권한 없음) None.
fn try_symlink_file(target: &Path, link: &Path) -> Option<()> {
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    match made {
        Ok(()) => Some(()),
        Err(e) => {
            eprintln!("symlinks cannot be made here, the link-part case is skipped: {e}");
            None
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_control_session_lists_pages_makes_renames_stats_and_trashes_host_files() {
    let mut paired = PairedHost::start("files-rpc", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    let total = FILE_LIST_PAGE_MAX_ENTRIES + 7;
    for index in 0..total {
        std::fs::write(host_dir.join(format!("f{index:05}")), b"").unwrap();
    }
    std::fs::create_dir(host_dir.join("sub")).unwrap();
    let (mut viewer, agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;

    let info = file_rpc(&mut viewer, 1, FileRpcOp::Info).await;
    assert!(matches!(&info, FileRpcReply::Ok(FileRpcOk::Info { home, .. }) if !home.is_empty()), "{info:?}");
    assert!(matches!(file_rpc(&mut viewer, 2, FileRpcOp::Roots).await, FileRpcReply::Ok(FileRpcOk::Roots { roots }) if !roots.is_empty()));

    // 페이지를 넘겨 가며 전부 — 빠지거나 겹치는 이름 없이
    let mut seen = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let reply = file_rpc(&mut viewer, 10 + pages, FileRpcOp::List { path: path_text(&host_dir), cursor: cursor.take() }).await;
        let FileRpcReply::Ok(FileRpcOk::List { entries, next }) = reply else { panic!("목록이 실패했다: {reply:?}") };
        assert!(entries.len() <= FILE_LIST_PAGE_MAX_ENTRIES);
        if pages == 0 {
            assert_eq!(entries.len(), FILE_LIST_PAGE_MAX_ENTRIES);
        }
        seen.extend(entries.into_iter().map(|entry| (entry.name, entry.kind)));
        pages += 1;
        match next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(pages, 2);
    let mut expected: Vec<(String, FileWireEntryKind)> = (0..total).map(|index| (format!("f{index:05}"), FileWireEntryKind::File)).collect();
    expected.push(("sub".into(), FileWireEntryKind::Dir));
    assert_eq!(seen, expected);

    let made = host_dir.join("made");
    assert_eq!(file_rpc(&mut viewer, 20, FileRpcOp::Mkdir { path: path_text(&made) }).await, FileRpcReply::Ok(FileRpcOk::Done {}));
    assert!(made.is_dir());
    assert_eq!(rpc_error_code(file_rpc(&mut viewer, 21, FileRpcOp::Mkdir { path: path_text(&made) }).await), FileWireErrorCode::Exists);
    assert_eq!(file_rpc(&mut viewer, 22, FileRpcOp::Rename { path: path_text(&made), new_name: "renamed".into() }).await, FileRpcReply::Ok(FileRpcOk::Done {}));
    assert!(host_dir.join("renamed").is_dir() && !made.exists());
    assert!(matches!(file_rpc(&mut viewer, 23, FileRpcOp::Stat { path: path_text(&host_dir.join("renamed")) }).await, FileRpcReply::Ok(FileRpcOk::Stat { kind: FileWireEntryKind::Dir, .. })));
    assert_eq!(rpc_error_code(file_rpc(&mut viewer, 24, FileRpcOp::Stat { path: path_text(&host_dir.join("missing")) }).await), FileWireErrorCode::NotFound);
    assert_eq!(rpc_error_code(file_rpc(&mut viewer, 25, FileRpcOp::Rename { path: path_text(&host_dir.join("renamed")), new_name: "..".into() }).await), FileWireErrorCode::InvalidPath);

    // 휴지통 — 이 테스트의 호스트는 가짜 휴지통을 쓴다(실제 휴지통을 건드리지 않는다)
    let doomed = host_dir.join("f00003");
    assert_eq!(file_rpc(&mut viewer, 26, FileRpcOp::Trash { paths: vec![path_text(&doomed)] }).await, FileRpcReply::Ok(FileRpcOk::Done {}));
    assert_eq!(*paired.host.trashed.lock().unwrap_or_else(|e| e.into_inner()), vec![doomed.clone()]);

    // FT4 · 정규화하지 않는 `..` 거절(⑧)
    let parent_hop = format!("{}{}sub{}..{}f00001", path_text(&host_dir), std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR);
    assert_eq!(rpc_error_code(file_rpc(&mut viewer, 30, FileRpcOp::Stat { path: parent_hop.clone() }).await), FileWireErrorCode::InvalidPath);
    assert_eq!(rpc_error_code(file_rpc(&mut viewer, 31, FileRpcOp::List { path: "relative".into(), cursor: None }).await), FileWireErrorCode::InvalidPath);
    if cfg!(windows) {
        // 실제로 있는 파일을 `\\?\` 로 가리켜도 열지 않는다 — 앞의 검사를 건너뛰는 표기다. UNC 는 열려고 시도조차 하지 않는다
        let verbatim = format!(r"\\?\{}", path_text(&host_dir.join("f00001")));
        assert_eq!(rpc_error_code(file_rpc(&mut viewer, 32, FileRpcOp::Stat { path: verbatim }).await), FileWireErrorCode::UnsupportedPath);
        assert_eq!(rpc_error_code(file_rpc(&mut viewer, 33, FileRpcOp::Stat { path: r"\\.\C:".into() }).await), FileWireErrorCode::UnsupportedPath);
        assert_eq!(rpc_error_code(file_rpc(&mut viewer, 34, FileRpcOp::List { path: r"\\gpv-test-server.invalid\share".into(), cursor: None }).await), FileWireErrorCode::UnsupportedPath);
    }

    end_product_session(&mut paired, viewer, agent).await;
    // 바꾼 것만 적는다 — 목록 · stat · info · roots 는 적지 않는다
    let lines = file_audit_lines(&paired);
    let ops: Vec<(&str, bool)> = lines.iter().map(|(op, _, _, ok)| (op.as_str(), *ok)).collect();
    assert_eq!(ops, [("mkdir", true), ("mkdir", false), ("rename", true), ("rename", false), ("trash", true)]);
    assert_eq!(lines[0].1, path_text(&made));
    assert_eq!(lines[4].1, path_text(&doomed));
    assert!(paired.host.audit().await.iter().any(|event| matches!(event, RemoteAuditEvent::SessionStarted { files: true, .. })));
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_and_download_carry_the_same_bytes_and_leave_an_audit_line() {
    let mut paired = PairedHost::start("files-transfer", true).await;
    let host_dir = paired.dir.0.join("host-files");
    let local_dir = paired.dir.0.join("local-files");
    std::fs::create_dir(&host_dir).unwrap();
    std::fs::create_dir(&local_dir).unwrap();
    let (mut viewer, agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;

    // ② 보내기: 이 PC → 호스트. 수정 시각이 따라간다
    let sent = file_test_bytes(3 * 1024 * 1024 + 17, 1);
    let local_source = local_dir.join("up.bin");
    std::fs::write(&local_source, &sent).unwrap();
    let mtime = std::time::UNIX_EPOCH + Duration::from_millis(1_650_000_000_123);
    std::fs::File::options().write(true).open(&local_source).unwrap().set_modified(mtime).unwrap();
    viewer.send(GuiToViewerNetMessage::FileUpload { transfer_id: 1, local_path: path_text(&local_source), remote_dir: path_text(&host_dir), name: "up.bin".into(), overwrite: false, resume: false }).await;
    let (result, progress) = file_transfer_end(&mut viewer, 1).await;
    assert_eq!(result, FileTransferResult::Ok);
    assert!(progress >= 1, "진행 통지가 하나도 없었다");
    assert!(std::fs::read(host_dir.join("up.bin")).unwrap() == sent, "호스트에 도착한 바이트가 다르다");
    assert_eq!(std::fs::metadata(host_dir.join("up.bin")).unwrap().modified().unwrap(), mtime);
    assert!(part_files_in(&host_dir).is_empty());
    // 같은 이름은 덮어쓰기를 청하지 않으면 시작 응답에서 거절된다
    viewer.send(GuiToViewerNetMessage::FileUpload { transfer_id: 2, local_path: path_text(&local_source), remote_dir: path_text(&host_dir), name: "up.bin".into(), overwrite: false, resume: false }).await;
    assert!(matches!(file_transfer_end(&mut viewer, 2).await.0, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::Exists, .. })));
    // 호스트에 만들 수 없는 이름
    viewer.send(GuiToViewerNetMessage::FileUpload { transfer_id: 3, local_path: path_text(&local_source), remote_dir: path_text(&host_dir), name: "../escape.bin".into(), overwrite: false, resume: false }).await;
    assert!(matches!(file_transfer_end(&mut viewer, 3).await.0, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::InvalidPath, .. })));
    assert!(!paired.dir.0.join("escape.bin").exists());

    // ③ 받기: 호스트 → 이 PC
    let hosted = file_test_bytes(2 * 1024 * 1024 + 5, 2);
    std::fs::write(host_dir.join("down.bin"), &hosted).unwrap();
    let local_target = local_dir.join("down.bin");
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 4, remote_path: path_text(&host_dir.join("down.bin")), local_path: path_text(&local_target), overwrite: false, resume: None }).await;
    assert_eq!(file_transfer_end(&mut viewer, 4).await.0, FileTransferResult::Ok);
    assert!(std::fs::read(&local_target).unwrap() == hosted, "이 PC 에 도착한 바이트가 다르다");
    assert!(part_files_in(&local_dir).is_empty());
    // 이미 있는 이름 — 호스트에 묻기 전에 거절된다
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 5, remote_path: path_text(&host_dir.join("down.bin")), local_path: path_text(&local_target), overwrite: false, resume: None }).await;
    assert!(matches!(file_transfer_end(&mut viewer, 5).await.0, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::Exists, .. })));
    // 덮어쓰기를 청하면 바뀐다 · 폴더는 받지 않는다 · 없는 파일
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 6, remote_path: path_text(&host_dir.join("up.bin")), local_path: path_text(&local_target), overwrite: true, resume: None }).await;
    assert_eq!(file_transfer_end(&mut viewer, 6).await.0, FileTransferResult::Ok);
    assert!(std::fs::read(&local_target).unwrap() == sent);
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 7, remote_path: path_text(&host_dir.join("missing")), local_path: path_text(&local_dir.join("missing")), overwrite: false, resume: None }).await;
    assert!(matches!(file_transfer_end(&mut viewer, 7).await.0, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::NotFound, .. })));
    assert!(!local_dir.join("missing").exists() && part_files_in(&local_dir).is_empty());

    end_product_session(&mut paired, viewer, agent).await;
    let lines = file_audit_lines(&paired);
    let upload_target = path_text(&host_dir.join("up.bin"));
    assert!(lines.contains(&("upload".into(), upload_target.clone(), Some(sent.len() as u64), true)), "{lines:?}");
    assert!(lines.contains(&("upload".into(), upload_target, None, false)), "{lines:?}");
    assert!(lines.contains(&("download".into(), path_text(&host_dir.join("down.bin")), Some(hosted.len() as u64), true)), "{lines:?}");
    assert!(lines.iter().any(|(op, path, _, ok)| op == "download" && path == &path_text(&host_dir.join("missing")) && !ok), "{lines:?}");
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_only_session_gets_no_files_and_cannot_open_a_second_stream() {
    let mut paired = PairedHost::start("files-view", true).await;
    // 제품의 뷰어: Connected.files = false(session_comes_up 이 단언한다), 파일 요청은 뷰어 net 이 거절한다
    let (mut viewer, agent, session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::View).await;
    assert_eq!(session.permission, RemotePermission::View);
    assert_eq!(rpc_error_code(file_rpc(&mut viewer, 1, FileRpcOp::Roots).await), FileWireErrorCode::FilesNotAllowed);
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 1, remote_path: "/x".into(), local_path: path_text(&paired.dir.0.join("x")), overwrite: false, resume: None }).await;
    assert!(matches!(file_transfer_end(&mut viewer, 1).await.0, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::FilesNotAllowed, .. })));
    end_product_session(&mut paired, viewer, agent).await;

    // 규약 밖의 뷰어가 파일을 청해도: HelloAck 는 files = false 이고, 둘째 양방향 스트림은 열리지 않는다(QUIC 한도 1)
    let raw = RawSession::start(&mut paired, RemotePermission::View, RemoteApprovalDecision::View, true).await;
    assert!(!raw.files, "보기 전용 세션에 파일이 허용됐다");
    assert!(stays_blocked(raw.conn.open_bi()).await, "보기 전용 세션이 둘째 양방향 스트림을 열었다");
    raw.end().await;
    assert!(paired.host.audit().await.iter().any(|event| matches!(event, RemoteAuditEvent::SessionStarted { permission: RemotePermission::View, files: false, .. })));
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_control_session_gets_files_only_when_the_viewer_asks_for_them() {
    let mut paired = PairedHost::start("files-want", true).await;
    // 청한 제어 세션: 둘째 스트림이 열리고 RPC 가 답한다 — 아래 단언이 늘 참인 단언이 아니라는 대조군
    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    assert!(raw.files);
    let (mut send, mut recv) = within("a file stream to open", raw.conn.open_bi()).await.unwrap();
    write_wire_message_within(&mut send, &FileStreamOpen::Rpc, FILE_STREAM_HEAD_MAX_BYTES).await.unwrap();
    write_wire_message_within(&mut send, &gpv_remote_core::file_wire::FileRpcRequest { id: 9, op: FileRpcOp::Roots }, FILE_STREAM_HEAD_MAX_BYTES).await.unwrap();
    let answer = within("the RPC answer", read_wire_message_within::<_, gpv_remote_core::file_wire::FileRpcResponse>(&mut recv, 256 * 1024)).await.unwrap().unwrap();
    assert!(matches!(answer.reply, FileRpcReply::Ok(FileRpcOk::Roots { .. })) && answer.id == 9);
    // 같은 종류의 둘째 스트림(RPC)은 reset 된다
    let (mut second_send, mut second_recv) = within("a second RPC stream to open", raw.conn.open_bi()).await.unwrap();
    write_wire_message_within(&mut second_send, &FileStreamOpen::Rpc, FILE_STREAM_HEAD_MAX_BYTES).await.unwrap();
    assert!(within("the second RPC stream to be reset", read_wire_message_within::<_, gpv_remote_core::file_wire::FileRpcResponse>(&mut second_recv, 1024)).await.is_err());
    drop((send, recv));
    raw.end().await;

    // 파일을 청하지 않은 제어 세션(옛 뷰어): files = false, 둘째 스트림은 열리지 않는다
    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, false).await;
    assert!(!raw.files, "wantFiles 없이 붙은 제어 세션에 파일이 허용됐다");
    assert!(stays_blocked(raw.conn.open_bi()).await, "wantFiles 없이 붙은 제어 세션이 둘째 양방향 스트림을 열었다");
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_shorter_or_longer_than_announced_leave_no_part_file() {
    let mut paired = PairedHost::start("files-length", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    assert!(raw.files);
    for (name, sent_len) in [("short.bin", 50usize), ("long.bin", 150), ("exact.bin", 100)] {
        let (mut send, mut recv) = raw.begin_upload(&host_dir, name, 100).await;
        // 길게 보내는 쪽은 호스트가 size 뒤를 읽다 끊을 수 있다 — 쓰기 실패는 그 결과다
        let _written_or_stopped = send.write_all(&file_test_bytes(sent_len, 3)).await;
        let _finished_or_stopped = send.finish();
        let end = within("the upload end reply", read_wire_message_within::<_, FileUploadReply>(&mut recv, FILE_STREAM_HEAD_MAX_BYTES)).await;
        if sent_len == 100 {
            assert_eq!(end.unwrap(), Some(FileUploadReply::Ok { offset: 0 }));
            assert_eq!(std::fs::read(host_dir.join(name)).unwrap(), file_test_bytes(100, 3));
        } else {
            assert!(matches!(end, Ok(Some(FileUploadReply::Err(_)))), "{name}: {end:?}");
            assert!(!host_dir.join(name).exists(), "{name} 이 완성본으로 남았다");
        }
        assert!(part_files_in(&host_dir).is_empty(), "{name}: .gpv-part 가 남았다");
    }
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_the_session_mid_upload_removes_the_part_file() {
    let mut paired = PairedHost::start("files-session-end", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    let (mut send, _recv) = raw.begin_upload(&host_dir, "half.bin", 1024 * 1024).await;
    send.write_all(&file_test_bytes(4096, 4)).await.unwrap();
    within("the part file to appear", async {
        while part_files_in(&host_dir).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    // 업로드 스트림은 열어 둔 채 세션을 끝낸다
    raw.end().await;
    until_no_part_file_in(&host_dir, "the host to remove the part file of the ended session").await;
    assert!(!host_dir.join("half.bin").exists());
    drop(send);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

// ── 이어받기(DOCS/remote-file-transfer-design.md §12 ②) ────────────────────────────────────────────────────────────────────────

/// 연결이 끊긴 올리기는 표식(머리의 mtimeMs)을 찍은 조각을 남기고, 다음 세션의 같은 머리는 그 뒤부터 받는다. 표식이 다르거나 · 원본보다
/// 길거나 · 링크인 조각은 잇지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn an_upload_cut_by_a_lost_link_leaves_a_marked_part_that_the_next_session_resumes() {
    let mut paired = PairedHost::start("files-resume-up", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    let source = file_test_bytes(1024 * 1024 + 333, 7);
    let mark = 1_650_000_000_000i64;
    let part = host_dir.join("big.bin.gpv-part");

    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    let (mut send, recv, offset) = raw.begin_upload_resumable(&host_dir, "big.bin", source.len() as u64, Some(mark), true).await;
    assert_eq!(offset, 0);
    let sent = 300_000usize;
    send.write_all(&source[..sent]).await.unwrap();
    // 호스트가 다 써 둔 뒤에 끊는다 — 그래야 표식 뒤에 끝나는 쓰기가 없다(있으면 다음에 처음부터 받는 쪽으로 어긋날 뿐이다)
    within("the host to write what was sent", async {
        while std::fs::metadata(&part).map(|meta| meta.len()).unwrap_or(0) < sent as u64 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    raw.lose_link().await;
    within("the host to mark the part with the source's mtime", async {
        while file_mtime_ms_of(&part) != mark {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    drop((send, recv));
    assert_eq!(std::fs::read(&part).unwrap(), &source[..sent], "남은 조각은 보낸 앞부분이다");
    assert!(!host_dir.join("big.bin").exists());

    // 새 세션의 같은 머리 → 조각 뒤부터
    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    assert_eq!(raw.upload_resumable(&host_dir, "big.bin", &source, mark).await, sent as u64);
    assert!(std::fs::read(host_dir.join("big.bin")).unwrap() == source, "이어 받은 완성본이 원본과 다르다");
    assert_eq!(file_mtime_ms_of(&host_dir.join("big.bin")), mark);
    assert!(part_files_in(&host_dir).is_empty());

    // 잇지 않는 조각: 표식이 다르다 · 원본보다 길다 · 링크다 — 0 부터 받아 원본 그대로가 된다
    let small = file_test_bytes(50_000, 8);
    std::fs::write(host_dir.join("other-mark.bin.gpv-part"), file_test_bytes(1000, 9)).unwrap();
    set_file_mtime_ms(&host_dir.join("other-mark.bin.gpv-part"), mark + 60_000);
    std::fs::write(host_dir.join("too-long.bin.gpv-part"), file_test_bytes(small.len() + 10, 9)).unwrap();
    set_file_mtime_ms(&host_dir.join("too-long.bin.gpv-part"), mark);
    let link_target = paired.dir.0.join("link-target.bin");
    std::fs::write(&link_target, file_test_bytes(1000, 9)).unwrap();
    set_file_mtime_ms(&link_target, mark);
    let has_link = try_symlink_file(&link_target, &host_dir.join("link.bin.gpv-part")).is_some();
    let mut names = vec!["other-mark.bin", "too-long.bin"];
    if has_link {
        names.push("link.bin");
    }
    for name in names {
        assert_eq!(raw.upload_resumable(&host_dir, name, &small, mark).await, 0, "{name}");
        assert!(std::fs::read(host_dir.join(name)).unwrap() == small, "{name}");
    }
    if has_link {
        assert_eq!(std::fs::read(&link_target).unwrap(), file_test_bytes(1000, 9), "링크를 따라가 그 대상에 썼다");
    }
    assert!(part_files_in(&host_dir).is_empty());
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 받기 머리의 `offset` — 그 뒤부터만 오고 응답 머리에 실린다. 원본보다 뒤면 거절. 감사 줄의 bytes 는 파일 크기다.
#[tokio::test(flavor = "multi_thread")]
async fn a_download_asked_from_an_offset_sends_only_the_rest() {
    let mut paired = PairedHost::start("files-resume-down-raw", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    let hosted = file_test_bytes(200_000, 10);
    let path = host_dir.join("down.bin");
    std::fs::write(&path, &hosted).unwrap();
    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    let download_from = |offset: u64| {
        let conn = raw.conn.clone();
        let path = path_text(&path);
        async move {
            let (mut send, mut recv) = within("a download stream to open", conn.open_bi()).await.unwrap();
            write_wire_message_within(&mut send, &FileStreamOpen::Download { path, offset }, FILE_STREAM_HEAD_MAX_BYTES).await.unwrap();
            send.finish().unwrap();
            let head = within("the download head", read_wire_message_within::<_, FileDownloadHead>(&mut recv, FILE_STREAM_HEAD_MAX_BYTES)).await.unwrap().unwrap();
            let rest = within("the download body", recv.read_to_end(1024 * 1024)).await.unwrap();
            (head, rest)
        }
    };
    let (head, rest) = download_from(150_000).await;
    assert!(matches!(head, FileDownloadHead::Ok { size: 200_000, offset: 150_000, .. }), "{head:?}");
    assert!(rest == hosted[150_000..], "offset 뒤부터만 와야 한다");
    let (head, rest) = download_from(200_000).await;
    assert!(matches!(head, FileDownloadHead::Ok { offset: 200_000, .. }) && rest.is_empty(), "{head:?}");
    let (head, rest) = download_from(200_001).await;
    assert!(matches!(head, FileDownloadHead::Err(FileWireError { code: FileWireErrorCode::InvalidPath, .. })), "{head:?}");
    assert!(rest.is_empty());
    raw.end().await;
    let lines = file_audit_lines(&paired);
    assert_eq!(lines.iter().filter(|(op, _, bytes, ok)| op == "download" && *ok && *bytes == Some(200_000)).count(), 2, "{lines:?}");
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 제품 뷰어 net 경유의 이어받기: 받기는 이 PC 의 표식 찍힌 조각 뒤부터, 보내기는 호스트의 조각 뒤부터 — 조각의 내용을 원본과 다르게
/// 두어 결과가 "조각 + 원본의 뒤"인지로 정말 중간부터 갔는지 잰다. 표식이 다르면 통째로 원본, 걷은 뒤 원본이 바뀌었으면 실패 + 조각 삭제.
#[tokio::test(flavor = "multi_thread")]
async fn the_viewer_net_resumes_downloads_and_uploads_after_the_marked_part() {
    let mut paired = PairedHost::start("files-resume-viewer", true).await;
    let host_dir = paired.dir.0.join("host-files");
    let local_dir = paired.dir.0.join("local-files");
    std::fs::create_dir(&host_dir).unwrap();
    std::fs::create_dir(&local_dir).unwrap();
    let mark = 1_660_000_000_000i64;
    let hosted = file_test_bytes(700_000, 11);
    std::fs::write(host_dir.join("down.bin"), &hosted).unwrap();
    set_file_mtime_ms(&host_dir.join("down.bin"), mark);
    let (mut viewer, agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    let resume = Some(FileDownloadResume { size: hosted.len() as u64, mtime_ms: mark });

    // 받기: 앞부분이 원본과 다른 조각 + 표식 → 결과 = 조각 + 원본[조각 길이..]
    let local = local_dir.join("down.bin");
    let local_part = local_dir.join("down.bin.gpv-part");
    let planted = file_test_bytes(250_000, 12);
    std::fs::write(&local_part, &planted).unwrap();
    set_file_mtime_ms(&local_part, mark);
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 1, remote_path: path_text(&host_dir.join("down.bin")), local_path: path_text(&local), overwrite: false, resume }).await;
    assert_eq!(file_transfer_end(&mut viewer, 1).await.0, FileTransferResult::Ok);
    let mut expected = planted.clone();
    expected.extend_from_slice(&hosted[planted.len()..]);
    assert!(std::fs::read(&local).unwrap() == expected, "받기가 조각 뒤부터 이어지지 않았다");
    assert!(part_files_in(&local_dir).is_empty());

    // 표식이 다른 조각은 버리고 통째로
    std::fs::remove_file(&local).unwrap();
    std::fs::write(&local_part, &planted).unwrap();
    set_file_mtime_ms(&local_part, mark + 60_000);
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 2, remote_path: path_text(&host_dir.join("down.bin")), local_path: path_text(&local), overwrite: false, resume }).await;
    assert_eq!(file_transfer_end(&mut viewer, 2).await.0, FileTransferResult::Ok);
    assert!(std::fs::read(&local).unwrap() == hosted);

    // 걷은 뒤 원본이 바뀌었다(크기가 기대값과 다르다) — 실패하고 조각을 지운다
    std::fs::write(&local_part, &planted).unwrap();
    set_file_mtime_ms(&local_part, mark);
    let changed = Some(FileDownloadResume { size: hosted.len() as u64 + 1, mtime_ms: mark });
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 3, remote_path: path_text(&host_dir.join("down.bin")), local_path: path_text(&local_dir.join("down.bin")), overwrite: true, resume: changed }).await;
    assert!(matches!(file_transfer_end(&mut viewer, 3).await.0, FileTransferResult::Err(_)));
    assert!(part_files_in(&local_dir).is_empty());

    // 보내기: 호스트에 앞부분이 다른 조각 + 표식(이 PC 원본의 수정 시각) → 결과 = 조각 + 원본[조각 길이..]
    let source = file_test_bytes(600_000, 13);
    let local_source = local_dir.join("up.bin");
    std::fs::write(&local_source, &source).unwrap();
    set_file_mtime_ms(&local_source, mark);
    let host_part = host_dir.join("up.bin.gpv-part");
    let planted = file_test_bytes(200_000, 14);
    std::fs::write(&host_part, &planted).unwrap();
    set_file_mtime_ms(&host_part, mark);
    viewer.send(GuiToViewerNetMessage::FileUpload { transfer_id: 4, local_path: path_text(&local_source), remote_dir: path_text(&host_dir), name: "up.bin".into(), overwrite: false, resume: true }).await;
    assert_eq!(file_transfer_end(&mut viewer, 4).await.0, FileTransferResult::Ok);
    let mut expected = planted.clone();
    expected.extend_from_slice(&source[planted.len()..]);
    assert!(std::fs::read(host_dir.join("up.bin")).unwrap() == expected, "보내기가 조각 뒤부터 이어지지 않았다");
    assert!(part_files_in(&host_dir).is_empty());

    end_product_session(&mut paired, viewer, agent).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

// ── 세션 도중 보기 전용으로 낮추기(session-7) ─────────────────────────────────────────────────────────────────────────────

/// 규약대로 굴지 않는 뷰어(제품 뷰어 net 을 거치지 않는다)가 낮춘 뒤에 무엇을 보내도 입력 · 클립보드 · 파일이 호스트에 닿지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn lowering_a_session_to_view_only_cuts_input_clipboard_and_files_at_once() {
    let mut paired = PairedHost::start("downgrade", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    let mut raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    assert!(raw.files);
    let session = paired.host.status().await.session.expect("the session is live");
    let key_down = || vec![RemoteInputEvent::Key { code: "KeyA".into(), down: true, repeat: false }];

    // 낮추기 전(대조군): 입력이 도우미에 닿고, 올리던 파일의 `.gpv-part` 가 있다
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::Input { events: Redacted::new(key_down()) }).await.unwrap();
    assert!(raw.agent.next().await == Some(NetToAgentMessage::Inject { events: Redacted::new(key_down()) }));
    let (mut upload, _upload_reply) = raw.begin_upload(&host_dir, "half.bin", 1024 * 1024).await;
    upload.write_all(&file_test_bytes(4096, 5)).await.unwrap();
    within("the part file to appear", async {
        while part_files_in(&host_dir).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    assert_eq!(paired.host.request(HostControlRequest::SessionDowngrade { session_id: session.session_id.clone() }).await, Ok(HostControlReply::Done));
    // 눌려 있던 키는 무엇보다 먼저 뗀다
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::ReleaseAll));
    // 세션이 설 때 · 경로가 바뀔 때의 SessionChanged(Control)가 대기열에 남아 있다 — 낮춘 것만 고른다(안 오면 읽기 시간 초과로 빨개진다)
    let lowered = paired.host.event("the lowered session", |event| match event {
        HostNetToGuiMessage::SessionChanged { session: Some(session) } if session.permission == RemotePermission::View => Some(session.clone()),
        _ => None,
    })
    .await;
    assert_eq!((lowered.session_id.as_str(), lowered.permission), (session.session_id.as_str(), RemotePermission::View));
    assert_eq!(raw.next_host_message("the permission change").await, HostToViewerMessage::PermissionChanged { permission: RemotePermission::View });
    until_no_part_file_in(&host_dir, "the host to remove the part file of the lowered session").await;
    assert!(!host_dir.join("half.bin").exists());
    drop(upload);

    // 이제 뷰어가 무엇을 보내도 도우미에 닿지 않는다 — 같은 스트림으로 뒤따른 Pause 가 먼저 닿는다
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::Input { events: Redacted::new(key_down()) }).await.unwrap();
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::ClipboardText { text: Redacted::new("smuggled".into()) }).await.unwrap();
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::ReleaseAll).await.unwrap();
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::Pause).await.unwrap();
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::CaptureStop));
    // 도우미의 클립보드도 뷰어로 가지 않는다 — 뒤따른 알림이 먼저 닿는다
    raw.agent.send(AgentToNetMessage::ClipboardText { text: Redacted::new("host secret".into()) }).await;
    raw.agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None })).await;
    assert_eq!(raw.next_host_message("the notice after the host clipboard").await, HostToViewerMessage::HostNotice(RemoteHostNotice { kind: RemoteHostNoticeKind::Locked, detail: None }));

    // 새 파일 스트림: 이미 받은 몫으로 열리더라도 머리도 읽히지 않고 거둬진다(답이 오면 실패)
    if let Ok(opened) = tokio::time::timeout(Duration::from_millis(500), raw.conn.open_bi()).await {
        let (mut send, mut recv) = opened.unwrap();
        // 호스트가 이미 거뒀으면 쓰기도 실패한다
        let _written_or_stopped = write_wire_message_within(&mut send, &FileStreamOpen::Rpc, FILE_STREAM_HEAD_MAX_BYTES).await;
        let _written_or_stopped = write_wire_message_within(&mut send, &gpv_remote_core::file_wire::FileRpcRequest { id: 9, op: FileRpcOp::Roots }, FILE_STREAM_HEAD_MAX_BYTES).await;
        let answer = within("the late file stream to be reset", read_wire_message_within::<_, gpv_remote_core::file_wire::FileRpcResponse>(&mut recv, 256 * 1024)).await;
        assert!(!matches!(answer, Ok(Some(_))), "보기 전용으로 낮춘 세션이 파일 요청에 답했다: {answer:?}");
    }

    // 다시 낮추기 · 다른 세션 id 는 아무것도 하지 않는다. 올리는 요청은 없다
    assert_eq!(paired.host.request(HostControlRequest::SessionDowngrade { session_id: session.session_id.clone() }).await, Ok(HostControlReply::Done));
    assert_eq!(paired.host.request(HostControlRequest::SessionDowngrade { session_id: "s-stale".into() }).await, Ok(HostControlReply::Done));
    raw.end().await;
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;

    let audit = paired.host.audit().await;
    let downgraded = RemoteAuditEvent::SessionDowngraded { name: "desk".into(), viewer_id: paired.viewer_id.clone() };
    assert_eq!(audit.iter().filter(|event| **event == downgraded).count(), 1, "{audit:?}");
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { permission: RemotePermission::View, .. }), "{:?}", audit[0]);
    // 제어로 시작한 세션이다 — 낮췄어도 권한을 올리는 변경의 10분 잠금은 남는다
    let other_viewer = viewer_id_of_key_file(&paired.dir.0.join("other-viewer.key"));
    assert_eq!(paired.host.request(peer_add(&other_viewer, "laptop", true)).await.unwrap_err().code, HostControlFailureCode::Busy);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// [잠그기](원격 도입 설계서 §8-K): 제품의 뷰어 net → 호스트 net → 도우미. 3초 안에 거듭 누른 것은 호스트 net 이 버린다. "끝나면 잠그기"는
/// 켜고 끌 때마다 도우미로 간다 — 끄면 그 세션은 끝날 때 잠기지 않는다(도우미가 정한다 — 끝 신호에는 잠금이 실리지 않는다).
#[tokio::test(flavor = "multi_thread")]
async fn the_viewer_locks_the_host_now_at_most_every_three_seconds_and_turns_lock_on_end_on_and_off() {
    let mut paired = PairedHost::start("lock-now", true).await;
    let mut viewer = ViewerGui::connect(&paired.viewer_key_file, &paired.host_address, RemotePermission::Control).await;
    assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let request = paired.approval_request().await;
    paired.host.request(HostControlRequest::SessionDecide { request_id: request.request_id, decision: RemoteApprovalDecision::Control, remember: false }).await.unwrap();
    // 잠글 수 있는 도우미의 제어 세션 — 뷰어가 canLock 을 받는다
    let (mut viewer, mut agent, _session) = paired.session_comes_up_locking(viewer, false, true).await;

    viewer.send(GuiToViewerNetMessage::LockHost).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::LockDesktop));
    // 곧바로 한 번 더 — 버린다. 뒤따른 토글이 먼저 닿는다
    viewer.send(GuiToViewerNetMessage::LockHost).await;
    viewer.send(GuiToViewerNetMessage::LockOnEnd { on: true }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::LockOnEnd { on: true }));
    viewer.send(GuiToViewerNetMessage::LockOnEnd { on: false }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::LockOnEnd { on: false }));

    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let audit = paired.host.audit().await;
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::ViewerLeft, locked: false, .. }), "{:?}", audit[0]);
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 망이 끊겨 끝난 세션도 잠근다(§8-K) — 자리를 비운 PC 가 바로 그 경우다. 끝 신호 앞에 "끝나면 잠그기"가 도우미에 가 있고, 도우미가 잠갔다고
/// 답한 것이 감사 기록에 남는다. 승인 창에 뜨지 않는 보기 전용 뷰어는 잠그지 못한다(아래 둘째 세션).
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_on_end_session_that_loses_its_viewer_is_locked_and_a_view_only_viewer_cannot_lock() {
    let mut paired = PairedHost::start("lock-on-end", true).await;
    let mut raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, false).await;
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::LockOnEnd { on: true }).await.unwrap();
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::LockOnEnd { on: true }));
    // Bye 없이 사라진다
    raw.endpoint.close().await;
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ConnectionLost }));
    raw.agent.send(AgentToNetMessage::SessionEnded { locked: true, reason: RemoteSessionEndReason::ConnectionLost }).await;
    assert_eq!(raw.agent.next().await, None);
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;
    let audit = paired.host.audit().await;
    assert!(matches!(&audit[0], RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::ConnectionLost, locked: true, .. }), "{:?}", audit[0]);

    // 보기 전용 세션: 규약을 어기고 보내도 도우미에 닿지 않는다 — 같은 스트림으로 뒤따른 Pause 가 먼저 닿는다
    let mut raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::View, false).await;
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::LockHost).await.unwrap();
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::LockOnEnd { on: true }).await.unwrap();
    write_control_message(&mut raw.control_tx, &ViewerToHostMessage::Pause).await.unwrap();
    assert_eq!(raw.agent.next().await, Some(NetToAgentMessage::CaptureStop));
    raw.end().await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 제품의 뷰어 net: 낮춘 것을 GUI 에 알리고, 그 뒤로는 파일 요청을 스스로 거절하고 클립보드를 보내지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn the_viewer_net_follows_a_downgrade_and_stops_offering_files_and_clipboard() {
    let mut paired = PairedHost::start("downgrade-viewer", true).await;
    let (mut viewer, mut agent, session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    assert_eq!(paired.host.request(HostControlRequest::SessionDowngrade { session_id: session.session_id }).await, Ok(HostControlReply::Done));
    assert_eq!(agent.next().await, Some(NetToAgentMessage::ReleaseAll));
    loop {
        match next_viewer_message(&mut viewer).await {
            ViewerNetToGuiMessage::LinkHealth { .. } => {}
            message => {
                assert_eq!(message, ViewerNetToGuiMessage::PermissionChanged { permission: RemotePermission::View });
                break;
            }
        }
    }
    assert_eq!(rpc_error_code(file_rpc(&mut viewer, 1, FileRpcOp::Roots).await), FileWireErrorCode::FilesNotAllowed);
    viewer.send(GuiToViewerNetMessage::ClipboardText { text: Redacted::new("local secret".into()) }).await;
    viewer.send(GuiToViewerNetMessage::Pause).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStop));
    end_product_session(&mut paired, viewer, agent).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_transfer_from_the_viewer_leaves_no_part_file_on_either_side() {
    let mut paired = PairedHost::start("files-cancel", true).await;
    let host_dir = paired.dir.0.join("host-files");
    let local_dir = paired.dir.0.join("local-files");
    std::fs::create_dir(&host_dir).unwrap();
    std::fs::create_dir(&local_dir).unwrap();
    // 첫 진행 통지 뒤에 취소해도 아직 한참 남는 크기
    let big = file_test_bytes(64 * 1024 * 1024, 5);
    std::fs::write(host_dir.join("big-down.bin"), &big).unwrap();
    std::fs::write(local_dir.join("big-up.bin"), &big).unwrap();
    drop(big);
    let (mut viewer, agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;

    // 이어받기를 건 전송이어도(제품 GUI 는 늘 건다 — §12) 사용자의 취소는 조각을 남기지 않는다: 받기는 취소 깃발, 보내기는 호스트가 본 reset
    let local_target = local_dir.join("big-down.bin.received");
    let resume = Some(FileDownloadResume { size: 64 * 1024 * 1024, mtime_ms: file_mtime_ms_of(&host_dir.join("big-down.bin")) });
    viewer.send(GuiToViewerNetMessage::FileDownload { transfer_id: 1, remote_path: path_text(&host_dir.join("big-down.bin")), local_path: path_text(&local_target), overwrite: false, resume }).await;
    file_transfer_first_progress(&mut viewer, 1).await;
    viewer.send(GuiToViewerNetMessage::FileTransferCancel { transfer_id: 1 }).await;
    assert_eq!(file_transfer_end(&mut viewer, 1).await.0, FileTransferResult::Cancelled);
    // 뷰어 쪽은 끝을 알리기 전에 지운다
    assert!(part_files_in(&local_dir).is_empty() && !local_target.exists());

    viewer.send(GuiToViewerNetMessage::FileUpload { transfer_id: 2, local_path: path_text(&local_dir.join("big-up.bin")), remote_dir: path_text(&host_dir), name: "big-up.bin".into(), overwrite: false, resume: true }).await;
    file_transfer_first_progress(&mut viewer, 2).await;
    viewer.send(GuiToViewerNetMessage::FileTransferCancel { transfer_id: 2 }).await;
    assert_eq!(file_transfer_end(&mut viewer, 2).await.0, FileTransferResult::Cancelled);
    until_no_part_file_in(&host_dir, "the host to remove the part file of the cancelled upload").await;
    assert!(!host_dir.join("big-up.bin").exists());

    // 취소 뒤에도 세션의 파일 기능은 그대로다
    assert!(matches!(file_rpc(&mut viewer, 3, FileRpcOp::Stat { path: path_text(&host_dir.join("big-down.bin")) }).await, FileRpcReply::Ok(FileRpcOk::Stat { kind: FileWireEntryKind::File, .. })));
    end_product_session(&mut paired, viewer, agent).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// zip 의 시작(묶을 바이트 합) · 끝 · 그 사이 진행 통지 수. 진행은 알린 합을 넘지 않아야 한다.
async fn file_zip_end(viewer: &mut ViewerGui, transfer_id: u32) -> (Option<u64>, FileTransferResult, usize) {
    let mut total = None;
    let mut progress = 0;
    loop {
        match next_viewer_message(viewer).await {
            ViewerNetToGuiMessage::FileZipStarted { transfer_id: id, total_bytes } if id == transfer_id => {
                assert!(total.is_none(), "zip {transfer_id} 의 시작이 두 번 왔다");
                total = Some(total_bytes);
            }
            ViewerNetToGuiMessage::FileTransferProgress { transfer_id: id, bytes_done } if id == transfer_id => {
                assert!(total.is_some_and(|total| bytes_done <= total), "zip {transfer_id}: 시작 전이거나 합을 넘는 진행 {bytes_done} (합 {total:?})");
                progress += 1;
            }
            ViewerNetToGuiMessage::FileTransferEnded { transfer_id: id, result } if id == transfer_id => return (total, result, progress),
            other => panic!("zip {transfer_id} 의 끝을 기다리는데 {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_is_made_on_the_host_and_reported_from_start_to_done_with_an_audit_line() {
    let mut paired = PairedHost::start("files-zip", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir_all(host_dir.join("sub").join("empty")).unwrap();
    let text = b"hello zip ".repeat(1000);
    let binary = file_test_bytes(3 * 1024 * 1024 + 9, 6);
    std::fs::write(host_dir.join("a.txt"), &text).unwrap();
    std::fs::write(host_dir.join("sub").join("b.bin"), &binary).unwrap();
    std::fs::write(host_dir.join("not-selected.txt"), b"x").unwrap();
    let (mut viewer, agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;

    let zip_path = host_dir.join("묶음.zip");
    let zip_of = |transfer_id, names: &[&str], zip_name: &str| GuiToViewerNetMessage::FileZip {
        transfer_id,
        remote_dir: path_text(&host_dir),
        names: names.iter().map(|name| name.to_string()).collect(),
        zip_name: zip_name.into(),
    };
    viewer.send(zip_of(1, &["a.txt", "sub"], "묶음.zip")).await;
    let (total, result, _progress) = file_zip_end(&mut viewer, 1).await;
    assert_eq!(result, FileTransferResult::Ok);
    assert_eq!(total, Some((text.len() + binary.len()) as u64));
    assert!(part_files_in(&host_dir).is_empty());
    let zip_size = std::fs::metadata(&zip_path).unwrap().len();
    {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = archive.file_names().map(String::from).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "sub/", "sub/b.bin", "sub/empty/"]);
        let mut unpacked = Vec::new();
        std::io::Read::read_to_end(&mut archive.by_name("sub/b.bin").unwrap(), &mut unpacked).unwrap();
        assert!(unpacked == binary, "zip 에서 꺼낸 바이트가 다르다");
    }

    // 같은 이름은 덮지 않는다 — 시작도 하지 않고 거절되고 있던 zip 은 그대로다
    let before = std::fs::read(&zip_path).unwrap();
    viewer.send(zip_of(2, &["a.txt"], "묶음.zip")).await;
    let (total, result, _) = file_zip_end(&mut viewer, 2).await;
    assert!(total.is_none() && matches!(result, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::Exists, .. })), "{total:?} {result:?}");
    assert!(std::fs::read(&zip_path).unwrap() == before);
    // 호스트에 만들 수 없는 이름 · 폴더 밖을 가리키는 원본
    viewer.send(zip_of(3, &["a.txt"], "../escape.zip")).await;
    assert!(matches!(file_zip_end(&mut viewer, 3).await.1, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::InvalidPath, .. })));
    viewer.send(zip_of(4, &["../a.txt"], "x.zip")).await;
    assert!(matches!(file_zip_end(&mut viewer, 4).await.1, FileTransferResult::Err(FileWireError { code: FileWireErrorCode::InvalidPath, .. })));
    assert!(!paired.dir.0.join("escape.zip").exists() && !host_dir.join("x.zip").exists() && part_files_in(&host_dir).is_empty());

    end_product_session(&mut paired, viewer, agent).await;
    let lines = file_audit_lines(&paired);
    assert!(lines.contains(&("zip".into(), path_text(&zip_path), Some(zip_size), true)), "{lines:?}");
    assert!(lines.contains(&("zip".into(), path_text(&zip_path), None, false)), "{lines:?}");
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_zip_from_the_viewer_leaves_neither_the_zip_nor_a_part_file() {
    let mut paired = PairedHost::start("files-zip-cancel", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    // 압축되지 않는 내용을 deflate 한다 — 첫 진행 통지 뒤에 취소해도 한참 남는다
    std::fs::write(host_dir.join("big.bin"), file_test_bytes(64 * 1024 * 1024, 7)).unwrap();
    let (mut viewer, agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;

    viewer.send(GuiToViewerNetMessage::FileZip { transfer_id: 1, remote_dir: path_text(&host_dir), names: vec!["big.bin".into()], zip_name: "big.zip".into() }).await;
    // 시작 → 첫 진행: 호스트가 `.gpv-part` 에 쓰고 있다
    loop {
        match next_viewer_message(&mut viewer).await {
            ViewerNetToGuiMessage::FileZipStarted { transfer_id: 1, .. } => {}
            ViewerNetToGuiMessage::FileTransferProgress { transfer_id: 1, .. } => break,
            other => panic!("zip 의 진행을 기다리는데 {other:?}"),
        }
    }
    assert!(!part_files_in(&host_dir).is_empty(), "진행이 왔는데 .gpv-part 가 없다");
    viewer.send(GuiToViewerNetMessage::FileTransferCancel { transfer_id: 1 }).await;
    assert_eq!(file_transfer_end(&mut viewer, 1).await.0, FileTransferResult::Cancelled);
    until_no_part_file_in(&host_dir, "the host to remove the part file of the cancelled zip").await;
    assert!(!host_dir.join("big.zip").exists(), "취소한 zip 이 완성본으로 남았다");

    // 취소 뒤에도 세션의 파일 기능은 그대로다
    assert!(matches!(file_rpc(&mut viewer, 2, FileRpcOp::Stat { path: path_text(&host_dir.join("big.bin")) }).await, FileRpcReply::Ok(FileRpcOk::Stat { kind: FileWireEntryKind::File, .. })));
    end_product_session(&mut paired, viewer, agent).await;
    assert!(file_audit_lines(&paired).contains(&("zip".into(), path_text(&host_dir.join("big.zip")), None, false)));
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_the_session_mid_zip_removes_the_part_file() {
    let mut paired = PairedHost::start("files-zip-session-end", true).await;
    let host_dir = paired.dir.0.join("host-files");
    std::fs::create_dir(&host_dir).unwrap();
    std::fs::write(host_dir.join("big.bin"), file_test_bytes(64 * 1024 * 1024, 8)).unwrap();
    let raw = RawSession::start(&mut paired, RemotePermission::Control, RemoteApprovalDecision::Control, true).await;
    let (mut send, recv) = within("a zip stream to open", raw.conn.open_bi()).await.unwrap();
    let head = FileStreamOpen::Zip { dir: path_text(&host_dir), names: vec!["big.bin".into()], zip_name: "big.zip".into() };
    write_wire_message_within(&mut send, &head, FILE_STREAM_HEAD_MAX_BYTES).await.unwrap();
    send.finish().unwrap();
    within("the part file to appear", async {
        while part_files_in(&host_dir).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    // zip 스트림은 쥔 채(받는 쪽을 놓지 않고) 세션을 끝낸다 — 호스트의 묶는 스레드가 세션 끝을 보고 멈춰야 한다
    raw.end().await;
    until_no_part_file_in(&host_dir, "the host to remove the part file of the ended session's zip").await;
    assert!(!host_dir.join("big.zip").exists());
    drop((send, recv));
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 사용자 net 의 인계(remote-logon-screen §4.4 · 검토 19): GUI 가 "인계로 끝내라"를 보내면 진행 중 세션이 `Bye { hostHandover }` 로 끝나고
/// net 은 GUI 가 링크를 닫지 않아도 스스로 끝난다 — 뷰어는 이 사유로만 같은 주소에 다시 붙는다.
#[tokio::test(flavor = "multi_thread")]
async fn exit_for_logon_handover_says_host_handover_and_the_net_exits_on_its_own() {
    let mut paired = PairedHost::start("handover", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    assert_eq!(paired.host.request(HostControlRequest::ExitForLogonHandover).await, Ok(HostControlReply::Done));
    agent.finish_session(RemoteSessionEndReason::HostHandover).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostHandover });
    // GUI 쪽 링크(to_net)는 그대로 쥐고 있다
    assert!(paired.host.to_net.is_some());
    assert_eq!(within("the host net to exit by itself", paired.host.net).await.unwrap(), REMOTE_NET_EXIT_OK);
}

/// 로그오프 때 앱의 종료 정리는 인계 요청을 쓰고 답을 기다리지 않은 채 곧바로 stdin 을 닫는다(`host_net_shutdown`) — 뒤따른 EOF 가
/// 앞선 요청을 덮어 `hostShutdown` 이 되면 뷰어는 다시 걸지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_handover_request_followed_at_once_by_stdin_eof_still_says_host_handover() {
    let mut paired = PairedHost::start("handover-then-eof", true).await;
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    let frame = local_json_frame(&GuiToHostNetMessage { id: 1_000, request: HostControlRequest::ExitForLogonHandover }).unwrap();
    write_frame_bytes(paired.host.to_net.as_mut().unwrap(), &frame).await.unwrap();
    drop(paired.host.to_net.take());
    agent.finish_session(RemoteSessionEndReason::HostHandover).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostHandover });
    assert_eq!(within("the host net to exit", paired.host.net).await.unwrap(), REMOTE_NET_EXIT_OK);
}

/// GUI 의 "다음 세션 끝나면 잠금"(remote-logon-screen §4.5 (1) 8): 세션이 없을 때 보내면 다음 세션 하나에만, 세션 중이면 그 세션에 걸린다.
#[tokio::test(flavor = "multi_thread")]
async fn lock_next_session_on_end_arms_exactly_one_session() {
    let mut paired = PairedHost::start("lock-next-session", true).await;
    assert_eq!(paired.host.request(HostControlRequest::LockNextSessionOnEnd).await, Ok(HostControlReply::Done));
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::LockOnEnd { on: true }));
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    paired.host.event("the session to end", |event| matches!(event, HostNetToGuiMessage::SessionChanged { session: None }).then_some(())).await;

    // 둘째 세션에는 걸려 있지 않다 — 걸려 있었다면 입력보다 먼저 도우미에 갔다
    let (mut viewer, mut agent, _session) = paired.session(RemotePermission::Control, RemoteApprovalDecision::Control).await;
    viewer.send(GuiToViewerNetMessage::Input { events: Redacted::new(vec![RemoteInputEvent::Move { x: 1, y: 1 }]) }).await;
    assert!(agent.next().await == Some(NetToAgentMessage::Inject { events: Redacted::new(vec![RemoteInputEvent::Move { x: 1, y: 1 }]) }));
    // 세션 중에 보내면 그 세션에 곧바로
    assert_eq!(paired.host.request(HostControlRequest::LockNextSessionOnEnd).await, Ok(HostControlReply::Done));
    assert_eq!(agent.next().await, Some(NetToAgentMessage::LockOnEnd { on: true }));
    viewer.send(GuiToViewerNetMessage::Stop).await;
    agent.finish_session(RemoteSessionEndReason::ViewerLeft).await;
    assert_eq!(paired.host.quit().await, REMOTE_NET_EXIT_OK);
}

/// 로그온 화면 서비스 자리(remote-logon-screen §4.1 ①) — 같은 stdio 에 서비스 메시지와 GUI 계약이 섞여 흐른다.
#[cfg(windows)]
struct LogonService {
    to_net: DuplexStream,
    from_net: DuplexStream,
    next_id: u32,
    audit: Vec<RemoteAuditEvent>,
    agent_requests: VecDeque<u32>,
    net: JoinHandle<i32>,
}

#[cfg(windows)]
impl LogonService {
    async fn start(relay: &TestRelay, host_key_text: String, peers: Vec<gpv_remote_core::host_config_file::HostPeerRecord>) -> Self {
        use gpv_remote_core::local_frame::LogonServiceToNetMessage;
        use gpv_remote_net::host_runtime::{run_logon_host_net, HostLogonNetOptions};
        let (mut to_net, net_reader) = pipe();
        let (net_writer, mut from_net) = pipe();
        let net = tokio::spawn(run_logon_host_net(HostLogonNetOptions { app_version: APP_VERSION.into(), relay_override: Some(relay.host_override()) }, net_reader, net_writer));
        within("the logon service link version exchange", open_local_link(&mut from_net, &mut to_net, APP_VERSION)).await.unwrap();
        let mut service = Self { to_net, from_net, next_id: 0, audit: Vec::new(), agent_requests: VecDeque::new(), net };
        service.send(&LogonServiceToNetMessage::LogonBootstrap { host_secret_key: Redacted::new(host_key_text), relay_urls: vec![relay.url.to_string()], peers }).await;
        service
    }

    async fn send(&mut self, message: &impl serde::Serialize) {
        write_frame_bytes(&mut self.to_net, &local_json_frame(message).unwrap()).await.unwrap();
    }

    /// 프레임 하나. 서비스 몫(감사 줄 · 도우미 요청)은 모아 두고 GUI 계약 메시지는 돌려준다. 링크가 닫혔으면 Err.
    async fn pump(&mut self) -> Result<Option<HostNetToGuiMessage>, ()> {
        use gpv_remote_core::local_frame::LogonNetToServiceMessage;
        let Some((kind, body)) = within("a frame from the logon net", read_local_frame(&mut self.from_net)).await.unwrap() else { return Err(()) };
        assert_eq!(kind, LocalFrameKind::Json);
        // GUI 계약 독자는 서비스 메시지를 Unknown 으로 읽는다 — 서비스 쪽을 먼저 본다
        match decode_local_json_message::<LogonNetToServiceMessage>(&body) {
            Ok(LogonNetToServiceMessage::LogonAuditLine { entry }) => self.audit.push(entry.event),
            Ok(LogonNetToServiceMessage::LogonLaunchAgent { number }) => self.agent_requests.push_back(number),
            Err(_) => return Ok(Some(decode_local_json_message(&body).unwrap())),
        }
        Ok(None)
    }

    async fn request(&mut self, request: HostControlRequest) -> Result<HostControlReply, HostControlFailure> {
        self.next_id += 1;
        self.send(&GuiToHostNetMessage { id: self.next_id, request }).await;
        loop {
            if let Some(HostNetToGuiMessage::Response { id, result }) = self.pump().await.expect("logon net closed its link") {
                if id == self.next_id {
                    return result;
                }
            }
        }
    }

    async fn agent_request(&mut self) -> u32 {
        loop {
            if let Some(number) = self.agent_requests.pop_front() {
                return number;
            }
            self.pump().await.expect("logon net closed its link");
        }
    }

    /// net 이 끝날 때까지 남은 프레임을 읽는다(감사 줄은 모은다).
    async fn exit_code(mut self) -> (i32, Vec<RemoteAuditEvent>) {
        while self.pump().await.is_ok() {}
        (within("the logon net to exit", self.net).await.unwrap(), self.audit)
    }
}

/// 로그온 net 에 허용 기기 하나가 들어와 세션이 선 상태(첫 캡쳐 시작까지) — 도우미는 서비스처럼 방향마다 만든 파이프에 붙은 가짜다.
/// `displays = false` 면 도우미가 `SessionStart` 를 받은 데서 멈춘다(목록 전 — 뷰어는 아직 `HelloAck` 를 받지 않았다).
#[cfg(windows)]
struct LogonSessionUp {
    service: LogonService,
    viewer: ViewerGui,
    agent: FakeAgent,
    viewer_id: String,
    _relay: TestRelay,
    _dir: ScratchDir,
}

/// 로그온 net 에 허용 기기 하나가 들어와 net 이 서비스에 도우미를 청한 데까지 — 서비스는 아직 답하지 않았다(뷰어는 `Granted` 만 받았다).
#[cfg(windows)]
struct LogonAgentAsked {
    service: LogonService,
    viewer: ViewerGui,
    viewer_id: String,
    number: u32,
    label: String,
    relay: TestRelay,
    dir: ScratchDir,
}

#[cfg(windows)]
async fn logon_session_up(label: &str, displays: bool) -> LogonSessionUp {
    logon_agent_answered(logon_agent_asked(label).await, displays).await
}

#[cfg(windows)]
async fn logon_agent_asked(label: &str) -> LogonAgentAsked {
    use gpv_remote_core::host_config_file::HostPeerRecord;
    use gpv_remote_core::host_control_messages::RemoteHostPeer;

    let dir = ScratchDir::new(label);
    let relay = TestRelay::start().await;
    // 서비스가 사본에서 꺼내 주는 사용자 host.key 의 내용
    let host_key_file = dir.0.join("copy-of-host.key");
    let host_secret = load_or_create_secret_key_file(&host_key_file).unwrap();
    let viewer_key_file = dir.0.join("remote-viewer.key");
    let viewer_id = viewer_id_of_key_file(&viewer_key_file);
    let desk = HostPeerRecord {
        peer: RemoteHostPeer { viewer_id: viewer_id.clone(), name: "desk".into(), allow_control: true, added_at_ms: 1, last_connected_at_ms: None, auto_approve: true, logon_access: true },
        control_granted_before: true,
    };
    let mut service = LogonService::start(&relay, std::fs::read_to_string(&host_key_file).unwrap(), vec![desk]).await;

    within("the logon net to reach its relay", async {
        while !matches!(service.request(HostControlRequest::Status).await, Ok(HostControlReply::Status { status }) if status.listening) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let Ok(HostControlReply::Address { address }) = service.request(HostControlRequest::Address).await else { panic!("Address 요청이 실패했다") };
    let host_address = address.address.expect("로그온 net 은 사용자와 같은 키 · 같은 주소로 받는다");
    assert_eq!(gpv_remote_core::host_address::decode_host_address(&host_address).unwrap().endpoint_id, *host_secret.public().as_bytes());
    // 정본은 서비스의 사본이다 — 설정을 바꾸는 요청은 받지 않는다
    assert_eq!(service.request(peer_add(&viewer_id_of_key_file(&dir.0.join("other.key")), "laptop", true)).await.unwrap_err().code, HostControlFailureCode::Unsupported);

    // 허용 기기는 승인 창 없이 들어온다(auto_approve — 정책 분기 없음). 도우미는 서비스에 청한다
    let mut viewer = ViewerGui::connect(&viewer_key_file, &host_address, RemotePermission::Control).await;
    assert!(viewer.next_state().await == RemoteViewerLinkState::AwaitingApproval);
    let number = within("the logon net to ask for an agent", service.agent_request()).await;
    assert_eq!(number, 1);
    LogonAgentAsked { service, viewer, viewer_id, number, label: label.to_string(), relay, dir }
}

/// 서비스가 도우미 요청에 답한다 — 방향마다 만든 파이프에 가짜 도우미가 붙고 세션이 선다.
#[cfg(windows)]
async fn logon_agent_answered(asked: LogonAgentAsked, displays: bool) -> LogonSessionUp {
    use gpv_remote_core::local_frame::{logon_agent_pipe_names, LogonServiceToNetMessage};
    use tokio::net::windows::named_pipe::ServerOptions;

    let LogonAgentAsked { mut service, mut viewer, viewer_id, number, label, relay, dir } = asked;
    // 테스트끼리 같은 프로세스에서 돈다 — 이름에 label 을 넣어 첫 인스턴스 생성이 겹치지 않게
    let pipe_name = format!(r"\\.\pipe\gpv-rnet-it-{label}-agent-{}-{number}", std::process::id());
    // 서비스처럼 방향마다 파이프 하나 — 도우미 stdin 은 to_agent, stdout 은 from_agent
    let names = logon_agent_pipe_names(&pipe_name);
    let create = |name: &str| ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(name).unwrap();
    let (to_agent, from_agent) = (create(&names.to_agent), create(&names.from_agent));
    service.send(&LogonServiceToNetMessage::LogonAgentPipe { number, pipe: Some(pipe_name) }).await;
    within("the logon net to open the to-agent pipe", to_agent.connect()).await.unwrap();
    within("the logon net to open the from-agent pipe", from_agent.connect()).await.unwrap();
    let mut agent = FakeAgent { from_net: Box::new(to_agent), to_net: Box::new(from_agent) };
    within("the agent link version exchange", open_local_link(&mut agent.from_net, &mut agent.to_net, APP_VERSION)).await.unwrap();

    assert_eq!(agent.next().await, Some(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false }));
    if !displays {
        return LogonSessionUp { service, viewer, agent, viewer_id, _relay: relay, _dir: dir };
    }
    let displays = vec![RemoteDisplay { id: FAKE_DISPLAY_ID, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
    agent.send(AgentToNetMessage::Displays { displays: displays.clone(), capture_display_id: None }).await;
    let logon_screen = vec![RemoteHostNotice { kind: RemoteHostNoticeKind::LogonScreen, detail: None }];
    let connected = viewer.next_state().await;
    assert!(
        connected == RemoteViewerLinkState::Connected { minor: REMOTE_WIRE_MINOR, app: Some(APP_VERSION.into()), permission: RemotePermission::Control, host_os: RemoteOs::current(), displays, notices: logon_screen, files: false, auto_approved: true, can_lock: false },
        "{connected:?}"
    );
    assert_eq!(agent.next().await, Some(NetToAgentMessage::CaptureStart { display_id: FAKE_DISPLAY_ID, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false, screen_profile: RemoteScreenProfile::TextFirst, screen_codec_video: false, screen_codec_large_block: false }));
    LogonSessionUp { service, viewer, agent, viewer_id, _relay: relay, _dir: dir }
}

/// 로그온 모드(remote-logon-screen §4.1 · §4.6): 상태는 시작 프레임에서, 도우미는 서비스가 만든 파이프에서, 감사 줄은 서비스로 간다.
/// 파일 · 클립보드는 없고 `HelloAck.notices` 에 `logonScreen` 이 실린다. 서비스가 받기를 멈추면 그 사유의 `Bye` 로 끝난다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_host_serves_from_the_bootstrap_and_asks_the_service_for_its_agent() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonSessionUp { mut service, mut viewer, mut agent, viewer_id, _relay, _dir } = logon_session_up("logon-mode", true).await;
    // 클립보드는 어느 쪽으로도 넘지 않는다: 뷰어 것은 도우미에 가지 않고(다음 것이 곧바로 입력), 도우미 것은 뷰어에 가지 않는다
    viewer.send(GuiToViewerNetMessage::ClipboardText { text: Redacted::new("secret".into()) }).await;
    viewer.send(GuiToViewerNetMessage::Input { events: Redacted::new(vec![RemoteInputEvent::Move { x: 1, y: 1 }]) }).await;
    assert!(agent.next().await == Some(NetToAgentMessage::Inject { events: Redacted::new(vec![RemoteInputEvent::Move { x: 1, y: 1 }]) }));
    agent.send(AgentToNetMessage::ClipboardText { text: Redacted::new("copied on the logon screen".into()) }).await;
    agent.send(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::HandingOver, detail: None })).await;
    assert_eq!(next_viewer_message(&mut viewer).await, ViewerNetToGuiMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::HandingOver, detail: None }));
    service.send(&LogonServiceToNetMessage::LogonUserDesktopReached).await;

    // 서비스가 받기를 멈춘다(인계) → 세션은 그 사유로 끝나고 net 이 끝난다
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostHandover }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::HostHandover }));
    agent.send(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::HostHandover }).await;
    // net 이 링크를 닫는다 — 도우미는 to_agent 파이프에서 EOF 를 본다
    let closed = within("the logon net to close the agent pipe", read_local_frame(&mut agent.from_net)).await;
    assert!(matches!(closed, Ok(None)) || matches!(&closed, Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe), "{closed:?}");
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostHandover });
    let (exit_code, audit) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
    // 감사 줄은 디스크가 아니라 서비스로 갔다
    assert!(audit.contains(&RemoteAuditEvent::SessionStarted { name: "desk".into(), viewer_id: viewer_id.clone(), permission: RemotePermission::Control, auto_approved: true, files: false }), "{audit:?}");
    assert!(audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::HostHandover, .. })), "{audit:?}");
}

/// 끊긴 주인 세션 복귀(remote-logon-screen §4.5 (5) · 0.95.11 실기): 도우미가 사라지는 옛 로그온 화면 세션과 함께 끝나도 net 은 곧바로
/// `captureFailed` 로 끝내지 않고 서비스의 끝내기를 잠깐 기다린다 — 서비스가 `hostHandover` 로 넘기면 뷰어는 그 사유로 다시 붙는다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_whose_agent_vanished_waits_for_the_services_handover() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonSessionUp { mut service, mut viewer, agent, _relay, _dir, .. } = logon_session_up("logon-agent-vanished", true).await;
    // 도우미 프로세스가 세션과 함께 사라졌다 — 두 파이프가 닫힌다
    drop(agent);
    // 서비스가 그 소멸을 보고(AgentExited) 인계로 넘기기까지의 지연
    tokio::time::sleep(Duration::from_millis(300)).await;
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostHandover }).await;
    let reason = viewer.disconnect_reason().await;
    assert!(reason == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostHandover }, "{reason:?}");
    let (exit_code, audit) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
    assert!(audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::HostHandover, .. })), "{audit:?}");
}

/// 느린 로그오프(0.96.6 실기): 도우미는 끝나는 옛 콘솔 세션과 함께 걷히고, Windows 가 콘솔을 넘겨 서비스가 `hostHandover` 로 끝내러 오기까지
/// 5.6초가 걸렸다 — 옛 기한(2초)을 넘긴 늦은 인계도 그 사유로 끝나야 뷰어가 다시 붙는다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_whose_agent_vanished_takes_a_late_handover_from_a_slow_logoff() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonSessionUp { mut service, mut viewer, agent, _relay, _dir, .. } = logon_session_up("logon-agent-vanished-slow", true).await;
    drop(agent);
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostHandover }).await;
    let reason = viewer.disconnect_reason().await;
    assert!(reason == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostHandover }, "{reason:?}");
    let (exit_code, audit) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
    assert!(audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::HostHandover, .. })), "{audit:?}");
}

/// 같은 경합에서 뷰어가 더 늦게 닿으면 도우미는 디스플레이 목록을 보내기 전에 걷힌다 — 그 길도 서비스의 인계를 기다린다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_whose_agent_vanished_before_its_display_list_waits_for_the_handover() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonSessionUp { mut service, mut viewer, agent, _relay, _dir, .. } = logon_session_up("logon-agent-vanished-early", false).await;
    drop(agent);
    tokio::time::sleep(Duration::from_millis(300)).await;
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostHandover }).await;
    let reason = viewer.disconnect_reason().await;
    assert!(reason == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostHandover }, "{reason:?}");
    let (exit_code, audit) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
    assert!(audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::HostHandover, .. })), "{audit:?}");
}

/// 인계를 기다리는 동안 뷰어가 떠나면 기한을 채우지 않고 곧바로 그 사유로 끝난다 — 기한 내내 세션을 쥐면 그 뷰어의 다음 접속이 Busy 로 거절된다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_waiting_for_the_handover_ends_at_once_when_the_viewer_leaves() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonSessionUp { mut service, mut viewer, agent, _relay, _dir, .. } = logon_session_up("logon-agent-vanished-viewer-left", true).await;
    drop(agent);
    // net 이 도우미 링크의 끝을 보고 기다리기 시작한 뒤에 떠난다
    tokio::time::sleep(Duration::from_millis(500)).await;
    let left_at = std::time::Instant::now();
    viewer.send(GuiToViewerNetMessage::Stop).await;
    while !service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { .. })) {
        service.pump().await.expect("logon net closed its link");
    }
    assert!(left_at.elapsed() < Duration::from_millis(5_000), "{:?}", left_at.elapsed());
    assert!(service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::ViewerLeft, .. })), "{:?}", service.audit);
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostShutdown }).await;
    let (exit_code, _) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
}

/// 끝나는 콘솔(remote-logon-screen §4.3): 서비스는 로그오프 중인 세션에 도우미를 띄우지 않고 새 로그온 화면이 설 때까지 답을 미룬다.
/// 그동안 뷰어는 붙은 채 기다리고(끝나지 않는다), 답이 오면 세션이 그대로 선다. 옛 답 기한(10초)을 넘겨 답해 그 기한이 되살아나면 잡는다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_waits_for_an_agent_the_service_holds_back() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let mut asked = logon_agent_asked("logon-agent-held").await;
    let held_until = tokio::time::Instant::now() + Duration::from_millis(11_000);
    // 쥐고 있는 동안 net 은 세션을 끝내지 않고 받기도 이어 간다
    while tokio::time::Instant::now() < held_until {
        assert!(matches!(asked.service.request(HostControlRequest::Status).await, Ok(HostControlReply::Status { status }) if status.listening && status.session.is_some()));
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(!asked.service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { .. })), "{:?}", asked.service.audit);

    // 새 콘솔이 섰다 — 서비스가 답하고, 세션은 처음부터 거기서 선 것처럼 이어진다(logon_agent_answered 가 Connected 까지 잰다)
    let LogonSessionUp { mut service, mut viewer, mut agent, _relay, _dir, .. } = logon_agent_answered(asked, true).await;
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostShutdown }).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::HostShutdown }));
    agent.send(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::HostShutdown }).await;
    assert!(viewer.disconnect_reason().await == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostShutdown });
    let (exit_code, _) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
}

/// 도우미를 기다리는 세션도 서비스가 끝내면 곧바로 그 사유로 끝난다 — 기다림이 끝나기를 기다리면 멈추는 서비스(시스템 종료)가 net 을
/// 제때 내리지 못하고, 뷰어는 사유 없이 끊긴다. 따라가는 뷰어는 이 `hostShutdown` 을 공백으로 읽고 다시 건다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_waiting_for_its_agent_ends_at_once_when_the_service_ends_it() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonAgentAsked { mut service, mut viewer, .. } = logon_agent_asked("logon-agent-held-stop").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ended_at = std::time::Instant::now();
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostShutdown }).await;
    let reason = viewer.disconnect_reason().await;
    assert!(reason == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::HostShutdown }, "{reason:?}");
    let (exit_code, audit) = service.exit_code().await;
    assert!(ended_at.elapsed() < Duration::from_millis(5_000), "{:?}", ended_at.elapsed());
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
    assert!(audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::HostShutdown, .. })), "{audit:?}");
}

/// 도우미를 기다리는 동안 뷰어가 떠나면 곧바로 끝난다 — 쥔 채 남으면 그 뷰어의 다음 접속(따라가는 묶음의 다음 시도)이 Busy 로 거절된다.
/// 늦게 온 서비스의 답은 받을 세션이 없어 버려지고, net 은 다음 접속을 받는다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_waiting_for_its_agent_ends_at_once_when_the_viewer_leaves() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonAgentAsked { mut service, mut viewer, number, .. } = logon_agent_asked("logon-agent-held-left").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let left_at = std::time::Instant::now();
    viewer.send(GuiToViewerNetMessage::Stop).await;
    while !service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { .. })) {
        service.pump().await.expect("logon net closed its link");
    }
    assert!(left_at.elapsed() < Duration::from_millis(5_000), "{:?}", left_at.elapsed());
    assert!(service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::ViewerLeft, .. })), "{:?}", service.audit);
    // 서비스가 뒤늦게 답해도(없는 파이프 이름) net 은 그것을 열지 않고 받기를 이어 간다
    service.send(&LogonServiceToNetMessage::LogonAgentPipe { number, pipe: Some(r"\\.\pipe\gpv-rnet-it-logon-agent-held-left-late".into()) }).await;
    assert!(matches!(service.request(HostControlRequest::Status).await, Ok(HostControlReply::Status { status }) if status.listening && status.session.is_none()));
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostShutdown }).await;
    let (exit_code, _) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
}

/// 서비스가 끝내러 오지 않으면 기한 뒤 `captureFailed` 로 끝난다 — 보고 없이 사라진 도우미는 실패로 남고(뷰어는 다시 걸지 않는다), 세션이
/// 15분 상한까지 Busy 로 남지 않는다. 기한을 끝없이 늘리는 변경을 이 시험이 잡는다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_whose_agent_vanished_ends_as_capture_failed_when_no_handover_comes() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonSessionUp { mut service, mut viewer, agent, _relay, _dir, .. } = logon_session_up("logon-agent-vanished-no-handover", true).await;
    let dropped_at = std::time::Instant::now();
    drop(agent);
    let reason = viewer.disconnect_reason().await;
    let took = dropped_at.elapsed();
    assert!(reason == RemoteViewerDisconnectReason::Bye { reason: RemoteSessionEndReason::CaptureFailed }, "{reason:?}");
    // 기한은 host_session.rs 의 LOGON_AGENT_LOSS_GRACE_MS(30초)다 — 값을 바꾸면 이 범위도 같이 옮긴다
    assert!(took >= Duration::from_millis(29_500) && took < Duration::from_millis(33_000), "{took:?}");
    while !service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { .. })) {
        service.pump().await.expect("logon net closed its link");
    }
    assert!(service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::CaptureFailed, .. })), "{:?}", service.audit);
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostShutdown }).await;
    let (exit_code, _) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
}

/// 뷰어가 떠나면 서비스는 그 끝을 정리(도우미의 잠금 확인 · 연결 끝맺음) 전에 듣는다 — 정리 뒤에 들으면 그 사이 온 주인 GUI 의 임대를
/// 인계 성공으로 적는다(0.95.13 실기 2b). 끝 알림은 한 번뿐이고, 정리가 끝난 뒤에도 상태가 세션을 되살리지 않는다. 감사 기록(잠금 확인
/// 포함)은 정리 뒤에 남는다.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_logon_mode_session_tells_the_service_it_ended_before_its_cleanup() {
    use gpv_remote_core::local_frame::LogonServiceToNetMessage;

    let LogonSessionUp { mut service, mut viewer, mut agent, _relay, _dir, .. } = logon_session_up("logon-viewer-left", true).await;
    viewer.send(GuiToViewerNetMessage::Stop).await;
    assert_eq!(agent.next().await, Some(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft }));
    // 도우미는 아직 답하지 않았다(정리 중) — 그래도 끝 알림이 온다. 감사 줄은 정리 뒤라 아직 없다
    while !matches!(service.pump().await.expect("logon net closed its link"), Some(HostNetToGuiMessage::SessionChanged { session: None })) {}
    assert!(!service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { .. })), "{:?}", service.audit);

    agent.send(AgentToNetMessage::SessionEnded { locked: true, reason: RemoteSessionEndReason::ViewerLeft }).await;
    assert_eq!(agent.next().await, None, "net 은 세션이 끝나면 도우미 링크를 닫는다");
    let mut after_end = Vec::new();
    while !service.audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { .. })) {
        after_end.extend(service.pump().await.expect("logon net closed its link"));
    }
    service.send(&LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::HostShutdown }).await;
    while let Ok(message) = service.pump().await {
        after_end.extend(message);
    }
    for message in &after_end {
        match message {
            HostNetToGuiMessage::SessionChanged { .. } => panic!("a second session notice after the end: {after_end:?}"),
            HostNetToGuiMessage::StatusChanged { status } => assert!(status.session.is_none(), "the status brought the ended session back: {status:?}"),
            _ => {}
        }
    }
    let (exit_code, audit) = service.exit_code().await;
    assert_eq!(exit_code, REMOTE_NET_EXIT_OK);
    assert!(audit.iter().any(|event| matches!(event, RemoteAuditEvent::SessionEnded { reason: RemoteSessionEndReason::ViewerLeft, locked: true, .. })), "{audit:?}");
}
