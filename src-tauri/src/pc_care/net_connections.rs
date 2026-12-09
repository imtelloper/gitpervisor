//! 네트워크 연결(리소스 모니터 [네트워크] 탭 · 기능 모음 [네트워크 연결]) — TCPView 처럼 이 PC의 TCP·UDP
//! 엔드포인트를 프로세스와 함께 보이고, 연결을 끊는다.
//!
//! 무엇을 부르는지는 Sysinternals TCPView 의 임포트·문자열 관찰에서 골랐다(D:\DEVELOPMENT\reverse-engineering\TCPView,
//! 코드는 보지 않음). Windows = iphlpapi `GetExtendedTcpTable/UdpTable`(OWNER_MODULE) + `SetTcpEntry`,
//! Linux = `/proc/net/{tcp,tcp6,udp,udp6}` + `/proc/<pid>/fd` 의 소켓 inode, macOS = `lsof -F`.
//! 연결 끊기는 Windows(IPv4만 — OS 에 IPv6 API 가 없다)와 Linux(`ss -K`)만 된다. macOS 에는 같은 도구가 없다.

use std::net::IpAddr;

use serde::Serialize;

use super::net_traffic::NetTraffic;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_pccare_network as text;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NetProtocol {
    Tcp,
    Udp,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NetTcpState {
    Closed,
    Listen,
    SynSent,
    SynReceived,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    DeleteTcb,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetConnection {
    pub protocol: NetProtocol,
    pub ip_version: u8,
    pub local_addr: String,
    pub local_port: u16,
    /// UDP 는 연결이 없어 None.
    pub remote_addr: Option<String>,
    pub remote_port: Option<u16>,
    /// UDP 는 None.
    pub state: Option<NetTcpState>,
    /// 권한이 없어 소유 프로세스를 못 본 소켓(Linux·macOS 의 남의 프로세스)은 None.
    pub pid: Option<u32>,
    pub process_name: Option<String>,
    /// Windows 의 소유 모듈 — svchost 안의 소켓이면 서비스 이름(RpcEptMapper 등)이다.
    pub module: Option<String>,
    /// 소켓이 만들어진 시각(Unix ms). Windows 만 준다.
    pub created_ms: Option<i64>,
    /// 보낸 · 받은 바이트(pc_care/net_traffic.rs). 무엇부터 셌는지는 snapshot 의 `traffic`. 모르면 None.
    pub bytes_sent: Option<u64>,
    pub bytes_recv: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetConnectionsSnapshot {
    pub connections: Vec<NetConnection>,
    /// 이 OS 에서 [연결 끊기]를 보일지.
    pub close_supported: bool,
    /// 목록이 일부일 때 그 이유(권한 없어 PID 를 못 본 소켓이 있다 등). 다 보이면 None.
    pub note: Option<String>,
    pub traffic: NetTraffic,
    /// [송수신 바이트 보기]를 보일지 — Windows 에서 수집이 꺼져 있을 때만 true.
    pub traffic_startable: bool,
    /// 바이트를 못 센 이유(도구 실패 · 도우미가 끝남). 없으면 None.
    pub traffic_error: Option<String>,
}

impl NetConnectionsSnapshot {
    fn new(connections: Vec<NetConnection>, close_supported: bool, note: Option<String>) -> Self {
        Self { connections, close_supported, note, traffic: NetTraffic::Off, traffic_startable: false, traffic_error: None }
    }
}

// ─── 순수 변환 ────────────────────────────────────────────────────────────────

/// Windows `MIB_TCP_STATE`(1~12)와 같은 순서.
#[cfg_attr(not(windows), allow(dead_code))]
fn tcp_state_from_mib(v: u32) -> Option<NetTcpState> {
    use NetTcpState::*;
    Some(match v {
        1 => Closed,
        2 => Listen,
        3 => SynSent,
        4 => SynReceived,
        5 => Established,
        6 => FinWait1,
        7 => FinWait2,
        8 => CloseWait,
        9 => Closing,
        10 => LastAck,
        11 => TimeWait,
        12 => DeleteTcb,
        _ => return None,
    })
}

/// Linux 커널 `tcp_states.h` 값(16진 두 자리).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn tcp_state_from_linux(hex: &str) -> Option<NetTcpState> {
    use NetTcpState::*;
    Some(match u8::from_str_radix(hex, 16).ok()? {
        0x01 => Established,
        0x02 => SynSent,
        0x03 => SynReceived,
        0x04 => FinWait1,
        0x05 => FinWait2,
        0x06 => TimeWait,
        0x07 => Closed,
        0x08 => CloseWait,
        0x09 => LastAck,
        0x0A => Listen,
        0x0B => Closing,
        _ => return None,
    })
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tcp_state_from_lsof(s: &str) -> Option<NetTcpState> {
    use NetTcpState::*;
    Some(match s {
        "LISTEN" => Listen,
        "ESTABLISHED" => Established,
        "SYN_SENT" => SynSent,
        "SYN_RCVD" => SynReceived,
        "FIN_WAIT_1" => FinWait1,
        "FIN_WAIT_2" => FinWait2,
        "CLOSE_WAIT" => CloseWait,
        "CLOSING" => Closing,
        "LAST_ACK" => LastAck,
        "TIME_WAIT" => TimeWait,
        "CLOSED" => Closed,
        _ => return None,
    })
}

/// `/proc/net/*` 의 `0100007F:1F90` → (127.0.0.1, 8080). 주소는 32비트 낱말마다 호스트 바이트 순서(리틀 엔디언)로,
/// 포트는 그냥 16진수로 찍힌다.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_addr(field: &str) -> Option<(IpAddr, u16)> {
    let (addr, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let word = |i: usize| -> Option<[u8; 4]> {
        Some(u32::from_str_radix(addr.get(i * 8..i * 8 + 8)?, 16).ok()?.to_le_bytes())
    };
    let ip = match addr.len() {
        8 => IpAddr::from(word(0)?),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            IpAddr::from(b)
        }
        _ => return None,
    };
    Some((ip, port))
}

/// `/proc/net/{tcp,udp}[6]` 한 줄 → (연결, 소켓 inode). 머리줄·깨진 줄은 None.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_net_line(line: &str, protocol: NetProtocol) -> Option<(NetConnection, u64)> {
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() < 10 || !f[0].ends_with(':') {
        return None;
    }
    let (local, lport) = parse_proc_addr(f[1])?;
    let (remote, rport) = parse_proc_addr(f[2])?;
    let inode: u64 = f[9].parse().ok()?;
    let (remote_addr, remote_port, state) = match protocol {
        NetProtocol::Tcp => (Some(remote.to_string()), Some(rport), tcp_state_from_linux(f[3])),
        // connect() 한 UDP 소켓만 원격 주소를 가진다 — 나머지(0.0.0.0:0)는 비운다.
        NetProtocol::Udp if rport != 0 => (Some(remote.to_string()), Some(rport), None),
        NetProtocol::Udp => (None, None, None),
    };
    let conn = NetConnection {
        protocol,
        ip_version: if local.is_ipv4() { 4 } else { 6 },
        local_addr: local.to_string(),
        local_port: lport,
        remote_addr,
        remote_port,
        state,
        pid: None,
        process_name: None,
        module: None,
        created_ms: None,
        bytes_sent: None,
        bytes_recv: None,
    };
    Some((conn, inode))
}

/// `addr:port` · `[v6]:port` · `*:port` → (주소, 포트). `*` 는 IP 버전에 맞는 와일드카드로.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn split_lsof_endpoint(s: &str, v6: bool) -> Option<(String, u16)> {
    let (addr, port) = s.rsplit_once(':')?;
    let port = port.parse().ok()?;
    let addr = addr.trim_start_matches('[').trim_end_matches(']');
    let addr = if addr == "*" { if v6 { "::" } else { "0.0.0.0" } } else { addr };
    Some((addr.to_string(), port))
}

