//! 호스트 net(`gitpervisor-remote-net --host`) 링크 — 자식 모드(DOCS/remote-desktop-design.md §3.2 · §8.5 · §9.7 · §11.4).
//!
//! GUI 가 호스트 net 을 자식으로 띄우고 stdio 프레임으로 말한다. 이름 있는 소켓이 없으니 e2e 샤드·dev 앱이 남의 net 에
//! 붙을 수 없고, GUI 가 죽으면 stdin EOF 로 net 이 스스로 끝난다. 서비스 모드(pipe·UDS)는 M2 몫이라 여기 없다.
//!
//! 메인 exe 는 인터넷을 만지는 크레이트를 링크하지 않는다 — 여기서 쓰는 것은 순수 타입 크레이트(`gpv_remote_core`)뿐이고
//! lib.rs 의 구조 테스트가 그것을 지킨다.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use gpv_remote_core::file_audit_lines::{file_audit_tail, FileAuditEntry, FILE_AUDIT_FILE_NAME};
use gpv_remote_core::host_config_file::HostConfigFile;
use gpv_remote_core::host_control_messages::{
    GuiToHostNetMessage, HostControlFailure, HostControlFailureCode, HostControlReply, HostControlRequest, HostNetToGuiMessage, RemoteHostAddress,
    RemoteHostApprovalRequest, RemoteHostConfig, DEFAULT_HOST_RELAY_URLS, RemoteHostListenFailure, RemoteHostSession, RemoteHostStatus, RemoteRelayState,
};
use gpv_remote_core::local_frame::{
    check_local_version, decode_local_json_body, encode_local_json_frame, encode_local_version_frame, parse_local_frame_prefix,
    LocalFrameError, LocalFrameKind, LOCAL_FRAME_PREFIX_BYTES, REMOTE_NET_EXIT_ELEVATED_TOKEN,
};
use gpv_remote_core::peer_text::sanitize_peer_text;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};

use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_git_net, text_remote, text_remote_logon};
use crate::remote_logon_lease::{LogonLease, RemoteLogonLeaseState};

const REMOTE_NET_BIN: &str = "gitpervisor-remote-net";
const REMOTE_AGENT_BIN: &str = "gitpervisor-remote-agent";
/// 호스트 net 상태 폴더의 설정 파일(켬/끔 · 릴레이 · 기기 목록의 정본 — §9.4). 있으면 "켠 적이 있다".
const HOST_CONFIG_FILE_NAME: &str = "host.json";
/// 두 원격 실행 파일(remote/bins)은 빌드할 때 이 패키지의 버전을 읽어 같은 값을 쓴다(remote/bins/build.rs) —
/// 로컬 연결의 첫 프레임(`Version`)으로 맞춰 본다(§8.5).
const REMOTE_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) const REMOTE_HOST_APPROVAL_EVENT: &str = "remote://host-approval";
pub(crate) const REMOTE_HOST_SESSION_EVENT: &str = "remote://host-session";
pub(crate) const REMOTE_HOST_STATUS_EVENT: &str = "remote://host-status";

/// 새로 복사한 exe 의 첫 실행은 백신 검사로 몇 초 걸릴 수 있다.
const HOST_NET_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// 조회는 프런트 `call` 래퍼의 8초 타임아웃보다 먼저 끝나야 한다 — 안 그러면 사유 없는 TS 타임아웃만 보인다.
const HOST_NET_QUERY_REPLY_TIMEOUT: Duration = Duration::from_secs(6);
/// 끄기는 엔드포인트를 닫을 때까지 걸린다(M0 실측: 릴레이가 안 닿으면 17초 — net 이 기한을 둔다).
const HOST_NET_CHANGE_REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// stdin 을 닫은 뒤 net 이 스스로 끝나기를 기다리는 시간(§11.4). 넘기면 kill — 업데이터가 덮어쓸 exe 를 잠근 채 두지 않는다.
pub(crate) const HOST_NET_EXIT_GRACE: Duration = Duration::from_secs(2);
const HOST_NET_MAX_QUICK_FAILURES: u32 = 3;
const HOST_NET_RETRY_COOLDOWN: Duration = Duration::from_secs(30);
/// 이만큼 살았던 net 의 종료는 "연달아 실패"로 세지 않는다.
const HOST_NET_STABLE_AFTER: Duration = Duration::from_secs(60);

/// 호스트 net 의 응답 — 바깥 `IpcError`(링크 자체의 실패)와 달리 net 이 요청을 거절한 사유다.
pub(crate) type HostNetReply = Result<HostControlReply, HostControlFailure>;

pub(crate) struct RemoteBinaryPaths {
    pub net: PathBuf,
    pub agent: PathBuf,
}

/// 벤치가 릴리스 프로필로 구운 net · 도우미가 있는 폴더(`remote_binary_paths`).
#[cfg(feature = "remote-dev-tools")]
const REMOTE_BIN_DIR_ENV: &str = "GPV_REMOTE_BIN_DIR";

fn remote_binary_file_name(base: &str) -> String {
    format!("{base}{}", std::env::consts::EXE_SUFFIX)
}

/// 두 원격 실행 파일의 위치. 설치본은 메인 exe 옆의 것을 그대로 쓴다. 개발 중에도 메인 exe 옆(`target/<profile>/`)이다 —
/// 만드는 패키지(remote/bins)는 다르지만 워크스페이스가 target 을 같이 쓴다.
///
/// 디버그 빌드는 `app_local_data_dir/remote-bin/<내용 해시>/` 의 사본을 쓴다(§9.7 "바이너리 잠금") — 실행 중인 exe 는
/// 잠기므로 `target/debug` 의 것을 직접 띄우면 dev 앱이 켜져 있는 동안 재빌드가 막힌다(conpty.dll 과 같은 함정).
/// 폴더 이름이 내용 해시라, 이 폴더를 공유하는 샤드·dev 앱이 서로 다른 빌드의 바이너리를 집지 않는다.
pub(crate) fn remote_binary_paths(app: &AppHandle) -> Result<RemoteBinaryPaths, IpcError> {
    let missing = |what: &dyn std::fmt::Display| IpcError::new(ErrorCode::ToolNotFound, text_remote::remote_binary_missing(what));
    // 원격 초당 장 수 벤치(tests/bench/remote-fps.mjs)는 net · 도우미를 릴리스 프로필로 따로 굽는다 — 디버그 도우미의 인코드 시간은
    // 출하본의 것이 아니다. 그 폴더를 그대로 쓴다(사본을 만들지 않는다 — 벤치만 쓰는 폴더라 잠겨도 된다). dev 도구 빌드에만 있다.
    #[cfg(feature = "remote-dev-tools")]
    if let Some(dir) = std::env::var_os(REMOTE_BIN_DIR_ENV) {
        let dir = PathBuf::from(dir);
        let paths = RemoteBinaryPaths { net: dir.join(remote_binary_file_name(REMOTE_NET_BIN)), agent: dir.join(remote_binary_file_name(REMOTE_AGENT_BIN)) };
        if let Some(absent) = [&paths.net, &paths.agent].into_iter().find(|path| !path.is_file()) {
            return Err(missing(&absent.display()));
        }
        return Ok(paths);
    }
    let main_exe = std::env::current_exe().map_err(|e| missing(&e))?;
    let Some(built_dir) = main_exe.parent() else {
        return Err(missing(&main_exe.display()));
    };
    let built = RemoteBinaryPaths {
        net: built_dir.join(remote_binary_file_name(REMOTE_NET_BIN)),
        agent: built_dir.join(remote_binary_file_name(REMOTE_AGENT_BIN)),
    };
    for path in [&built.net, &built.agent] {
        if !path.is_file() {
            // 두 exe 는 메인 패키지와 따로 빌드한다(remote/bins) — 디버그 빌드에서 없는 것은 대개 아직 안 만든 것이라 만드는 법을 알린다.
            if cfg!(debug_assertions) {
                return Err(IpcError::new(ErrorCode::ToolNotFound, text_remote::remote_binary_not_built(&path.display())));
            }
            return Err(missing(&path.display()));
        }
    }
    if !cfg!(debug_assertions) {
        return Ok(built);
    }
    let copy_failed = |dir: &dyn std::fmt::Display, e: &dyn std::fmt::Display| IpcError::new(ErrorCode::Io, text_remote::remote_binary_copy_failed(dir, e));
    let bin_root = app.path().app_local_data_dir().map_err(|e| copy_failed(&"remote-bin", &e))?.join("remote-bin");
    copy_remote_binaries_by_content_hash(built_dir, &bin_root).map_err(|e| copy_failed(&bin_root.display(), &e))
}

/// `bin_root/<두 파일 내용의 해시>/` 에 **한 번만** 쓰고 덮어쓰지 않는다 — 먼저 뜬 앱이 그 exe 를 잠그고 있어도 된다.
fn copy_remote_binaries_by_content_hash(built_dir: &Path, bin_root: &Path) -> std::io::Result<RemoteBinaryPaths> {
    let names = [remote_binary_file_name(REMOTE_NET_BIN), remote_binary_file_name(REMOTE_AGENT_BIN)];
    let mut hasher = Sha256::new();
    for name in &names {
        std::io::copy(&mut std::fs::File::open(built_dir.join(name))?, &mut hasher)?;
    }
    let content_hash: String = hasher.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect();
    let dir = bin_root.join(content_hash);
    std::fs::create_dir_all(&dir)?;
    for name in &names {
        let placed = dir.join(name);
        if placed.is_file() {
            continue;
        }
        // 임시 이름에 쓰고 rename — 같은 폴더를 보는 다른 인스턴스가 반쯤 쓰인 exe 를 실행하지 않게 한다.
        let partial = dir.join(format!("{name}.{}.partial", std::process::id()));
        std::fs::copy(built_dir.join(name), &partial)?;
        if let Err(e) = std::fs::rename(&partial, &placed) {
            if let Err(cleanup) = std::fs::remove_file(&partial) {
                log::warn!("[remote] could not remove {}: {cleanup}", partial.display());
            }
            // 그 사이 다른 인스턴스가 같은 내용을 놓았으면(실행 중이라 못 덮은 것) 실패가 아니다
            if !placed.is_file() {
                return Err(e);
            }
        }
    }
    Ok(RemoteBinaryPaths { net: dir.join(&names[0]), agent: dir.join(&names[1]) })
}

/// 자식 모드의 호스트 상태 폴더(host.json · host.key · audit.log) — dev·설치본은 identifier 로, 샤드는 `GPV_DATA_DIR` 로 갈린다.
fn host_net_state_dir(app: &AppHandle) -> Result<PathBuf, IpcError> {
    crate::state::data_root(app)
        .map(|root| root.join("remote-host"))
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::data_folder_not_found()))
}

/// dev·e2e 스위치(§9.7 · §12.3 ③). `remote-dev-tools` 피처로 빌드된 것에서만 켜진다 — 프로필이 아니라 피처로 가른다:
/// 릴리스 빌드에는 컴파일되지 않고, prod 모드 e2e 빌드는 켤 수 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteDevTools {
    Off,
    /// `GPV_REMOTE_DEV_RELAY=1`: 호스트 net 이 자기 안에 로컬 테스트 릴레이를 띄운다. 도우미는 진짜다 — 릴레이 서버가 없는
    /// 개발자가 한 PC 에서 자기 자신에게 붙어 볼 때.
    LocalTestRelay,
    /// `GPV_REMOTE_E2E=1`: 위에 더해 가짜 도우미 — e2e 가 제품과 같은 경로(릴레이 경유)로 붙되 개발자의 화면을 잡지 않고
    /// 스위트의 입력을 기록 파일에만 적는다.
    LocalTestRelayAndFakeAgent,
}

impl RemoteDevTools {
    /// 호스트가 로컬 테스트 릴레이(자체 서명 인증서)에 붙어 있다 — 뷰어 net 도 `--dev-insecure-relay` 로 떠야 그 릴레이를 믿는다.
    pub(crate) fn uses_local_test_relay(self) -> bool {
        self != Self::Off
    }
}

