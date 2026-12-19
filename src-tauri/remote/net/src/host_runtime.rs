//! `--host` 모드의 몸통: 엔드포인트 · accept 루프 · GUI 요청 처리 · 상태 폴더. 판단은 `host::HostPolicy` 에 묻는다.
//!
//! 태스크 하나(이 파일의 루프)가 정책 상태를 혼자 쥔다. 연결 태스크(`host_session`)는 이벤트로 묻고 명령으로 답을 받는다 —
//! "기기를 지우면 그 세션이 즉시 끊긴다" 같은 순서가 락 없이 한 줄로 선다.

use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpv_remote_core::host_address::{decode_viewer_id, encode_host_address, DecodedHostAddress, ENDPOINT_ID_BYTES};
use gpv_remote_core::host_control_messages::{
    GuiToHostNetMessage, HostControlFailure, HostControlFailureCode, HostControlReply, HostControlRequest, HostNetToGuiMessage, RemoteAuditEvent, RemoteHostAddress,
    RemoteHostConfig, RemoteHostListenFailure, RemoteHostSession, RemoteHostStatus, RemoteRelayState,
};
use gpv_remote_core::local_frame::LogonServiceToNetMessage;
use gpv_remote_core::wire::{RemoteConnectionPath, RemoteDeniedReason, RemoteSessionEndReason, APPROVAL_TIMEOUT_MS};
use iroh::endpoint::{Incoming, IncomingAddr};
use iroh::{Endpoint, RelayMap, SecretKey, Watcher as _};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinError, JoinSet};

use crate::host::{
    host_session_allows_files, HostApprovalOutcome, HostConnectionEnd, HostEndpointChange, HostHelloOutcome, HostIncomingOrigin, HostLiveConnection, HostPolicy, HostPreHandshakeVerdict, ViewerKey,
};
use crate::host_agent_link::{HostAgentLauncher, AGENT_EXIT_AFTER_LINK_CLOSE_TIMEOUT_MS, AGENT_SESSION_END_TIMEOUT_MS};
use crate::host_audit::HostAuditLog;
use crate::host_control::{open_host_gui_link, open_logon_service_link, HostGuiLink, HostGuiSender};
use crate::host_display_restore::{restore_displays_from_leftover_file, HostDisplayRestorer, HOST_DISPLAY_RESTORE_FILE_NAME};
use crate::host_file_audit::HOST_FILE_AUDIT_FILE_NAME;
use crate::host_files::{host_file_system_trash, HostFileTrash};
use crate::host_instance_pid::HostInstancePid;
use crate::host_logon_mode::{host_logon_state_from_bootstrap, logon_service_agent_launcher, HostLogonAgentPipes};
use crate::host_logon_screen_limits::{logon_screen_session_overdue, LogonScreenSessionLimiter};
use gpv_remote_core::host_config_file::HostConfigFile;
use crate::host_peers::{HostStateDir, HOST_AUDIT_FILE_NAME, HOST_CONFIG_FILE_NAME, HOST_KEY_FILE_NAME, HOST_PID_FILE_NAME};
use crate::host_session::{host_can_serve_viewer, serve_host_connection, HostConnCommand, HostConnectionContext, HostEvent, HostSessionStateFiles, HOST_HAS_H264, LAST_MESSAGE_FLUSH_TIMEOUT_MS};
use crate::net_endpoint::{bind_remote_endpoint, close_remote_endpoint, load_or_create_secret_key_file, relay_map_from_urls, secret_key_from_text, RelayCertificateTrust};
use crate::remote_frame_io::LocalLinkOpenError;
use crate::{REMOTE_NET_EXIT_FAILURE, REMOTE_NET_EXIT_OK, REMOTE_NET_EXIT_VERSION_MISMATCH};

/// 동시에 둘 수 있는 연결 수(핸드셰이크 중 · Hello 대기 · 승인 대기 · 세션). 등록된 키들이 접속을 쏟아부어도 태스크가 끝없이
/// 늘지 않는다. 기기 하나의 몫은 `HOST_CONNECTIONS_PER_DEVICE_MAX` 가 따로 자른다.
pub const HOST_CONCURRENT_CONNECTIONS_MAX: usize = 8;
const HOST_STATUS_POLL_MS: u64 = 1_000;
/// 엔드포인트를 연 뒤 이만큼 릴레이에 붙지 못하면 "닿지 못했다"로 올린다. `home_relay_status` 는 릴레이에 닿지 못해도 실패한
/// 시도를 내놓지 않을 때가 있다(실제 프로세스 실측: 인증서를 믿을 수 없는 릴레이를 설정하면 10초 뒤에도 연결도 오류도 없었다) —
/// 기한이 없으면 주소를 잘못 넣은 사용자의 화면이 "연결 중"에 영영 머문다. 붙을 때는 1초 안에 붙는다.
const HOST_RELAY_CONNECT_PATIENCE_MS: u64 = 10_000;

/// host.json 의 릴레이 대신 쓰는 로컬 테스트 릴레이(`--dev-local-relay` · 통합 테스트).
#[cfg(feature = "local-test-relay")]
#[derive(Clone)]
pub struct HostRelayOverride {
    pub relay_map: RelayMap,
    /// 호스트 주소 문자열에 실리는 URL.
    pub relay_urls: Vec<String>,
}

pub struct HostNetOptions {
    pub app_version: String,
    pub state_dir: PathBuf,
    pub agent_launcher: HostAgentLauncher,
    /// 세션이 바꾼 해상도를 복구 파일로 되돌리는 것(§8-N) — 제품은 `host_display_restore::agent_display_restorer`.
    pub display_restorer: HostDisplayRestorer,
    #[cfg(feature = "local-test-relay")]
    pub relay_override: Option<HostRelayOverride>,
    /// 실제 휴지통 대신 쓰는 것(통합 테스트) — 테스트가 이 PC 의 휴지통에 파일을 넣지 않게.
    #[cfg(feature = "local-test-relay")]
    pub file_trash_override: Option<HostFileTrash>,
    /// 이 PC 에 H.264 인코더가 있다고 칠지(통합 테스트) — None 이면 OS 로 정한다(`HOST_HAS_H264`). 가짜 도우미는 어느 OS 에서나 H.264 를 낸다.
    #[cfg(feature = "local-test-relay")]
    pub host_has_h264_override: Option<bool>,
}

/// `--host --logon-mode`(remote-logon-screen §4.1). 상태 폴더 · 도우미 실행 파일이 없다 — 상태는 stdin 의 시작 프레임으로, 도우미는
/// 서비스 왕복으로 온다.
pub struct HostLogonNetOptions {
    pub app_version: String,
    #[cfg(feature = "local-test-relay")]
    pub relay_override: Option<HostRelayOverride>,
}

/// 두 모드가 같이 쓰는 실행 설정. 상태가 어디 사는지는 `HostStateHome` 이 따로 쥔다.
struct HostRuntimeSetup {
    app_version: String,
    agent_launcher: HostAgentLauncher,
    display_restorer: HostDisplayRestorer,
    /// 자체 화면 코덱을 모르는 뷰어도 섬길 수 있다(`host_can_serve_viewer`).
    host_has_h264: bool,
    #[cfg(feature = "local-test-relay")]
    relay_override: Option<HostRelayOverride>,
    #[cfg(feature = "local-test-relay")]
    file_trash_override: Option<HostFileTrash>,
}

enum HostStateHome {
    Dir(HostStateDir),
    /// `--logon-mode`: 시작 프레임이 준 것을 메모리에만 둔다 — 디스크에 아무것도 쓰지 않는다(remote-logon-screen §4.1 3). 상태 변경
    /// (마지막 접속 시각 등)은 프로세스와 함께 버려진다.
    LogonMemory(HostLogonRuntime),
}

struct HostLogonRuntime {
    host_secret_key: SecretKey,
    agent_pipes: HostLogonAgentPipes,
    session_limiter: LogonScreenSessionLimiter,
    current_session: Option<HostLogonSessionWatch>,
}

/// 로그온 화면 세션이 사용자 데스크톱에 닿지 못한 채 오래 끄는지 본다(§4.6 상한).
struct HostLogonSessionWatch {
    conn_serial: u64,
    started_at_ms: u64,
    /// 서비스가 `LogonUserDesktopReached` 를 보냈다(주인 확인 이벤트를 켰다).
    reached_user_desktop: bool,
}