/// `lsof -nP -i -F pcPtnT -T s` 출력 → 연결 목록. `p` 가 프로세스 묶음을, `f` 가 파일(소켓) 하나를 연다.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_lsof_inet(out: &str) -> Vec<NetConnection> {
    struct Sock {
        proto: Option<NetProtocol>,
        v6: bool,
        name: Option<String>,
        state: Option<NetTcpState>,
    }
    let mut res = Vec::new();
    let mut pid: Option<u32> = None;
    let mut cmd = String::new();
    let mut cur: Option<Sock> = None;
    let flush = |cur: &mut Option<Sock>, pid: Option<u32>, cmd: &str, res: &mut Vec<NetConnection>| {
        let Some(s) = cur.take() else { return };
        let (Some(protocol), Some(name)) = (s.proto, s.name) else { return };
        let (local, remote) = match name.split_once("->") {
            Some((l, r)) => (l.to_string(), Some(r.to_string())),
            None => (name, None),
        };
        let Some((local_addr, local_port)) = split_lsof_endpoint(&local, s.v6) else { return };
        let remote = remote.and_then(|r| split_lsof_endpoint(&r, s.v6));
        res.push(NetConnection {
            protocol,
            ip_version: if s.v6 { 6 } else { 4 },
            local_addr,
            local_port,
            remote_addr: remote.as_ref().map(|r| r.0.clone()),
            remote_port: remote.map(|r| r.1),
            state: if protocol == NetProtocol::Tcp { s.state } else { None },
            pid,
            process_name: (!cmd.is_empty()).then(|| cmd.to_string()),
            module: None,
            created_ms: None,
            bytes_sent: None,
            bytes_recv: None,
        });
    };
    for line in out.lines() {
        let Some(tag) = line.chars().next() else { continue };
        let val = &line[tag.len_utf8()..];
        match tag {
            'p' => {
                flush(&mut cur, pid, &cmd, &mut res);
                pid = val.parse().ok();
                cmd.clear();
            }
            'c' => cmd = val.to_string(),
            'f' => {
                flush(&mut cur, pid, &cmd, &mut res);
                cur = Some(Sock { proto: None, v6: false, name: None, state: None });
            }
            't' => {
                if let Some(s) = cur.as_mut() {
                    s.v6 = val == "IPv6";
                }
            }
            'P' => {
                if let Some(s) = cur.as_mut() {
                    s.proto = match val {
                        "TCP" => Some(NetProtocol::Tcp),
                        "UDP" => Some(NetProtocol::Udp),
                        _ => None,
                    };
                }
            }
            'n' => {
                if let Some(s) = cur.as_mut() {
                    s.name = Some(val.to_string());
                }
            }
            'T' => {
                if let (Some(s), Some(st)) = (cur.as_mut(), val.strip_prefix("ST=")) {
                    s.state = tcp_state_from_lsof(st);
                }
            }
            _ => {}
        }
    }
    flush(&mut cur, pid, &cmd, &mut res);
    res
}

