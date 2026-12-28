//! net `--logon-mode`(DOCS/remote-logon-screen-design.md §4.1 · §4.6) — 로그온 화면 서비스가 띄운 net 만 쓰는 것.
//!
//! 상태는 stdin 의 시작 프레임(`LogonBootstrap`)으로 받아 메모리에만 둔다. 도우미는 net 이 띄우지 못한다(이 크레이트는 unsafe 를
//! 금지해 DACL 을 붙인 파이프 서버를 만들 수 없다) — 서비스에 청하고, 서비스가 만든 두 파이프(방향마다 하나)에 클라이언트로 붙는다.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpv_remote_core::host_address::{decode_viewer_id, validate_relay_urls};
use gpv_remote_core::host_config_file::{HostConfigFile, HostPeerRecord};
use gpv_remote_core::local_frame::{LogonNetToServiceMessage, LOGON_AGENT_HOLD_MAX_MS};
use iroh::SecretKey;
use tokio::sync::oneshot;

use crate::host_agent_link::{HostAgentLauncher, HostAgentLink};
use crate::host_control::HostGuiSender;
use crate::net_endpoint::secret_key_from_text;

/// 도우미를 청한 뒤 서비스가 파이프 이름을 답하기까지. 서비스는 파이프만 만들어 답하고 도우미는 net 이 붙은 뒤에 띄우므로 답 자체는
/// 빠르다 — 다만 콘솔이 끝나는 중(로그오프) · 전환 중이면 서비스가 새 콘솔이 설 때까지 답을 미룬다(remote-logon-screen §4.3 끝나는 콘솔).
/// 그 상한에 여유 10초`[가정]`를 더했다 — 넘기면 그 세션은 캡쳐 실패로 끝난다. 기다리는 동안에도 세션은 서비스의 끝내기 · 뷰어의
/// 떠남으로 곧바로 끝난다(`host_session` 의 `agent_link_or_session_end`).
pub const LOGON_AGENT_PIPE_REPLY_TIMEOUT_MS: u64 = LOGON_AGENT_HOLD_MAX_MS + 10_000;
const LOGON_AGENT_PIPE_PREFIX: &str = r"\\.\pipe\";

/// 시작 프레임을 메모리 상태로 옮긴다. 받기는 켜진 채로 시작한다(서비스가 net 을 띄웠다 = 받을 때다). 유휴 끊김은 끈다 — 사용자의
/// `host.json` 값이 프레임에 없다. 포트 매핑도 끈다 — 같은 이유이고, 서비스 계정이 사용자 모르게 라우터를 건드리지 않게 한다. 틀린 것이 하나라도 있으면 통째로 거절한다(`HostStateDir::load_config` 와 같은 규칙).
pub fn host_logon_state_from_bootstrap(host_secret_key: &str, relay_urls: Vec<String>, peers: Vec<HostPeerRecord>) -> Result<(SecretKey, HostConfigFile), String> {
    let secret_key = secret_key_from_text(host_secret_key).ok_or("LogonBootstrap carries a host key that is not a key")?;
    // 릴레이 없이는 랑데부할 길이 없어 엔드포인트를 열지 않는다 — 그 net 은 떠 있기만 하고 아무도 받지 못한다
    if relay_urls.is_empty() {
        return Err("LogonBootstrap carries no relay URL".to_string());
    }
    validate_relay_urls(&relay_urls).map_err(|e| format!("LogonBootstrap relay URLs: {e}"))?;
    for record in &peers {
        decode_viewer_id(&record.peer.viewer_id).map_err(|e| format!("LogonBootstrap peer {}: {e}", record.peer.viewer_id))?;
    }
    Ok((secret_key, HostConfigFile { enabled: true, relay_urls, peers, idle_disconnect_minutes: 0, port_mapping: false }))
}

/// net 이 여는 것은 이름 있는 파이프뿐이다 — 이름이 아니라 경로가 오면 파일을 여는 셈이 된다.
pub fn logon_agent_pipe_name_is_a_pipe(name: &str) -> bool {
    name.len() > LOGON_AGENT_PIPE_PREFIX.len() && name.starts_with(LOGON_AGENT_PIPE_PREFIX) && !name[LOGON_AGENT_PIPE_PREFIX.len()..].contains(['\\', '/'])
}

