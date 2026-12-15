//! iroh 엔드포인트와 기기 키 — 호스트·뷰어 두 모드가 같이 쓰는 것(설계서 §4.2, §4.3).
//!
//! 구성은 양쪽 모두 `presets::Minimal`(주소 조회 없음) + `RelayMode::Custom` 이다. portmapper(UPnP · NAT-PMP · PCP)는 호스트 설정
//! `port_mapping` 이 켜졌을 때만 쓴다 — iroh 기본값은 켬이라 끌 때도 반드시 명시한다.
//! 0-RTT 는 쓰지 않는다(M0 N6): 세션 티켓을 저장하지 않고(`max_tls_tickets(0)`), 뷰어는 `connect()` 만, 호스트는
//! `incoming` 의 핸드셰이크 완료만 기다린다 — iroh 에는 TLS 수준에서 early data 를 끄는 공개 API 가 없다.

use std::future::Future;
use std::io::{self, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpv_remote_core::host_address::{decode_endpoint_id, encode_endpoint_id};
use gpv_remote_core::wire::{RemoteConnectionPath, REMOTE_ALPN};
use iroh::dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData};
use iroh::endpoint::{presets, BindError, Connection, PortmapperConfig, QuicTransportConfig, VarInt};
use iroh::{Endpoint, RelayMap, RelayMode, RelayUrl, SecretKey};

/// 릴레이가 불통이면 `Endpoint::close()` 가 17초 걸렸다(M0 W2, 평소 0~1ms) — 이 기한 뒤에는 drop 으로 넘어간다.
pub const ENDPOINT_CLOSE_TIMEOUT_MS: u64 = 1_000;
/// 뷰어가 호스트에 여는 스트림은 양방향 제어 스트림 하나뿐이다(단방향은 0). QUIC 기본값(양방향 100 · 단방향 100)을 두면,
/// 받는 코드가 없는 스트림도 상대가 열어 흐름 제어 창(1.25MB)만큼씩 채울 수 있다 — 연결당 약 250MB.
pub const HOST_ACCEPTS_CONTROL_STREAMS_MAX: u32 = 1;
/// 파일이 허용된 연결 하나에 한해(`HelloAck { files: true }` 직전) 올리는 양방향 한도 — 제어 1 + 파일 RPC 1 + 파일 전송 1
/// (DOCS/remote-file-transfer-design.md §5). 엔드포인트 한도는 1 그대로라 허용 전 · 허용되지 않은 연결은 둘째 스트림을 열지 못한다.
pub const HOST_ACCEPTS_STREAMS_WITH_FILES_MAX: u32 = 3;
/// 호스트가 뷰어에 여는 스트림은 영상 실행마다 단방향 하나다(§8.1, 양방향은 0). 새 실행은 앞 실행의 스트림을 reset 한 직후에
/// 열리고, 뷰어가 그 reset 을 읽기 전까지는 앞 스트림도 열린 것으로 센다 — 그래서 둘. 모자라면 호스트의 `open_uni` 가 기다린다.
pub const VIEWER_ACCEPTS_VIDEO_STREAMS_MAX: u32 = 2;
/// 가드 안쪽 조회의 기한. iroh 가 바깥에서 거는 기한(3초대)이 먼저 끝난다 — 그보다 길기만 하면 된다.
const RELAY_NAME_LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayCertificateTrust {
    /// iroh 기본: 내장 webpki 루트.
    WebPki,
    /// 자체 서명한 로컬 테스트 릴레이. 출하 빌드에는 이 값 자체가 없다.
    #[cfg(feature = "local-test-relay")]
    AnyCertificate,
}

/// 키 파일과 `Start.viewerKey` 가 같은 표기를 쓴다: 비밀키 32바이트의 base64url.
pub fn secret_key_from_text(text: &str) -> Option<SecretKey> {
    decode_endpoint_id(text.trim()).ok().map(|bytes| SecretKey::from_bytes(&bytes))
}

/// 키 파일을 읽고, 없으면 만든다(소유자 전용).
pub fn load_or_create_secret_key_file(path: &Path) -> io::Result<SecretKey> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Windows 에는 걸 것이 없다: 자식 모드의 키 파일은 사용자 프로필 아래에 있어 물려받은 ACL 이 이미 그 사용자 전용이다.
    // 서비스 모드(M2)의 ACL 은 설치 단계가 건다(§4.2).
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Ok(mut file) => {
            let key = SecretKey::generate();
            file.write_all(encode_endpoint_id(&key.to_bytes()).as_bytes())?;
            file.sync_all()?;
            Ok(key)
        }
        // 다른 프로세스가 방금 만들었어도(`--viewer-id` 와 `--viewer` 가 겹칠 때) 같은 키를 읽게 된다
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let text = std::fs::read_to_string(path)?;
            secret_key_from_text(&text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("key file {} does not hold a device key", path.display())))
        }
        Err(e) => Err(e),
    }
}