/// 끊을 연결의 네 값. 셸·명령줄로 넘어가므로(Linux `ss`, Windows 승격 도우미) 숫자·IP 로 파싱되는 것만 통과시킨다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TcpQuad {
    local: IpAddr,
    local_port: u16,
    remote: IpAddr,
    remote_port: u16,
}

fn parse_quad(local: &str, local_port: u16, remote: &str, remote_port: u16) -> Result<TcpQuad, IpcError> {
    let ip = |s: &str| s.trim().parse::<IpAddr>().map_err(|_| IpcError::new(ErrorCode::NotFound, text::net_bad_address(s)));
    let (l, r) = (ip(local)?, ip(remote)?);
    if local_port == 0 || remote_port == 0 || l.is_ipv4() != r.is_ipv4() {
        return Err(IpcError::new(ErrorCode::NotFound, text::net_bad_quad(local, local_port, remote, remote_port)));
    }
    Ok(TcpQuad { local: l, local_port, remote: r, remote_port })
}

fn still_established(conns: &[NetConnection], q: &TcpQuad) -> bool {
    let same = |a: &str, b: &IpAddr| a.parse::<IpAddr>().is_ok_and(|x| x == *b);
    conns.iter().any(|c| {
        c.protocol == NetProtocol::Tcp
            && c.state == Some(NetTcpState::Established)
            && c.local_port == q.local_port
            && c.remote_port == Some(q.remote_port)
            && same(&c.local_addr, &q.local)
            && c.remote_addr.as_deref().is_some_and(|r| same(r, &q.remote))
    })
}

// ─── 커맨드 ───────────────────────────────────────────────────────────────────

#[tauri::command(async)]
pub async fn net_connections_list() -> Result<NetConnectionsSnapshot, IpcError> {
    tokio::task::spawn_blocking(|| {
        let mut snap = imp::list()?;
        super::net_traffic::fill_traffic(&mut snap);
        Ok(snap)
    })
    .await
    .map_err(|e| IpcError::new(ErrorCode::Io, text::net_list_failed(e)))?
}

/// ESTABLISHED TCP 연결 하나를 끊는다. 권한이 없으면 `PermissionDenied` — 프런트가 `elevate: true` 로 다시 부른다.
/// 끊은 뒤 목록을 다시 읽어 정말 사라졌는지 본다(`ss -K` 는 커널 지원이 없으면 아무 일 없이 0 을 돌려준다).
#[tauri::command(async)]
pub async fn net_connection_close(
    local_addr: String,
    local_port: u16,
    remote_addr: String,
    remote_port: u16,
    elevate: bool,
) -> Result<(), IpcError> {
    let q = parse_quad(&local_addr, local_port, &remote_addr, remote_port)?;
    imp::close(q, elevate).await?;
    let after = net_connections_list().await?;
    if still_established(&after.connections, &q) {
        return Err(IpcError::new(ErrorCode::Io, text::net_close_no_effect()));
    }
    Ok(())
}

// ─── Windows ──────────────────────────────────────────────────────────────────

/// 연결 끊기 관리자 도우미 — `<exe> HELPER_FLAG <로컬IPv4> <로컬포트> <원격IPv4> <원격포트>`. 끝 코드 = SetTcpEntry 결과.
#[cfg_attr(not(windows), allow(dead_code))]
const TCP_CLOSE_HELPER_FLAG: &str = "--gpv-elevated-tcp-close";

#[cfg_attr(not(windows), allow(dead_code))]
fn parse_tcp_close_helper_args(rest: &[String]) -> Option<TcpQuad> {
    let [l, lp, r, rp] = rest else { return None };
    let q = parse_quad(l, lp.parse().ok()?, r, rp.parse().ok()?).ok()?;
    q.local.is_ipv4().then_some(q)
}

/// lib.rs `run()` 초입에서 부른다. 이 도우미로 띄워진 게 아니면 None.
#[cfg(windows)]
pub(crate) fn run_elevated_tcp_close_helper() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(TCP_CLOSE_HELPER_FLAG)) {
        return None;
    }
    let rest: Vec<String> = args.map(|a| a.to_string_lossy().into_owned()).collect();
    // 관리자 프로세스는 받은 값을 다시 거른다 — 형식이 어긋나면 아무것도 건드리지 않는다.
    let Some(q) = parse_tcp_close_helper_args(&rest) else { return Some(2) };
    Some(win::set_tcp_delete(&q) as i32)
}