/// **`GPV_REMOTE_E2E=1` 인데 피처가 없는 빌드면 `Err`** — 조용히 무시하면 e2e 가 진짜 도우미를 띄워 개발자의 화면을 잡고
/// 스위트의 입력을 실제로 넣는다. `GPV_REMOTE_DEV_RELAY` 는 도우미를 바꾸지 않으므로 피처 없는 빌드에서는 꺼진 것과 같다.
fn remote_dev_tools_for_switches(e2e_switch: Option<&std::ffi::OsStr>, dev_relay_switch: Option<&std::ffi::OsStr>, feature_built: bool) -> Result<RemoteDevTools, ()> {
    let is_on = |switch: Option<&std::ffi::OsStr>| switch.is_some_and(|value| value == "1");
    match (is_on(e2e_switch), is_on(dev_relay_switch), feature_built) {
        // 둘 다 켜져 있으면 가짜 도우미다 — e2e 가 도는 동안에는 어떤 경우에도 진짜 화면을 잡지 않는다
        (true, _, true) => Ok(RemoteDevTools::LocalTestRelayAndFakeAgent),
        (true, _, false) => Err(()),
        (false, true, true) => Ok(RemoteDevTools::LocalTestRelay),
        (false, _, _) => Ok(RemoteDevTools::Off),
    }
}

/// 이 프로세스의 dev 스위치. 뷰어 링크도 이것으로 정한다 — 호스트와 뷰어가 판정을 따로 하면 한쪽만 테스트 릴레이를 믿는다.
pub(crate) fn remote_dev_tools() -> Result<RemoteDevTools, IpcError> {
    let (e2e_switch, dev_relay_switch) = (std::env::var_os("GPV_REMOTE_E2E"), std::env::var_os("GPV_REMOTE_DEV_RELAY"));
    let dev_tools = remote_dev_tools_for_switches(e2e_switch.as_deref(), dev_relay_switch.as_deref(), cfg!(feature = "remote-dev-tools"))
        .map_err(|()| IpcError::new(ErrorCode::Unsupported, text_remote::remote_e2e_tools_not_built()))?;
    if dev_tools == RemoteDevTools::Off && dev_relay_switch.is_some_and(|value| value == "1") {
        log::warn!("[remote] GPV_REMOTE_DEV_RELAY=1 is ignored: this build lacks the remote-dev-tools feature");
    }
    Ok(dev_tools)
}

fn host_net_args(state_dir: &Path, agent_exe: &Path, dev_tools: RemoteDevTools) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--host".into(), "--state-dir".into(), state_dir.into(), "--agent-exe".into(), agent_exe.into()];
    if dev_tools.uses_local_test_relay() {
        args.push("--dev-local-relay".into());
    }
    if dev_tools == RemoteDevTools::LocalTestRelayAndFakeAgent {
        args.push("--dev-fake-agent-log".into());
        args.push(state_dir.join("fake-agent-input.jsonl").into());
    }
    args
}

/// 로컬 IPC 프레임 하나(`[u32 LE 길이][u8 종류][본문]`)를 읽는다. 길이 상한은 `parse_local_frame_prefix` 가 본다.
pub(crate) fn read_local_frame(reader: &mut impl Read) -> std::io::Result<(LocalFrameKind, Vec<u8>)> {
    let mut prefix = [0u8; LOCAL_FRAME_PREFIX_BYTES];
    reader.read_exact(&mut prefix)?;
    let (kind, body_len) = parse_local_frame_prefix(prefix).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body)?;
    Ok((kind, body))
}

/// 자식이 스스로 끝나기를 `grace` 까지 기다리고, 남으면 kill 한 뒤 거둔다. 스스로 끝났으면 그 종료 상태, 죽였으면 None.
pub(crate) fn wait_or_kill_remote_child(child: &mut Child, grace: Duration) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + grace;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill()?;
    child.wait()?;
    Ok(None)
}

/// 요청 id ↔ 응답을 기다리는 쪽. 읽기 스레드와 요청하는 쪽이 같은 락 아래에서 본다.
#[derive(Default)]
struct HostNetReplyWaiters {
    last_request_id: u32,
    waiting: HashMap<u32, mpsc::Sender<HostNetReply>>,
    /// 읽기 스레드가 끝났다 — 이 뒤에 등록한 요청은 답을 받을 길이 없다.
    link_closed: bool,
}

impl HostNetReplyWaiters {
    fn register(&mut self) -> Option<(u32, mpsc::Receiver<HostNetReply>)> {
        if self.link_closed {
            return None;
        }
        self.last_request_id = self.last_request_id.wrapping_add(1);
        let (reply_tx, reply_rx) = mpsc::channel();
        self.waiting.insert(self.last_request_id, reply_tx);
        Some((self.last_request_id, reply_rx))
    }

    /// 기다리는 쪽이 없으면(시간 초과로 떠났다) false.
    fn deliver(&mut self, request_id: u32, reply: HostNetReply) -> bool {
        self.waiting.remove(&request_id).is_some_and(|reply_tx| reply_tx.send(reply).is_ok())
    }

    /// 보내는 쪽을 버리면 기다리던 `recv` 가 곧바로 끊김으로 돌아온다.
    fn close(&mut self) {
        self.link_closed = true;
        self.waiting.clear();
    }
}

struct HostNetChild {
    process: Child,
    stdin: ChildStdin,
    reply_waiters: Arc<Mutex<HostNetReplyWaiters>>,
    started: Instant,
    /// 로그온 화면 서비스의 임대(remote-logon-screen §4.4) — 연결이 곧 임대라 net 과 같이 놓인다.
    logon_lease: LogonLease,
}

struct HostNetLink {
    child: Option<HostNetChild>,
    quick_failures: u32,
    last_failure: Option<Instant>,
    /// 앱 종료 정리가 지나갔다 — 그 뒤의 요청이 net 을 다시 띄우면 고아가 된다.
    shut_down: bool,
    /// net 이 승격된 토큰이라 거부했다 — net 은 이 앱의 토큰을 물려받고, 그 토큰은 앱이 사는 동안 바뀌지 않는다. 다시 띄우지 않는다.
    elevated_token_refused: bool,
    /// 한 스레드가 락 밖에서 로그온 화면 서비스의 임대를 받는 중이다(remote-logon-screen §4.4 검토 12) — 그동안 net 을 띄우지 않고,
    /// 상태 조회는 "시작 중"으로 답하며, 다른 요청은 `HOST_NET_LOGON_LEASE_SETTLED` 를 기다린다.
    logon_lease_starting: bool,
    /// 받아 온 임대 — 다음에 띄우는 net 이 가져간다.
    pending_logon_lease: Option<LogonLease>,
    /// 이 GUI 의 세션이 끊겨 net 을 내리고 임대를 서비스에 넘겼다(remote-logon-screen §9-Q12) — 다시 연결될 때까지 net 을 띄우지 않는다.
    logon_lease_parked: bool,
}

/// 호스트 net 은 앱당 하나다(수신 세션이 동시에 하나 — §5.3).
static HOST_NET_LINK: Mutex<HostNetLink> = Mutex::new(HostNetLink {
    child: None,
    quick_failures: 0,
    last_failure: None,
    shut_down: false,
    elevated_token_refused: false,
    logon_lease_starting: false,
    pending_logon_lease: None,
    logon_lease_parked: false,
});
static HOST_NET_LOGON_LEASE_SETTLED: Condvar = Condvar::new();

/// 시작하다 실패한 net 이 왜 끝났는지. 승격 거부는 `Version` 을 쓰기 전에 끝나서 GUI 에는 "보내지 못했다" · "응답 전에
/// 끝났다"로만 보인다 — 사유를 아는 것은 종료 코드뿐이다(사유 문장은 net 의 stderr → 앱 로그에만 간다).
enum HostNetStartFailure {
    /// 띄웠는데 못 쓴다 — 연달아 실패로 센다.
    Failed(IpcError),
    /// §7.5 · §13-Q38. 연달아 실패로 세지 않는다 — 세면 세 번째부터 "연달아 실패" 문구가 진짜 사유를 가린다.
    ElevatedToken,
}

fn host_net_start_failure_for_exit_code(exit_code: Option<i32>, otherwise: IpcError) -> HostNetStartFailure {
    if exit_code == Some(REMOTE_NET_EXIT_ELEVATED_TOKEN) {
        HostNetStartFailure::ElevatedToken
    } else {
        HostNetStartFailure::Failed(otherwise)
    }
}

fn host_net_elevated_token_error() -> IpcError {
    IpcError::new(ErrorCode::Unsupported, text_remote::remote_host_elevated_token_refused())
}

/// 죽은 net 은 다음 요청이 다시 띄우지만, 연달아 실패하면 `HOST_NET_RETRY_COOLDOWN` 에 한 번만 시도한다 —
/// 설정 화면이 2초마다 상태를 묻기 때문에, 제한이 없으면 뜨자마자 죽는 net 을 2초마다 띄운다.
fn host_net_restart_allowed(quick_failures: u32, since_last_failure: Option<Duration>) -> bool {
    quick_failures < HOST_NET_MAX_QUICK_FAILURES || since_last_failure.is_none_or(|since| since >= HOST_NET_RETRY_COOLDOWN)
}

fn quick_failures_after_host_net_exit(quick_failures: u32, lived: Duration) -> u32 {
    if lived >= HOST_NET_STABLE_AFTER {
        1
    } else {
        quick_failures.saturating_add(1)
    }
}

fn stop_host_net_process(process: &mut Child) {
    if let Err(e) = process.kill().and_then(|()| process.wait().map(|_| ())) {
        log::warn!("[remote] could not stop host net (pid {}): {e}", process.id());
    }
}

fn note_host_net_failure(link: &mut HostNetLink, lived: Duration) {
    link.quick_failures = quick_failures_after_host_net_exit(link.quick_failures, lived);
    link.last_failure = Some(Instant::now());
}

/// 끝난 자식, 그리고 읽기 스레드가 끝나 더는 답을 못 받는 자식을 치운다.
fn reap_dead_host_net(link: &mut HostNetLink) {
    let Some(child) = link.child.as_mut() else {
        return;
    };
    let lived = child.started.elapsed();
    match child.process.try_wait() {
        Ok(Some(status)) => log::warn!("[remote] host net exited after {}s ({status})", lived.as_secs()),
        Ok(None) => {
            if !child.reply_waiters.lock().unwrap_or_else(|e| e.into_inner()).link_closed {
                return;
            }
            log::warn!("[remote] host net stopped talking after {}s — stopping it", lived.as_secs());
            stop_host_net_process(&mut child.process);
        }
        Err(e) => {
            log::warn!("[remote] could not check host net (pid {}): {e}", child.process.id());
            return;
        }
    }
    link.child = None;
    note_host_net_failure(link, lived);
}

/// 링크 락을 쥔 채 돌려준다. net 을 새로 띄울 차례면 **락을 놓고** 로그온 화면 서비스의 임대를 받아 `pending_logon_lease` 에 둔다 —
/// 임대는 최대 15초를 기다리는데(§4.4), 락 안에서 기다리면 설정 화면의 2초 상태 조회까지 줄을 선다(검토 12). 다른 스레드가 받는 중이면
/// `wait_limit` 까지 기다린다.
fn lock_host_net_link_with_logon_lease(app: &AppHandle, wait_limit: Duration) -> Result<MutexGuard<'static, HostNetLink>, IpcError> {
    let deadline = Instant::now() + wait_limit;
    let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        reap_dead_host_net(&mut link);
        let would_start = !link.shut_down
            && !link.elevated_token_refused
            && !link.logon_lease_parked
            && host_net_restart_allowed(link.quick_failures, link.last_failure.map(|at| at.elapsed()));
        if link.child.is_some() || link.pending_logon_lease.is_some() || !would_start {
            return Ok(link);
        }
        if !link.logon_lease_starting {
            break;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(IpcError::new(ErrorCode::Timeout, text_remote_logon::remote_logon_lease_starting()));
        }
        link = HOST_NET_LOGON_LEASE_SETTLED.wait_timeout(link, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    link.logon_lease_starting = true;
    drop(link);
    let logon_lease = crate::remote_logon_lease::acquire_logon_lease(app);
    let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
    link.logon_lease_starting = false;
    // 종료 정리 · 세션 끊김이 그사이 지나갔으면 net 을 띄우지 않으니 임대도 쥐지 않는다
    if !link.shut_down && !link.logon_lease_parked {
        link.pending_logon_lease = Some(logon_lease);
    }
    HOST_NET_LOGON_LEASE_SETTLED.notify_all();
    Ok(link)
}