/// 모양 검증(`validate_relay_urls`)을 지난 URL 만 넘긴다. 그래도 iroh 의 파서가 거절하면 그 URL 을 돌려준다.
pub fn relay_map_from_urls(urls: &[String]) -> Result<RelayMap, String> {
    let parsed: Result<Vec<RelayUrl>, String> = urls.iter().map(|url| url.parse::<RelayUrl>().map_err(|_| url.clone())).collect();
    Ok(RelayMode::custom(parsed?).relay_map())
}

/// 릴레이 이름이 풀려서는 안 되는 주소(T12): 이 PC(루프백 · 0.0.0.0) · 사설망 · 링크로컬. IPv4 를 품은 IPv6 표기(`::ffff:a.b.c.d`)는
/// 속의 IPv4 로 본다 — AAAA 로 같은 주소를 돌려주는 우회를 막는다. `host_runtime` 의 "공인 주소인가"를 뒤집어 쓰지 않는 이유:
/// 그 판정은 통신사 NAT 대역(100.64/10 — Tailscale 같은 오버레이의 주소)과 NAT64(64:ff9b::/96 — IPv6 전용망에서 공인 IPv4 로
/// 가는 길)까지 떨어뜨려, 멀쩡한 릴레이에 붙지 못하는 망이 생긴다.
fn is_this_machine_or_private_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_this_machine_or_private_network(IpAddr::V4(v4)),
            None => v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() || v6.is_unicast_link_local(),
        },
    }
}

/// 릴레이 이름을 푸는 리졸버(T12): 이 PC · 사설망 · 링크로컬 주소는 결과에서 버린다 — 남이 건넨 호스트 주소의 릴레이 이름으로
/// 이 PC 나 내부망의 443 에 붙게 만들지 못한다. iroh 는 릴레이 이름을 풀 때마다(재접속 포함) 여기를 지난다.
/// IP 리터럴 URL 은 DNS 를 타지 않는다 — 그쪽은 주소 문자열을 받을 때 `core::host_address` 가 거른다.
#[derive(Debug, Clone)]
struct RelayNamePrivateAddressGuard {
    system: DnsResolver,
    /// iroh 는 붙지 못한 릴레이를 계속 다시 푼다 — 버렸다는 로그는 엔드포인트마다 한 번이면 된다.
    drop_logged: Arc<AtomicBool>,
}

type RelayNameLookup<T> = Pin<Box<dyn Future<Output = Result<BoxIter<T>, DnsError>> + Send>>;

impl RelayNamePrivateAddressGuard {
    fn without_private_addresses(&self, host: &str, resolved: impl Iterator<Item = IpAddr>) -> Vec<IpAddr> {
        let (dropped, public): (Vec<IpAddr>, Vec<IpAddr>) = resolved.partition(|ip| is_this_machine_or_private_network(*ip));
        if !dropped.is_empty() && !self.drop_logged.swap(true, Ordering::Relaxed) {
            eprintln!("remote-net: relay name {host} resolves to this machine or a private network ({dropped:?}), those addresses are not used");
        }
        public
    }
}

impl Resolver for RelayNamePrivateAddressGuard {
    fn lookup_ipv4(&self, host: String) -> RelayNameLookup<Ipv4Addr> {
        let guard = self.clone();
        Box::pin(async move {
            let resolved = guard.system.lookup_ipv4(host.clone(), RELAY_NAME_LOOKUP_TIMEOUT).await?;
            let public = guard.without_private_addresses(&host, resolved).into_iter().filter_map(|ip| match ip {
                IpAddr::V4(v4) => Some(v4),
                IpAddr::V6(_) => None,
            });
            Ok(Box::new(public) as BoxIter<_>)
        })
    }

    fn lookup_ipv6(&self, host: String) -> RelayNameLookup<Ipv6Addr> {
        let guard = self.clone();
        Box::pin(async move {
            let resolved = guard.system.lookup_ipv6(host.clone(), RELAY_NAME_LOOKUP_TIMEOUT).await?;
            let public = guard.without_private_addresses(&host, resolved).into_iter().filter_map(|ip| match ip {
                IpAddr::V6(v6) => Some(v6),
                IpAddr::V4(_) => None,
            });
            Ok(Box::new(public) as BoxIter<_>)
        })
    }

    fn lookup_txt(&self, _host: String) -> RelayNameLookup<TxtRecordData> {
        // 주소 조회(DNS · pkarr)를 쓰지 않는 구성이라 TXT 를 물을 일이 없다
        Box::pin(async { Ok(Box::new(std::iter::empty()) as BoxIter<_>) })
    }