#[cfg(windows)]
mod win {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, GetOwnerModuleFromTcp6Entry, GetOwnerModuleFromTcpEntry,
        GetOwnerModuleFromUdp6Entry, GetOwnerModuleFromUdpEntry, SetTcpEntry, MIB_TCP6ROW_OWNER_MODULE,
        MIB_TCPROW_LH, MIB_TCPROW_LH_0, MIB_TCPROW_OWNER_MODULE, MIB_TCP_STATE_DELETE_TCB, MIB_UDP6ROW_OWNER_MODULE,
        MIB_UDPROW_OWNER_MODULE, TCPIP_OWNER_MODULE_BASIC_INFO, TCPIP_OWNER_MODULE_INFO_BASIC,
        TCP_TABLE_OWNER_MODULE_ALL, UDP_TABLE_OWNER_MODULE,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    use super::{tcp_state_from_mib, NetConnection, NetProtocol, TcpQuad};

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const FILETIME_UNIX_DIFF_100NS: i64 = 116_444_736_000_000_000;

    /// 표 하나를 통째로 받는다. 두 호출 사이에 연결이 늘면 다시 부족하다고 하므로 몇 번 되묻는다.
    fn table<R: Copy>(fetch: impl Fn(*mut core::ffi::c_void, &mut u32) -> u32) -> Result<Vec<R>, u32> {
        let mut size = 0u32;
        let mut buf: Vec<u64> = Vec::new(); // u64 로 잡아 행 구조체(8바이트 정렬)의 정렬을 보장한다
        for _ in 0..5 {
            let code = fetch(if buf.is_empty() { std::ptr::null_mut() } else { buf.as_mut_ptr().cast() }, &mut size);
            match code {
                0 if !buf.is_empty() => {
                    let base = buf.as_ptr().cast::<u8>();
                    // SAFETY: 성공한 표는 dwNumEntries(u32) 뒤 행 정렬 위치부터 R 이 n 개 이어진다(MIB_*TABLE_OWNER_MODULE).
                    let n = unsafe { *base.cast::<u32>() } as usize;
                    let rows = unsafe { base.add(std::mem::align_of::<R>().max(4)).cast::<R>() };
                    let fits = std::mem::align_of::<R>().max(4) + n * std::mem::size_of::<R>() <= size as usize;
                    if !fits {
                        return Err(ERROR_INSUFFICIENT_BUFFER);
                    }
                    return Ok((0..n).map(|i| unsafe { *rows.add(i) }).collect());
                }
                0 | ERROR_INSUFFICIENT_BUFFER => buf = vec![0u64; (size as usize).div_ceil(8) + 1],
                other => return Err(other),
            }
        }
        Err(ERROR_INSUFFICIENT_BUFFER)
    }