fn ensure_host_net_child<'a>(link: &'a mut HostNetLink, app: &AppHandle) -> Result<&'a mut HostNetChild, IpcError> {
    if link.shut_down {
        return Err(IpcError::new(ErrorCode::Cancelled, text_remote::remote_app_shutting_down()));
    }
    reap_dead_host_net(link);
    let child = match link.child.take() {
        Some(child) => child,
        None => {
            if link.elevated_token_refused {
                return Err(host_net_elevated_token_error());
            }
            if link.logon_lease_parked {
                return Err(IpcError::new(ErrorCode::Busy, text_remote_logon::remote_logon_lease_parked()));
            }
            if !host_net_restart_allowed(link.quick_failures, link.last_failure.map(|at| at.elapsed())) {
                return Err(IpcError::new(
                    ErrorCode::Network,
                    text_remote::remote_host_net_keeps_failing(link.quick_failures, HOST_NET_RETRY_COOLDOWN.as_secs()),
                ));
            }
            // 받아 둔 임대는 이 시도가 가져간다 — 띄우지 못하면 같이 놓는다(net 없이 쥐고 있으면 서비스가 받지 못한다)
            let logon_lease = link.pending_logon_lease.take().unwrap_or_else(LogonLease::none);
            // 여기서 실패하면 띄운 것이 없다(실행 파일 없음 등) — "연달아 실패"로 세면 세 번째부터 진짜 사유가 가려진다
            let command = host_net_command(app)?;
            match start_host_net_child(app, command, logon_lease.clone()) {
                Ok(child) => {
                    if logon_lease.grant.is_some() || logon_lease.connection_for_requests().is_some() {
                        let app = app.clone();
                        // 링크 락을 쥔 채 부른다 — 호스트 net 에 요청을 보내는 일은 따로 돈다
                        std::thread::spawn(move || crate::remote_logon_lease::after_host_net_started_with_lease(app, logon_lease));
                    }
                    child
                }
                Err(HostNetStartFailure::ElevatedToken) => {
                    link.elevated_token_refused = true;
                    return Err(host_net_elevated_token_error());
                }
                Err(HostNetStartFailure::Failed(e)) => {
                    note_host_net_failure(link, Duration::ZERO);
                    return Err(e);
                }
            }
        }
    };
    Ok(link.child.insert(child))
}

/// 호스트 net 을 띄울 명령(프로세스 계약의 `--host` 인자). 아직 아무것도 띄우지 않는다.
fn host_net_command(app: &AppHandle) -> Result<Command, IpcError> {
    let dev_tools = remote_dev_tools()?;
    let binaries = remote_binary_paths(app)?;
    let state_dir = host_net_state_dir(app)?;
    std::fs::create_dir_all(&state_dir).map_err(|e| IpcError::new(ErrorCode::Io, text_remote::remote_state_dir_unusable(&state_dir.display(), &e)))?;
    let mut command = Command::new(&binaries.net);
    command
        .args(host_net_args(&state_dir, &binaries.agent, dev_tools))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        shut_down_before_the_host_net();
    }
    Ok(command)
}

/// 스스로 끝나는 중인 net 을 거두고 종료 코드를 읽는다. 기한을 넘기면 kill 하고 None.
fn reap_exiting_host_net(process: &mut Child) -> Option<i32> {
    match wait_or_kill_remote_child(process, HOST_NET_EXIT_GRACE) {
        Ok(status) => status.and_then(|status| status.code()),
        Err(e) => {
            log::warn!("[remote] could not reap host net (pid {}): {e}", process.id());
            None
        }
    }
}

/// 띄우고 `Version` 을 맞춰 본다. 여기서의 실패는 "띄웠는데 못 쓴다"라 연달아 실패로 센다(승격 거부만 빼고).
fn start_host_net_child(app: &AppHandle, mut command: Command, logon_lease: LogonLease) -> Result<HostNetChild, HostNetStartFailure> {
    let spawn_failed = |program: &std::ffi::OsStr, e: &dyn std::fmt::Display| {
        HostNetStartFailure::Failed(IpcError::new(ErrorCode::Io, text_remote::remote_host_net_spawn_failed(&Path::new(program).display(), e)))
    };
    let mut process = command.spawn().map_err(|e| spawn_failed(command.get_program(), &e))?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (process.stdin.take(), process.stdout.take(), process.stderr.take()) else {
        stop_host_net_process(&mut process);
        return Err(spawn_failed(command.get_program(), &"stdio pipes were not created"));
    };
    // `Version` 을 쓰기 전에 붙인다 — 일찍 끝난 net 이 stderr 에 남긴 사유가 쓰기 실패로 돌아가는 길에서도 로그에 남게
    std::thread::spawn(move || log_host_net_stderr(stderr));
    let sent = encode_local_version_frame(REMOTE_APP_VERSION)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        .and_then(|frame| stdin.write_all(&frame))
        .and_then(|()| stdin.flush());
    if let Err(e) = sent {
        // 쓰기 실패는 대개 net 이 이미 끝났다는 뜻이다(파이프가 닫혔다) — 종료 코드로 사유를 가른다
        let exit_code = reap_exiting_host_net(&mut process);
        return Err(host_net_start_failure_for_exit_code(exit_code, IpcError::new(ErrorCode::Network, text_remote::remote_host_net_send_failed(&e))));
    }

    let reply_waiters = Arc::new(Mutex::new(HostNetReplyWaiters::default()));
    let (version_tx, version_rx) = mpsc::channel();
    let reader_app = app.clone();
    let reader_waiters = reply_waiters.clone();
    std::thread::spawn(move || read_host_net_stdout(reader_app, stdout, reader_waiters, version_tx));

    let refused = match version_rx.recv_timeout(HOST_NET_HANDSHAKE_TIMEOUT) {
        Ok(Ok(())) => {
            log::info!("[remote] host net started (pid {})", process.id());
            return Ok(HostNetChild { process, stdin, reply_waiters, started: Instant::now(), logon_lease });
        }
        Ok(Err(LocalFrameError::VersionMismatch { theirs, ours })) => {
            IpcError::new(ErrorCode::Unsupported, text_remote::remote_host_net_version_mismatch(&theirs, &ours))
        }
        Ok(Err(e)) => IpcError::new(ErrorCode::Network, text_remote::remote_host_net_bad_handshake(&e)),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            IpcError::new(ErrorCode::Timeout, text_remote::remote_host_net_no_handshake(HOST_NET_HANDSHAKE_TIMEOUT.as_secs()))
        }
        // 첫 프레임 전에 stdout 이 닫혔다 = net 이 끝나는 중이다
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let exit_code = reap_exiting_host_net(&mut process);
            return Err(host_net_start_failure_for_exit_code(exit_code, IpcError::new(ErrorCode::Network, text_remote::remote_host_net_exited())));
        }
    };
    stop_host_net_process(&mut process);
    Err(HostNetStartFailure::Failed(refused))
}

fn read_host_net_stdout(
    app: AppHandle,
    mut stdout: ChildStdout,
    reply_waiters: Arc<Mutex<HostNetReplyWaiters>>,
    version_tx: mpsc::Sender<Result<(), LocalFrameError>>,
) {
    let version_matches = match read_local_frame(&mut stdout) {
        Ok((_, body)) => {
            let checked = check_local_version(&body, REMOTE_APP_VERSION);
            let matches = checked.is_ok();
            // 받는 쪽이 기한을 넘겨 떠났으면 보낼 곳이 없다 — 그쪽이 이미 이 자식을 끝내는 중이다
            let _ = version_tx.send(checked);
            matches
        }
        Err(e) => {
            // version_tx 를 버리는 것이 "첫 프레임 전에 끝났다"는 신호다
            log::warn!("[remote] host net closed its output before the version frame: {e}");
            false
        }
    };
    while version_matches {
        match read_local_frame(&mut stdout) {
            Ok((LocalFrameKind::Json, body)) => match decode_local_json_body::<HostNetToGuiMessage>(&body) {
                Ok(message) => dispatch_host_net_message(&app, &reply_waiters, message),
                Err(e) => log::warn!("[remote] host net sent a message this app cannot read: {e}"),
            },
            Ok((LocalFrameKind::Video | LocalFrameKind::ViewVideo, _)) => log::warn!("[remote] host net sent a video frame on the control link — dropped"),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::UnexpectedEof {
                    log::warn!("[remote] host net link broke: {e}");
                }
                break;
            }
        }
    }
    reply_waiters.lock().unwrap_or_else(|e| e.into_inner()).close();
    note_remote_host_session(None);
    // 죽은 net 의 승인 창·세션 표시가 화면에 남지 않게 한다
    emit_remote_host_event(&app, REMOTE_HOST_APPROVAL_EVENT, None::<RemoteHostApprovalRequest>);
    emit_remote_host_event(&app, REMOTE_HOST_SESSION_EVENT, None::<RemoteHostSession>);
}

fn dispatch_host_net_message(app: &AppHandle, reply_waiters: &Mutex<HostNetReplyWaiters>, message: HostNetToGuiMessage) {
    match message {
        HostNetToGuiMessage::Response { id, result } => {
            if !reply_waiters.lock().unwrap_or_else(|e| e.into_inner()).deliver(id, result) {
                log::warn!("[remote] host net answered request {id} after its caller gave up");
            }
        }
        HostNetToGuiMessage::ApprovalChanged { request } => emit_remote_host_event(app, REMOTE_HOST_APPROVAL_EVENT, request),
        HostNetToGuiMessage::SessionChanged { session } => {
            note_remote_host_session(session.clone());
            emit_remote_host_event(app, REMOTE_HOST_SESSION_EVENT, session);
        }
        HostNetToGuiMessage::StatusChanged { status } => {
            note_remote_host_session(status.session.clone());
            emit_remote_host_event(app, REMOTE_HOST_STATUS_EVENT, remote_host_status_for_ui(status));
        }
        HostNetToGuiMessage::Unknown => log::warn!("[remote] host net sent an event type this app does not know"),
    }
}

/// 호스트 net 이 마지막으로 알린 수신 세션. 긴급 중지 단축키와 메인 창 닫기 확인이 읽는다 — 둘 다 메인 스레드에서 돌아
/// net 에 묻고 기다릴 수 없다(조회 기한 6초). net 이 사라지면(링크가 닫히면) None 이다.
static REMOTE_HOST_SESSION_NOW: Mutex<Option<RemoteHostSession>> = Mutex::new(None);

fn note_remote_host_session(session: Option<RemoteHostSession>) {
    *REMOTE_HOST_SESSION_NOW.lock().unwrap_or_else(|e| e.into_inner()) = session;
}

pub(crate) fn remote_host_session_now() -> Option<RemoteHostSession> {
    REMOTE_HOST_SESSION_NOW.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn emit_remote_host_event<T: serde::Serialize + Clone>(app: &AppHandle, event: &str, payload: T) {
    if let Err(e) = app.emit(event, payload) {
        log::warn!("[remote] could not emit {event}: {e}");
    }
}

/// 프런트의 `RemoteHostStatus`. net 의 상태에 GUI 만 아는 것 하나를 더한다 — net 을 아예 못 띄우는 실행은 net 이 말할 수 없다.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteHostStatusForUi {
    #[serde(flatten)]
    pub status: RemoteHostStatus<String>,
    /// 이 실행에서는 받을 수 없는 사유(지금은 승격 거부뿐 — §13-Q38). net 이 보낸 상태에서는 늘 None.
    pub unavailable_reason: Option<String>,
}

