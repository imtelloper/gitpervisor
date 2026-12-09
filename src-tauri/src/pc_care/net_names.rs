//! 리소스 모니터 [네트워크] 탭의 원격 주소 이름 풀기(역방향 조회) · Whois — TCPView 의 Resolve Addresses · Whois 에 해당.
//!
//! 이름은 TCPView 처럼 OS 해석기(`getnameinfo` — hosts 파일 · OS DNS 캐시까지 탄다)로 푼다. 의존성 트리에 있는
//! hickory-resolver 는 DNS PTR 만 물어 hosts 파일 · 로컬 이름을 놓친다.
//! Whois 는 whois.iana.org 에 묻고, 그 답의 `refer:` 서버(그 주소를 맡은 지역 인터넷 등록 기관)에 한 번 더 묻는다.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_pccare_network as text;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetHostName {
    pub addr: String,
    /// 이름이 없는 주소(PTR 레코드 없음 · 조회 실패)는 None.
    pub host: Option<String>,
    /// 아직 푸는 중 — 다음에 다시 물으면 캐시에서 바로 온다.
    pub pending: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetWhois {
    /// 마지막으로 답한 서버(whois.apnic.net 등).
    pub server: String,
    pub text: String,
}

/// 한 번에 받는 주소 수 — 프런트는 이 단위로 나눠 보낸다.
const RESOLVE_MAX_PER_CALL: usize = 256;
/// 응답 없는 DNS 서버에 걸린 주소 하나가 나머지를 줄 세우지 않게 동시에 푼다.
const RESOLVE_WORKERS: usize = 8;
/// 커맨드는 이만큼만 기다리고 끝난 것만 돌려준다 — 프런트 IPC 동시 호출은 8개뿐이라(ipc.ts MAX_CONCURRENT) 느린 PTR
/// 조회가 슬롯을 수십 초 잡으면 다른 화면이 굶는다. 늦은 답은 캐시에 들어가 다음 물음(2초 갱신)에 나간다.
const RESOLVE_WAIT: Duration = Duration::from_secs(3);
/// 일이 없는 일꾼은 이만큼 기다렸다 끝난다.
const RESOLVE_WORKER_IDLE: Duration = Duration::from_secs(30);
/// 실패(이름 없음)도 담는다 — 안 그러면 2초 갱신마다 같은 주소를 다시 물어 느린 조회가 쌓인다.
const NAME_TTL: Duration = Duration::from_secs(600);

const WHOIS_ROOT: &str = "whois.iana.org";
const WHOIS_TIMEOUT: Duration = Duration::from_secs(8);
const WHOIS_MAX_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct Resolver {
    cache: HashMap<IpAddr, (Option<String>, Instant)>,
    queued: HashSet<IpAddr>,
    queue: VecDeque<IpAddr>,
    workers: usize,
}

/// (상태, 일감 신호, 답 신호).
static RESOLVER: LazyLock<(Mutex<Resolver>, Condvar, Condvar)> =
    LazyLock::new(|| (Mutex::new(Resolver::default()), Condvar::new(), Condvar::new()));

// ─── 순수 판정 ────────────────────────────────────────────────────────────────

/// Whois 로 물을 만한 공인 주소인가 — 사설 · 루프백 · 링크로컬 · CGNAT · 문서용 · 멀티캐스트 주소는
/// 등록 기관이 "IANA 예약"만 돌려주니 묻지 않는다.
pub(crate) fn whois_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [o0, o1, ..] = a.octets();
            let cgnat = o0 == 100 && (o1 & 0xC0) == 64; // 100.64.0.0/10
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_multicast()
                || a.is_broadcast()
                || a.is_documentation()
                || cgnat
                || o0 == 0)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return whois_allowed(IpAddr::V4(v4));
            }
            let s0 = a.segments()[0];
            let ula = (s0 & 0xFE00) == 0xFC00; // fc00::/7
            let link_local = (s0 & 0xFFC0) == 0xFE80; // fe80::/10
            let documentation = s0 == 0x2001 && a.segments()[1] == 0x0DB8;
            !(a.is_loopback() || a.is_unspecified() || a.is_multicast() || ula || link_local || documentation)
        }
    }
}

/// IANA 답의 `refer:`(또는 `whois:`) 줄 → 다음에 물을 서버. 호스트 이름 글자만 받는다 — 답이 무엇이든 그 값으로
/// 43번 포트 말고 다른 곳에 붙거나 이상한 이름을 해석하지 않게.
pub(crate) fn whois_refer(answer: &str) -> Option<String> {
    answer.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if !matches!(key.trim().to_ascii_lowercase().as_str(), "refer" | "whois") {
            return None;
        }
        let host = value.trim().to_ascii_lowercase();
        let ok = !host.is_empty()
            && host.len() <= 253
            && host.contains('.')
            && !host.starts_with(['.', '-'])
            && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
        ok.then_some(host)
    })
}