    /// 소유 모듈 이름. System(4) · Idle 처럼 모듈이 없는 소켓은 None.
    fn owner_module<R>(row: &R, get: unsafe extern "system" fn(*const R, i32, *mut core::ffi::c_void, *mut u32) -> u32) -> Option<String> {
        let mut size = 0u32;
        // SAFETY: 크기만 묻는 호출 — 버퍼 없이 size 를 채운다.
        if unsafe { get(row, TCPIP_OWNER_MODULE_INFO_BASIC, std::ptr::null_mut(), &mut size) } != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: buf 는 size 바이트 이상이고 8바이트 정렬 — TCPIP_OWNER_MODULE_BASIC_INFO 와 그 뒤 문자열이 들어간다.
        if unsafe { get(row, TCPIP_OWNER_MODULE_INFO_BASIC, buf.as_mut_ptr().cast(), &mut size) } != 0 {
            return None;
        }
        let info = unsafe { &*buf.as_ptr().cast::<TCPIP_OWNER_MODULE_BASIC_INFO>() };
        if info.pModuleName.is_null() {
            return None;
        }
        // SAFETY: pModuleName 은 buf 안을 가리키는 NUL 끝 UTF-16 문자열이다.
        let len = (0..).take_while(|&i| unsafe { *info.pModuleName.add(i) } != 0).count();
        let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(info.pModuleName, len) });
        (!s.is_empty()).then_some(s)
    }

    fn port(dw: u32) -> u16 {
        u16::from_be(dw as u16)
    }
    fn v4(dw: u32) -> String {
        Ipv4Addr::from(dw.to_ne_bytes()).to_string()
    }
    fn v6(b: [u8; 16]) -> String {
        Ipv6Addr::from(b).to_string()
    }
    fn created(ft: i64) -> Option<i64> {
        (ft > 0).then(|| (ft - FILETIME_UNIX_DIFF_100NS) / 10_000)
    }

    #[allow(clippy::too_many_arguments)]
    fn conn(
        protocol: NetProtocol,
        ip_version: u8,
        local_addr: String,
        local_port: u16,
        remote: Option<(String, u16)>,
        state: Option<u32>,
        pid: u32,
        module: Option<String>,
        ts: i64,
    ) -> NetConnection {
        NetConnection {
            protocol,
            ip_version,
            local_addr,
            local_port,
            remote_addr: remote.as_ref().map(|r| r.0.clone()),
            remote_port: remote.map(|r| r.1),
            state: state.and_then(tcp_state_from_mib),
            pid: Some(pid),
            process_name: None,
            module,
            created_ms: created(ts),
            bytes_sent: None,
            bytes_recv: None,
        }
    }

    pub(super) fn connections() -> Result<Vec<NetConnection>, (&'static str, u32)> {
        let mut out = Vec::new();
        // SAFETY(아래 네 fetch): 버퍼 포인터·크기는 table() 이 맞춰 넘긴다.
        let t4: Vec<MIB_TCPROW_OWNER_MODULE> =
            table(|p, s| unsafe { GetExtendedTcpTable(p, s, 0, AF_INET as u32, TCP_TABLE_OWNER_MODULE_ALL, 0) })
                .map_err(|e| ("GetExtendedTcpTable(v4)", e))?;
        for r in &t4 {
            let m = owner_module(r, GetOwnerModuleFromTcpEntry);
            out.push(conn(NetProtocol::Tcp, 4, v4(r.dwLocalAddr), port(r.dwLocalPort),
                Some((v4(r.dwRemoteAddr), port(r.dwRemotePort))), Some(r.dwState), r.dwOwningPid, m, r.liCreateTimestamp));
        }
        let t6: Vec<MIB_TCP6ROW_OWNER_MODULE> =
            table(|p, s| unsafe { GetExtendedTcpTable(p, s, 0, AF_INET6 as u32, TCP_TABLE_OWNER_MODULE_ALL, 0) })
                .map_err(|e| ("GetExtendedTcpTable(v6)", e))?;
        for r in &t6 {
            let m = owner_module(r, GetOwnerModuleFromTcp6Entry);
            out.push(conn(NetProtocol::Tcp, 6, v6(r.ucLocalAddr), port(r.dwLocalPort),
                Some((v6(r.ucRemoteAddr), port(r.dwRemotePort))), Some(r.dwState), r.dwOwningPid, m, r.liCreateTimestamp));
        }
        let u4: Vec<MIB_UDPROW_OWNER_MODULE> =
            table(|p, s| unsafe { GetExtendedUdpTable(p, s, 0, AF_INET as u32, UDP_TABLE_OWNER_MODULE, 0) })
                .map_err(|e| ("GetExtendedUdpTable(v4)", e))?;
        for r in &u4 {
            let m = owner_module(r, GetOwnerModuleFromUdpEntry);
            out.push(conn(NetProtocol::Udp, 4, v4(r.dwLocalAddr), port(r.dwLocalPort), None, None, r.dwOwningPid, m, r.liCreateTimestamp));
        }
        let u6: Vec<MIB_UDP6ROW_OWNER_MODULE> =
            table(|p, s| unsafe { GetExtendedUdpTable(p, s, 0, AF_INET6 as u32, UDP_TABLE_OWNER_MODULE, 0) })
                .map_err(|e| ("GetExtendedUdpTable(v6)", e))?;
        for r in &u6 {
            let m = owner_module(r, GetOwnerModuleFromUdp6Entry);
            out.push(conn(NetProtocol::Udp, 6, v6(r.ucLocalAddr), port(r.dwLocalPort), None, None, r.dwOwningPid, m, r.liCreateTimestamp));
        }
        Ok(out)
    }

    /// 0 = 성공. 5(ACCESS_DENIED)·317 은 관리자 권한이 없다는 뜻이다.
    pub(super) fn set_tcp_delete(q: &TcpQuad) -> u32 {
        let (IpAddr::V4(l), IpAddr::V4(r)) = (q.local, q.remote) else { return 87 }; // ERROR_INVALID_PARAMETER
        let row = MIB_TCPROW_LH {
            Anonymous: MIB_TCPROW_LH_0 { State: MIB_TCP_STATE_DELETE_TCB },
            dwLocalAddr: u32::from_ne_bytes(l.octets()),
            dwLocalPort: u32::from(q.local_port.to_be()),
            dwRemoteAddr: u32::from_ne_bytes(r.octets()),
            dwRemotePort: u32::from(q.remote_port.to_be()),
        };
        // SAFETY: row 는 완전히 채운 MIB_TCPROW 이고 호출 동안 산다.
        unsafe { SetTcpEntry(&row) }
    }
}

#[cfg(windows)]
mod imp {
    use super::{text, win, NetConnectionsSnapshot, TcpQuad, TCP_CLOSE_HELPER_FLAG};
    use crate::error::{ErrorCode, IpcError};
    use crate::pc_care::elevate::{run_elevated, ElevatedProgram};

    pub(super) fn list() -> Result<NetConnectionsSnapshot, IpcError> {
        let mut connections =
            win::connections().map_err(|(api, code)| IpcError::new(ErrorCode::Io, text::net_api_failed(api, code)))?;
        super::fill_process_names(&mut connections);
        Ok(NetConnectionsSnapshot::new(connections, true, None))
    }