    fn clear_cache(&self) {
        self.system.clear_cache();
    }

    fn reset(&self) -> Box<dyn Resolver> {
        self.system.reset();
        Box::new(self.clone())
    }
}

const VIEWER_INITIAL_RTT: std::time::Duration = std::time::Duration::from_millis(100);

/// `port_mapping`: 공유기에 바깥 포트를 열어 달라고 요청한다. 매핑된 공인 주소는 직접 연결 후보로 상대에게 간다 — 상대가 대칭형 NAT
/// 뒤여도 이 주소로는 직결이 선다. 대가는 UPnP 탐색(SSDP 멀티캐스트)이 macOS 등에서 방화벽 질문을 띄울 수 있다는 것.
pub async fn bind_remote_endpoint(secret_key: SecretKey, relay_map: RelayMap, accepts_sessions: bool, port_mapping: bool, trust: RelayCertificateTrust) -> Result<Endpoint, BindError> {
    // 상대가 열 수 있는 스트림을 이 역할이 실제로 받는 만큼만 준다(릴레이의 QAD 연결은 iroh 가 따로 구성한다)
    let (bidi_streams, uni_streams) = if accepts_sessions { (HOST_ACCEPTS_CONTROL_STREAMS_MAX, 0) } else { (0, VIEWER_ACCEPTS_VIDEO_STREAMS_MAX) };
    let mut transport = QuicTransportConfig::builder().max_concurrent_bidi_streams(VarInt::from_u32(bidi_streams)).max_concurrent_uni_streams(VarInt::from_u32(uni_streams));
    if !accepts_sessions {
        // 뷰어의 첫 Initial 재전송을 촘촘히 — 기본 333ms 면 PTO 가 약 1 → 2 → 4초라, 로그온 화면 인계 공백(사용자 net 이 0.5~2.2초에 섬)에
        // 건 시도가 Bye 뒤 약 4.5초의 두 번째 재전송에야 닿았다(0.95.12 VM). RTT 표본이 생기면 실측값으로 바뀌므로 첫 핸드셰이크에만 걸린다.
        // 대가는 RTT 가 큰 중계에서 Initial 이 한두 번 더 나가는 것
        transport = transport.initial_rtt(VIEWER_INITIAL_RTT);
    }
    let transport = transport.build();
    let relay_names = RelayNamePrivateAddressGuard { system: DnsResolver::new(), drop_logged: Arc::new(AtomicBool::new(false)) };
    let mut builder = Endpoint::builder(presets::Minimal)
        .secret_key(secret_key)
        .relay_mode(RelayMode::Custom(relay_map))
        .max_tls_tickets(0)
        .transport_config(transport)
        .dns_resolver(DnsResolver::custom(relay_names))
        .portmapper_config(if port_mapping { PortmapperConfig::default() } else { PortmapperConfig::Disabled });
    if accepts_sessions {
        builder = builder.alpns(vec![REMOTE_ALPN.to_vec()]);
    }
    match trust {
        RelayCertificateTrust::WebPki => {}
        #[cfg(feature = "local-test-relay")]
        RelayCertificateTrust::AnyCertificate => builder = builder.ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify()),
    }
    builder.bind().await
}

/// "끔"은 close + 핸들 drop 이다 — close 만으로는 UDP 소켓이 닫히지 않는다(M0 W2: close 3초 뒤에도 2개, drop 뒤 0개).
/// 부르는 쪽은 이 엔드포인트의 `Connection` 도 전부 놓은 뒤여야 한다.
pub async fn close_remote_endpoint(endpoint: Endpoint) {
    if tokio::time::timeout(Duration::from_millis(ENDPOINT_CLOSE_TIMEOUT_MS), endpoint.close()).await.is_err() {
        eprintln!("remote-net: endpoint close did not finish within {ENDPOINT_CLOSE_TIMEOUT_MS}ms, dropping it");
    }
    drop(endpoint);
}