/// 서버마다 질의 줄. ARIN 은 그냥 IP 를 주면 기관 요약만 주고, `n <ip>` 여야 네트워크 블록을 준다.
pub(crate) fn whois_query_line(server: &str, ip: IpAddr) -> String {
    if server == "whois.arin.net" {
        format!("n {ip}\r\n")
    } else {
        format!("{ip}\r\n")
    }
}

/// Whois 응답은 인코딩 표시가 없다. 대부분 ASCII · UTF-8 이고, 옛 RIPE 레코드는 Latin-1 이다 — UTF-8 이 아니면
/// 바이트를 그대로 Latin-1 글자로 읽는다(손실 없이 모든 바이트가 글자 하나가 된다).
fn decode_whois(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => e.into_bytes().iter().map(|&b| char::from(b)).collect(),
    }
}

// ─── 이름 풀기 ────────────────────────────────────────────────────────────────

fn fresh_name(r: &Resolver, ip: IpAddr) -> Option<Option<String>> {
    r.cache.get(&ip).filter(|(_, at)| at.elapsed() < NAME_TTL).map(|(h, _)| h.clone())
}

fn resolver_lock() -> std::sync::MutexGuard<'static, Resolver> {
    RESOLVER.0.lock().unwrap_or_else(|e| e.into_inner())
}

fn resolve_worker() {
    let (_, work, done) = &*RESOLVER;
    let mut r = resolver_lock();
    loop {
        let Some(ip) = r.queue.pop_front() else {
            let (g, wait) = work.wait_timeout(r, RESOLVE_WORKER_IDLE).unwrap_or_else(|e| e.into_inner());
            r = g;
            if wait.timed_out() && r.queue.is_empty() {
                r.workers -= 1;
                return;
            }
            continue;
        };
        drop(r);
        let host = display_name_of(ip);
        r = resolver_lock();
        r.cache.insert(ip, (host, Instant::now()));
        r.queued.remove(&ip);
        done.notify_all();
    }
}

fn enqueue(r: &mut Resolver, ip: IpAddr) {
    if !r.queued.insert(ip) {
        return;
    }
    r.queue.push_back(ip);
    if r.workers < RESOLVE_WORKERS {
        r.workers += 1;
        std::thread::spawn(resolve_worker);
    } else {
        RESOLVER.1.notify_one();
    }
}