/// 서비스에 청한 도우미(`LogonLaunchAgent { number }`)와 그 답(`LogonAgentPipe`)을 잇는다.
#[derive(Clone, Default)]
pub struct HostLogonAgentPipes {
    inner: Arc<Mutex<HostLogonAgentPipesInner>>,
}

#[derive(Default)]
struct HostLogonAgentPipesInner {
    last_number: u32,
    waiting: HashMap<u32, oneshot::Sender<Option<String>>>,
}

impl HostLogonAgentPipes {
    fn ask(&self) -> (u32, oneshot::Receiver<Option<String>>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.last_number += 1;
        let number = inner.last_number;
        let (reply_tx, reply_rx) = oneshot::channel();
        inner.waiting.insert(number, reply_tx);
        (number, reply_rx)
    }

    fn forget(&self, number: u32) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).waiting.remove(&number);
    }

    pub fn answer(&self, number: u32, pipe: Option<String>) {
        let waiting = self.inner.lock().unwrap_or_else(|e| e.into_inner()).waiting.remove(&number);
        match waiting {
            // 받을 세션이 기한을 넘겨 이미 끝났으면 버린다 — 서비스는 붙는 클라이언트가 없으면 그 파이프를 거둔다
            Some(reply) => {
                let _session_gone = reply.send(pipe);
            }
            None => eprintln!("remote-net: logon service answered agent request {number}, which no session is waiting for"),
        }
    }
}

struct ForgetLogonAgentRequest<'a> {
    pipes: &'a HostLogonAgentPipes,
    number: u32,
}

impl Drop for ForgetLogonAgentRequest<'_> {
    fn drop(&mut self) {
        self.pipes.forget(self.number);
    }
}

/// 세션마다 서비스에 도우미를 청하고, 답으로 온 파이프에 붙는다. 링크의 `child` 는 None — 도우미 수명은 서비스가 쥔다.
pub fn logon_service_agent_launcher(service: HostGuiSender, pipes: HostLogonAgentPipes) -> HostAgentLauncher {
    Arc::new(move || {
        let (service, pipes) = (service.clone(), pipes.clone());
        Box::pin(async move {
            let (number, reply) = pipes.ask();
            // 답을 받지 못하고 끝나는 길(기한 · 기다리는 사이 세션이 끝나 이 future 가 버려짐)에서 대기표를 지운다 — 답을 받았으면 이미 없다
            let _waiting = ForgetLogonAgentRequest { pipes: &pipes, number };
            service.send_to_logon_service(LogonNetToServiceMessage::LogonLaunchAgent { number });
            let pipe = match tokio::time::timeout(Duration::from_millis(LOGON_AGENT_PIPE_REPLY_TIMEOUT_MS), reply).await {
                Ok(Ok(Some(pipe))) => pipe,
                Ok(Ok(None)) => return Err(io::Error::other(format!("the logon service did not start agent {number}"))),
                Ok(Err(_)) => return Err(io::Error::other(format!("the logon service link closed before agent {number} was answered"))),
                Err(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, format!("the logon service did not answer agent request {number} within {LOGON_AGENT_PIPE_REPLY_TIMEOUT_MS}ms"))),
            };
            if !logon_agent_pipe_name_is_a_pipe(&pipe) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("the logon service answered agent request {number} with {pipe}, which is not a pipe name")));
            }
            open_logon_agent_pipe(&pipe)
        })
    })
}

#[cfg(windows)]
fn open_logon_agent_pipe(pipe: &str) -> io::Result<HostAgentLink> {
    use gpv_remote_core::local_frame::logon_agent_pipe_names;
    // 보안 QoS 는 기본값(SECURITY_IDENTIFICATION) 그대로 — 파이프 서버가 net 을 가장해 무엇을 하지는 못한다
    let open = |name: &str| {
        tokio::net::windows::named_pipe::ClientOptions::new().open(name).map_err(|e| io::Error::new(e.kind(), format!("agent pipe {name} could not be opened: {e}")))
    };
    let names = logon_agent_pipe_names(pipe);
    let to_agent = open(&names.to_agent)?;
    let from_agent = open(&names.from_agent)?;
    Ok(HostAgentLink { reader: Box::new(from_agent), writer: Box::new(to_agent), child: None })
}