/// net 이 코드로 올린 "켜져 있는데 못 받는 사유"를 현재 UI 언어의 문구로 바꾼다 — 프런트의 `RemoteHostStatus.error` 는 문장이다.
pub(crate) fn remote_host_status_for_ui(status: RemoteHostStatus) -> RemoteHostStatusForUi {
    let status = status.with_error_text(|failure| {
        match failure {
            RemoteHostListenFailure::EndpointBindFailed => text_remote::remote_listen_endpoint_bind_failed(),
            RemoteHostListenFailure::RelayUnreachable => text_remote::remote_listen_relay_unreachable(),
            RemoteHostListenFailure::RelayRefused => text_remote::remote_listen_relay_refused(),
            RemoteHostListenFailure::StateStoreUnusable => text_remote::remote_listen_state_store_unusable(),
        }
        .to_string()
    });
    RemoteHostStatusForUi { status, unavailable_reason: None }
}

/// 승격 거부로 net 을 띄울 수 없는 실행의 상태 조회 — net 을 띄우지 않고 host.json 만 읽어 답한다. 실패로 돌려주면 설정의
/// 받기 스위치가 실패 줄에 가려 host.json 에 남은 `enabled: true` 를 끌 수도 없다(끄기는 `turn_reception_off_without_host_net` 이 한다).
/// 승격 거부 기록이 없으면 None — 부르는 쪽이 net 에 묻는다.
pub(crate) fn host_status_without_host_net(app: &AppHandle) -> Result<Option<RemoteHostStatusForUi>, IpcError> {
    if !HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner()).elevated_token_refused {
        return Ok(None);
    }
    let host_config = host_net_state_dir(app)?.join(HOST_CONFIG_FILE_NAME);
    let text = match std::fs::read_to_string(&host_config) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_remote::remote_host_config_unreadable(&host_config.display(), &e))),
    };
    Ok(Some(host_status_while_host_net_refused(text.as_deref())))
}

fn host_status_while_host_net_refused(host_config_text: Option<&str>) -> RemoteHostStatusForUi {
    // 읽히지 않는 host.json 으로는 net 도 받지 않는다(stateStoreUnusable) — 꺼짐으로 보이는 것이 사실이고, 사유 줄은 그대로 붙는다
    let enabled = host_config_text
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|config| config.get("enabled").and_then(serde_json::Value::as_bool))
        == Some(true);
    RemoteHostStatusForUi {
        status: RemoteHostStatus {
            enabled,
            listening: false,
            relay: RemoteRelayState::NotConfigured,
            public_address_known: false,
            session: None,
            pending_approval: None,
            error: None,
        },
        unavailable_reason: Some(text_remote::remote_host_elevated_token_refused().to_string()),
    }
}

/// net 의 stderr 한 줄 → 앱 로그에 쓸 문자열(호스트 net · 뷰어 net 공용). 그 줄에는 상대가 고른 바이트가 실릴 수 있다 — QUIC 닫기
/// 프레임의 사유가 연결 오류의 문구에 그대로 나온다. 제어 문자(ESC · `\r` 은 터미널로 로그를 볼 때 앞 글자를 덮는다)와 글자 순서를
/// 뒤집는 문자를 지운다. 길이는 읽는 쪽이 이미 줄당 8KB 로 끊었다.
pub(crate) fn remote_net_stderr_line_for_log(line: &[u8]) -> String {
    sanitize_peer_text(&String::from_utf8_lossy(line), line.len()).trim_end().to_string()
}

/// net 의 stderr(로그 — 비밀·입력 내용은 net 이 싣지 않는다)를 앱 로그로 옮긴다. 읽지 않으면 파이프가 차서 net 이 멈춘다.
fn log_host_net_stderr(stderr: ChildStderr) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        // 줄바꿈 없는 출력이 메모리를 끝없이 먹지 않게 한 줄을 8KB 로 끊는다
        match reader.by_ref().take(8192).read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => log::info!("[remote-net] {}", remote_net_stderr_line_for_log(&line)),
            Err(e) => {
                log::warn!("[remote] could not read host net stderr: {e}");
                break;
            }
        }
    }
}

/// 한 번도 켠 적 없는 PC(host.json 없음 · 자식 없음)의 조회에는 프로세스를 띄우지 않고 답한다 — 타이틀바 버튼이 앱 시작 때
/// 상태를 묻는데, 그것만으로 모든 사용자에게 net 이 뜨면 "host.json 이 있을 때만 띄운다"(§3.2)가 무의미해진다.
/// 답은 net 이 그 상태에서 줄 것과 같다(꺼짐 · 키 없음 · 기기 없음). 바꾸는 요청은 None — net 을 띄워 보낸다.
fn host_reply_before_first_enable(request: &HostControlRequest) -> Option<HostControlReply> {
    match request {
        HostControlRequest::Status => Some(HostControlReply::Status {
            status: RemoteHostStatus {
                enabled: false,
                listening: false,
                relay: RemoteRelayState::NotConfigured,
                public_address_known: false,
                session: None,
                pending_approval: None,
                error: None,
            },
        }),
        HostControlRequest::ConfigGet => Some(HostControlReply::Config { config: RemoteHostConfig { relay_urls: DEFAULT_HOST_RELAY_URLS.iter().map(|url| url.to_string()).collect(), idle_disconnect_minutes: 0, port_mapping: false } }),
        HostControlRequest::Address => Some(HostControlReply::Address { address: RemoteHostAddress { address: None, allowlist_line: None } }),
        HostControlRequest::Peers => Some(HostControlReply::Peers { peers: Vec::new() }),
        HostControlRequest::AuditTail { .. } => Some(HostControlReply::Audit { entries: Vec::new() }),
        // 끝낼 net 이 없다 — 이것 때문에 net 을 띄우면 받기를 켠 적 없는 PC 에 net 이 섰다 사라진다
        HostControlRequest::ExitForLogonHandover | HostControlRequest::LockNextSessionOnEnd => Some(HostControlReply::Done),
        HostControlRequest::ConfigSet { .. }
        | HostControlRequest::PeerAdd { .. }
        | HostControlRequest::PeerUpdate { .. }
        | HostControlRequest::PeerRemove { .. }
        | HostControlRequest::SessionDecide { .. }
        | HostControlRequest::SessionStop { .. }
        | HostControlRequest::SessionDowngrade { .. }
        | HostControlRequest::Unknown => None,
    }
}

/// 지금 세션을 보기 전용으로 낮춘다(session-7). net 은 언제나 `Done` 으로 답한다(다른 세션 · 이미 보기 전용이면 no-op) —
/// 거절은 이 요청을 모르는 net 의 `Unsupported` 뿐이다. 올리는 커맨드는 일부러 없다.
#[tauri::command(async)]
pub fn remote_host_session_downgrade(app: AppHandle, session_id: String) -> Result<(), IpcError> {
    match host_net_request(&app, HostControlRequest::SessionDowngrade { session_id })? {
        Ok(HostControlReply::Done) => Ok(()),
        Err(HostControlFailure { code: HostControlFailureCode::Unsupported, .. }) => {
            Err(IpcError::new(ErrorCode::Unsupported, text_remote::remote_host_request_unsupported().to_string()))
        }
        Ok(_) | Err(_) => Err(IpcError::new(ErrorCode::Network, text_remote::remote_host_net_unexpected_reply("SessionDowngrade"))),
    }
}

/// 호스트 net 에 요청 하나를 보내고 같은 id 의 응답을 기다린다. net 이 없으면 띄운다.
///
/// 바깥 `Err` 는 링크의 실패(실행 파일 없음 · 시작 실패 · 죽음 · 시간 초과), 안쪽 `Err` 는 net 이 요청을 거절한 사유다.
/// 응답 변형이 요청과 맞는지는 부르는 쪽(commands/remote.rs)이 본다 — 타입으로 묶여 있지 않다.
pub(crate) fn host_net_request(app: &AppHandle, request: HostControlRequest) -> Result<HostNetReply, IpcError> {
    let turns_reception_off = request_only_turns_reception_off(&request);
    // macOS: 받기를 켜는 순간 앱이 직접 화면 기록 · 손쉬운 사용 허용 창을 띄운다(도우미가 청하면 뜨지 않는다)
    #[cfg(target_os = "macos")]
    if matches!(&request, HostControlRequest::ConfigSet { patch } if patch.enabled == Some(true)) {
        crate::remote_host_permissions_macos::ask_for_missing_remote_host_permissions();
    }
    match host_net_request_over_link(app, request) {
        Err(link_failure) if turns_reception_off => turn_reception_off_without_host_net(app, link_failure),
        answered => answered,
    }
}

fn request_only_turns_reception_off(request: &HostControlRequest) -> bool {
    matches!(request, HostControlRequest::ConfigSet { patch } if patch.enabled == Some(false) && patch.relay_urls.is_none())
}

/// 수신 끄기는 호스트 net 이 답하지 못해도 성공해야 한다(§9.4 "끄기는 언제나"). 오류로 끝내면 `enabled: true` 인 host.json 이
/// 남아, 지금은 못 뜨는 net 이 나중에 뜨는 순간(재시도 대기가 풀릴 때 · 앱을 다시 켤 때) 사용자가 끈 수신이 되살아난다.
/// 그래서 답하지 않는 net 은 끝내고 `enabled` 만 GUI 가 직접 내린다. 이때뿐이다 — net 이 없어 host.json 을 쓰는 쪽이 둘이
/// 되지 않고(링크 락을 쥐고 있다), 내리는 변경이라 §5.7 의 잠금 대상도 아니다. 감사 로그(net 의 것)에는 남지 않는다.
fn turn_reception_off_without_host_net(app: &AppHandle, link_failure: IpcError) -> Result<HostNetReply, IpcError> {
    let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
    // 종료 정리가 내보낸 net 은 아직 host.json 을 쓰고 있을 수 있다
    if link.shut_down {
        return Err(link_failure);
    }
    if let Some(mut child) = link.child.take() {
        stop_host_net_process(&mut child.process);
        note_host_net_failure(&mut link, child.started.elapsed());
    }
    let host_config = host_net_state_dir(app)?.join(HOST_CONFIG_FILE_NAME);
    match write_reception_off_to_host_config(&host_config) {
        Ok(()) => {
            log::warn!("[remote] reception was turned off in {} without the host net: {link_failure}", host_config.display());
            Ok(Ok(HostControlReply::Done))
        }
        Err(e) => Err(IpcError::new(ErrorCode::Io, text_git_net::data_save_failed(&host_config.display().to_string(), e))),
    }
}

/// host.json 의 `enabled` 만 false 로 바꾼다 — 나머지(릴레이 · 기기 목록 · 이 빌드가 모르는 필드)는 그대로 둔다.
fn write_reception_off_to_host_config(host_config: &Path) -> std::io::Result<()> {
    let text = match std::fs::read_to_string(host_config) {
        Ok(text) => text,
        // 켠 적이 없다
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // 읽히지 않는 host.json 으로는 net 도 받지 않는다(stateStoreUnusable). 덮어쓰면 손으로 고치던 기기 목록이 사라진다
    let Ok(serde_json::Value::Object(mut config)) = serde_json::from_str(&text) else {
        return Ok(());
    };
    if config.get("enabled") != Some(&serde_json::Value::Bool(true)) {
        return Ok(());
    }
    config.insert("enabled".to_string(), serde_json::Value::Bool(false));
    crate::state::save_bytes_at(host_config, &serde_json::to_vec_pretty(&config)?)
}

fn host_net_request_over_link(app: &AppHandle, request: HostControlRequest) -> Result<HostNetReply, IpcError> {
    let is_query = matches!(
        request,
        HostControlRequest::Status | HostControlRequest::ConfigGet | HostControlRequest::Address | HostControlRequest::Peers | HostControlRequest::AuditTail { .. }
    );
    let reply_timeout = if is_query { HOST_NET_QUERY_REPLY_TIMEOUT } else { HOST_NET_CHANGE_REPLY_TIMEOUT };
    let exited = || IpcError::new(ErrorCode::Network, text_remote::remote_host_net_exited());

    let (request_id, reply_rx, reply_waiters) = {
        let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
        reap_dead_host_net(&mut link);
        if link.child.is_none() && !host_net_state_dir(app)?.join(HOST_CONFIG_FILE_NAME).is_file() {
            if let Some(reply) = host_reply_before_first_enable(&request) {
                return Ok(Ok(reply));
            }
        }
        drop(link);
        let mut link = lock_host_net_link_with_logon_lease(app, reply_timeout)?;
        let child = ensure_host_net_child(&mut link, app)?;
        let (request_id, reply_rx) = child.reply_waiters.lock().unwrap_or_else(|e| e.into_inner()).register().ok_or_else(exited)?;
        let sent = encode_local_json_frame(&GuiToHostNetMessage { id: request_id, request })
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            .and_then(|frame| child.stdin.write_all(&frame))
            .and_then(|()| child.stdin.flush());
        if let Err(e) = sent {
            child.reply_waiters.lock().unwrap_or_else(|e| e.into_inner()).waiting.remove(&request_id);
            return Err(IpcError::new(ErrorCode::Network, text_remote::remote_host_net_send_failed(&e)));
        }
        (request_id, reply_rx, child.reply_waiters.clone())
    };
    // 링크 락을 놓고 기다린다 — 느린 요청 하나가 2초 주기 상태 조회를 줄 세우지 않게.
    match reply_rx.recv_timeout(reply_timeout) {
        Ok(reply) => Ok(reply),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(exited()),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            reply_waiters.lock().unwrap_or_else(|e| e.into_inner()).waiting.remove(&request_id);
            Err(IpcError::new(ErrorCode::Timeout, text_remote::remote_host_net_reply_timed_out(reply_timeout.as_secs())))
        }
    }
}