async fn next_logon_service_message(messages: &mut Option<mpsc::UnboundedReceiver<LogonServiceToNetMessage>>) -> LogonServiceToNetMessage {
    match messages {
        Some(messages) => match messages.recv().await {
            Some(message) => message,
            // 링크가 닫혔다 — 같은 읽기 태스크가 GUI 요청 채널도 닫으므로 serve 가 그쪽에서 끝난다
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

fn epoch_ms_now() -> u64 {
    // 시계가 1970년 이전이면 0 — 그런 PC 에서도 죽지는 않는다
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

fn host_io_failure(file_name: &str) -> HostControlFailure {
    HostControlFailure { code: HostControlFailureCode::Io, target: Some(file_name.to_string()) }
}

/// QAD 가 돌려준 반사 주소(또는 인터페이스의 공인 주소)가 후보에 있는가 — 없으면 주소 제한형 NAT 에서 말없이 영구 중계가 된다(§4.3).
fn is_public_ip_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let carrier_grade_nat = v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64;
            !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || v4.is_documentation() || carrier_grade_nat)
        }
        // 전역 유니캐스트 2000::/3
        IpAddr::V6(v6) => v6.segments()[0] & 0xe000 == 0x2000,
    }
}

fn hex_of_endpoint_id(id: &[u8; ENDPOINT_ID_BYTES]) -> String {
    id.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn next_incoming_connection(endpoint: &Option<Endpoint>) -> Option<Incoming> {
    match endpoint {
        Some(endpoint) => endpoint.accept().await,
        None => std::future::pending().await,
    }
}

struct HostRuntime {
    setup: HostRuntimeSetup,
    home: HostStateHome,
    /// 로그온 모드에서 서비스가 보낸 것(도우미 파이프 답 · 받기 끝 · 사용자 데스크톱 닿음). 사용자 net 은 None.
    logon_service_messages: Option<mpsc::UnboundedReceiver<LogonServiceToNetMessage>>,
    /// host.json 을 읽지 못했다 — 그 위에 덮어쓰면 손으로 고치던 페어 목록이 사라지므로 설정 변경을 전부 거절한다.
    state_store_unusable: bool,
    policy: HostPolicy,
    audit: HostAuditLog,
    gui: HostGuiSender,
    endpoint: Option<Endpoint>,
    listen_failure: Option<RemoteHostListenFailure>,
    /// 지금의 엔드포인트를 연 때.
    endpoint_opened_at: Option<Instant>,
    host_endpoint_id: Option<[u8; ENDPOINT_ID_BYTES]>,
    connections: JoinSet<()>,
    /// 연결 태스크마다 그 접속의 키(릴레이가 붙인 ID)와 일련번호 — 기기별 한도를 세고, 비정상으로 끝난 태스크의 연결을 치운다.
    open_connections: HashMap<tokio::task::Id, (ViewerKey, u64)>,
    /// 승인 대기 중이거나 세션 중인 연결에 명령을 보내는 길.
    live_commands: HashMap<u64, mpsc::UnboundedSender<HostConnCommand>>,
    /// 그 연결의 `Hello.wantFiles` — 세션이 서면 접속 기록(`SessionStarted.files`)에 파일 허용 여부를 적는다.
    viewer_wants_files: HashMap<u64, bool>,
    events_tx: mpsc::UnboundedSender<HostEvent>,
    events_rx: mpsc::UnboundedReceiver<HostEvent>,
    next_conn_serial: u64,
    last_status: Option<RemoteHostStatus>,
    instance_pid: Arc<Mutex<Option<HostInstancePid>>>,
    /// `host.json` 의 유휴 끊김(분) — 진행 중인 세션도 이 값을 따라간다(줄이면 그 세션에 곧바로 걸린다).
    idle_disconnect_minutes: watch::Sender<u32>,
    /// GUI 가 `LockNextSessionOnEnd` 를 보냈는데 그때 세션이 없었다 — 다음에 서는 세션 하나를 "끝나면 잠금"으로 연다.
    lock_next_session_on_end: bool,
    /// 로그온 모드에서 끝을 판정했지만 정리 중인 세션의 연결 — 서비스에는 이미 끝났다고 알렸다(`HostEvent::SessionEnding`). 상태에도 세션을
    /// 싣지 않고, 그 연결의 `ConnectionFinished` 는 끝 알림을 다시 보내지 않는다.
    ending_session: Option<u64>,
}

impl HostRuntime {
    fn start(options: HostNetOptions, gui: HostGuiSender) -> Self {
        let HostNetOptions {
            app_version,
            state_dir,
            agent_launcher,
            display_restorer,
            #[cfg(feature = "local-test-relay")]
            relay_override,
            #[cfg(feature = "local-test-relay")]
            file_trash_override,
            #[cfg(feature = "local-test-relay")]
            host_has_h264_override,
        } = options;
        #[cfg(feature = "local-test-relay")]
        let host_has_h264 = host_has_h264_override.unwrap_or(HOST_HAS_H264);
        #[cfg(not(feature = "local-test-relay"))]
        let host_has_h264 = HOST_HAS_H264;
        let setup = HostRuntimeSetup {
            app_version,
            agent_launcher,
            display_restorer,
            host_has_h264,
            #[cfg(feature = "local-test-relay")]
            relay_override,
            #[cfg(feature = "local-test-relay")]
            file_trash_override,
        };
        let store = HostStateDir::new(state_dir.clone());
        let mut state_store_unusable = false;
        if let Err(e) = store.ensure_exists() {
            eprintln!("remote-net: state folder {} cannot be created: {e}", state_dir.display());
            state_store_unusable = true;
        }
        let instance_pid = match HostInstancePid::take_over(store.file(HOST_PID_FILE_NAME)) {
            Ok(instance_pid) => Some(instance_pid),
            Err(e) => {
                eprintln!("remote-net: {} could not be taken over, leftover processes of a previous run are not collected: {e}", store.file(HOST_PID_FILE_NAME).display());
                None
            }
        };
        let config = store.load_config().unwrap_or_else(|e| {
            eprintln!("remote-net: host state is unusable, reception stays off: {e}");
            state_store_unusable = true;
            HostConfigFile::default()
        });
        // 켠 적이 있으면 키가 있다 — 꺼져 있어도 이 PC 의 주소는 답할 수 있다
        let host_endpoint_id = std::fs::read_to_string(store.file(HOST_KEY_FILE_NAME)).ok().and_then(|text| secret_key_from_text(&text)).map(|key| *key.public().as_bytes());
        let audit = HostAuditLog::new(store.file(HOST_AUDIT_FILE_NAME));
        Self::assemble(setup, HostStateHome::Dir(store), None, config, state_store_unusable, host_endpoint_id, instance_pid, audit, gui)
    }

    /// 로그온 모드 — GUI 자리에 선 서비스가 승인 경로를 그대로 탄다(`gui_attached`, 검토 17). 허용 기기는 `auto_approve` 로 와서
    /// `on_hello` 가 곧바로 `AutoGranted` 를 낸다.
    fn start_logon(
        setup: HostRuntimeSetup,
        host_secret_key: SecretKey,
        config: HostConfigFile,
        agent_pipes: HostLogonAgentPipes,
        service_messages: mpsc::UnboundedReceiver<LogonServiceToNetMessage>,
        gui: HostGuiSender,
    ) -> Self {
        let host_endpoint_id = Some(*host_secret_key.public().as_bytes());
        let audit = HostAuditLog::to_logon_service(gui.clone());
        let home = HostStateHome::LogonMemory(HostLogonRuntime { host_secret_key, agent_pipes, session_limiter: LogonScreenSessionLimiter::default(), current_session: None });
        Self::assemble(setup, home, Some(service_messages), config, false, host_endpoint_id, None, audit, gui)
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        setup: HostRuntimeSetup,
        home: HostStateHome,
        logon_service_messages: Option<mpsc::UnboundedReceiver<LogonServiceToNetMessage>>,
        config: HostConfigFile,
        state_store_unusable: bool,
        host_endpoint_id: Option<[u8; ENDPOINT_ID_BYTES]>,
        instance_pid: Option<HostInstancePid>,
        audit: HostAuditLog,
        gui: HostGuiSender,
    ) -> Self {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (idle_disconnect_minutes, _) = watch::channel(config.idle_disconnect_minutes);
        Self {
            idle_disconnect_minutes,
            audit,
            policy: HostPolicy::new(config, true, epoch_ms_now()),
            setup,
            home,
            logon_service_messages,
            state_store_unusable,
            gui,
            endpoint: None,
            listen_failure: None,
            endpoint_opened_at: None,
            host_endpoint_id,
            connections: JoinSet::new(),
            open_connections: HashMap::new(),
            live_commands: HashMap::new(),
            viewer_wants_files: HashMap::new(),
            events_tx,
            events_rx,
            next_conn_serial: 0,
            last_status: None,
            instance_pid: Arc::new(Mutex::new(instance_pid)),
            lock_next_session_on_end: false,
            ending_session: None,
        }
    }

    /// None = 로그온 모드(디스크가 없다).
    fn state_dir(&self) -> Option<&HostStateDir> {
        match &self.home {
            HostStateHome::Dir(store) => Some(store),
            HostStateHome::LogonMemory(_) => None,
        }
    }

    /// 로그에 적을 상태 파일 이름 — 로그온 모드에는 경로가 없다.
    fn state_file_label(&self, name: &str) -> String {
        self.state_dir().map_or_else(|| name.to_string(), |store| store.file(name).display().to_string())
    }

    fn record_audit(&mut self, now_ms: u64, event: RemoteAuditEvent) {
        if let Err(e) = self.audit.record(now_ms, event) {
            eprintln!("remote-net: {} could not be written: {e}", self.state_file_label(HOST_AUDIT_FILE_NAME));
        }
    }

    fn file_trash(&self) -> HostFileTrash {
        #[cfg(feature = "local-test-relay")]
        if let Some(trash) = &self.setup.file_trash_override {
            return trash.clone();
        }
        host_file_system_trash()
    }

    fn effective_relay_urls(&self) -> Vec<String> {
        #[cfg(feature = "local-test-relay")]
        if let Some(relay) = &self.setup.relay_override {
            return relay.relay_urls.clone();
        }
        self.policy.config().relay_urls.clone()
    }

    fn effective_relay_map(&self) -> Result<(RelayMap, RelayCertificateTrust), String> {
        #[cfg(feature = "local-test-relay")]
        if let Some(relay) = &self.setup.relay_override {
            return Ok((relay.relay_map.clone(), RelayCertificateTrust::AnyCertificate));
        }
        Ok((relay_map_from_urls(&self.policy.config().relay_urls)?, RelayCertificateTrust::WebPki))
    }

    /// 켜져 있을 때만 부른다. 호스트 키는 처음 켤 때 여기서 생긴다. 릴레이가 없으면 랑데부 수단이 없어 엔드포인트를 열지 않는다
    /// — 등록된 뷰어는 릴레이로만 오고(§4.5), 직접 온 첫 패킷은 어차피 무시한다.
    async fn open_endpoint(&mut self) {
        self.listen_failure = None;
        let secret_key = match &self.home {
            HostStateHome::Dir(store) => match load_or_create_secret_key_file(&store.file(HOST_KEY_FILE_NAME)) {
                Ok(secret_key) => secret_key,
                Err(e) => {
                    eprintln!("remote-net: host key {} is unusable: {e}", store.file(HOST_KEY_FILE_NAME).display());
                    self.listen_failure = Some(RemoteHostListenFailure::StateStoreUnusable);
                    return;
                }
            },
            HostStateHome::LogonMemory(logon) => logon.host_secret_key.clone(),
        };
        self.host_endpoint_id = Some(*secret_key.public().as_bytes());
        if self.effective_relay_urls().is_empty() {
            return;
        }
        let (relay_map, trust) = match self.effective_relay_map() {
            Ok(relay) => relay,
            Err(url) => {
                eprintln!("remote-net: relay URL {url} is not usable");
                self.listen_failure = Some(RemoteHostListenFailure::RelayUnreachable);
                return;
            }
        };
        match bind_remote_endpoint(secret_key, relay_map, true, self.policy.config().port_mapping, trust).await {
            Ok(endpoint) => {
                self.endpoint = Some(endpoint);
                self.endpoint_opened_at = Some(Instant::now());
            }
            Err(e) => {
                eprintln!("remote-net: endpoint could not be bound: {e}");
                self.listen_failure = Some(RemoteHostListenFailure::EndpointBindFailed);
            }
        }
    }

    /// 진행 중인 것을 전부 끝내고 엔드포인트를 닫는다. 끝나면 이 프로세스에 UDP 소켓이 없다.
    async fn close_endpoint(&mut self, reason: RemoteSessionEndReason) {
        self.listen_failure = None;
        for live in self.policy.live_connections() {
            match live {
                HostLiveConnection::AwaitingApproval { conn_serial } => self.deny_pending_connection(conn_serial, RemoteDeniedReason::Rejected),
                HostLiveConnection::InSession { conn_serial } => self.command_connection(conn_serial, HostConnCommand::End(reason)),
            }
        }
        // 세션의 종료 정리(뷰어에 Bye · 도우미의 키 해제와 캡쳐 정지)를 기한까지 기다린다. 도우미 쪽 기한 둘을 다 덮어야 한다 —
        // 모자라면 아래의 중단이 링크가 닫힌 뒤의 대기를 끊어, 보고가 늦은 도우미가 kill 도 정리 확인도 없이 남는다
        let deadline = tokio::time::Instant::now() + Duration::from_millis(AGENT_SESSION_END_TIMEOUT_MS + AGENT_EXIT_AFTER_LINK_CLOSE_TIMEOUT_MS + LAST_MESSAGE_FLUSH_TIMEOUT_MS);
        while self.policy.session().is_some() {
            match tokio::time::timeout_at(deadline, self.events_rx.recv()).await {
                Ok(Some(event)) => self.on_host_event(event),
                Ok(None) | Err(_) => break,
            }
        }
        // Connection 핸들을 쥔 태스크가 하나라도 남으면 소켓이 닫히지 않는다(M0 W2) — 남은 것은 중단시킨다
        self.connections.shutdown().await;
        self.open_connections.clear();
        let now_ms = epoch_ms_now();
        for live in self.policy.live_connections() {
            let (HostLiveConnection::AwaitingApproval { conn_serial } | HostLiveConnection::InSession { conn_serial }) = live;
            eprintln!("remote-net: connection {conn_serial} did not finish its cleanup in time and was aborted");
            self.finish_connection(conn_serial, reason, None, false, now_ms);
        }
        self.live_commands.clear();
        self.viewer_wants_files.clear();
        if let Some(endpoint) = self.endpoint.take() {
            close_remote_endpoint(endpoint).await;
        }
    }

    fn command_connection(&mut self, conn_serial: u64, command: HostConnCommand) {
        if let Some(commands) = self.live_commands.get(&conn_serial) {
            // 연결 태스크가 방금 끝났으면 받을 곳이 없다 — 그 끝남은 ConnectionFinished 로 따로 온다
            let _connection_gone = commands.send(command);
        }
    }

    fn deny_pending_connection(&mut self, conn_serial: u64, reason: RemoteDeniedReason) {
        self.command_connection(conn_serial, HostConnCommand::Deny(reason));
        self.live_commands.remove(&conn_serial);
        self.viewer_wants_files.remove(&conn_serial);
        if self.policy.on_connection_gone(conn_serial, epoch_ms_now()) == HostConnectionEnd::ApprovalWithdrawn {
            self.gui.send(HostNetToGuiMessage::ApprovalChanged { request: None });
        }
    }

    /// `locked` = 세션 끝 정리에서 도우미가 잠근 것을 확인했다(연결 태스크가 끝맺지 못한 경로는 false — 확인한 것이 없다).
    fn finish_connection(&mut self, conn_serial: u64, reason: RemoteSessionEndReason, path: Option<RemoteConnectionPath>, locked: bool, now_ms: u64) {
        let end_announced = self.ending_session.take_if(|ending| *ending == conn_serial).is_some();
        self.live_commands.remove(&conn_serial);
        self.viewer_wants_files.remove(&conn_serial);
        if let HostStateHome::LogonMemory(logon) = &mut self.home {
            if logon.current_session.as_ref().is_some_and(|watch| watch.conn_serial == conn_serial) {
                logon.current_session = None;
            }
        }
        match self.policy.on_connection_gone(conn_serial, now_ms) {
            HostConnectionEnd::Untracked => {}
            HostConnectionEnd::ApprovalWithdrawn => self.gui.send(HostNetToGuiMessage::ApprovalChanged { request: None }),
            HostConnectionEnd::SessionEnded(session) => {
                self.record_audit(
                    now_ms,
                    RemoteAuditEvent::SessionEnded {
                        name: session.name,
                        viewer_id: session.viewer_id,
                        permission: session.permission,
                        duration_ms: now_ms.saturating_sub(session.started_at_ms),
                        reason,
                        path: path.or(session.path),
                        locked,
                    },
                );
                if !end_announced {
                    self.gui.send(HostNetToGuiMessage::SessionChanged { session: None });
                }
            }
        }
    }

    fn on_incoming_connection(&mut self, incoming: Incoming) {
        let origin = match incoming.remote_addr() {
            IncomingAddr::Relay { endpoint_id, .. } => HostIncomingOrigin::ViaRelay(*endpoint_id.as_bytes()),
            _ => HostIncomingOrigin::DirectAddress,
        };
        // 방금 끝난 연결이 한도에 남아 있으면 곧바로 다시 붙는 기기가 거절된다 — 세기 전에 거둔다
        while let Some(joined) = self.connections.try_join_next_with_id() {
            self.on_connection_task_joined(joined);
        }
        let open_connections_of_device = self.open_connections.values().filter(|(device, _)| origin == HostIncomingOrigin::ViaRelay(*device)).count();
        match (self.policy.pre_handshake_verdict(origin, open_connections_of_device), origin) {
            (HostPreHandshakeVerdict::Handshake, HostIncomingOrigin::ViaRelay(device)) if self.connections.len() < HOST_CONCURRENT_CONNECTIONS_MAX => {
                self.next_conn_serial += 1;
                let ctx = HostConnectionContext {
                    conn_serial: self.next_conn_serial,
                    events: self.events_tx.clone(),
                    agent_launcher: self.setup.agent_launcher.clone(),
                    app_version: self.setup.app_version.clone(),
                    instance_pid: self.instance_pid.clone(),
                    state_files: self.state_dir().map(|store| HostSessionStateFiles { file_audit: store.file(HOST_FILE_AUDIT_FILE_NAME), display_restore: store.file(HOST_DISPLAY_RESTORE_FILE_NAME) }),
                    file_trash: self.file_trash(),
                    idle_disconnect_minutes: self.idle_disconnect_minutes.subscribe(),
                    display_restorer: self.setup.display_restorer.clone(),
                };
                let task = self.connections.spawn(serve_host_connection(ctx, incoming));
                self.open_connections.insert(task.id(), (device, self.next_conn_serial));
            }
            // 기기별 한도 또는 전체 한도. 뷰어는 이 거절을 "호스트가 이 기기를 모른다"로 읽는다 — 어느 기기가 몇 번 걸렸는지 남긴다
            (HostPreHandshakeVerdict::Handshake | HostPreHandshakeVerdict::RefuseOverDeviceLimit, HostIncomingOrigin::ViaRelay(device)) => {
                incoming.refuse();
                // 방금의 판정이 본 페어 목록이라 늘 있다
                if let Some(index) = self.policy.config().peer_index_of_key(&device) {
                    let peer = &self.policy.config().peers[index].peer;
                    self.audit.count_connection_limit_refusal(&peer.name, &peer.viewer_id, epoch_ms_now());
                }
            }
            (HostPreHandshakeVerdict::Refuse, _) => {
                incoming.refuse();
                self.audit.count_unknown_key_refusal(epoch_ms_now());
            }
            (HostPreHandshakeVerdict::Ignore, _) | (_, HostIncomingOrigin::DirectAddress) => incoming.ignore(),
        }
    }

    fn on_connection_task_joined(&mut self, joined: Result<(tokio::task::Id, ()), JoinError>) {
        let task = match &joined {
            Ok((task, ())) => *task,
            Err(e) => e.id(),
        };
        let open = self.open_connections.remove(&task);
        if let Err(e) = joined {
            eprintln!("remote-net: a connection task ended abnormally: {e}");
            // 그 태스크는 ConnectionFinished 를 보내지 못했다 — 쥐고 있던 승인 요청·세션을 여기서 치운다
            if let Some((_, conn_serial)) = open {
                self.finish_connection(conn_serial, RemoteSessionEndReason::ConnectionLost, None, false, epoch_ms_now());
            }
        }
    }

    fn on_host_event(&mut self, event: HostEvent) {
        let now_ms = epoch_ms_now();
        match event {
            HostEvent::Authenticated { viewer, paired } => {
                let is_paired = self.policy.config().peer_index_of_key(&viewer).is_some();
                if !is_paired {
                    self.audit.count_unknown_key_refusal(now_ms);
                }
                // 연결 태스크가 그 사이 끝났으면 답을 받을 곳이 없다
                let _connection_gone = paired.send(is_paired);
            }
            // 엔드포인트를 닫으며 중단시킨 연결 태스크가 그 직전에 넣어 둔 Hello. 답을 받을 쪽이 없는 연결에 승인 요청을 만들면
            // ConnectionFinished 가 영영 오지 않아, 그 요청(허용을 누르면 세션)이 남는다
            HostEvent::Hello { commands, .. } if commands.is_closed() => {}
            HostEvent::Hello { conn_serial, viewer, want, want_files, screen_codec, commands } => match self.policy.on_hello(conn_serial, &viewer, want, host_can_serve_viewer(screen_codec, self.setup.host_has_h264), now_ms) {
                HostHelloOutcome::NotPaired => {
                    self.audit.count_unknown_key_refusal(now_ms);
                    let _connection_gone = commands.send(HostConnCommand::CloseSilently);
                }
                HostHelloOutcome::Denied(reason) => {
                    // 무인 PC 라 토스트는 띄우지 않는다 — 접속 기록에만 남긴다(앞에 사람이 있다면 거절당한 뷰어 쪽이다)
                    if reason == RemoteDeniedReason::PeerOutdated {
                        if let Some(index) = self.policy.config().peer_index_of_key(&viewer) {
                            let peer = &self.policy.config().peers[index].peer;
                            let event = RemoteAuditEvent::PeerOutdatedRefused { name: peer.name.clone(), viewer_id: peer.viewer_id.clone() };
                            self.record_audit(now_ms, event);
                        }
                    }
                    let _connection_gone = commands.send(HostConnCommand::Deny(reason));
                }
                HostHelloOutcome::AskGui(request) => {
                    self.live_commands.insert(conn_serial, commands);
                    self.viewer_wants_files.insert(conn_serial, want_files);
                    let (events, request_id) = (self.events_tx.clone(), request.request_id.clone());
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(APPROVAL_TIMEOUT_MS)).await;
                        // 코어가 끝났으면 승인할 것도 없다
                        let _core_gone = events.send(HostEvent::ApprovalExpired { request_id });
                    });
                    self.gui.send(HostNetToGuiMessage::ApprovalChanged { request: Some(request) });
                }
                // 승인 창도 알림도 없다 — GUI 에는 세션이 섰다는 것만 간다
                HostHelloOutcome::AutoGranted(session) => {
                    self.live_commands.insert(conn_serial, commands);
                    self.viewer_wants_files.insert(conn_serial, want_files);
                    self.start_granted_session(conn_serial, session, true, now_ms);
                }
            },
            HostEvent::PathChanged { conn_serial, path } => {
                if let Some(session) = self.policy.note_session_path(conn_serial, path) {
                    self.gui.send(HostNetToGuiMessage::SessionChanged { session: Some(session) });
                }
            }
            HostEvent::DisplayModeChanged { conn_serial, change } => {
                if let Some(session) = self.policy.note_session_display_mode(conn_serial, change) {
                    self.record_audit(now_ms, RemoteAuditEvent::DisplayModeChanged { name: session.name.clone(), viewer_id: session.viewer_id.clone(), from: change.from, to: change.to });
                    self.gui.send(HostNetToGuiMessage::SessionChanged { session: Some(session) });
                }
            }
            HostEvent::ConnectionFinished { conn_serial, reason, path, locked } => self.finish_connection(conn_serial, reason, path, locked, now_ms),
            // 로그온 모드만 — 서비스는 이 알림으로 인계 성패를 가른다. 사용자 GUI 는 세션 끝 알림에 접속 기록을 다시 읽는데 그 줄(`SessionEnded`)은
            // 정리 뒤에 적히므로 지금처럼 `ConnectionFinished` 에서 알린다
            HostEvent::SessionEnding { conn_serial } => {
                let in_session = self.policy.live_connections().contains(&HostLiveConnection::InSession { conn_serial });
                if in_session && matches!(self.home, HostStateHome::LogonMemory(_)) {
                    self.ending_session = Some(conn_serial);
                    self.gui.send(HostNetToGuiMessage::SessionChanged { session: None });
                }
            }
            HostEvent::ApprovalExpired { request_id } => {
                if let Some(conn_serial) = self.policy.on_approval_expired(&request_id, now_ms) {
                    self.command_connection(conn_serial, HostConnCommand::Deny(RemoteDeniedReason::Timeout));
                    self.live_commands.remove(&conn_serial);
                    self.gui.send(HostNetToGuiMessage::ApprovalChanged { request: None });
                }
            }
        }
    }

    fn status_now(&self) -> RemoteHostStatus {
        let enabled = self.policy.config().enabled;
        let relay_configured = !self.effective_relay_urls().is_empty();
        let (relay, relay_failure, public_address_known) = match &self.endpoint {
            Some(endpoint) => {
                let statuses = endpoint.home_relay_status().get();
                let (relay, failure) = if statuses.iter().any(|status| status.is_connected()) {
                    (RemoteRelayState::Connected, None)
                } else if statuses.iter().any(|status| status.auth_denied_reason().is_some()) {
                    (RemoteRelayState::Failed, Some(RemoteHostListenFailure::RelayRefused))
                } else if statuses.iter().any(|status| status.last_error().is_some()) || self.endpoint_opened_at.is_some_and(|at| at.elapsed() >= Duration::from_millis(HOST_RELAY_CONNECT_PATIENCE_MS)) {
                    (RemoteRelayState::Failed, Some(RemoteHostListenFailure::RelayUnreachable))
                } else {
                    (RemoteRelayState::Connecting, None)
                };
                (relay, failure, endpoint.addr().ip_addrs().any(|addr| is_public_ip_address(addr.ip())))
            }
            None if !relay_configured => (RemoteRelayState::NotConfigured, None, false),
            // 켜져 있는데 엔드포인트가 없다 = 열다가 실패했다(사유는 listen_failure)
            None if enabled => (RemoteRelayState::Failed, None, false),
            // 꺼져 있을 때를 가리키는 값이 없다 — 화면은 꺼져 있으면 이 값을 보이지 않는다
            None => (RemoteRelayState::Connecting, None, false),
        };
        RemoteHostStatus {
            enabled,
            listening: relay == RemoteRelayState::Connected,
            relay,
            public_address_known,
            // 끝났다고 알린 세션을 상태로 되살리면 서비스가 다시 "세션 중"으로 본다
            session: self.policy.session().filter(|_| self.ending_session.is_none()).cloned(),
            pending_approval: self.policy.pending_approval().cloned(),
            error: if self.state_store_unusable { Some(RemoteHostListenFailure::StateStoreUnusable) } else { self.listen_failure.or(relay_failure) },
        }
    }

    fn emit_status_if_changed(&mut self) {
        let status = self.status_now();
        if self.last_status.as_ref() != Some(&status) {
            self.last_status = Some(status.clone());
            self.gui.send(HostNetToGuiMessage::StatusChanged { status });
        }
    }

    /// 릴레이 설정에 넣는 `access.allowlist` 한 줄 — 이 PC 와 등록한 기기 전부(iroh-relay 는 EndpointId 를 16진수로 읽는다).
    fn host_address(&self) -> RemoteHostAddress {
        let relay_urls = self.effective_relay_urls();
        let Some(endpoint_id) = self.host_endpoint_id.filter(|_| !relay_urls.is_empty()) else { return RemoteHostAddress { address: None, allowlist_line: None } };
        let peer_ids = self.policy.config().peers.iter().filter_map(|record| decode_viewer_id(&record.peer.viewer_id).ok());
        let quoted: Vec<String> = std::iter::once(endpoint_id).chain(peer_ids).map(|id| format!("\"{}\"", hex_of_endpoint_id(&id))).collect();
        RemoteHostAddress {
            address: encode_host_address(&DecodedHostAddress { endpoint_id, relay_urls }).ok(),
            allowlist_line: Some(format!("access.allowlist = [{}]", quoted.join(", "))),
        }
    }

    async fn answer_gui_request(&mut self, request: HostControlRequest) -> Result<HostControlReply, HostControlFailure> {
        let now_ms = epoch_ms_now();
        match request {
            HostControlRequest::Status => Ok(HostControlReply::Status { status: self.status_now() }),
            HostControlRequest::ConfigGet => Ok(HostControlReply::Config { config: RemoteHostConfig { relay_urls: self.policy.config().relay_urls.clone(), idle_disconnect_minutes: self.policy.config().idle_disconnect_minutes, port_mapping: self.policy.config().port_mapping } }),
            HostControlRequest::Address => Ok(HostControlReply::Address { address: self.host_address() }),
            HostControlRequest::Peers => Ok(HostControlReply::Peers { peers: self.policy.peers() }),
            HostControlRequest::AuditTail { limit } => match self.audit.tail(limit as usize, now_ms) {
                Ok(entries) => Ok(HostControlReply::Audit { entries }),
                Err(e) => {
                    eprintln!("remote-net: {} could not be read: {e}", self.state_file_label(HOST_AUDIT_FILE_NAME));
                    Err(host_io_failure(HOST_AUDIT_FILE_NAME))
                }
            },
            HostControlRequest::SessionDecide { request_id, decision, remember } => {
                let outcome = self.policy.on_gui_decision(&request_id, decision, remember, now_ms)?;
                self.gui.send(HostNetToGuiMessage::ApprovalChanged { request: None });
                match outcome {
                    HostApprovalOutcome::Rejected { conn_serial } => {
                        self.command_connection(conn_serial, HostConnCommand::Deny(RemoteDeniedReason::Rejected));
                        self.live_commands.remove(&conn_serial);
                    }
                    HostApprovalOutcome::Granted { conn_serial, session, remembered } => {
                        // 바로 접속을 켠 것도 설정 변경이다 — 설정에서 켠 것과 같은 줄로 남긴다
                        if remembered {
                            let event = RemoteAuditEvent::PeerUpdated { name: session.name.clone(), viewer_id: session.viewer_id.clone(), allow_control: true, auto_approve: true };
                            self.record_audit(now_ms, event);
                        }
                        self.start_granted_session(conn_serial, session, false, now_ms);
                    }
                }
                Ok(HostControlReply::Done)
            }
            HostControlRequest::SessionStop { session_id } => {
                // 늦은 클릭이 그 사이 새로 붙은 세션을 끊지 않게 id 가 같을 때만
                let live = self.policy.session().filter(|session| session.session_id == session_id).and_then(|session| self.policy.live_connection_of_viewer(&session.viewer_id));
                if let Some(HostLiveConnection::InSession { conn_serial }) = live {
                    self.command_connection(conn_serial, HostConnCommand::End(RemoteSessionEndReason::HostStopped));
                }
                Ok(HostControlReply::Done)
            }
            // 내리는 변경이라 잠금을 보지 않는다(§5.7). GUI 의 세션 줄은 곧바로 보기로 바뀌고, 입력 · 클립보드 · 파일은 연결 태스크가 막는다
            HostControlRequest::SessionDowngrade { session_id } => {
                if let Some((conn_serial, session)) = self.policy.downgrade_session(&session_id) {
                    self.record_audit(now_ms, RemoteAuditEvent::SessionDowngraded { name: session.name.clone(), viewer_id: session.viewer_id.clone() });
                    self.command_connection(conn_serial, HostConnCommand::DowngradeToView);
                    self.gui.send(HostNetToGuiMessage::SessionChanged { session: Some(session) });
                }
                Ok(HostControlReply::Done)
            }
            HostControlRequest::ConfigSet { .. } | HostControlRequest::PeerAdd { .. } | HostControlRequest::PeerUpdate { .. } | HostControlRequest::PeerRemove { .. } => {
                self.apply_config_request(&request, now_ms).await
            }
            // 끝내는 것은 serve 가 이 답을 보낸 뒤에 한다 — 진행 중 세션은 `Bye { hostHandover }` 로 끝난다(remote-logon-screen §4.4)
            HostControlRequest::ExitForLogonHandover => Ok(HostControlReply::Done),
            HostControlRequest::LockNextSessionOnEnd => {
                let live = self.policy.session().and_then(|session| self.policy.live_connection_of_viewer(&session.viewer_id));
                match live {
                    Some(HostLiveConnection::InSession { conn_serial }) => self.command_connection(conn_serial, HostConnCommand::LockOnEnd),
                    _ => self.lock_next_session_on_end = true,
                }
                Ok(HostControlReply::Done)
            }
            HostControlRequest::Unknown => Err(HostControlFailure { code: HostControlFailureCode::Unsupported, target: None }),
        }
    }

    /// 로그온 모드에서만 거절할 수 있다: 기기당 한 시간 6세션(remote-logon-screen §4.6). 통과하면 사용자 데스크톱에 닿는지 보기 시작한다.
    fn logon_screen_session_may_start(&mut self, conn_serial: u64, session: &RemoteHostSession, now_ms: u64) -> bool {
        let HostStateHome::LogonMemory(logon) = &mut self.home else { return true };
        // 승인한 기기라 ID 가 늘 읽힌다 — 못 읽으면 셀 수 없으므로 받지 않는다
        let Ok(viewer) = decode_viewer_id(&session.viewer_id) else { return false };
        if !logon.session_limiter.try_start_session(&viewer, now_ms) {
            return false;
        }
        logon.current_session = Some(HostLogonSessionWatch { conn_serial, started_at_ms: now_ms, reached_user_desktop: false });
        true
    }

    /// 상태 폴링(1초)마다 부른다. 끝내는 명령은 한 번만 보낸다 — 끝남은 `ConnectionFinished` 로 따로 온다.
    fn end_logon_screen_session_if_overdue(&mut self, now_ms: u64) {
        let HostStateHome::LogonMemory(logon) = &mut self.home else { return };
        let Some(watch) = logon.current_session.take_if(|watch| logon_screen_session_overdue(watch.started_at_ms, watch.reached_user_desktop, now_ms)) else { return };
        eprintln!("remote-net: logon screen session {} did not reach a user desktop in time, ending it", watch.conn_serial);
        self.command_connection(watch.conn_serial, HostConnCommand::End(RemoteSessionEndReason::HostStopped));
    }

    /// 돌려주는 값이 있으면 받기를 끝낸다 — 그 사유로 진행 중 세션에 `Bye` 를 보내고 프로세스가 끝난다.
    fn on_logon_service_message(&mut self, message: LogonServiceToNetMessage) -> Option<RemoteSessionEndReason> {
        let HostStateHome::LogonMemory(logon) = &mut self.home else { return None };
        match message {
            LogonServiceToNetMessage::LogonBootstrap { .. } => eprintln!("remote-net: the logon service sent a second LogonBootstrap, ignoring it"),
            LogonServiceToNetMessage::LogonAgentPipe { number, pipe } => logon.agent_pipes.answer(number, pipe),
            LogonServiceToNetMessage::LogonStopReceiving { reason } => return Some(reason),
            LogonServiceToNetMessage::LogonUserDesktopReached => {
                if let Some(watch) = &mut logon.current_session {
                    watch.reached_user_desktop = true;
                }
            }
        }
        None
    }

    fn start_granted_session(&mut self, conn_serial: u64, session: RemoteHostSession, auto_approved: bool, now_ms: u64) {
        if !self.logon_screen_session_may_start(conn_serial, &session, now_ms) {
            eprintln!("remote-net: device {} ({}) is over its logon screen sessions this hour, refusing", session.name, session.viewer_id);
            // 아직 Grant 를 보내지 않았다 — 연결 태스크는 승인 대기에 있어 거절로 끝난다. 시작 기록이 없으니 끝 기록도 남지 않는다
            self.deny_pending_connection(conn_serial, RemoteDeniedReason::Rejected);
            return;
        }
        // 마지막 접속 시각 · 제어 허용 이력 · 바로 접속. 못 써도 승인은 유효하다 — 세션을 막을 이유가 못 된다
        if let Some(store) = self.state_dir() {
            if let Err(e) = store.save_config(self.policy.config()) {
                eprintln!("remote-net: {} could not be written: {e}", store.file(HOST_CONFIG_FILE_NAME).display());
            }
        }
        // 연결 태스크(`host_session`)도 같은 함수 · 같은 값으로 `HelloAck.files` 를 정한다
        let files = host_session_allows_files(session.permission, self.viewer_wants_files.get(&conn_serial).copied().unwrap_or(false), self.state_dir().is_none());
        let event = RemoteAuditEvent::SessionStarted { name: session.name.clone(), viewer_id: session.viewer_id.clone(), permission: session.permission, auto_approved, files };
        self.record_audit(now_ms, event);
        self.command_connection(conn_serial, HostConnCommand::Grant { session: session.clone(), auto_approved });
        if std::mem::take(&mut self.lock_next_session_on_end) {
            self.command_connection(conn_serial, HostConnCommand::LockOnEnd);
        }
        self.gui.send(HostNetToGuiMessage::SessionChanged { session: Some(session) });
    }

    async fn apply_config_request(&mut self, request: &HostControlRequest, now_ms: u64) -> Result<HostControlReply, HostControlFailure> {
        if self.state_store_unusable {
            return Err(host_io_failure(HOST_CONFIG_FILE_NAME));
        }
        // 로그온 모드의 정본은 서비스의 사본이다 — 여기서 바꾼 것은 저장할 곳도 이어받을 곳도 없다
        let Some(store) = self.state_dir() else { return Err(HostControlFailure { code: HostControlFailureCode::Unsupported, target: None }) };
        let plan = self.policy.plan_config_request(request, now_ms)?;
        // 디스크가 먼저다 — 저장하지 못한 변경을 메모리에만 두면 재시작 뒤 조용히 되돌아간다
        if let Err(e) = store.save_config(&plan.config) {
            eprintln!("remote-net: {} could not be written: {e}", store.file(HOST_CONFIG_FILE_NAME).display());
            return Err(host_io_failure(HOST_CONFIG_FILE_NAME));
        }
        self.policy.commit_config(plan.config);
        self.idle_disconnect_minutes.send_replace(self.policy.config().idle_disconnect_minutes);
        for event in plan.audit {
            self.record_audit(now_ms, event);
        }
        if let Some((viewer_id, reason)) = plan.disconnects {
            match self.policy.live_connection_of_viewer(&viewer_id) {
                Some(HostLiveConnection::AwaitingApproval { conn_serial }) => self.deny_pending_connection(conn_serial, RemoteDeniedReason::Rejected),
                Some(HostLiveConnection::InSession { conn_serial }) => self.command_connection(conn_serial, HostConnCommand::End(reason)),
                None => {}
            }
        }
        match plan.endpoint {
            HostEndpointChange::Keep => {}
            HostEndpointChange::Open => self.open_endpoint().await,
            HostEndpointChange::Close => self.close_endpoint(RemoteSessionEndReason::HostDisabled).await,
            HostEndpointChange::Rebind => {
                self.close_endpoint(RemoteSessionEndReason::HostStopped).await;
                self.open_endpoint().await;
            }
        }
        Ok(plan.reply)
    }

    /// 돌려주는 값은 진행 중 세션에 보낼 `Bye` 의 사유 — GUI 가 떠났으면 `hostShutdown`, 인계면 `hostHandover`, 로그온 모드에서
    /// 서비스가 받기를 멈추게 했으면 그 사유.
    async fn serve(&mut self, mut gui_requests: mpsc::Receiver<GuiToHostNetMessage>) -> RemoteSessionEndReason {
        // 지난 실행이 세션 도중에 죽어(net 까지) 되돌리지 못한 해상도(§8-N) — 접속을 받기 전에 되돌린다. 켜져 있지 않아도 한다
        if let Some(store) = self.state_dir() {
            restore_displays_from_leftover_file(store.file(HOST_DISPLAY_RESTORE_FILE_NAME), self.setup.display_restorer.clone()).await;
        }
        if self.policy.config().enabled && !self.state_store_unusable {
            self.open_endpoint().await;
        }
        let mut status_poll = tokio::time::interval(Duration::from_millis(HOST_STATUS_POLL_MS));
        loop {
            tokio::select! {
                request = gui_requests.recv() => {
                    // stdin EOF = GUI 가 끝났다 → 정상 종료
                    let Some(GuiToHostNetMessage { id, request }) = request else { break RemoteSessionEndReason::HostShutdown };
                    let hands_over = matches!(request, HostControlRequest::ExitForLogonHandover);
                    let result = self.answer_gui_request(request).await;
                    self.gui.send(HostNetToGuiMessage::Response { id, result });
                    if hands_over {
                        break RemoteSessionEndReason::HostHandover;
                    }
                }
                message = next_logon_service_message(&mut self.logon_service_messages) => {
                    if let Some(reason) = self.on_logon_service_message(message) {
                        break reason;
                    }
                }
                incoming = next_incoming_connection(&self.endpoint) => match incoming {
                    Some(incoming) => self.on_incoming_connection(incoming),
                    None => {
                        eprintln!("remote-net: endpoint stopped accepting connections");
                        self.endpoint = None;
                        self.listen_failure = Some(RemoteHostListenFailure::EndpointBindFailed);
                    }
                },
                Some(event) = self.events_rx.recv() => self.on_host_event(event),
                Some(joined) = self.connections.join_next_with_id(), if !self.connections.is_empty() => self.on_connection_task_joined(joined),
                _ = status_poll.tick() => {
                    let now_ms = epoch_ms_now();
                    if self.audit.refusal_counts_are_due(now_ms) {
                        if let Err(e) = self.audit.flush_refusal_counts(now_ms) {
                            eprintln!("remote-net: {} could not be written: {e}", self.state_file_label(HOST_AUDIT_FILE_NAME));
                        }
                    }
                    self.end_logon_screen_session_if_overdue(now_ms);
                }
            }
            self.emit_status_if_changed();
        }
    }

    async fn shut_down(mut self, end_reason: RemoteSessionEndReason) {
        self.policy.set_gui_attached(false);
        self.close_endpoint(end_reason).await;
        if let Err(e) = self.audit.flush_refusal_counts(epoch_ms_now()) {
            eprintln!("remote-net: {} could not be written: {e}", self.state_file_label(HOST_AUDIT_FILE_NAME));
        }
        let instance_pid = self.instance_pid.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(instance_pid) = instance_pid {
            if let Err(e) = instance_pid.release() {
                eprintln!("remote-net: {} could not be removed: {e}", self.state_file_label(HOST_PID_FILE_NAME));
            }
        }
    }
}