// ponytail: macOS 로그인 창(remote-logon-screen §7.1 L2)은 소켓으로 잇는다 — 그 단계에서 이 자리를 채운다
#[cfg(not(windows))]
fn open_logon_agent_pipe(pipe: &str) -> io::Result<HostAgentLink> {
    Err(io::Error::new(io::ErrorKind::Unsupported, format!("agent pipe {pipe}: logon mode agent pipes exist only on Windows")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_address::{encode_endpoint_id, encode_viewer_id};
    use gpv_remote_core::host_control_messages::RemoteHostPeer;

    fn peer(viewer_id: String) -> HostPeerRecord {
        HostPeerRecord {
            peer: RemoteHostPeer { viewer_id, name: "desk".into(), allow_control: true, added_at_ms: 1, last_connected_at_ms: None, auto_approve: true, logon_access: true },
            control_granted_before: true,
        }
    }

    #[test]
    fn a_bootstrap_becomes_an_enabled_in_memory_config_or_is_refused_whole() {
        let key_text = encode_endpoint_id(&[7u8; 32]);
        let relays = vec!["https://relay.example.com".to_string()];
        let desk = peer(encode_viewer_id(&[1u8; 32]));
        let (key, config) = host_logon_state_from_bootstrap(&key_text, relays.clone(), vec![desk.clone()]).unwrap();
        assert_eq!(key.to_bytes(), [7u8; 32]);
        assert_eq!(config, HostConfigFile { enabled: true, relay_urls: relays.clone(), peers: vec![desk.clone()], idle_disconnect_minutes: 0, port_mapping: false });

        for (key_text, relays, peers, complaint) in [
            ("not a key".to_string(), relays.clone(), vec![desk.clone()], "not a key"),
            (key_text.clone(), vec![], vec![desk.clone()], "no relay"),
            (key_text.clone(), vec!["ftp://relay.example.com".into()], vec![desk.clone()], "relay URLs"),
            (key_text.clone(), relays.clone(), vec![desk, peer("gpv-rv1:broken".into())], "peer gpv-rv1:broken"),
        ] {
            let error = host_logon_state_from_bootstrap(&key_text, relays, peers).unwrap_err();
            assert!(error.contains(complaint), "{error}");
        }
    }

    #[test]
    fn only_a_pipe_name_is_opened() {
        assert!(logon_agent_pipe_name_is_a_pipe(r"\\.\pipe\gitpervisor-remote-logon-agent-40-2"));
        for not_a_pipe in [r"C:\Windows\System32\config\SAM", r"\\.\pipe\", r"\\.\pipe\..\..\C:\x", r"\\server\pipe\x", r"\\.\pipe\a/b", ""] {
            assert!(!logon_agent_pipe_name_is_a_pipe(not_a_pipe), "{not_a_pipe}");
        }
    }

    #[tokio::test]
    async fn an_agent_answer_reaches_only_the_session_that_asked() {
        let pipes = HostLogonAgentPipes::default();
        let (first, first_reply) = pipes.ask();
        let (second, second_reply) = pipes.ask();
        assert_eq!((first, second), (1, 2));
        pipes.answer(second, None);
        pipes.answer(first, Some(r"\\.\pipe\a".into()));
        assert_eq!(first_reply.await.unwrap(), Some(r"\\.\pipe\a".into()));
        assert_eq!(second_reply.await.unwrap(), None);
        // 기한을 넘겨 잊은 번호의 늦은 답은 아무 데도 가지 않는다
        let (third, third_reply) = pipes.ask();
        pipes.forget(third);
        pipes.answer(third, Some(r"\\.\pipe\late".into()));
        assert!(third_reply.await.is_err());
    }

    /// 서비스가 답을 미루는 동안 세션이 끝나면(서비스가 끝냄 · 뷰어가 떠남) 세션은 런처의 future 를 버린다 — 그때 대기표가 남지 않아야 한다.
    /// 남으면 버려진 요청마다 net 수명 동안 쌓인다.
    #[tokio::test]
    async fn an_abandoned_agent_request_leaves_no_waiter_behind() {
        let pipes = HostLogonAgentPipes::default();
        let waiting = |pipes: &HostLogonAgentPipes| pipes.inner.lock().unwrap_or_else(|e| e.into_inner()).waiting.len();
        let launcher = logon_service_agent_launcher(HostGuiSender::detached(), pipes.clone());
        let mut launch = launcher();
        // 요청이 나가고 답을 기다리는 데까지 돌린다
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut launch).await.is_err());
        assert_eq!(waiting(&pipes), 1);
        drop(launch);
        assert_eq!(waiting(&pipes), 0);
    }
}