/// 앱 시작 때: `remote-host/host.json` 이 있을 때만 호스트 net 을 띄운다(§3.2). 없으면 한 번도 켠 적 없는 것 — 프로세스 0.
/// 켜져 있는지는 net 이 자기 `enabled` 를 보고 정한다(꺼져 있으면 소켓을 열지 않는다).
pub(crate) fn start_if_enabled(app: &AppHandle) {
    let has_host_config = match host_net_state_dir(app) {
        Ok(dir) => dir.join(HOST_CONFIG_FILE_NAME).is_file(),
        Err(e) => {
            log::warn!("[remote] host net not started: {e}");
            false
        }
    };
    if !has_host_config {
        return;
    }
    // 바이너리 해시·핸드셰이크가 setup(이벤트 루프 시작 전)을 붙잡지 않게 따로 돈다
    let app = app.clone();
    std::thread::spawn(move || {
        // macOS: 받기가 켜진 채 앱이 떴으면 빠진 권한을 앱이 청한다(이미 있으면 아무것도 띄우지 않는다)
        #[cfg(target_os = "macos")]
        if host_net_state_dir(&app).ok().and_then(|dir| std::fs::read_to_string(dir.join(HOST_CONFIG_FILE_NAME)).ok()).and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()).and_then(|config| config.get("enabled").and_then(serde_json::Value::as_bool)) == Some(true) {
            crate::remote_host_permissions_macos::ask_for_missing_remote_host_permissions();
        }
        start_host_net_with_logon_lease(&app);
    });
}

fn start_host_net_with_logon_lease(app: &AppHandle) {
    let started = lock_host_net_link_with_logon_lease(app, crate::remote_logon_lease::LOGON_LEASE_GRANT_TIMEOUT + HOST_NET_HANDSHAKE_TIMEOUT)
        .and_then(|mut link| ensure_host_net_child(&mut link, app).map(|_| ()));
    if let Err(e) = started {
        log::warn!("[remote] host net not started: {e}");
    }
}

/// 이 GUI 의 세션 자리에 따라 임대를 놓거나 되찾는다(remote-logon-screen §4.5 (5) · §9-Q12). `park` = 끊긴 세션. 놓을 때는 net 을 먼저
/// 끝내고 임대를 놓는다 — 같은 호스트 키의 net 둘이 한 릴레이에서 겹쳐 받지 않게. 쥔 임대가 없으면(서비스 없음 · 주인 아님) 넘겨받을
/// 쪽이 없으니 net 을 그대로 둔다. 앱 종료 정리가 지나갔으면 false — 감시를 끝낸다.
pub(crate) fn follow_logon_lease_session(app: &AppHandle, park: bool, place: crate::remote_logon_lease::LogonLeaseSessionPlace) -> bool {
    let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
    if link.shut_down {
        return false;
    }
    if park == link.logon_lease_parked {
        return true;
    }
    if !park {
        link.logon_lease_parked = false;
        drop(link);
        log::info!("[remote-logon] this session is back ({place:?}) — taking the lease back and starting the host net");
        start_host_net_with_logon_lease(app);
        return true;
    }
    reap_dead_host_net(&mut link);
    if !link.child.as_ref().is_some_and(|child| child.logon_lease.state == RemoteLogonLeaseState::Held) {
        return true;
    }
    link.logon_lease_parked = true;
    link.pending_logon_lease = None;
    let child = link.child.take();
    drop(link);
    let Some(HostNetChild { mut process, stdin, logon_lease, .. }) = child else { return true };
    log::info!("[remote-logon] this session is disconnected — stopping the host net and leaving the console to the logon service");
    // stdin EOF 가 정상 종료 요청이다 — 진행 중인 세션을 끝내고 나간다
    drop(stdin);
    match wait_or_kill_remote_child(&mut process, HOST_NET_EXIT_GRACE) {
        Ok(Some(status)) => log::info!("[remote-logon] host net exited for the disconnected session ({status})"),
        Ok(None) => log::warn!("[remote-logon] host net was still running {}ms after stdin EOF — killed", HOST_NET_EXIT_GRACE.as_millis()),
        Err(e) => log::warn!("[remote-logon] could not reap host net (pid {}): {e}", process.id()),
    }
    drop(logon_lease);
    true
}

/// 지금 net 이 쥔 임대(받는 중이면 "시작 중"). 조회 · 회수 전파가 이 사본의 연결로 서비스에 묻는다 — 링크 락은 곧바로 놓는다.
pub(crate) fn host_net_logon_lease() -> LogonLease {
    let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
    reap_dead_host_net(&mut link);
    if link.logon_lease_starting {
        return LogonLease { state: RemoteLogonLeaseState::Starting, ..LogonLease::none() };
    }
    link.child.as_ref().map(|child| child.logon_lease.clone()).unwrap_or_else(LogonLease::none)
}

/// 로그온 접속을 켠 뒤(승격 enable · refresh): 이미 떠 있는 net 도 임대를 쥔다 — 그렇지 않으면 앱을 다시 켤 때까지 인계 · 회수 · 어긋남
/// 표시가 쥔 연결 없이 돈다. 서비스는 사용자가 로그인해 있으면 받지 않고 있으니 곧바로 `Granted` 를 준다.
pub(crate) fn adopt_logon_lease_for_running_host_net(app: &AppHandle) {
    let started = {
        let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
        reap_dead_host_net(&mut link);
        match &link.child {
            // 연결을 쥔 임대가 있으면 그대로 둔다 — 파이프 인스턴스가 하나라 새로 열어도 바쁨으로 끝난다
            Some(child) if child.logon_lease.connection.is_none() => child.started,
            _ => return,
        }
    };
    let logon_lease = crate::remote_logon_lease::acquire_logon_lease(app);
    let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
    match link.child.as_mut() {
        Some(child) if child.started == started => child.logon_lease = logon_lease.clone(),
        // 그사이 net 이 바뀌었다 — 새 net 은 자기 임대를 받았다
        _ => return,
    }
    drop(link);
    crate::remote_logon_lease::after_host_net_started_with_lease(app.clone(), logon_lease);
}

/// 로그온 접속을 끈 뒤(승격 disable): 서비스가 사라졌으니 쥔 임대를 놓는다.
pub(crate) fn release_logon_lease() {
    let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(child) = link.child.as_mut() {
        child.logon_lease = LogonLease::none();
    }
    link.pending_logon_lease = None;
}

/// 사용자 `host.json`(net 이 원자적으로 바꿔 쓴다). 없으면 기본값 — 켠 적이 없다.
pub(crate) fn read_host_config_file(app: &AppHandle) -> Result<HostConfigFile, String> {
    let path = host_net_state_dir(app).map_err(|e| e.message)?.join(HOST_CONFIG_FILE_NAME);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HostConfigFile::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// 임대를 받는 동안 · 세션이 끊겨 임대를 넘긴 동안의 상태 조회 — net 에 묻지 않고 host.json 만 읽어 곧바로 답한다(§4.4 "시작 중" · §9-Q12).
/// 그 밖이면 None.
pub(crate) fn host_status_while_logon_lease_starting(app: &AppHandle) -> Result<Option<RemoteHostStatusForUi>, IpcError> {
    let message = {
        let link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
        if link.logon_lease_starting {
            text_remote_logon::remote_logon_lease_starting()
        } else if link.logon_lease_parked {
            text_remote_logon::remote_logon_lease_parked()
        } else {
            return Ok(None);
        }
    };
    let enabled = read_host_config_file(app).map(|config| config.enabled).unwrap_or_else(|e| {
        // net 도 이 파일로는 받지 않는다(stateStoreUnusable) — 꺼짐으로 보이는 것이 사실이다
        log::warn!("[remote] host status while starting: {e}");
        false
    });
    Ok(Some(RemoteHostStatusForUi {
        status: RemoteHostStatus {
            enabled,
            listening: false,
            relay: RemoteRelayState::NotConfigured,
            public_address_known: false,
            session: None,
            pending_approval: None,
            error: Some(message.to_string()),
        },
        unavailable_reason: None,
    }))
}

/// 앱 종료 정리의 `remote` 단계(§11.4): stdin 을 닫아 정상 종료를 청하고, 기한까지 기다린 뒤 남으면 kill 한다.
/// "보낸다"에서 끝내면 업데이터가 이어서 덮어쓸 exe 가 아직 잠겨 있다. 로그오프 · 시스템 종료면 그 앞에 인계를 청할 수 있다
/// (`host_net_exit_request`).
pub(crate) fn host_net_shutdown() {
    let child = {
        let mut link = HOST_NET_LINK.lock().unwrap_or_else(|e| e.into_inner());
        link.shut_down = true;
        link.pending_logon_lease = None;
        link.child.take()
    };
    let Some(HostNetChild { mut process, mut stdin, reply_waiters, logon_lease, .. }) = child else {
        return;
    };
    let handover_request = host_net_exit_request(windows_session_is_ending(), logon_lease.state);
    if handover_request.is_some() {
        // 인계를 청하기 **전에** 알린다 — 뷰어는 인계 Bye 를 받자마자 다시 걸고, 그때 서비스가 이 세션이 끝나는 중임을 알아야 여기에 도우미를
        // 띄우지 않고 새 로그온 화면이 설 때까지 그 접속을 쥔다(remote-logon-screen §4.3 끝나는 콘솔)
        crate::remote_logon_lease::announce_session_ending(&logon_lease);
    }
    // 답은 기다리지 않고 받을 자리만 쥔다(놓으면 읽기 스레드가 "늦은 답"으로 적는다) — net 은 요청을 뒤의 EOF 보다 먼저 읽어 인계로 끝난다
    let _handover_reply = handover_request.and_then(|request| {
        let Some((request_id, reply_rx)) = reply_waiters.lock().unwrap_or_else(|e| e.into_inner()).register() else {
            log::warn!("[remote-logon] this Windows session is ending, but the host net link is already closed — no handover request");
            return None;
        };
        let sent = encode_local_json_frame(&GuiToHostNetMessage { id: request_id, request })
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            .and_then(|frame| stdin.write_all(&frame))
            .and_then(|()| stdin.flush());
        match sent {
            Ok(()) => log::info!("[remote-logon] this Windows session is ending — asked the host net to hand the session over to the logon service"),
            Err(e) => log::warn!("[remote-logon] this Windows session is ending, but the handover request did not reach the host net: {e}"),
        }
        Some(reply_rx)
    });
    // stdin EOF 가 정상 종료 요청이다 — net 이 세션을 끝내고 도우미 정리를 기다린 뒤 나간다
    drop(stdin);
    match wait_or_kill_remote_child(&mut process, HOST_NET_EXIT_GRACE) {
        Ok(Some(status)) => log::info!("[remote] host net exited on stdin EOF ({status})"),
        Ok(None) => log::warn!("[remote] host net was still running {}ms after stdin EOF — killed", HOST_NET_EXIT_GRACE.as_millis()),
        Err(e) => log::warn!("[remote] could not reap host net (pid {}): {e}", process.id()),
    }
    // net 이 끝난 뒤에 임대를 놓는다 — 같은 호스트 키의 net 둘이 한 릴레이에서 겹쳐 받지 않게(`follow_logon_lease_session` 과 같다)
    drop(logon_lease);
}

/// 앱이 끝날 때 stdin EOF 앞에 net 에 보낼 요청(remote-logon-screen §4.5 (1) 1). None = EOF 만 → `Bye { hostShutdown }`.
/// 인계는 로그오프 · 시스템 종료 중이고 로그온 화면 서비스의 임대를 쥐었을 때뿐이다 — 이어받을 서비스가 없는데 `hostHandover` 를 보내면
/// 뷰어가 2분 동안 헛되이 다시 건다. 사용자가 앱만 끈 것은 세션이 끝나는 것이 아니라 인계가 아니다.
pub(crate) fn host_net_exit_request(session_ending: bool, lease: RemoteLogonLeaseState) -> Option<HostControlRequest> {
    (session_ending && lease == RemoteLogonLeaseState::Held).then_some(HostControlRequest::ExitForLogonHandover)
}

/// 이 Windows 세션이 로그오프 · 시스템 종료 중인가. 앱 종료 정리(tao 가 `WM_ENDSESSION` 을 `RunEvent::Exit` 로 준다)가 사용자의
/// 종료와 가르는 데 쓴다 — 창 메시지를 따로 받지 않는다.
pub(crate) fn windows_session_is_ending() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
        unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
    }
    #[cfg(not(windows))]
    false
}