/// 두 모드의 끝까지: 서비스가 끝나면 세션을 끝내고 도우미 정리를 기다린 뒤 GUI(서비스)로 남은 것을 내보낸다.
async fn serve_host_runtime(mut runtime: HostRuntime, requests: mpsc::Receiver<GuiToHostNetMessage>, writer_done: tokio::task::JoinHandle<()>) -> i32 {
    let end_reason = runtime.serve(requests).await;
    // shut_down 이 runtime(= 마지막 HostGuiSender)을 놓으면 쓰기 태스크가 남은 것을 내보내고 끝난다
    runtime.shut_down(end_reason).await;
    if let Err(e) = writer_done.await {
        eprintln!("remote-net: GUI writer task ended abnormally: {e}");
    }
    REMOTE_NET_EXIT_OK
}

fn exit_code_of_link_failure(e: &LocalLinkOpenError) -> i32 {
    if matches!(e, LocalLinkOpenError::Version(_)) {
        REMOTE_NET_EXIT_VERSION_MISMATCH
    } else {
        REMOTE_NET_EXIT_FAILURE
    }
}

/// `--host` 모드. `gui_reader` 가 끝나면(자식 모드의 stdin EOF) 세션을 끝내고 도우미 정리를 기다린 뒤 돌아온다.
pub async fn run_host_net<R, W>(options: HostNetOptions, gui_reader: R, gui_writer: W) -> i32
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let gui_link = match open_host_gui_link(gui_reader, gui_writer, &options.app_version).await {
        Ok(gui_link) => gui_link,
        Err(e) => {
            eprintln!("remote-net: GUI control link did not open: {e}");
            return exit_code_of_link_failure(&e);
        }
    };
    let HostGuiLink { requests, sender, writer_done } = gui_link;
    serve_host_runtime(HostRuntime::start(options, sender), requests, writer_done).await
}