/// 지금 트래픽이 가는 경로와 그 RTT(ms). "직접/중계"는 메시지로 주고받지 않고 각자 자기 연결에서 읽는다(§8.3).
pub fn selected_connection_path(conn: &Connection) -> Option<(RemoteConnectionPath, u32)> {
    let paths = conn.paths();
    let selected = paths.iter().find(|path| path.is_selected())?;
    let kind = if selected.is_relay() { RemoteConnectionPath::Relayed } else { RemoteConnectionPath::Direct };
    Some((kind, u32::try_from(selected.rtt().as_millis()).unwrap_or(u32::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_name_keeps_only_addresses_outside_this_machine_and_private_networks() {
        let guard = RelayNamePrivateAddressGuard { system: DnsResolver::new(), drop_logged: Arc::new(AtomicBool::new(false)) };
        let dropped = ["127.0.0.1", "127.8.8.8", "10.0.0.5", "172.16.5.5", "192.168.0.10", "169.254.169.254", "0.0.0.0", "::1", "::", "fd12::1", "fe80::1", "::ffff:127.0.0.1", "::ffff:10.0.0.5"];
        // 통신사 NAT 대역 · NAT64 는 내부망으로 치지 않는다
        let kept = ["93.184.215.14", "100.64.0.1", "2606:2800:21f:cb07:6820:80da:af6b:8b2c", "64:ff9b::5db8:d70e", "::ffff:93.184.215.14"];
        let resolved = dropped.iter().chain(&kept).map(|ip| ip.parse::<IpAddr>().unwrap());
        assert_eq!(guard.without_private_addresses("relay.example.com", resolved), kept.map(|ip| ip.parse::<IpAddr>().unwrap()));
        assert!(guard.drop_logged.load(Ordering::Relaxed));
        // 버릴 것이 없으면 그대로다
        assert_eq!(guard.without_private_addresses("relay.example.com", kept.iter().map(|ip| ip.parse::<IpAddr>().unwrap())).len(), kept.len());
    }

    #[tokio::test]
    async fn the_endpoint_does_not_use_a_relay_name_that_resolves_to_this_machine() {
        let endpoint = bind_remote_endpoint(SecretKey::generate(), RelayMode::custom(Vec::<RelayUrl>::new()).relay_map(), false, false, RelayCertificateTrust::WebPki).await.unwrap();
        // iroh 가 릴레이 이름을 풀 때 쓰는 바로 그 리졸버에 묻는다
        let resolved = endpoint.dns_resolver().unwrap().lookup_ipv4_ipv6("localhost", Duration::from_secs(5)).await.map(|found| found.collect::<Vec<_>>());
        close_remote_endpoint(endpoint).await;
        assert!(resolved.as_ref().is_ok_and(|found| found.is_empty()), "localhost resolved to {resolved:?}");
    }

    /// 실기 전용 — 이 PC 의 공유기에 묻고, 켠 엔드포인트를 잠시 띄워 둔다(공개 릴레이 n0 에 붙는다):
    /// `cargo test -p gpv-remote-net --lib real_router_port_mapping -- --ignored --nocapture`.
    /// ① 공유기가 UPnP · PCP · NAT-PMP 중 무엇을 받는지 ② `port_mapping` 을 켠 엔드포인트가 `GPV_PORTMAP_HOLD_SECS`(기본 20)초 떠 있는
    /// 동안 공유기의 매핑 표(Windows: `HNetCfg.NATUPnP` 의 StaticPortMappingCollection)에 그 UDP 포트가 생기는지를 밖에서 본다.
    /// 공유기가 셋 다 끈 망 · CGNAT 뒤는 ①이 전부 false 다 — 실패가 아니라 그 망의 성질이라 단언하지 않는다.
    #[tokio::test]
    #[ignore]
    async fn real_router_port_mapping() {
        let probe = portmapper::Client::new(portmapper::Config::default()).probe().await;
        eprintln!("router probe: {probe:?}");
        let relay_map = relay_map_from_urls(&gpv_remote_core::host_control_messages::DEFAULT_HOST_RELAY_URLS.iter().map(|url| url.to_string()).collect::<Vec<_>>()).unwrap();
        let endpoint = bind_remote_endpoint(SecretKey::generate(), relay_map, true, true, RelayCertificateTrust::WebPki).await.unwrap();
        eprintln!("port_mapping=true bound={:?}", endpoint.bound_sockets());
        let hold = std::env::var("GPV_PORTMAP_HOLD_SECS").ok().and_then(|secs| secs.parse().ok()).unwrap_or(20);
        tokio::time::sleep(Duration::from_secs(hold)).await;
        let public: Vec<_> = endpoint.addr().ip_addrs().copied().filter(|addr| !is_this_machine_or_private_network(addr.ip())).collect();
        eprintln!("public candidates={public:?}");
        close_remote_endpoint(endpoint).await;
    }

    #[test]
    fn key_file_is_created_once_and_read_back_the_same() {
        let dir = std::env::temp_dir().join(format!("gpv-rnet-key-{}-{:?}", std::process::id(), std::thread::current().id()));
        let path = dir.join("nested").join("remote-viewer.key");
        let created = load_or_create_secret_key_file(&path).unwrap();
        let reread = load_or_create_secret_key_file(&path).unwrap();
        assert_eq!(created.to_bytes(), reread.to_bytes());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.len(), 43);
        assert_eq!(secret_key_from_text(&format!(" {text}\n")).unwrap().to_bytes(), created.to_bytes());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);

        std::fs::write(&path, "not a key").unwrap();
        assert_eq!(load_or_create_secret_key_file(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(secret_key_from_text("").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