/// 로그오프 때 이 앱을 호스트 net 보다 먼저 끝내게 한다(기본 0x280 → 0x300, "응용 중 먼저" 구간의 맨 아래).
/// net 은 shell32 · ole32 를 통해 user32 를 싣는 창 없는 프로세스라 `CTRL_LOGOFF_EVENT` 를 받지 못하고(SetConsoleCtrlHandler 문서),
/// 시스템이 차례가 오면 말없이 끝낸다(실기: 종료 코드 0x40010004, Bye 없음 → 뷰어가 33초 뒤에야 끊김을 앎). 이 앱이 먼저 차례를
/// 받아야 종료 정리가 살아 있는 net 에 인계 · EOF 를 전할 수 있다. 프로세스 전체 값이라 net 을 띄울 때마다 다시 걸어도 같다.
#[cfg(windows)]
fn shut_down_before_the_host_net() {
    use windows_sys::Win32::System::Threading::SetProcessShutdownParameters;
    if unsafe { SetProcessShutdownParameters(0x300, 0) } == 0 {
        log::warn!("[remote] shutdown order not raised above the host net: {}", std::io::Error::last_os_error());
    }
}

/// 호스트 GUI 의 "파일 기록" — `file-audit.log` 최근 줄(최신이 먼저), 읽기만 한다. 접속 기록과 달리 net 을 거치지 않는다: 같은
/// 상태 폴더의 파일이고, net 이 꺼져 있어도 지난 기록은 보여야 한다. 서비스 모드(M2)가 상태 폴더를 옮기면 이 경로도 따라가야 한다.
#[tauri::command(async)]
pub fn remote_host_file_audit_tail(app: AppHandle, limit: u32) -> Result<Vec<FileAuditEntry>, IpcError> {
    let current = host_net_state_dir(&app)?.join(FILE_AUDIT_FILE_NAME);
    // net 의 회전 규칙(host_audit.rs `rotated_audit_path`) — 한 세대 `.1`
    let rotated = current.with_file_name(format!("{FILE_AUDIT_FILE_NAME}.1"));
    let read = |path: &Path| match std::fs::read(path) {
        // 쓰는 도중 잘린 마지막 줄이 UTF-8 중간에서 끊겼을 수 있다 — 그 줄만 파싱에서 빠지고 나머지는 보인다
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(IpcError::new(ErrorCode::Io, text_remote::remote_host_file_audit_read_failed(path.display(), e))),
    };
    Ok(file_audit_tail(&read(&current)?, &read(&rotated)?, limit as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_control_messages::{HostControlFailureCode, RemoteApprovalDecision, RemoteHostConfigPatch};
    use gpv_remote_core::local_frame::LOCAL_FRAME_BODY_MAX_BYTES;

    #[test]
    fn host_net_args_follow_the_process_contract() {
        let state_dir = Path::new("data").join("remote-host");
        let args = |dev_tools| -> Vec<String> { host_net_args(&state_dir, Path::new("bin/agent.exe"), dev_tools).iter().map(|a| a.to_string_lossy().into_owned()).collect() };
        let state = state_dir.to_string_lossy().into_owned();
        // 스위치가 꺼져 있으면 dev 플래그는 하나도 나가지 않는다 — 피처 없는 net 은 그것을 "알 수 없는 인자"로 거절한다. 캡쳐 도구
        // 경로(옛 `--capture-tool`)도 없다 — 캡쳐 자식은 도우미 자신이다(N4)
        assert_eq!(args(RemoteDevTools::Off), ["--host", "--state-dir", state.as_str(), "--agent-exe", "bin/agent.exe"]);
        // 릴레이만: 도우미는 진짜여야 한다 — 가짜 기록 파일 인자가 붙으면 net 이 도우미를 --fake 로 띄운다
        assert_eq!(args(RemoteDevTools::LocalTestRelay), ["--host", "--state-dir", state.as_str(), "--agent-exe", "bin/agent.exe", "--dev-local-relay"]);
        let fake_log = state_dir.join("fake-agent-input.jsonl").to_string_lossy().into_owned();
        assert_eq!(
            args(RemoteDevTools::LocalTestRelayAndFakeAgent),
            ["--host", "--state-dir", state.as_str(), "--agent-exe", "bin/agent.exe", "--dev-local-relay", "--dev-fake-agent-log", fake_log.as_str()]
        );
    }

    #[test]
    fn dev_switches_need_the_feature_and_e2e_never_falls_back_to_the_real_agent() {
        use std::ffi::OsStr;
        let (on, off) = (Some(OsStr::new("1")), Some(OsStr::new("0")));
        for feature_built in [false, true] {
            assert_eq!(remote_dev_tools_for_switches(None, None, feature_built), Ok(RemoteDevTools::Off));
            assert_eq!(remote_dev_tools_for_switches(off, Some(OsStr::new("")), feature_built), Ok(RemoteDevTools::Off));
        }
        assert_eq!(remote_dev_tools_for_switches(on, None, true), Ok(RemoteDevTools::LocalTestRelayAndFakeAgent));
        assert_eq!(remote_dev_tools_for_switches(None, on, true), Ok(RemoteDevTools::LocalTestRelay));
        // 둘 다 켜져 있으면 가짜 도우미가 이긴다
        assert_eq!(remote_dev_tools_for_switches(on, on, true), Ok(RemoteDevTools::LocalTestRelayAndFakeAgent));
        // e2e 가 켰는데 피처 없는 빌드 — 진짜 도우미(실제 화면 캡쳐·입력 주입)로 떨어지지 않고 거절한다
        assert_eq!(remote_dev_tools_for_switches(on, None, false), Err(()));
        assert_eq!(remote_dev_tools_for_switches(on, on, false), Err(()));
        // 릴레이 스위치만이면 피처 없는 빌드는 출하 동작 그대로다(도우미는 어차피 진짜다)
        assert_eq!(remote_dev_tools_for_switches(None, on, false), Ok(RemoteDevTools::Off));

        // 뷰어 net 의 --dev-insecure-relay 는 둘 중 어느 쪽이든 붙는다
        assert!(!RemoteDevTools::Off.uses_local_test_relay());
        assert!(RemoteDevTools::LocalTestRelay.uses_local_test_relay() && RemoteDevTools::LocalTestRelayAndFakeAgent.uses_local_test_relay());
    }

    #[test]
    fn net_stderr_lines_lose_control_and_bidi_characters_before_the_app_log() {
        // ESC · \r 은 터미널로 로그를 볼 때 앞 글자를 덮고, U+202E 는 글자 순서를 뒤집는다
        let line = b"remote-net: connecting to the host failed: closed by peer: \x1b[2K\r[2026-11-27][ERROR] forged\x00 \xe2\x80\xae txt.exe \xff  \r\n";
        assert_eq!(
            remote_net_stderr_line_for_log(line),
            "remote-net: connecting to the host failed: closed by peer: [2K[2026-11-27][ERROR] forged  txt.exe \u{FFFD}"
        );
        assert_eq!(remote_net_stderr_line_for_log(b"relay connected\n"), "relay connected");
        assert_eq!(remote_net_stderr_line_for_log("거실 PC 연결됨\r\n".as_bytes()), "거실 PC 연결됨");
        assert_eq!(remote_net_stderr_line_for_log(b"\n"), "");
    }

    #[test]
    fn host_net_restarts_are_rate_limited_after_quick_failures() {
        assert!(host_net_restart_allowed(0, None));
        assert!(host_net_restart_allowed(HOST_NET_MAX_QUICK_FAILURES - 1, Some(Duration::ZERO)));
        // 세 번 연달아 죽으면 식을 때까지 다시 띄우지 않는다 — 2초 주기 상태 조회가 무한 재시작이 되지 않게
        assert!(!host_net_restart_allowed(HOST_NET_MAX_QUICK_FAILURES, Some(Duration::from_secs(2))));
        assert!(!host_net_restart_allowed(HOST_NET_MAX_QUICK_FAILURES + 5, Some(HOST_NET_RETRY_COOLDOWN - Duration::from_millis(1))));
        assert!(host_net_restart_allowed(HOST_NET_MAX_QUICK_FAILURES + 5, Some(HOST_NET_RETRY_COOLDOWN)));

        assert_eq!(quick_failures_after_host_net_exit(0, Duration::from_secs(1)), 1);
        assert_eq!(quick_failures_after_host_net_exit(2, Duration::from_secs(1)), 3);
        // 오래 살다 죽은 것은 새로 센다
        assert_eq!(quick_failures_after_host_net_exit(7, HOST_NET_STABLE_AFTER), 1);
        assert_eq!(quick_failures_after_host_net_exit(u32::MAX, Duration::ZERO), u32::MAX);
    }

    #[test]
    fn only_the_host_nets_elevated_token_exit_code_turns_a_start_failure_into_the_elevated_reason() {
        let generic = || IpcError::new(ErrorCode::Network, "generic");
        assert!(matches!(host_net_start_failure_for_exit_code(Some(REMOTE_NET_EXIT_ELEVATED_TOKEN), generic()), HostNetStartFailure::ElevatedToken));
        // 도우미의 승격 거부 코드(7)는 net 의 종료 코드가 아니다 · 죽인 net(None) · 다른 실패는 부르는 쪽의 문구 그대로
        for exit_code in [None, Some(0), Some(1), Some(2), Some(3), Some(gpv_remote_core::local_frame::AGENT_EXIT_ELEVATED_TOKEN)] {
            match host_net_start_failure_for_exit_code(exit_code, generic()) {
                HostNetStartFailure::Failed(e) => assert_eq!((e.code, e.message.as_str()), (ErrorCode::Network, "generic"), "{exit_code:?}"),
                HostNetStartFailure::ElevatedToken => panic!("{exit_code:?} became the elevated-token reason"),
            }
        }
        // 그 사유는 사용자에게 보이는 문구다(일반 문구가 아니다)
        let shown = host_net_elevated_token_error();
        assert_eq!(shown.message, text_remote::remote_host_elevated_token_refused());
        assert_ne!(shown.message, text_remote::remote_host_net_exited());
    }

    /// 로그오프 · 시스템 종료로 앱이 끝날 때만, 그리고 로그온 화면 서비스가 받기를 이어받을 때(임대를 쥐었을 때)만 인계다 — 그 밖은
    /// stdin EOF 만 보내 net 이 `hostShutdown` 으로 끝난다(뷰어는 다시 걸지 않고 곧바로 끝을 안다).
    #[test]
    fn only_a_session_ending_with_a_held_logon_lease_asks_the_host_net_to_hand_over() {
        assert_eq!(host_net_exit_request(true, RemoteLogonLeaseState::Held), Some(HostControlRequest::ExitForLogonHandover));
        for lease in [
            RemoteLogonLeaseState::None,
            RemoteLogonLeaseState::Starting,
            RemoteLogonLeaseState::TimedOut,
            RemoteLogonLeaseState::ServiceMissing,
            RemoteLogonLeaseState::NotOwner,
            RemoteLogonLeaseState::ServerMismatch,
            RemoteLogonLeaseState::Failed,
        ] {
            assert_eq!(host_net_exit_request(true, lease), None, "{lease:?}");
        }
        // 사용자가 앱만 끈 것은 인계가 아니다 — 임대를 쥐었어도
        assert_eq!(host_net_exit_request(false, RemoteLogonLeaseState::Held), None);
        assert_eq!(host_net_exit_request(false, RemoteLogonLeaseState::None), None);
        // 시험을 도는 이 세션은 끝나는 중이 아니다 — 아니면 위의 앱 종료 정리가 모든 종료를 인계로 볼 것이다
        assert!(!windows_session_is_ending());
    }

    #[test]
    fn host_net_replies_are_paired_by_request_id() {
        let mut waiters = HostNetReplyWaiters::default();
        let (first_id, first_rx) = waiters.register().unwrap();
        let (second_id, second_rx) = waiters.register().unwrap();
        assert_ne!(first_id, second_id);

        // 응답은 요청 순서와 무관하게 id 로 간다
        let refused = HostControlFailure { code: HostControlFailureCode::Busy, target: None };
        assert!(waiters.deliver(second_id, Err(refused.clone())));
        assert!(waiters.deliver(first_id, Ok(HostControlReply::Done)));
        assert_eq!(first_rx.try_recv(), Ok(Ok(HostControlReply::Done)));
        assert_eq!(second_rx.try_recv(), Ok(Err(refused)));

        // 같은 id 의 두 번째 응답 · 모르는 id · 기다리던 쪽이 떠난 id 는 배달되지 않는다
        assert!(!waiters.deliver(first_id, Ok(HostControlReply::Done)));
        assert!(!waiters.deliver(9_999, Ok(HostControlReply::Done)));
        let (gone_id, gone_rx) = waiters.register().unwrap();
        drop(gone_rx);
        assert!(!waiters.deliver(gone_id, Ok(HostControlReply::Done)));

        // 링크가 닫히면 기다리던 쪽은 끊김으로 깨고, 그 뒤의 등록은 거절된다
        let (_, waiting_rx) = waiters.register().unwrap();
        waiters.close();
        assert_eq!(waiting_rx.recv_timeout(Duration::from_secs(5)), Err(mpsc::RecvTimeoutError::Disconnected));
        assert!(waiters.register().is_none());
    }

    #[test]
    fn read_local_frame_reads_back_what_core_encodes() {
        let request = GuiToHostNetMessage { id: 4, request: HostControlRequest::AuditTail { limit: 50 } };
        let mut stream = encode_local_version_frame("0.17.0").unwrap();
        stream.extend(encode_local_json_frame(&request).unwrap());
        let mut reader = std::io::Cursor::new(stream);

        let (kind, body) = read_local_frame(&mut reader).unwrap();
        assert_eq!(kind, LocalFrameKind::Json);
        assert_eq!(check_local_version(&body, "0.17.0"), Ok(()));
        let (_, body) = read_local_frame(&mut reader).unwrap();
        assert_eq!(decode_local_json_body::<GuiToHostNetMessage>(&body), Ok(request));
        // 프레임 경계에서 끝난 스트림 = 상대가 닫았다
        assert_eq!(read_local_frame(&mut reader).unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);

        // 상한을 넘는 길이는 본문을 할당하기 전에 거절한다
        let mut oversized = ((LOCAL_FRAME_BODY_MAX_BYTES + 2) as u32).to_le_bytes().to_vec();
        oversized.push(LocalFrameKind::Json as u8);
        assert_eq!(read_local_frame(&mut std::io::Cursor::new(oversized)).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        // 본문이 잘린 프레임
        let mut truncated = encode_local_version_frame("0.17.0").unwrap();
        truncated.truncate(truncated.len() - 3);
        assert_eq!(read_local_frame(&mut std::io::Cursor::new(truncated)).unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn only_queries_are_answered_before_the_first_enable() {
        let Some(HostControlReply::Status { status }) = host_reply_before_first_enable(&HostControlRequest::Status) else {
            panic!("a Status request must get a Status reply");
        };
        assert!(!status.enabled && !status.listening);
        assert_eq!(status.relay, RemoteRelayState::NotConfigured);
        assert_eq!((status.session, status.pending_approval, status.error), (None, None, None));
        // 응답 변형이 요청과 맞아야 커맨드가 받는다
        assert_eq!(host_reply_before_first_enable(&HostControlRequest::ConfigGet), Some(HostControlReply::Config { config: RemoteHostConfig { relay_urls: DEFAULT_HOST_RELAY_URLS.iter().map(|url| url.to_string()).collect(), idle_disconnect_minutes: 0, port_mapping: false } }));
        assert_eq!(
            host_reply_before_first_enable(&HostControlRequest::Address),
            Some(HostControlReply::Address { address: RemoteHostAddress { address: None, allowlist_line: None } })
        );
        assert_eq!(host_reply_before_first_enable(&HostControlRequest::Peers), Some(HostControlReply::Peers { peers: vec![] }));
        assert_eq!(host_reply_before_first_enable(&HostControlRequest::AuditTail { limit: 50 }), Some(HostControlReply::Audit { entries: vec![] }));

        // 바꾸는 요청은 여기서 답하지 않는다 — net 이 받아 host.json 에 남겨야 한다
        let viewer_id = || "gpv-rv1:AA".to_string();
        for change in [
            HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled: Some(true), relay_urls: None } },
            HostControlRequest::PeerAdd { viewer_id: viewer_id(), name: "desk".into(), allow_control: true },
            HostControlRequest::PeerUpdate { viewer_id: viewer_id(), name: "desk".into(), allow_control: false, auto_approve: false, logon_access: None },
            HostControlRequest::PeerRemove { viewer_id: viewer_id() },
            HostControlRequest::SessionDecide { request_id: "r1".into(), decision: RemoteApprovalDecision::Reject, remember: false },
            HostControlRequest::SessionStop { session_id: "s1".into() },
            HostControlRequest::SessionDowngrade { session_id: "s1".into() },
            HostControlRequest::Unknown,
        ] {
            assert_eq!(host_reply_before_first_enable(&change), None, "{change:?}");
        }
    }

    #[test]
    fn turning_reception_off_is_written_to_host_json_when_the_host_net_cannot_answer() {
        let config_set = |enabled, relay_urls| HostControlRequest::ConfigSet { patch: RemoteHostConfigPatch { idle_disconnect_minutes: None, port_mapping: None, enabled, relay_urls } };
        assert!(request_only_turns_reception_off(&config_set(Some(false), None)));
        // 켜기 · 릴레이 변경이 섞인 요청은 올리는 변경이다 — net 없이 GUI 가 대신 쓰지 않는다
        for elevating in [config_set(Some(true), None), config_set(None, Some(vec![])), config_set(Some(false), Some(vec![])), HostControlRequest::Status] {
            assert!(!request_only_turns_reception_off(&elevating), "{elevating:?}");
        }

        let tmp = tempfile::tempdir().unwrap();
        let host_config = tmp.path().join("remote-host").join(HOST_CONFIG_FILE_NAME);
        // 켠 적이 없으면 만들지 않는다 — 파일이 생기면 다음 앱 시작이 net 을 띄운다
        write_reception_off_to_host_config(&host_config).unwrap();
        assert!(!host_config.exists());

        std::fs::create_dir_all(host_config.parent().unwrap()).unwrap();
        let peer = serde_json::json!({ "viewerId": "gpv-rv1:AA", "name": "desk", "allowControl": true, "addedAtMs": 5, "lastConnectedAtMs": null, "controlGrantedBefore": true });
        let written = serde_json::json!({ "enabled": true, "relayUrls": ["https://relay.example.com"], "peers": [peer], "addedByALaterBuild": 7 });
        std::fs::write(&host_config, serde_json::to_vec(&written).unwrap()).unwrap();
        write_reception_off_to_host_config(&host_config).unwrap();
        let mut expected = written.clone();
        expected["enabled"] = false.into();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&host_config).unwrap()).unwrap(), expected);
        let leftovers: Vec<_> = std::fs::read_dir(host_config.parent().unwrap()).unwrap().flatten().map(|entry| entry.file_name()).filter(|name| *name != HOST_CONFIG_FILE_NAME).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // 읽히지 않는 파일은 건드리지 않는다(net 도 그 파일로는 받지 않는다)
        std::fs::write(&host_config, b"{ \"enabled\": true, ").unwrap();
        write_reception_off_to_host_config(&host_config).unwrap();
        assert_eq!(std::fs::read(&host_config).unwrap(), b"{ \"enabled\": true, ");
    }

    const REMOTE_HOST_STATUS_UI_KEYS: [&str; 8] = ["enabled", "error", "listening", "pendingApproval", "publicAddressKnown", "relay", "session", "unavailableReason"];

    fn remote_host_status_json_keys(status: &RemoteHostStatusForUi) -> Vec<String> {
        let json = serde_json::to_value(status).unwrap();
        let mut keys: Vec<String> = json.as_object().unwrap().keys().cloned().collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn an_elevated_run_answers_status_from_host_json_as_unavailable() {
        let status_of = |text: Option<&str>| host_status_while_host_net_refused(text);
        // 켠 채로 둔 PC: 스위치는 켜짐으로 보여야 [끄기]를 누를 수 있다 — 받지는 않는다
        let on = status_of(Some(r#"{ "enabled": true, "relayUrls": ["https://relay.example.com"], "peers": [] }"#));
        assert!(on.status.enabled && !on.status.listening);
        assert_eq!(on.unavailable_reason.as_deref(), Some(text_remote::remote_host_elevated_token_refused()));
        assert_eq!((on.status.relay, on.status.public_address_known), (RemoteRelayState::NotConfigured, false));
        assert!(on.status.session.is_none() && on.status.pending_approval.is_none() && on.status.error.is_none());
        // 끈 PC · 켠 적 없는 PC · 읽히지 않는 파일 · enabled 가 참이 아닌 값 — 전부 꺼짐이고 사유는 그대로 붙는다
        for text in [Some(r#"{ "enabled": false }"#), None, Some("{ \"enabled\": true, "), Some(r#"{ "enabled": "true" }"#), Some("[]")] {
            let off = status_of(text);
            assert!(!off.status.enabled && !off.status.listening, "{text:?}");
            assert_eq!(off.unavailable_reason.as_deref(), Some(text_remote::remote_host_elevated_token_refused()), "{text:?}");
        }
        // 프런트가 보는 키는 net 이 보낸 상태와 같다
        assert_eq!(remote_host_status_json_keys(&on), REMOTE_HOST_STATUS_UI_KEYS);
        assert_eq!(serde_json::to_value(&on).unwrap()["unavailableReason"], text_remote::remote_host_elevated_token_refused());
    }

    #[test]
    fn listen_failure_codes_become_text_and_the_rest_of_the_status_is_kept() {
        let status = RemoteHostStatus {
            enabled: true,
            listening: false,
            relay: RemoteRelayState::Failed,
            public_address_known: false,
            session: None,
            pending_approval: None,
            error: Some(RemoteHostListenFailure::RelayRefused),
        };
        let for_ui = remote_host_status_for_ui(status.clone());
        assert_eq!(for_ui.status.error.as_deref(), Some(text_remote::remote_listen_relay_refused()));
        assert_eq!((for_ui.status.enabled, for_ui.status.listening, for_ui.status.relay), (true, false, RemoteRelayState::Failed));
        // net 이 보낸 상태는 net 이 떠 있다는 뜻이다 — "받을 수 없음"이 아니다
        assert_eq!(for_ui.unavailable_reason, None);
        // 프런트 타입의 키가 전부 나간다 — pendingApproval 이 빠지면(undefined) 다음 상태 조회가 떠 있는 승인 창을 닫는다
        assert_eq!(remote_host_status_json_keys(&for_ui), REMOTE_HOST_STATUS_UI_KEYS);
        assert_eq!(remote_host_status_for_ui(RemoteHostStatus { error: None, ..status }).status.error, None);

        let texts: std::collections::BTreeSet<&str> = [
            text_remote::remote_listen_endpoint_bind_failed(),
            text_remote::remote_listen_relay_unreachable(),
            text_remote::remote_listen_relay_refused(),
            text_remote::remote_listen_state_store_unusable(),
        ]
        .into_iter()
        .collect();
        assert_eq!(texts.len(), 4, "each listen failure needs its own sentence");
    }

    #[test]
    fn remote_binaries_are_copied_once_into_a_content_hash_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let built_dir = tmp.path().join("target");
        let bin_root = tmp.path().join("remote-bin");
        std::fs::create_dir_all(&built_dir).unwrap();
        let net_name = remote_binary_file_name(REMOTE_NET_BIN);
        let agent_name = remote_binary_file_name(REMOTE_AGENT_BIN);
        std::fs::write(built_dir.join(&net_name), b"net build 1").unwrap();
        std::fs::write(built_dir.join(&agent_name), b"agent build 1").unwrap();

        let first = copy_remote_binaries_by_content_hash(&built_dir, &bin_root).unwrap();
        assert_eq!(std::fs::read(&first.net).unwrap(), b"net build 1");
        assert_eq!(std::fs::read(&first.agent).unwrap(), b"agent build 1");
        assert_eq!(first.net.parent(), first.agent.parent());
        assert_eq!(first.net.parent().unwrap().parent(), Some(bin_root.as_path()));

        // 같은 빌드는 같은 폴더를 가리키고, 이미 놓인 파일은 다시 쓰지 않는다(먼저 뜬 앱이 잠그고 있어도 된다)
        std::fs::write(&first.net, b"in use by the first app").unwrap();
        let again = copy_remote_binaries_by_content_hash(&built_dir, &bin_root).unwrap();
        assert_eq!(again.net, first.net);
        assert_eq!(std::fs::read(&again.net).unwrap(), b"in use by the first app");

        // 다시 빌드한 바이너리는 다른 폴더로 간다 — 옛 사본을 덮지 않는다
        std::fs::write(built_dir.join(&agent_name), b"agent build 2").unwrap();
        let rebuilt = copy_remote_binaries_by_content_hash(&built_dir, &bin_root).unwrap();
        assert_ne!(rebuilt.net.parent(), first.net.parent());
        assert_eq!(std::fs::read(&rebuilt.agent).unwrap(), b"agent build 2");
        assert_eq!(std::fs::read(&first.agent).unwrap(), b"agent build 1");
        let leftovers: Vec<_> = std::fs::read_dir(rebuilt.net.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().ends_with(".partial")).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // 하나라도 없으면 조용히 넘어가지 않는다
        std::fs::remove_file(built_dir.join(&net_name)).unwrap();
        assert_eq!(copy_remote_binaries_by_content_hash(&built_dir, &bin_root).err().map(|e| e.kind()), Some(std::io::ErrorKind::NotFound));
    }

    /// stdin 이 닫힐 때까지 사는 진짜 자식 — 호스트 net 의 "stdin EOF = 정상 종료"와 같은 모양이다.
    fn child_that_lives_until_stdin_eof() -> Child {
        let mut command = if cfg!(windows) {
            let mut findstr = Command::new("findstr");
            findstr.arg("gpv-remote-test");
            findstr
        } else {
            Command::new("cat")
        };
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command.spawn().unwrap()
    }

    #[test]
    fn a_child_gets_its_grace_period_and_is_killed_after_it() {
        // stdin 을 닫으면 기한 안에 스스로 끝난다 → 종료 상태가 돌아온다
        let mut polite = child_that_lives_until_stdin_eof();
        drop(polite.stdin.take());
        assert!(wait_or_kill_remote_child(&mut polite, Duration::from_secs(10)).unwrap().is_some());

        // stdin 이 열려 있으면 끝나지 않는다 → 기한 뒤 kill, 그리고 거둬져 있다
        let mut lingering = child_that_lives_until_stdin_eof();
        let started = Instant::now();
        assert!(wait_or_kill_remote_child(&mut lingering, Duration::from_millis(150)).unwrap().is_none());
        assert!(started.elapsed() >= Duration::from_millis(150));
        assert!(lingering.try_wait().unwrap().is_some(), "killed child must already be reaped");
    }

    /// 원격 초당 장 수 벤치(tests/bench/remote-fps.mjs)의 스위치는 dev 피처 빌드에만 있어야 한다 — 출하본이 환경 변수 하나로 장면 파일을
    /// 화면 대신 보내거나 net · 도우미를 다른 폴더에서 집으면 안 된다. 스위치 이름의 정의가 cfg 아래에 있으면 피처 없는 빌드에서 그
    /// 이름을 쓰는 코드는 컴파일되지 않으므로, 이름 리터럴이 (가) cfg 로 묶인 모듈 파일 안이나 (나) 바로 윗줄이 그 피처의 cfg 인 곳에만
    /// 있는지 본다. 이름은 조각으로 둔다 — 통째로 쓰면 이 시험이 자기 자신을 잡는다.
    #[test]
    fn remote_bench_switches_exist_only_in_dev_feature_builds() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let gated_modules = [
            ("remote/agent/src", "capture_corpus", "fake-agent"),
            ("remote/agent/src", "capture_fault_injection", "remote-fault-injection"),
            ("remote/net/src", "dev_link_emulation", "local-test-relay"),
        ];
        for (dir, module, feature) in gated_modules {
            let lib = std::fs::read_to_string(root.join(dir).join("lib.rs")).unwrap();
            let lines: Vec<&str> = lib.lines().map(str::trim).collect();
            let at = lines.iter().position(|line| *line == format!("mod {module};")).unwrap_or_else(|| panic!("{dir}/lib.rs declares no mod {module}"));
            assert_eq!(lines[at - 1], format!("#[cfg(feature = \"{feature}\")]"), "{dir}/lib.rs: mod {module} must compile only with {feature}");
        }
        let switches = [
            ("FAKE_CORPUS", "fake-agent"),
            ("FAKE_LOGICAL_CPUS", "fake-agent"),
            ("FAKE_PHYSICAL_CPUS", "fake-agent"),
            ("FAKE_FRAME_LOG", "fake-agent"),
            ("FAKE_SCREEN_CODEC_PROFILE", "fake-agent"),
            ("FAULT", "remote-fault-injection"),
            ("DEV_LINK", "local-test-relay"),
            ("BIN_DIR", "remote-dev-tools"),
        ];
        // 조각으로 둔다 — 이 파일도 훑으므로 통째로 쓰면 아래의 "조립된 이름" 검사가 이 시험을 잡는다
        let prefix = ["GPV", "REMOTE", ""].join("_");
        let mut found = vec![0; switches.len()];
        let mut stack: Vec<std::path::PathBuf> = ["src", "remote/agent/src", "remote/net/src", "remote/core/src", "remote/bins/src"].iter().map(|dir| root.join(dir)).collect();
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().map(|entry| entry.unwrap().path()));
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") || gated_modules.iter().any(|(_, module, _)| path.file_stem().is_some_and(|stem| stem == *module)) {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = source.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                // format!("…{x}") · concat!("…", "FAKE_…") 로 조립한 이름은 아래의 리터럴 검사를 지난다 — 조립 자체를 막는다(CLAUDE.md: 식별자를 런타임에 조립하지 않는다)
                assert!(
                    !line.contains(&format!("{prefix}\"")) && !line.contains(&format!("{prefix}{{")),
                    "{}:{} assembles a {prefix}… name — write the whole name as one literal so this test can see it",
                    path.display(),
                    index + 1
                );
                for (switch, (name, feature)) in switches.iter().enumerate() {
                    if !line.contains(&format!("\"{prefix}{name}")) {
                        continue;
                    }
                    found[switch] += 1;
                    let above = index.checked_sub(1).map_or("", |above| lines[above].trim());
                    assert_eq!(above, format!("#[cfg(feature = \"{feature}\")]"), "{}:{} names {prefix}{name} outside the {feature} feature", path.display(), index + 1);
                }
            }
        }
        // 이름을 바꾸거나 지워서 검사가 아무것도 안 보게 되면 빨개진다 — 모듈 안에만 있는 것(장면 · 동영상 프로필 스위치 · 회선)은 위의 mod 선언이 지킨다
        for ((name, _), count) in switches.iter().zip(found) {
            assert!(count > 0 || matches!(*name, "FAKE_CORPUS" | "FAKE_SCREEN_CODEC_PROFILE" | "FAULT" | "DEV_LINK"), "{prefix}{name} was not found — update this test");
        }
    }

    /// 원격 결함 주입(도우미 capture_fault_injection.rs · 뷰어 remote-screen-fault.ts)은 개발 빌드 전용이다 — 출하본이 환경 변수 하나로 원격
    /// 화면을 깨뜨리면 안 된다. 릴리스 설치 파일을 굽는 설정 어디에서도 그 피처(또는 그것을 켜는 dev-tools)가 켜지지 않는지 본다. 뷰어 쪽은
    /// 릴리스 번들을 구워 보는 tests/remote/check-remote-fault-not-shipped.mjs 가 지킨다.
    #[test]
    fn remote_fault_injection_never_reaches_a_release_build() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let repo = root.parent().unwrap();
        let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        // 조각으로 둔다 — 통째로 쓰면 이 파일(src-tauri/src)을 훑는 다른 검사가 이 시험을 잡을 수 있다
        let feature = ["remote", "fault", "injection"].join("-");
        let release_yml = read(&repo.join(".github/workflows/release.yml"));
        let stage = read(&repo.join("scripts/stage-remote-bins.mjs"));
        for (path, text) in [
            ("release.yml", release_yml.clone()),
            ("stage-remote-bins.mjs", stage.clone()),
            ("tauri.conf.json", read(&root.join("tauri.conf.json"))),
            ("tauri.remote-bins.conf.json", read(&root.join("tauri.remote-bins.conf.json"))),
            ("src-tauri/Cargo.toml", read(&root.join("Cargo.toml"))),
        ] {
            assert!(!text.contains(&feature), "{path} names the {feature} feature");
        }
        // 릴리스의 원격 실행 파일은 stage-remote-bins 가 피처 없이 굽는다 — dev-tools 가 이 피처를 켠다
        assert!(stage.contains("\"gpv-remote-bins\"") && !stage.contains("--features") && !stage.contains("--all-features"), "stage-remote-bins.mjs builds the remote binaries with features");
        assert!(!release_yml.contains("--all-features") && !release_yml.contains("dev-tools") && !release_yml.contains("build:remote-bins"), "release.yml builds with the dev features");
        // 이 피처를 켜는 곳은 도우미 · bins 의 피처 표뿐이고, 어느 것도 기본 피처가 아니다
        for manifest in ["remote/agent/Cargo.toml", "remote/bins/Cargo.toml"] {
            let text = read(&root.join(manifest));
            assert!(text.contains(&format!("{feature} = [")), "{manifest} no longer declares {feature} — update this test");
            assert!(!text.lines().any(|line| line.trim_start().starts_with("default") && (line.contains(&feature) || line.contains("dev-tools"))), "{manifest} turns {feature} on by default");
        }
        let package = read(&repo.join("package.json"));
        let scripts_turning_it_on: Vec<&str> = package.lines().filter(|line| line.contains(" dev-tools") || line.contains(&feature)).map(str::trim).collect();
        assert!(scripts_turning_it_on.iter().all(|line| line.starts_with("\"build:remote-bins\"")), "{scripts_turning_it_on:?}");
    }
}