    pub(super) async fn close(q: TcpQuad, elevate: bool) -> Result<(), IpcError> {
        if !q.local.is_ipv4() {
            return Err(IpcError::new(ErrorCode::Io, text::net_close_ipv6_unsupported()));
        }
        if elevate {
            let args = [
                TCP_CLOSE_HELPER_FLAG.to_string(),
                q.local.to_string(),
                q.local_port.to_string(),
                q.remote.to_string(),
                q.remote_port.to_string(),
            ];
            return run_elevated(ElevatedProgram::TcpCloseHelper, &args).await;
        }
        match win::set_tcp_delete(&q) {
            0 => Ok(()),
            5 | 317 => Err(IpcError::new(ErrorCode::PermissionDenied, text::net_close_needs_admin())),
            code => Err(IpcError::new(ErrorCode::Io, text::net_api_failed("SetTcpEntry", code))),
        }
    }
}

// ─── Linux ────────────────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;

    use super::{parse_proc_net_line, text, NetConnectionsSnapshot, NetProtocol, TcpQuad};
    use crate::error::{ErrorCode, IpcError};
    use crate::pc_care::elevate::{run_elevated, ElevatedProgram};

    /// 소켓 inode → PID. 남의 프로세스 fd 는 root 가 아니면 못 읽는다 — 그 소켓은 PID 가 비고 note 로 알린다.
    fn socket_owners() -> HashMap<u64, u32> {
        let mut map = HashMap::new();
        let Ok(procs) = std::fs::read_dir("/proc") else { return map };
        for p in procs.flatten() {
            let Some(pid) = p.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            // 권한 없는 프로세스·그새 끝난 프로세스는 건너뛴다 — 목록 전체를 막을 이유가 없다.
            let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else { continue };
            for fd in fds.flatten() {
                let Ok(link) = std::fs::read_link(fd.path()) else { continue };
                let link = link.to_string_lossy();
                if let Some(inode) = link.strip_prefix("socket:[").and_then(|s| s.strip_suffix(']')) {
                    if let Ok(inode) = inode.parse() {
                        map.entry(inode).or_insert(pid);
                    }
                }
            }
        }
        map
    }

    pub(super) fn list() -> Result<NetConnectionsSnapshot, IpcError> {
        let owners = socket_owners();
        let mut connections = Vec::new();
        let mut unknown = 0usize;
        for (file, proto) in [
            ("/proc/net/tcp", NetProtocol::Tcp),
            ("/proc/net/tcp6", NetProtocol::Tcp),
            ("/proc/net/udp", NetProtocol::Udp),
            ("/proc/net/udp6", NetProtocol::Udp),
        ] {
            // IPv6 가 꺼진 커널엔 tcp6 · udp6 가 없다 — 그 파일만 건너뛴다.
            let body = match std::fs::read_to_string(file) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(IpcError::new(ErrorCode::Io, text::net_read_failed(file, e))),
            };
            for (mut c, inode) in body.lines().filter_map(|l| parse_proc_net_line(l, proto)) {
                c.pid = owners.get(&inode).copied();
                // inode 0 = TIME_WAIT 처럼 소켓 객체가 이미 없는 연결 — 원래 주인이 없다.
                if c.pid.is_none() && inode != 0 {
                    unknown += 1;
                }
                connections.push(c);
            }
        }
        super::fill_process_names(&mut connections);
        let note = (unknown > 0).then(|| text::net_note_pid_hidden(unknown));
        Ok(NetConnectionsSnapshot::new(connections, true, note))
    }

    pub(super) async fn close(q: TcpQuad, elevate: bool) -> Result<(), IpcError> {
        // ss -K 는 CAP_NET_ADMIN 이 없으면 아무것도 안 하고 0 으로 끝난다 — root 가 아니면 곧바로 승격을 청한다.
        // SAFETY: geteuid 는 실패하지 않는 순수 조회다.
        if !elevate && unsafe { libc::geteuid() } != 0 {
            return Err(IpcError::new(ErrorCode::PermissionDenied, text::net_close_needs_admin()));
        }
        let args: Vec<String> = [
            "-K", "dst", &q.remote.to_string(), "dport", "=", &q.remote_port.to_string(),
            "src", &q.local.to_string(), "sport", "=", &q.local_port.to_string(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if elevate {
            return run_elevated(ElevatedProgram::Ss, &args).await;
        }
        let out = tokio::process::Command::new("/usr/bin/ss")
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .map_err(|e| IpcError::new(ErrorCode::ToolNotFound, text::net_tool_failed("ss", e)))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(IpcError::new(ErrorCode::Io, String::from_utf8_lossy(&out.stderr).trim().to_string()))
        }
    }
}

// ─── macOS ────────────────────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
mod imp {
    use super::{parse_lsof_inet, text, NetConnectionsSnapshot, TcpQuad};
    use crate::error::{ErrorCode, IpcError};