/// 캐시에 없는 주소를 일꾼에게 넘기고 `wait` 만큼 답을 기다린다. 그때까지 못 푼 주소는 pending 으로 돌려준다.
fn resolve_within(ips: &[IpAddr], wait: Duration) -> Vec<NetHostName> {
    let deadline = Instant::now() + wait;
    let mut r = resolver_lock();
    for &ip in ips {
        if fresh_name(&r, ip).is_none() {
            enqueue(&mut r, ip);
        }
    }
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || ips.iter().all(|&ip| fresh_name(&r, ip).is_some()) {
            break;
        }
        r = RESOLVER.2.wait_timeout(r, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    ips.iter()
        .map(|&ip| {
            let got = fresh_name(&r, ip);
            NetHostName { addr: ip.to_string(), pending: got.is_none(), host: got.flatten() }
        })
        .collect()
}

/// 표에 보일 이름. 루프백은 TCPView 처럼 늘 `localhost` — OS 해석기는 hosts 파일의 첫 줄을 돌려줘서, Docker Desktop 이
/// 넣은 `127.0.0.1 kubernetes.docker.internal` 이 있으면 루프백 연결이 전부 그 이름으로 보였다(2026-12-09 실측).
fn display_name_of(ip: IpAddr) -> Option<String> {
    if ip.is_loopback() || ip.to_canonical().is_loopback() {
        return Some("localhost".to_string());
    }
    os_name_of(ip)
}

/// OS 해석기로 역방향 조회. 이름이 없으면 None — PTR 이 없는 주소가 대부분이라 실패는 "이름 없음"이지 오류가 아니다.
#[cfg(windows)]
fn os_name_of(ip: IpAddr) -> Option<String> {
    use windows_sys::Win32::Networking::WinSock::{GetNameInfoW, WSAStartup, NI_NAMEREQD, WSADATA};
    static WSA: std::sync::Once = std::sync::Once::new();
    // getnameinfo 는 Winsock 초기화가 먼저다. std 도 소켓을 처음 쓸 때 같은 일을 하지만 여기선 소켓을 안 연다.
    // SAFETY: WSADATA 는 출력 버퍼다. 짝이 되는 WSACleanup 은 부르지 않는다(프로세스 수명 동안 쓴다).
    WSA.call_once(|| unsafe {
        let mut d: WSADATA = std::mem::zeroed();
        WSAStartup(0x0202, &mut d);
    });
    let sa = socket2::SockAddr::from(SocketAddr::new(ip, 0));
    let mut host = [0u16; 1025]; // NI_MAXHOST
    // SAFETY: sa 는 len 바이트짜리 유효한 소켓 주소, host 는 넘긴 길이만큼 쓸 수 있다.
    let rc = unsafe {
        GetNameInfoW(sa.as_ptr().cast(), sa.len(), host.as_mut_ptr(), host.len() as u32, std::ptr::null_mut(), 0, NI_NAMEREQD as i32)
    };
    if rc != 0 {
        return None;
    }
    let len = host.iter().position(|&c| c == 0).unwrap_or(host.len());
    let name = String::from_utf16(&host[..len]).ok()?;
    (!name.is_empty()).then_some(name)
}

#[cfg(unix)]
fn os_name_of(ip: IpAddr) -> Option<String> {
    let sa = socket2::SockAddr::from(SocketAddr::new(ip, 0));
    let mut host = [0 as libc::c_char; 1025]; // NI_MAXHOST
    // SAFETY: sa 는 len 바이트짜리 유효한 소켓 주소, host 는 넘긴 길이만큼 쓸 수 있다.
    let rc = unsafe {
        libc::getnameinfo(sa.as_ptr().cast(), sa.len(), host.as_mut_ptr(), host.len() as libc::socklen_t, std::ptr::null_mut(), 0, libc::NI_NAMEREQD)
    };
    if rc != 0 {
        return None;
    }
    // SAFETY: 성공한 getnameinfo 는 host 를 NUL 로 끝낸다.
    let name = unsafe { std::ffi::CStr::from_ptr(host.as_ptr()) }.to_str().ok()?.to_string();
    (!name.is_empty()).then_some(name)
}

// ─── 커맨드 ───────────────────────────────────────────────────────────────────

/// 원격 주소들의 이름. 3초 안에 못 푼 주소는 pending — 계속 풀어 캐시(10분, 이름 없음 포함)에 넣고, 다음 물음에 돌려준다.
#[tauri::command(async)]
pub async fn net_resolve_hosts(addrs: Vec<String>) -> Result<Vec<NetHostName>, IpcError> {
    if addrs.len() > RESOLVE_MAX_PER_CALL {
        return Err(IpcError::new(ErrorCode::Io, text::net_resolve_too_many(addrs.len(), RESOLVE_MAX_PER_CALL)));
    }
    let ips = addrs
        .iter()
        .map(|a| a.trim().parse::<IpAddr>().map_err(|_| IpcError::new(ErrorCode::NotFound, text::net_bad_address(a))))
        .collect::<Result<Vec<_>, _>>()?;
    tokio::task::spawn_blocking(move || resolve_within(&ips, RESOLVE_WAIT))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text::net_list_failed(e)))
}

async fn whois_ask(server: &str, query: &str) -> Result<String, IpcError> {
    let timed_out = || IpcError::new(ErrorCode::Timeout, text::net_whois_timeout(server, WHOIS_TIMEOUT.as_secs()));
    let failed = |e: std::io::Error| IpcError::new(ErrorCode::Network, text::net_whois_failed(server, e));
    let mut stream = tokio::time::timeout(WHOIS_TIMEOUT, tokio::net::TcpStream::connect((server, 43)))
        .await
        .map_err(|_| timed_out())?
        .map_err(failed)?;
    stream.write_all(query.as_bytes()).await.map_err(failed)?;
    let mut buf = Vec::new();
    // 서버는 답을 다 보내고 연결을 닫는다. 상한을 넘기면 거기서 자른다 — 정상 레코드는 수십 KB 를 넘지 않는다.
    let mut limited = (&mut stream).take(WHOIS_MAX_BYTES as u64);
    tokio::time::timeout(WHOIS_TIMEOUT, limited.read_to_end(&mut buf)).await.map_err(|_| timed_out())?.map_err(failed)?;
    Ok(decode_whois(buf))
}

/// 같은 서버에 한 번 더 물을 실패인가 — 타임아웃만. 순간 지연은 다시 물으면 대개 0.5초 안에 온다(2026-12-09 실측:
/// ARIN 접속이 한 번 11초 걸렸다가 곧바로 0.15초). 거절 · 이름 풀기 실패는 다시 물어도 같다.
fn whois_should_retry(e: &IpcError) -> bool {
    e.code == ErrorCode::Timeout
}

async fn whois_ask_retrying(server: &str, query: &str) -> Result<String, IpcError> {
    match whois_ask(server, query).await {
        Err(e) if whois_should_retry(&e) => whois_ask(server, query).await,
        other => other,
    }
}