/// `--host --logon-mode`(remote-logon-screen §4.1). 링크의 첫 프레임 `Version` 다음이 시작 프레임 `LogonBootstrap` 이고, 그 뒤로는
/// GUI 계약과 서비스 메시지가 같은 stdio 에 섞여 흐른다. 디스크에 아무것도 쓰지 않는다. 서비스가 받기를 멈추게 하거나(`LogonStopReceiving`)
/// stdin 이 닫히면 세션을 끝내고 돌아온다.
pub async fn run_logon_host_net<R, W>(options: HostLogonNetOptions, service_reader: R, service_writer: W) -> i32
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let (link, mut service_messages) = match open_logon_service_link(service_reader, service_writer, &options.app_version).await {
        Ok(opened) => opened,
        Err(e) => {
            eprintln!("remote-net: logon service link did not open: {e}");
            return exit_code_of_link_failure(&e);
        }
    };
    let (host_secret_key, config) = match service_messages.recv().await {
        Some(LogonServiceToNetMessage::LogonBootstrap { host_secret_key, relay_urls, peers }) => match host_logon_state_from_bootstrap(host_secret_key.expose(), relay_urls, peers) {
            Ok(state) => state,
            Err(e) => {
                eprintln!("remote-net: {e}");
                return REMOTE_NET_EXIT_FAILURE;
            }
        },
        Some(other) => {
            eprintln!("remote-net: the logon service sent {other:?} before LogonBootstrap");
            return REMOTE_NET_EXIT_FAILURE;
        }
        None => {
            eprintln!("remote-net: the logon service link closed before LogonBootstrap");
            return REMOTE_NET_EXIT_FAILURE;
        }
    };
    let HostGuiLink { requests, sender, writer_done } = link;
    let agent_pipes = HostLogonAgentPipes::default();
    let setup = HostRuntimeSetup {
        app_version: options.app_version,
        agent_launcher: logon_service_agent_launcher(sender.clone(), agent_pipes.clone()),
        // 부르지 않는다 — 로그온 화면 세션에는 복구 파일이 없고(`HostConnectionContext.state_files`) 해상도 바꾸기도 받지 않는다
        display_restorer: Arc::new(|path: &Path| Err(io::Error::other(format!("logon mode restores no display modes ({})", path.display())))),
        host_has_h264: HOST_HAS_H264,
        #[cfg(feature = "local-test-relay")]
        relay_override: options.relay_override,
        #[cfg(feature = "local-test-relay")]
        file_trash_override: None,
    };
    serve_host_runtime(HostRuntime::start_logon(setup, host_secret_key, config, agent_pipes, service_messages, sender), requests, writer_done).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_peers::scratch_state_dir;
    use gpv_remote_core::host_config_file::HostPeerRecord;
    use gpv_remote_core::host_address::encode_viewer_id;
    use gpv_remote_core::host_control_messages::{RemoteApprovalDecision, RemoteHostPeer};
    use gpv_remote_core::wire::RemotePermission;

    const DESK: [u8; ENDPOINT_ID_BYTES] = [1u8; ENDPOINT_ID_BYTES];

    /// 기기 "desk" 하나가 등록된, 엔드포인트를 열지 않은 런타임. 같이 돌려주는 것은 GUI 링크의 반대쪽 끝 — 놓으면 GUI 가 떠난 것이 된다.
    async fn runtime_with_one_peer(label: &str) -> (HostRuntime, PathBuf, impl Sized) {
        let dir = scratch_state_dir(label);
        let peer = RemoteHostPeer { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control: true, added_at_ms: 1, last_connected_at_ms: None, auto_approve: false, logon_access: false };
        HostStateDir::new(dir.clone()).save_config(&HostConfigFile { enabled: false, relay_urls: vec![], peers: vec![HostPeerRecord { peer, control_granted_before: false }], idle_disconnect_minutes: 0, port_mapping: false }).unwrap();
        let (mut gui_to_net, net_reader) = tokio::io::duplex(64 * 1024);
        let (net_writer, mut net_to_gui) = tokio::io::duplex(64 * 1024);
        let (gui_link, gui_side) = tokio::join!(open_host_gui_link(net_reader, net_writer, "test"), crate::remote_frame_io::open_local_link(&mut net_to_gui, &mut gui_to_net, "test"));
        gui_side.unwrap();
        let options = HostNetOptions {
            app_version: "test".into(),
            state_dir: dir.clone(),
            agent_launcher: Arc::new(|| Box::pin(std::future::ready(Err(std::io::Error::other("no agent in this test"))))),
            display_restorer: Arc::new(|_| Err(std::io::Error::other("no agent in this test"))),
            #[cfg(feature = "local-test-relay")]
            relay_override: None,
            #[cfg(feature = "local-test-relay")]
            file_trash_override: None,
            #[cfg(feature = "local-test-relay")]
            host_has_h264_override: None,
        };
        (HostRuntime::start(options, gui_link.unwrap().sender), dir, (gui_to_net, net_to_gui))
    }

    #[tokio::test]
    async fn a_hello_from_a_connection_that_is_already_gone_raises_no_approval() {
        let (mut runtime, dir, _gui) = runtime_with_one_peer("gone-hello").await;
        // 엔드포인트를 닫으며 중단시킨 연결 태스크가 그 직전에 큐에 넣은 Hello — 답을 받을 쪽이 이미 없다
        let (commands, receiver) = mpsc::unbounded_channel();
        drop(receiver);
        runtime.on_host_event(HostEvent::Hello { conn_serial: 1, viewer: DESK, want: RemotePermission::View, want_files: false, screen_codec: true, commands });
        assert!(runtime.policy.pending_approval().is_none(), "사라진 연결이 승인 요청을 남겼다");
        assert!(runtime.live_commands.is_empty());

        // 살아 있는 연결의 Hello 는 그대로 승인 요청이 된다
        let (commands, _alive) = mpsc::unbounded_channel();
        runtime.on_host_event(HostEvent::Hello { conn_serial: 2, viewer: DESK, want: RemotePermission::View, want_files: false, screen_codec: true, commands });
        assert!(runtime.policy.pending_approval().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn an_auto_approve_hello_grants_the_connection_and_records_it_as_auto_approved() {
        let (mut runtime, dir, _gui) = runtime_with_one_peer("auto-approve").await;
        let turn_on = HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control: true, auto_approve: true, logon_access: None };
        runtime.apply_config_request(&turn_on, epoch_ms_now()).await.unwrap();
        let (commands, mut receiver) = mpsc::unbounded_channel();
        runtime.on_host_event(HostEvent::Hello { conn_serial: 3, viewer: DESK, want: RemotePermission::Control, want_files: true, screen_codec: true, commands });
        assert!(runtime.policy.pending_approval().is_none());
        match receiver.try_recv() {
            // 연결 태스크가 HelloAck.auto_approved 로 뷰어에 알린다(자동 재접속의 근거)
            Ok(HostConnCommand::Grant { session, auto_approved }) => assert!(session.permission == RemotePermission::Control && auto_approved),
            _ => panic!("바로 접속 기기의 연결은 곧바로 Grant 를 받아야 한다"),
        }
        let audit = runtime.audit.tail(10, epoch_ms_now()).unwrap();
        assert!(audit.iter().any(|entry| matches!(&entry.event, RemoteAuditEvent::SessionStarted { auto_approved: true, permission: RemotePermission::Control, files: true, .. })), "{audit:?}");
        // 마지막 접속 시각이 디스크에도 남는다
        assert!(HostStateDir::new(dir.clone()).load_config().unwrap().peers[0].peer.last_connected_at_ms.is_some());
        runtime.finish_connection(3, RemoteSessionEndReason::ViewerLeft, None, false, epoch_ms_now());

        // 바로 접속을 끈 뒤 승인 창으로 선 세션은 auto_approved = false — 뷰어가 다음 끊김부터 다시 붙지 않는다
        let turn_off = HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control: true, auto_approve: false, logon_access: None };
        runtime.apply_config_request(&turn_off, epoch_ms_now()).await.unwrap();
        let (commands, mut receiver) = mpsc::unbounded_channel();
        runtime.on_host_event(HostEvent::Hello { conn_serial: 4, viewer: DESK, want: RemotePermission::Control, want_files: true, screen_codec: true, commands });
        let request_id = runtime.policy.pending_approval().expect("바로 접속을 끄면 승인 요청이 떠야 한다").request_id.clone();
        let decide = HostControlRequest::SessionDecide { request_id, decision: RemoteApprovalDecision::Control, remember: false };
        runtime.answer_gui_request(decide).await.unwrap();
        assert!(matches!(receiver.try_recv(), Ok(HostConnCommand::Grant { auto_approved: false, .. })));
        runtime.finish_connection(4, RemoteSessionEndReason::ViewerLeft, None, false, epoch_ms_now());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_connection_task_that_ends_abnormally_releases_what_it_held() {
        let (mut runtime, dir, _gui) = runtime_with_one_peer("task-died").await;
        // 승인 요청까지 간 연결의 태스크가 ConnectionFinished 를 보내지 못하고 끝났다(중단 · panic)
        let task = runtime.connections.spawn(std::future::pending());
        runtime.open_connections.insert(task.id(), (DESK, 7));
        let (commands, _alive) = mpsc::unbounded_channel();
        runtime.on_host_event(HostEvent::Hello { conn_serial: 7, viewer: DESK, want: RemotePermission::View, want_files: false, screen_codec: true, commands });
        assert!(runtime.policy.pending_approval().is_some());
        task.abort();
        let joined = runtime.connections.join_next_with_id().await.expect("the aborted task is still in the set");
        runtime.on_connection_task_joined(joined);
        assert!(runtime.policy.pending_approval().is_none(), "비정상으로 끝난 연결의 승인 요청이 남았다");
        assert!(runtime.open_connections.is_empty() && runtime.live_commands.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 로그온 모드 런타임 — 시작 프레임에 "desk" 가 바로 접속으로 담겼다. 같이 돌려주는 것은 서비스 쪽 끝.
    async fn logon_runtime_with_desk() -> (HostRuntime, impl Sized) {
        let (mut service_to_net, net_reader) = tokio::io::duplex(64 * 1024);
        let (net_writer, mut net_to_service) = tokio::io::duplex(64 * 1024);
        let (opened, service_side) = tokio::join!(open_logon_service_link(net_reader, net_writer, "test"), crate::remote_frame_io::open_local_link(&mut net_to_service, &mut service_to_net, "test"));
        service_side.unwrap();
        let (link, service_messages) = opened.unwrap();
        let peer = RemoteHostPeer { viewer_id: encode_viewer_id(&DESK), name: "desk".into(), allow_control: true, added_at_ms: 1, last_connected_at_ms: None, auto_approve: true, logon_access: true };
        let config = HostConfigFile { enabled: true, relay_urls: vec![], peers: vec![HostPeerRecord { peer, control_granted_before: true }], idle_disconnect_minutes: 0, port_mapping: false };
        let setup = HostRuntimeSetup {
            app_version: "test".into(),
            agent_launcher: Arc::new(|| Box::pin(std::future::ready(Err(std::io::Error::other("no agent in this test"))))),
            display_restorer: Arc::new(|_| Err(std::io::Error::other("no agent in this test"))),
            host_has_h264: HOST_HAS_H264,
            #[cfg(feature = "local-test-relay")]
            relay_override: None,
            #[cfg(feature = "local-test-relay")]
            file_trash_override: None,
        };
        let runtime = HostRuntime::start_logon(setup, SecretKey::from_bytes(&[9u8; 32]), config, HostLogonAgentPipes::default(), service_messages, link.sender);
        (runtime, (service_to_net, net_to_service, link.requests))
    }

    /// Hello 하나를 넣고 연결 태스크가 받은 첫 명령을 돌려준다.
    fn logon_hello(runtime: &mut HostRuntime, conn_serial: u64) -> (Option<HostConnCommand>, mpsc::UnboundedReceiver<HostConnCommand>) {
        let (commands, mut receiver) = mpsc::unbounded_channel();
        runtime.on_host_event(HostEvent::Hello { conn_serial, viewer: DESK, want: RemotePermission::Control, want_files: true, screen_codec: true, commands });
        (receiver.try_recv().ok(), receiver)
    }

    #[tokio::test]
    async fn a_logon_screen_device_gets_six_sessions_an_hour_and_no_more() {
        let (mut runtime, _service) = logon_runtime_with_desk().await;
        assert!(runtime.state_dir().is_none(), "로그온 모드에는 상태 폴더가 없다");
        for conn_serial in 1..=6u64 {
            let (first, _receiver) = logon_hello(&mut runtime, conn_serial);
            assert!(matches!(first, Some(HostConnCommand::Grant { auto_approved: true, .. })), "{conn_serial}번째 세션");
            runtime.finish_connection(conn_serial, RemoteSessionEndReason::ViewerLeft, None, false, epoch_ms_now());
        }
        let (first, _receiver) = logon_hello(&mut runtime, 7);
        assert!(matches!(first, Some(HostConnCommand::Deny(RemoteDeniedReason::Rejected))), "일곱 번째는 거절");
        assert!(runtime.policy.session().is_none() && runtime.live_commands.is_empty(), "거절한 시도가 세션을 남겼다");
        // 설정을 바꾸는 요청은 받지 않는다 — 저장할 디스크가 없다
        let rename = HostControlRequest::PeerUpdate { viewer_id: encode_viewer_id(&DESK), name: "x".into(), allow_control: true, auto_approve: true, logon_access: None };
        assert_eq!(runtime.apply_config_request(&rename, epoch_ms_now()).await.unwrap_err().code, HostControlFailureCode::Unsupported);
    }

    #[tokio::test]
    async fn a_logon_screen_session_that_never_reaches_a_user_desktop_ends_after_fifteen_minutes() {
        use crate::host_logon_screen_limits::LOGON_SCREEN_MAX_UNREACHED_MS;
        let (mut runtime, _service) = logon_runtime_with_desk().await;
        let t0 = epoch_ms_now();
        let (first, mut receiver) = logon_hello(&mut runtime, 1);
        assert!(matches!(first, Some(HostConnCommand::Grant { .. })));
        runtime.end_logon_screen_session_if_overdue(t0 + LOGON_SCREEN_MAX_UNREACHED_MS - 1_000);
        assert!(receiver.try_recv().is_err());
        runtime.end_logon_screen_session_if_overdue(t0 + LOGON_SCREEN_MAX_UNREACHED_MS + 60_000);
        assert!(matches!(receiver.try_recv(), Ok(HostConnCommand::End(RemoteSessionEndReason::HostStopped))));
        // 끝내라는 명령은 한 번만 — 끝남은 ConnectionFinished 로 온다
        runtime.end_logon_screen_session_if_overdue(t0 + 2 * LOGON_SCREEN_MAX_UNREACHED_MS);
        assert!(receiver.try_recv().is_err());
        runtime.finish_connection(1, RemoteSessionEndReason::HostStopped, None, false, epoch_ms_now());

        // 서비스가 주인 확인을 알린 세션은 끝내지 않는다
        let (first, mut receiver) = logon_hello(&mut runtime, 2);
        assert!(matches!(first, Some(HostConnCommand::Grant { .. })));
        assert_eq!(runtime.on_logon_service_message(LogonServiceToNetMessage::LogonUserDesktopReached), None);
        runtime.end_logon_screen_session_if_overdue(t0 + 10 * LOGON_SCREEN_MAX_UNREACHED_MS);
        assert!(receiver.try_recv().is_err());
        assert_eq!(runtime.on_logon_service_message(LogonServiceToNetMessage::LogonStopReceiving { reason: RemoteSessionEndReason::ConsoleUserChanged }), Some(RemoteSessionEndReason::ConsoleUserChanged));
    }

    #[test]
    fn only_routable_addresses_count_as_a_public_address() {
        for public in ["8.8.8.8", "203.0.114.7", "2001:4860:4860::8888"] {
            assert!(is_public_ip_address(public.parse().unwrap()), "{public}");
        }
        for not_public in ["192.168.0.10", "10.1.2.3", "172.16.5.5", "127.0.0.1", "169.254.1.1", "100.64.0.1", "100.127.255.254", "0.0.0.0", "fe80::1", "fd00::1", "::1"] {
            assert!(!is_public_ip_address(not_public.parse().unwrap()), "{not_public}");
        }
        assert_eq!(hex_of_endpoint_id(&[0xab; ENDPOINT_ID_BYTES]), "ab".repeat(32));
    }
}