    pub(super) fn list() -> Result<NetConnectionsSnapshot, IpcError> {
        // +c 0: 명령 이름을 9자에서 자르지 않는다. -T s: TCP 상태를 TST= 로 붙인다.
        let out = std::process::Command::new("/usr/sbin/lsof")
            .args(["-nP", "-i", "-F", "pcPtnT", "-T", "s", "+c", "0"])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| IpcError::new(ErrorCode::ToolNotFound, text::net_tool_failed("lsof", e)))?;
        // lsof 는 일부 파일을 못 읽어도 1 로 끝난다 — 출력이 있으면 그대로 쓴다.
        let connections = parse_lsof_inet(&String::from_utf8_lossy(&out.stdout));
        let note = Some(text::net_note_lsof_own_only().to_string());
        Ok(NetConnectionsSnapshot::new(connections, false, note))
    }

    pub(super) async fn close(_q: TcpQuad, _elevate: bool) -> Result<(), IpcError> {
        Err(IpcError::new(ErrorCode::ToolNotFound, text::net_close_unsupported_macos()))
    }
}

/// PID → 프로세스 이름. macOS 는 lsof 가 이미 이름을 줬으므로 빈 것만 채운다.
#[cfg(any(windows, target_os = "linux"))]
fn fill_process_names(conns: &mut [NetConnection]) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    for c in conns.iter_mut().filter(|c| c.process_name.is_none()) {
        c.process_name = match c.pid {
            Some(0) => Some("System Idle Process".to_string()), // i18n-ok: OS 프로세스 고유 이름
            Some(pid) => sys.process(sysinfo::Pid::from_u32(pid)).map(|p| p.name().to_string_lossy().into_owned()),
            None => None,
        };
    }
}