/// 원격 주소의 Whois — 사용자가 행 메뉴에서 고른 주소 하나만 IANA 와 그 주소를 맡은 등록 기관에 보낸다.
#[tauri::command(async)]
pub async fn net_whois(addr: String) -> Result<NetWhois, IpcError> {
    let ip: IpAddr = addr.trim().parse().map_err(|_| IpcError::new(ErrorCode::NotFound, text::net_bad_address(&addr)))?;
    if !whois_allowed(ip) {
        return Err(IpcError::new(ErrorCode::Io, text::net_whois_not_public(&addr)));
    }
    let root = whois_ask_retrying(WHOIS_ROOT, &whois_query_line(WHOIS_ROOT, ip)).await?;
    let Some(server) = whois_refer(&root).filter(|s| s != WHOIS_ROOT) else {
        return Ok(NetWhois { server: WHOIS_ROOT.to_string(), text: root });
    };
    let text = whois_ask_retrying(&server, &whois_query_line(&server, ip)).await?;
    Ok(NetWhois { server, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn net_whois_allowed_only_for_public_addresses() {
        for public in ["8.8.8.8", "203.10.98.167", "2606:4700::1111", "::ffff:1.1.1.1"] {
            assert!(whois_allowed(ip(public)), "{public}");
        }
        for private in [
            "10.0.0.1", "172.16.5.4", "192.168.0.70", "127.0.0.1", "169.254.1.1", "100.64.0.1", "0.0.0.0",
            "224.0.0.251", "255.255.255.255", "192.0.2.1", "::1", "::", "fe80::1", "fd00::1", "ff02::fb",
            "2001:db8::1", "::ffff:192.168.0.1",
        ] {
            assert!(!whois_allowed(ip(private)), "{private}");
        }
    }

    #[test]
    fn net_whois_refer_takes_only_hostname_characters() {
        let iana = "% IANA WHOIS server\n\nrefer:        whois.apnic.net\n\ninetnum:      203.0.0.0 - 203.255.255.255\n";
        assert_eq!(whois_refer(iana).as_deref(), Some("whois.apnic.net"));
        assert_eq!(whois_refer("whois: WHOIS.RIPE.NET\n").as_deref(), Some("whois.ripe.net"));
        assert_eq!(whois_refer("refer: evil.example; rm -rf /\n"), None);
        assert_eq!(whois_refer("refer: localhost\n"), None, "점 없는 이름은 받지 않는다");
        assert_eq!(whois_refer("refer: 10.0.0.1:8080\n"), None);
        assert_eq!(whois_refer("% no referral here\n"), None);
    }

    #[test]
    fn net_whois_query_line_per_server() {
        assert_eq!(whois_query_line("whois.arin.net", ip("8.8.8.8")), "n 8.8.8.8\r\n");
        assert_eq!(whois_query_line("whois.apnic.net", ip("1.1.1.1")), "1.1.1.1\r\n");
    }

    #[test]
    fn net_whois_retries_only_timeouts() {
        assert!(whois_should_retry(&IpcError::new(ErrorCode::Timeout, "t")));
        assert!(!whois_should_retry(&IpcError::new(ErrorCode::Network, "refused")));
        assert!(!whois_should_retry(&IpcError::new(ErrorCode::Io, "not public")));
    }

    #[test]
    fn net_whois_decode_keeps_latin1_bytes() {
        assert_eq!(decode_whois("netname: KR".as_bytes().to_vec()), "netname: KR");
        assert_eq!(decode_whois(vec![b'M', 0xFC, b'n']), "Mün");
    }

    /// 루프백은 hosts 파일 · OS 해석기로 늘 이름이 있다 — getnameinfo 호출 배선(Winsock 초기화 · 버퍼)을 실제로 탄다.
    #[test]
    fn net_resolve_os_resolver_wiring_answers_for_loopback() {
        assert!(os_name_of(ip("127.0.0.1")).is_some_and(|h| !h.is_empty()));
    }

    #[test]
    fn net_resolve_shows_loopback_as_localhost_and_caches() {
        let got = resolve_within(&[ip("127.0.0.1")], Duration::from_secs(10));
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].pending, got[0].host.as_deref()), (false, Some("localhost")), "{got:?}");
        assert_eq!(display_name_of(ip("::1")).as_deref(), Some("localhost"));
        assert_eq!(display_name_of(ip("::ffff:127.0.0.1")).as_deref(), Some("localhost"));
        assert!(fresh_name(&resolver_lock(), ip("127.0.0.1")).is_some(), "결과는 캐시에 남는다");
        // 기다림 0 이어도 캐시에 있으면 곧바로 답한다
        let again = resolve_within(&[ip("127.0.0.1")], Duration::ZERO);
        assert_eq!(again[0].host, got[0].host);
    }
}