/// 실기 테스트용 — 이 프로세스가 직접 연 루프백 TCP 연결로 `bytes` 만큼 보내고 다 받는다.
/// (보낸 쪽 로컬 포트, 서버 포트, 두 소켓) — 소켓을 살려 둬야 표에 ESTABLISHED 로 남는다.
#[cfg(test)]
pub(crate) fn own_loopback_traffic(bytes: usize) -> (u16, u16, std::net::TcpStream, std::net::TcpStream) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("루프백 리스너");
    let server_port = listener.local_addr().expect("리스너 주소").port();
    let mut client = std::net::TcpStream::connect(("127.0.0.1", server_port)).expect("루프백 연결");
    let (mut server, _) = listener.accept().expect("accept");
    let reader = std::thread::spawn(move || {
        let mut got = vec![0u8; bytes];
        server.read_exact(&mut got).expect("다 받기");
        server
    });
    client.write_all(&vec![7u8; bytes]).expect("보내기");
    let server = reader.join().expect("받는 스레드");
    (client.local_addr().expect("클라이언트 주소").port(), server_port, client, server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_proc_addr_parses_v4_v6_little_endian_words() {
        let (ip, port) = parse_proc_addr("0100007F:1F90").unwrap();
        assert_eq!((ip.to_string().as_str(), port), ("127.0.0.1", 8080));
        // ::1 → 마지막 낱말 0x00000001 이 리틀 엔디언으로 01000000
        let (ip, port) = parse_proc_addr("00000000000000000000000001000000:0016").unwrap();
        assert_eq!((ip.to_string().as_str(), port), ("::1", 22));
        assert!(parse_proc_addr("zz:1").is_none() && parse_proc_addr("0100007F").is_none());
    }

    #[test]
    fn net_proc_line_tcp_and_unconnected_udp() {
        let tcp = "   1: 0100007F:1F90 0200A8C0:D431 01 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 20 4 30 10 -1";
        let (c, inode) = parse_proc_net_line(tcp, NetProtocol::Tcp).unwrap();
        assert_eq!(inode, 4242);
        assert_eq!(c.state, Some(NetTcpState::Established));
        assert_eq!(c.remote_addr.as_deref(), Some("192.168.0.2"));
        assert_eq!(c.remote_port, Some(0xD431));
        let udp = "  5: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000   100        0 77 2 0000000000000000 0";
        let (u, _) = parse_proc_net_line(udp, NetProtocol::Udp).unwrap();
        assert_eq!((u.remote_addr, u.remote_port, u.state, u.local_port), (None, None, None, 5353));
        assert!(parse_proc_net_line("  sl  local_address rem_address   st tx_queue", NetProtocol::Tcp).is_none());
    }

    #[test]
    fn net_lsof_output_groups_sockets_by_process() {
        let out = "p501\ncrapportd\nf12\ntIPv4\nPTCP\nn127.0.0.1:631->127.0.0.1:52000\nTST=ESTABLISHED\n\
                   f13\ntIPv6\nPTCP\nn*:631\nTST=LISTEN\np77\ncmDNSResponder\nf5\ntIPv4\nPUDP\nn*:5353\n";
        let v = parse_lsof_inet(out);
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].pid, v[0].process_name.as_deref()), (Some(501), Some("rapportd")));
        assert_eq!((v[0].remote_addr.as_deref(), v[0].remote_port), (Some("127.0.0.1"), Some(52000)));
        assert_eq!(v[0].state, Some(NetTcpState::Established));
        assert_eq!((v[1].local_addr.as_str(), v[1].ip_version, v[1].state), ("::", 6, Some(NetTcpState::Listen)));
        assert_eq!((v[2].protocol, v[2].local_addr.as_str(), v[2].state), (NetProtocol::Udp, "0.0.0.0", None));
        assert_eq!(split_lsof_endpoint("[fe80::1]:22", true), Some(("fe80::1".to_string(), 22)));
    }

    #[test]
    fn net_states_map_from_each_os() {
        assert_eq!(tcp_state_from_mib(5), Some(NetTcpState::Established));
        assert_eq!(tcp_state_from_mib(12), Some(NetTcpState::DeleteTcb));
        assert_eq!(tcp_state_from_mib(0), None);
        assert_eq!(tcp_state_from_linux("0A"), Some(NetTcpState::Listen));
        assert_eq!(tcp_state_from_lsof("SYN_RCVD"), Some(NetTcpState::SynReceived));
    }

    #[test]
    fn net_close_args_reject_injection_and_mixed_families() {
        assert!(parse_quad("1.2.3.4; rm -rf /", 1, "5.6.7.8", 2).is_err());
        assert!(parse_quad("1.2.3.4", 0, "5.6.7.8", 2).is_err());
        assert!(parse_quad("1.2.3.4", 1, "::1", 2).is_err());
        assert!(parse_quad(" 10.0.0.1 ", 50000, "8.8.8.8", 443).is_ok());
        let args: Vec<String> = ["10.0.0.1", "50000", "8.8.8.8", "443"].iter().map(|s| s.to_string()).collect();
        assert!(parse_tcp_close_helper_args(&args).is_some());
        let v6: Vec<String> = ["::1", "50000", "::1", "443"].iter().map(|s| s.to_string()).collect();
        assert!(parse_tcp_close_helper_args(&v6).is_none(), "도우미는 IPv4 만 받는다");
        assert!(parse_tcp_close_helper_args(&args[..3]).is_none());
    }

    #[test]
    fn net_still_established_matches_quad_only() {
        let q = parse_quad("10.0.0.1", 50000, "8.8.8.8", 443).unwrap();
        let mk = |state| NetConnection {
            protocol: NetProtocol::Tcp,
            ip_version: 4,
            local_addr: "10.0.0.1".into(),
            local_port: 50000,
            remote_addr: Some("8.8.8.8".into()),
            remote_port: Some(443),
            state: Some(state),
            pid: Some(1),
            process_name: None,
            module: None,
            created_ms: None,
            bytes_sent: None,
            bytes_recv: None,
        };
        assert!(still_established(&[mk(NetTcpState::Established)], &q));
        assert!(!still_established(&[mk(NetTcpState::TimeWait)], &q));
        assert!(!still_established(&[], &q));
    }

    /// Linux · macOS 실기 — 직접 연 루프백 연결이 목록에 내 PID · ESTABLISHED · 보낸 바이트와 함께 나오는가.
    /// CI 수동 워크플로(.github/workflows/platform-probe.yml)나 그 OS 에서 `cargo test --lib net_live -- --ignored --nocapture`.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    #[ignore = "실기 확인용 — 해당 OS 에서 --ignored 로 돌린다"]
    fn net_live_own_loopback_has_owner_state_and_bytes() {
        const SENT: usize = 64 * 1024;
        let (cport, sport, _c, _s) = own_loopback_traffic(SENT);
        #[cfg(target_os = "macos")]
        {
            // 형식을 못 보고 짠 파서라, 틀리면 원문을 보고 고칠 수 있게 찍어 둔다.
            let raw = std::process::Command::new("/usr/bin/nettop")
                .args(["-L", "1", "-m", "tcp", "-n", "-x", "-J", "bytes_in,bytes_out"])
                .output()
                .expect("nettop");
            let text = String::from_utf8_lossy(&raw.stdout);
            println!("nettop 원문(앞 15줄):\n{}", text.lines().take(15).collect::<Vec<_>>().join("\n"));
            println!("내 연결 줄: {:?}", text.lines().filter(|l| l.contains(&format!(":{cport}")) || l.contains(&format!(".{cport}"))).collect::<Vec<_>>());
        }
        let mut snap = imp::list().expect("연결 목록");
        crate::pc_care::net_traffic::fill_traffic(&mut snap);
        let c = snap
            .connections
            .iter()
            .find(|c| c.protocol == NetProtocol::Tcp && c.local_port == cport && c.remote_port == Some(sport))
            .unwrap_or_else(|| panic!("내 연결 :{cport} → :{sport} 이 목록({}개)에 없다", snap.connections.len()));
        assert_eq!(c.pid, Some(std::process::id()), "{c:?}");
        assert_eq!(c.state, Some(NetTcpState::Established), "{c:?}");
        assert!(
            c.bytes_sent.is_some_and(|b| b >= SENT as u64),
            "보낸 바이트가 안 붙었다 — traffic={:?} error={:?} conn={c:?}",
            snap.traffic,
            snap.traffic_error
        );
    }

    /// 이 PC 의 실제 표 — 적어도 하나는 있다(이 테스트 러너의 루프백도 없을 수 있어 개수만 본다).
    #[cfg(windows)]
    #[test]
    fn net_windows_tables_read_on_this_machine() {
        let v = win::connections().expect("iphlpapi 표");
        assert!(!v.is_empty(), "TCP·UDP 엔드포인트가 하나도 없다");
        assert!(v.iter().all(|c| c.pid.is_some()));
    }
}
