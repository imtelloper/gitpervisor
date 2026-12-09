//! 연결별 송수신 바이트 — TCPView 의 Sent/Rcvd 열. 리소스 모니터 [네트워크] 탭(pc_care/net_connections.rs)이 표에 붙인다.
//!
//! - Windows: 커널 ETW 의 TcpIp · UdpIp 이벤트(TCPView 와 같은 출처). 세션은 관리자만 연다 — 비관리자로는
//!   `SetPerTcpConnectionEStats` 수집 켜기도 5(접근 거부)라(2026-12-09 실측) 다른 길이 없다. 그래서 승격된 이 앱
//!   자신(도우미 모드, 권한 창 한 번)이 세션을 돌리며 1초마다 누계를 이름 있는 파이프로 보낸다. 수집을 켠 뒤의 바이트만 있다.
//! - Linux: `ss -tinH` 의 tcp_info(bytes_sent · bytes_received) — root 없이 모든 TCP 소켓, 연결이 생긴 뒤부터 누계. UDP 는 없다.
//! - macOS: `nettop -L 1 -m tcp` — 연결이 생긴 뒤부터 누계(실기 필수 — 출력 형식을 이 PC 에서 못 봤다).

use std::collections::HashMap;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use super::net_connections::{NetConnection, NetConnectionsSnapshot, NetProtocol};
use crate::error::IpcError;

/// 표의 바이트 열이 무엇을 세는가.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NetTraffic {
    /// 값이 없다(Windows 에서 수집을 안 켰다 · 도구를 못 돌렸다).
    Off,
    /// 수집을 켠 뒤부터(Windows ETW).
    #[cfg_attr(not(windows), allow(dead_code))]
    SinceCollectorStart,
    /// 연결이 생긴 뒤부터(Linux · macOS — 커널이 소켓마다 센다).
    #[cfg_attr(windows, allow(dead_code))]
    SinceConnectionStart,
}

/// 집계 키. TCP 는 네 값으로 표의 행과 바로 맞는다. UDP 표의 행은 로컬 주소(대개 0.0.0.0)뿐이고 이벤트의 로컬 주소는
/// 실제 인터페이스 주소라 맞지 않으므로 (버전, 로컬 포트, PID)로 모은다 — 5353 처럼 여러 프로세스가 함께 묶는 포트를 PID 로 가른다.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum TrafficKey {
    Tcp { local: IpAddr, lport: u16, remote: IpAddr, rport: u16 },
    Udp { v6: bool, lport: u16, pid: u32 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TrafficBytes {
    pub sent: u64,
    pub recv: u64,
}

pub(crate) type TrafficTable = HashMap<TrafficKey, TrafficBytes>;

pub(crate) fn traffic_key_of(c: &NetConnection) -> Option<TrafficKey> {
    let local: IpAddr = c.local_addr.parse().ok()?;
    match c.protocol {
        NetProtocol::Tcp => Some(TrafficKey::Tcp {
            local,
            lport: c.local_port,
            remote: c.remote_addr.as_deref()?.parse().ok()?,
            rport: c.remote_port?,
        }),
        NetProtocol::Udp => Some(TrafficKey::Udp { v6: c.ip_version == 6, lport: c.local_port, pid: c.pid? }),
    }
}

/// 표의 행에 바이트를 붙인다. 표에 없는 행은 그대로(None) — "0 바이트"와 "모름"을 가른다.
pub(crate) fn attach_traffic(conns: &mut [NetConnection], table: &TrafficTable) {
    for c in conns.iter_mut() {
        if let Some(b) = traffic_key_of(c).and_then(|k| table.get(&k)) {
            c.bytes_sent = Some(b.sent);
            c.bytes_recv = Some(b.recv);
        }
    }
}

// ─── Windows ETW 이벤트 ───────────────────────────────────────────────────────

/// 커널 TcpIp · UdpIp 이벤트 하나 → (키, 바이트 수, 보냄?). 공개 MOF 정의(TcpIp_TypeGroup1/3 · UdpIp_TypeGroup1/2):
/// PID, size, daddr(원격), saddr(로컬), dport, sport 순서이고 주소는 네트워크 바이트 순서 그대로, 포트는 빅 엔디언이다.
/// opcode 10 = 보냄 v4, 11 = 받음 v4, 26 = 보냄 v6, 27 = 받음 v6. 그 밖의 opcode(연결 · 끊김 · 재전송)는 None.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn parse_etw_net_event(tcp: bool, opcode: u8, p: &[u8]) -> Option<(TrafficKey, u32, bool)> {
    let sent = matches!(opcode, 10 | 26);
    let (alen, v6) = match opcode {
        10 | 11 => (4usize, false),
        26 | 27 => (16usize, true),
        _ => return None,
    };
    let u32le = |o: usize| Some(u32::from_le_bytes(p.get(o..o + 4)?.try_into().ok()?));
    let u16be = |o: usize| Some(u16::from_be_bytes(p.get(o..o + 2)?.try_into().ok()?));
    let addr = |o: usize| -> Option<IpAddr> {
        let b = p.get(o..o + alen)?;
        Some(if v6 { IpAddr::from(<[u8; 16]>::try_from(b).ok()?) } else { IpAddr::from(<[u8; 4]>::try_from(b).ok()?) })
    };
    let (pid, size) = (u32le(0)?, u32le(4)?);
    let (remote, local) = (addr(8)?, addr(8 + alen)?);
    let (rport, lport) = (u16be(8 + 2 * alen)?, u16be(10 + 2 * alen)?);
    let key = if tcp { TrafficKey::Tcp { local, lport, remote, rport } } else { TrafficKey::Udp { v6, lport, pid } };
    Some((key, size, sent))
}

/// 도우미 → 앱 파이프의 한 줄(JSON). 1초마다 전체 누계를 보낸다 — 줄 하나만 읽어도 완전한 상태라 놓친 줄이 상관없다.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct TrafficWire {
    /// 세션을 못 열었을 때 그 이유(도우미는 이 줄을 보내고 끝난다).
    pub error: Option<String>,
    pub rows: Vec<(TrafficKey, TrafficBytes)>,
}

// ─── Linux `ss -tinH` ─────────────────────────────────────────────────────────

/// `192.168.1.5:22` · `[::1]:22` · `[::ffff:1.2.3.4]:22` · `[fe80::1%eth0]:22` · `*:22` → (주소, 포트).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_ss_endpoint(s: &str) -> Option<(IpAddr, u16)> {
    let (addr, port) = s.rsplit_once(':')?;
    let addr = addr.trim_start_matches('[').trim_end_matches(']');
    let addr = addr.split('%').next()?;
    Some((addr.parse().ok()?, port.parse().ok()?))
}

/// `ss -tinH` 출력 → TCP 연결별 누계. 소켓 줄(상태 recvq sendq 로컬 원격) 뒤에 들여 쓴 줄로 tcp_info 가 온다.
/// bytes_sent 는 커널 4.19+ 에만 있어, 없으면 bytes_acked(상대가 받았다고 확인한 바이트)로 대신한다.
/// 커널은 0 인 칸을 아예 찍지 않는다 — 받기만 한 소켓은 bytes_received 만 있다(2026-12-09 Ubuntu 24.04 · 커널 7.0 실측).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_ss_tcp_info(out: &str) -> TrafficTable {
    const STATES: [&str; 11] = [
        "ESTAB", "SYN-SENT", "SYN-RECV", "FIN-WAIT-1", "FIN-WAIT-2", "TIME-WAIT", "CLOSE-WAIT", "LAST-ACK", "CLOSING",
        "LISTEN", "CLOSED",
    ];
    struct Cur {
        key: TrafficKey,
        sent: Option<u64>,
        acked: Option<u64>,
        recv: Option<u64>,
    }
    let mut table = TrafficTable::new();
    let mut cur: Option<Cur> = None;
    let mut flush = |cur: &mut Option<Cur>| {
        if let Some(c) = cur.take() {
            let sent = c.sent.or(c.acked);
            if sent.is_some() || c.recv.is_some() {
                table.insert(c.key, TrafficBytes { sent: sent.unwrap_or(0), recv: c.recv.unwrap_or(0) });
            }
        }
    };
    for line in out.lines() {
        let toks: Vec<&str> = line.split_whitespace().collect();
        if toks.first().is_some_and(|t| STATES.contains(t)) {
            flush(&mut cur);
            let (Some(l), Some(r)) = (toks.get(3).and_then(|s| parse_ss_endpoint(s)), toks.get(4).and_then(|s| parse_ss_endpoint(s)))
            else {
                continue;
            };
            cur = Some(Cur { key: TrafficKey::Tcp { local: l.0, lport: l.1, remote: r.0, rport: r.1 }, sent: None, acked: None, recv: None });
        }
        let Some(c) = cur.as_mut() else { continue };
        for t in &toks {
            let num = |p: &str| t.strip_prefix(p).and_then(|v| v.parse::<u64>().ok());
            if let Some(v) = num("bytes_sent:") {
                c.sent = Some(v);
            } else if let Some(v) = num("bytes_acked:") {
                c.acked = Some(v);
            } else if let Some(v) = num("bytes_received:") {
                c.recv = Some(v);
            }
        }
    }
    flush(&mut cur);
    table
}

// ─── macOS `nettop` ───────────────────────────────────────────────────────────

/// nettop 의 끝점 — IPv4 는 `1.2.3.4:443`, IPv6 는 `fe80::1%en0.443` 처럼 포트를 점으로 붙인다.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_nettop_endpoint(s: &str) -> Option<(IpAddr, u16)> {
    let try_split = |sep: char| -> Option<(IpAddr, u16)> {
        let (a, p) = s.rsplit_once(sep)?;
        Some((a.split('%').next()?.trim_matches(['[', ']']).parse().ok()?, p.parse().ok()?))
    };
    try_split(':').or_else(|| try_split('.'))
}

/// `nettop -L 1 -m tcp -n -x -J bytes_in,bytes_out` CSV → TCP 연결별 누계. 머리줄(`bytes_in` 칸이 있는 줄)에서 열 위치를
/// 찾고, 첫 칸이 `tcp4 로컬<->원격` · `tcp6 …` 인 줄만 연결이다(`이름.pid` 프로세스 요약 줄 · `*` 대기 소켓은 건너뛴다).
/// 실제 모양(2026-12-09 GitHub macos-latest 실측): 머리줄 `,bytes_in,bytes_out,` — 첫 칸이 비었고 `time` 칸은 없다.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_nettop_csv(out: &str) -> TrafficTable {
    let mut table = TrafficTable::new();
    let mut cols: Option<(usize, usize)> = None;
    for line in out.lines() {
        let f: Vec<&str> = line.split(',').collect();
        let at = |name: &str| f.iter().position(|c| c.trim() == name);
        if let Some(found) = at("bytes_in").zip(at("bytes_out")) {
            cols = Some(found);
            continue;
        }
        let (Some((i_in, i_out)), Some(conn)) = (cols, f.first()) else { continue };
        let Some(rest) = conn.strip_prefix("tcp4 ").or_else(|| conn.strip_prefix("tcp6 ")) else { continue };
        let Some((l, r)) = rest.split_once("<->") else { continue };
        let (Some(l), Some(r)) = (parse_nettop_endpoint(l.trim()), parse_nettop_endpoint(r.trim())) else { continue };
        let num = |i: usize| f.get(i).and_then(|v| v.trim().parse::<u64>().ok());
        let (Some(recv), Some(sent)) = (num(i_in), num(i_out)) else { continue };
        table.insert(TrafficKey::Tcp { local: l.0, lport: l.1, remote: r.0, rport: r.1 }, TrafficBytes { sent, recv });
    }
    table
}

// ─── 표에 붙이기 ──────────────────────────────────────────────────────────────

/// `net_connections_list` 가 부른다. 바이트를 붙이고 snapshot 의 traffic · traffic_startable · traffic_error 를 채운다.
pub(crate) fn fill_traffic(snap: &mut NetConnectionsSnapshot) {
    imp::fill(snap);
}

#[tauri::command(async)]
pub async fn net_traffic_start() -> Result<(), IpcError> {
    imp::start().await
}

#[tauri::command(async)]
pub async fn net_traffic_stop() -> Result<(), IpcError> {
    imp::stop();
    Ok(())
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{parse_ss_tcp_info, NetConnectionsSnapshot, NetTraffic};
    use crate::error::IpcError;
    use crate::i18n::text_pccare_network as text;

    pub(super) fn fill(snap: &mut NetConnectionsSnapshot) {
        snap.traffic_startable = false;
        // 상태 필터 없이 -t 만 주면 LISTEN 을 뺀 모든 TCP 소켓이다(듣기 소켓은 바이트가 없다).
        match std::process::Command::new("/usr/bin/ss").args(["-tinH"]).stdin(std::process::Stdio::null()).output() {
            Ok(out) if out.status.success() => {
                super::attach_traffic(&mut snap.connections, &parse_ss_tcp_info(&String::from_utf8_lossy(&out.stdout)));
                snap.traffic = NetTraffic::SinceConnectionStart;
            }
            Ok(out) => snap.traffic_error = Some(text::net_tool_failed("ss", String::from_utf8_lossy(&out.stderr).trim())),
            Err(e) => snap.traffic_error = Some(text::net_tool_failed("ss", e)),
        }
    }

    pub(super) async fn start() -> Result<(), IpcError> {
        Ok(()) // 늘 켜져 있다 — 프런트는 traffic_startable=false 라 부르지 않는다.
    }

    pub(super) fn stop() {}
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{parse_nettop_csv, NetConnectionsSnapshot, NetTraffic};
    use crate::error::IpcError;
    use crate::i18n::text_pccare_network as text;

    pub(super) fn fill(snap: &mut NetConnectionsSnapshot) {
        snap.traffic_startable = false;
        let out = std::process::Command::new("/usr/bin/nettop")
            .args(["-L", "1", "-m", "tcp", "-n", "-x", "-J", "bytes_in,bytes_out"])
            .stdin(std::process::Stdio::null())
            .output();
        match out {
            Ok(out) if out.status.success() => {
                super::attach_traffic(&mut snap.connections, &parse_nettop_csv(&String::from_utf8_lossy(&out.stdout)));
                snap.traffic = NetTraffic::SinceConnectionStart;
            }
            Ok(out) => snap.traffic_error = Some(text::net_tool_failed("nettop", String::from_utf8_lossy(&out.stderr).trim())),
            Err(e) => snap.traffic_error = Some(text::net_tool_failed("nettop", e)),
        }
    }

    pub(super) async fn start() -> Result<(), IpcError> {
        Ok(())
    }

    pub(super) fn stop() {}
}

// ─── Windows: 앱 쪽(파이프 서버 · 누계 보관) ──────────────────────────────────

#[cfg(windows)]
mod imp {
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use tokio::io::AsyncBufReadExt;
    use tokio::net::windows::named_pipe::ServerOptions;

    use super::{NetConnectionsSnapshot, NetTraffic, TrafficTable, TrafficWire, HELPER_FLAG, PIPE_PREFIX};
    use crate::error::{ErrorCode, IpcError};
    use crate::i18n::text_pccare_network as text;
    use crate::pc_care::elevate::{spawn_elevated, ElevatedProgram};

    #[derive(Default)]
    struct Collector {
        running: bool,
        table: TrafficTable,
        error: Option<String>,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
    }

    static COLLECTOR: LazyLock<Mutex<Collector>> = LazyLock::new(|| Mutex::new(Collector::default()));

    fn lock() -> std::sync::MutexGuard<'static, Collector> {
        COLLECTOR.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn fill(snap: &mut NetConnectionsSnapshot) {
        let c = lock();
        snap.traffic_startable = !c.running;
        snap.traffic_error = c.error.clone();
        if c.running {
            super::attach_traffic(&mut snap.connections, &c.table);
            snap.traffic = NetTraffic::SinceCollectorStart;
        }
    }

    fn pipe_name() -> String {
        use std::hash::{BuildHasher, Hasher};
        // 추측하기 어려운 이름 — 남의 프로세스가 미리 같은 이름으로 파이프를 만들어 가로채는 것을 어렵게 한다.
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        format!("{PIPE_PREFIX}{}-{:016x}", std::process::id(), h.finish())
    }

    pub(super) async fn start() -> Result<(), IpcError> {
        if lock().running {
            return Ok(());
        }
        let name = pipe_name();
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .access_outbound(false)
            .reject_remote_clients(true)
            .create(&name)
            .map_err(|e| IpcError::new(ErrorCode::Io, text::net_traffic_pipe_failed(e)))?;
        spawn_elevated(ElevatedProgram::NetTrafficHelper, &[HELPER_FLAG.to_string(), name]).await?;
        tokio::time::timeout(Duration::from_secs(15), server.connect())
            .await
            .map_err(|_| IpcError::new(ErrorCode::Timeout, text::net_traffic_helper_silent()))?
            .map_err(|e| IpcError::new(ErrorCode::Io, text::net_traffic_pipe_failed(e)))?;

        // 첫 줄로 세션이 열렸는지 본다 — 못 열었으면 도우미가 이유를 한 줄 보내고 끝난다.
        let mut lines = tokio::io::BufReader::new(server).lines();
        let first = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .map_err(|_| IpcError::new(ErrorCode::Timeout, text::net_traffic_helper_silent()))?
            .map_err(|e| IpcError::new(ErrorCode::Io, text::net_traffic_pipe_failed(e)))?
            .ok_or_else(|| IpcError::new(ErrorCode::Io, text::net_traffic_helper_ended()))?;
        let wire: TrafficWire =
            serde_json::from_str(&first).map_err(|e| IpcError::new(ErrorCode::Io, text::net_traffic_pipe_failed(e)))?;
        if let Some(err) = wire.error {
            return Err(IpcError::new(ErrorCode::Io, err));
        }

        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();
        {
            let mut c = lock();
            *c = Collector { running: true, table: wire.rows.into_iter().collect(), error: None, stop: Some(stop_tx) };
        }
        tokio::spawn(async move {
            let ended = loop {
                tokio::select! {
                    // 파이프를 닫으면(이 태스크가 끝나 lines 가 떨어지면) 도우미의 다음 쓰기가 실패해 도우미가 세션을 닫고 끝난다.
                    _ = &mut stop_rx => break None,
                    line = lines.next_line() => match line {
                        Ok(Some(l)) => match serde_json::from_str::<TrafficWire>(&l) {
                            Ok(w) => lock().table = w.rows.into_iter().collect(),
                            Err(e) => break Some(text::net_traffic_pipe_failed(e)),
                        },
                        Ok(None) => break Some(text::net_traffic_helper_ended().to_string()),
                        Err(e) => break Some(text::net_traffic_pipe_failed(e)),
                    },
                }
            };
            let mut c = lock();
            *c = Collector { error: ended, ..Collector::default() };
        });
        Ok(())
    }

    pub(super) fn stop() {
        let mut c = lock();
        if let Some(tx) = c.stop.take() {
            // 받는 쪽(읽기 태스크)이 이미 끝났으면 보낼 곳이 없다 — 그때도 아래에서 상태를 비우면 된다.
            let _ = tx.send(());
        }
        *c = Collector::default();
    }
}

// ─── Windows: 승격된 도우미(ETW 세션) ─────────────────────────────────────────

/// 도우미 모드 — `<exe> HELPER_FLAG <파이프 이름>`. 앱이 만든 파이프에 붙어 1초마다 [`TrafficWire`] 한 줄을 쓴다.
#[cfg_attr(not(windows), allow(dead_code))]
const HELPER_FLAG: &str = "--gpv-elevated-net-traffic";
#[cfg_attr(not(windows), allow(dead_code))]
const PIPE_PREFIX: &str = r"\\.\pipe\gpv-net-traffic-";

/// 관리자 프로세스가 받는 유일한 값 — 우리 파이프 이름 꼴(접두어 + 숫자 · 16진수 · `-`)만 통과시킨다.
#[cfg_attr(not(windows), allow(dead_code))]
fn valid_helper_pipe(name: &str) -> bool {
    name.strip_prefix(PIPE_PREFIX)
        .is_some_and(|rest| !rest.is_empty() && rest.len() <= 64 && rest.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
}

/// lib.rs `run()` 초입에서 부른다. 이 도우미로 띄워진 게 아니면 None.
#[cfg(windows)]
pub(crate) fn run_net_traffic_helper() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(HELPER_FLAG)) {
        return None;
    }
    let pipe = args.next().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    if !valid_helper_pipe(&pipe) || args.next().is_some() {
        return Some(2);
    }
    Some(etw::serve(&pipe))
}

#[cfg(windows)]
mod etw {
    use std::collections::HashMap;
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};

    use windows_sys::core::GUID;
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
    use windows_sys::Win32::System::Diagnostics::Etw::{
        CloseTrace, ControlTraceW, OpenTraceW, ProcessTrace, StartTraceW, CONTROLTRACE_HANDLE, EVENT_RECORD,
        EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_FLAG_NETWORK_TCPIP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
        EVENT_TRACE_REAL_TIME_MODE, EVENT_TRACE_SYSTEM_LOGGER_MODE, PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD,
        PROCESS_TRACE_MODE_REAL_TIME, WNODE_FLAG_TRACED_GUID,
    };

    use super::{parse_etw_net_event, TrafficBytes, TrafficKey, TrafficWire};
    use crate::i18n::text_pccare_network as text;

    const SESSION_NAME: &str = "GitpervisorNetTrace";
    // 이 앱 전용 세션 식별자. 시스템 로거 모드는 SystemTraceControlGuid 가 아닌 아무 고유 GUID 면 된다.
    const SESSION_GUID: GUID = GUID::from_u128(0x6d1f3a52_2b7e_4c0a_9e51_7a3c9f0e4b21);
    const TCPIP_GUID: GUID = GUID::from_u128(0x9a280ac0_c8e0_11d1_84e2_00c04fb998a2);
    const UDPIP_GUID: GUID = GUID::from_u128(0xbf3a50c5_a9c9_4988_a005_2df0b7c80f80);
    /// 10분 동안 바이트가 없던 키는 버린다 — 끝난 연결이 계속 쌓이지 않게.
    const IDLE_DROP: Duration = Duration::from_secs(600);

    static AGG: LazyLock<Mutex<HashMap<TrafficKey, (TrafficBytes, Instant)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

    fn same_guid(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    unsafe extern "system" fn on_event(rec: *mut EVENT_RECORD) {
        // SAFETY: ETW 가 콜백 동안 유효한 레코드를 넘긴다. UserData 는 UserDataLength 바이트다.
        let r = unsafe { &*rec };
        let id = &r.EventHeader.ProviderId;
        let tcp = same_guid(id, &TCPIP_GUID);
        if !(tcp || same_guid(id, &UDPIP_GUID)) || r.UserData.is_null() {
            return;
        }
        let payload = unsafe { std::slice::from_raw_parts(r.UserData.cast::<u8>(), r.UserDataLength as usize) };
        let Some((key, size, sent)) = parse_etw_net_event(tcp, r.EventHeader.EventDescriptor.Opcode, payload) else { return };
        let mut agg = AGG.lock().unwrap_or_else(|e| e.into_inner());
        let (b, at) = agg.entry(key).or_insert((TrafficBytes::default(), Instant::now()));
        if sent {
            b.sent += u64::from(size);
        } else {
            b.recv += u64::from(size);
        }
        *at = Instant::now();
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// EVENT_TRACE_PROPERTIES + 세션 이름 자리. u64 로 잡아 구조체 정렬을 맞춘다.
    fn properties() -> Vec<u64> {
        let base = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
        let total = base + (SESSION_NAME.len() + 1) * 2;
        let mut buf = vec![0u64; total.div_ceil(8)];
        // SAFETY: buf 는 EVENT_TRACE_PROPERTIES 보다 크고 8바이트 정렬이다. 0 으로 시작해 필요한 필드만 채운다.
        let p = unsafe { &mut *buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>() };
        p.Wnode.BufferSize = total as u32;
        p.Wnode.Guid = SESSION_GUID;
        p.Wnode.ClientContext = 1; // QPC 시각
        p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        // 시스템 로거 모드(Windows 8+): "NT Kernel Logger" 하나를 다른 도구(TCPView · xperf)와 다투지 않는 전용 커널 세션.
        p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_SYSTEM_LOGGER_MODE;
        p.EnableFlags = EVENT_TRACE_FLAG_NETWORK_TCPIP;
        p.FlushTimer = 1;
        p.LoggerNameOffset = base as u32;
        buf
    }

    fn stop_session() -> u32 {
        let name = wide(SESSION_NAME);
        let mut props = properties();
        // SAFETY: 이름 · 속성 버퍼는 호출 동안 산다.
        unsafe { ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, name.as_ptr(), props.as_mut_ptr().cast(), EVENT_TRACE_CONTROL_STOP) }
    }

    struct Session {
        trace: PROCESSTRACE_HANDLE,
        pump: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Session {
        fn drop(&mut self) {
            stop_session();
            // SAFETY: OpenTraceW 가 준 핸들을 한 번만 닫는다. 닫으면 ProcessTrace 가 돌아온다.
            unsafe { CloseTrace(self.trace) };
            if let Some(t) = self.pump.take() {
                let _ = t.join(); // 펌프 스레드의 패닉은 여기서 더 할 일이 없다 — 세션은 이미 닫았다.
            }
        }
    }

    fn start() -> Result<Session, String> {
        // 앞선 도우미가 강제 종료되면 커널 세션이 남는다 — 같은 이름을 먼저 닫는다(없으면 4201, 정상).
        stop_session();
        let name = wide(SESSION_NAME);
        let mut props = properties();
        let mut handle = CONTROLTRACE_HANDLE { Value: 0 };
        // SAFETY: 이름 · 속성 버퍼는 호출 동안 산다.
        let rc = unsafe { StartTraceW(&mut handle, name.as_ptr(), props.as_mut_ptr().cast()) };
        if rc != 0 {
            return Err(text::net_traffic_etw_failed("StartTraceW", rc));
        }
        let mut logger = wide(SESSION_NAME);
        // SAFETY: 0 으로 시작해 실시간 소비에 필요한 필드만 채운다(Win32 관례). logger 는 OpenTraceW 동안 산다.
        let mut lf: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
        lf.LoggerName = logger.as_mut_ptr();
        lf.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        lf.Anonymous2.EventRecordCallback = Some(on_event);
        let trace = unsafe { OpenTraceW(&mut lf) };
        if trace.Value == u64::MAX {
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(-1) as u32;
            stop_session();
            return Err(text::net_traffic_etw_failed("OpenTraceW", err));
        }
        let t = trace.Value;
        let pump = std::thread::spawn(move || {
            let h = PROCESSTRACE_HANDLE { Value: t };
            // SAFETY: h 는 열린 실시간 추적 핸들 — CloseTrace 될 때까지 이벤트를 on_event 로 보낸다.
            unsafe { ProcessTrace(&h, 1, std::ptr::null(), std::ptr::null()) };
        });
        Ok(Session { trace, pump: Some(pump) })
    }

    fn snapshot() -> TrafficWire {
        let mut agg = AGG.lock().unwrap_or_else(|e| e.into_inner());
        agg.retain(|_, (_, at)| at.elapsed() < IDLE_DROP);
        TrafficWire { error: None, rows: agg.iter().map(|(k, (b, _))| (*k, *b)).collect() }
    }

    fn write_line(pipe: &mut std::fs::File, w: &TrafficWire) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(w).map_err(std::io::Error::other)?;
        line.push(b'\n');
        pipe.write_all(&line)?;
        pipe.flush()
    }

    /// 끝 코드: 0 = 앱이 파이프를 닫아 정상 종료, 3 = 파이프에 못 붙음, 4 = 세션을 못 염(이유는 파이프로 보냈다).
    pub(super) fn serve(pipe_name: &str) -> i32 {
        // SECURITY_IDENTIFICATION: 파이프 서버가 이 관리자 프로세스로 가장(impersonate)하지 못하게 한다 — 파이프 이름을
        // 가로챈 프로세스가 있어도 관리자 권한을 얻지 못한다.
        let Ok(mut pipe) = std::fs::OpenOptions::new().write(true).security_qos_flags(SECURITY_IDENTIFICATION).open(pipe_name)
        else {
            return 3;
        };
        let session = match start() {
            Ok(s) => s,
            Err(reason) => {
                // 이유를 알리는 것이 마지막 일이다 — 이 쓰기마저 실패하면 앱은 "도우미가 끝났다"로 본다.
                let _ = write_line(&mut pipe, &TrafficWire { error: Some(reason), rows: Vec::new() });
                return 4;
            }
        };
        loop {
            if write_line(&mut pipe, &snapshot()).is_err() {
                break; // 앱이 파이프를 닫았다(수집 끄기 · 앱 종료)
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        drop(session);
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn net_etw_payload_v4_v6_and_other_opcodes() {
        // v4 TCP 보냄: PID 1234, 1500 바이트, 원격 8.8.8.8:443, 로컬 192.168.0.70:50000
        let mut p = Vec::new();
        p.extend(1234u32.to_le_bytes());
        p.extend(1500u32.to_le_bytes());
        p.extend([8, 8, 8, 8]);
        p.extend([192, 168, 0, 70]);
        p.extend(443u16.to_be_bytes());
        p.extend(50000u16.to_be_bytes());
        p.extend([0u8; 8]); // connid · seqnum — 읽지 않는다
        let (k, size, sent) = parse_etw_net_event(true, 10, &p).unwrap();
        assert_eq!((size, sent), (1500, true));
        assert_eq!(k, TrafficKey::Tcp { local: ip("192.168.0.70"), lport: 50000, remote: ip("8.8.8.8"), rport: 443 });
        // 같은 페이로드를 UDP 받음으로 — (버전, 로컬 포트, PID)
        let (k, _, sent) = parse_etw_net_event(false, 11, &p).unwrap();
        assert_eq!((k, sent), (TrafficKey::Udp { v6: false, lport: 50000, pid: 1234 }, false));
        assert!(parse_etw_net_event(true, 12, &p).is_none(), "연결 · 끊김 이벤트는 바이트가 아니다");
        assert!(parse_etw_net_event(true, 10, &p[..19]).is_none(), "잘린 페이로드");

        let mut v6 = Vec::new();
        v6.extend(7u32.to_le_bytes());
        v6.extend(64u32.to_le_bytes());
        v6.extend(ip("2606:4700::1111").to_string().parse::<std::net::Ipv6Addr>().unwrap().octets());
        v6.extend(std::net::Ipv6Addr::LOCALHOST.octets());
        v6.extend(853u16.to_be_bytes());
        v6.extend(61000u16.to_be_bytes());
        let (k, size, sent) = parse_etw_net_event(true, 27, &v6).unwrap();
        assert_eq!((size, sent), (64, false));
        assert_eq!(k, TrafficKey::Tcp { local: ip("::1"), lport: 61000, remote: ip("2606:4700::1111"), rport: 853 });
        assert!(parse_etw_net_event(true, 26, &v6[..43]).is_none());
    }

    #[test]
    fn net_traffic_wire_roundtrips_enum_keys() {
        let w = TrafficWire {
            error: None,
            rows: vec![
                (TrafficKey::Tcp { local: ip("10.0.0.1"), lport: 1, remote: ip("::1"), rport: 2 }, TrafficBytes { sent: 5, recv: 6 }),
                (TrafficKey::Udp { v6: true, lport: 5353, pid: 9 }, TrafficBytes { sent: 0, recv: 1 }),
            ],
        };
        let back: TrafficWire = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back.rows, w.rows);
    }

    #[test]
    fn net_traffic_attaches_by_quad_and_udp_port_pid() {
        let mk = |protocol, local: &str, lport, remote: Option<(&str, u16)>, pid| NetConnection {
            protocol,
            ip_version: if local.contains(':') { 6 } else { 4 },
            local_addr: local.into(),
            local_port: lport,
            remote_addr: remote.map(|r| r.0.into()),
            remote_port: remote.map(|r| r.1),
            state: None,
            pid,
            process_name: None,
            module: None,
            created_ms: None,
            bytes_sent: None,
            bytes_recv: None,
        };
        let mut conns = vec![
            mk(NetProtocol::Tcp, "192.168.0.70", 50000, Some(("8.8.8.8", 443)), Some(1)),
            mk(NetProtocol::Udp, "0.0.0.0", 5353, None, Some(9)),
            mk(NetProtocol::Udp, "0.0.0.0", 5353, None, Some(10)),
            mk(NetProtocol::Tcp, "192.168.0.70", 50001, Some(("8.8.8.8", 443)), Some(1)),
        ];
        let mut t = TrafficTable::new();
        t.insert(TrafficKey::Tcp { local: ip("192.168.0.70"), lport: 50000, remote: ip("8.8.8.8"), rport: 443 }, TrafficBytes { sent: 10, recv: 20 });
        t.insert(TrafficKey::Udp { v6: false, lport: 5353, pid: 9 }, TrafficBytes { sent: 1, recv: 2 });
        attach_traffic(&mut conns, &t);
        assert_eq!((conns[0].bytes_sent, conns[0].bytes_recv), (Some(10), Some(20)));
        assert_eq!((conns[1].bytes_sent, conns[1].bytes_recv), (Some(1), Some(2)));
        assert_eq!(conns[2].bytes_sent, None, "같은 포트의 다른 PID 는 남의 바이트를 받지 않는다");
        assert_eq!(conns[3].bytes_sent, None, "표에 없는 연결은 0 이 아니라 모름");
    }

    #[test]
    fn net_ss_tcp_info_parses_two_line_records() {
        let out = "ESTAB 0      0      192.168.1.5:22   192.168.1.9:51234\n\
                   \t cubic wscale:7,7 rto:204 rtt:0.5/0.25 bytes_sent:4321 bytes_retrans:0 bytes_acked:4322 bytes_received:1234 segs_out:10\n\
                   ESTAB 0 0 [::ffff:10.0.0.2]:8080 [::ffff:10.0.0.3]:40000\n\
                   \t cubic bytes_acked:99 bytes_received:7\n\
                   TIME-WAIT 0 0 [fe80::1%eth0]:443 [fe80::2%eth0]:5000\n\
                   \t cubic\n";
        let t = parse_ss_tcp_info(out);
        let k1 = TrafficKey::Tcp { local: ip("192.168.1.5"), lport: 22, remote: ip("192.168.1.9"), rport: 51234 };
        assert_eq!(t.get(&k1), Some(&TrafficBytes { sent: 4321, recv: 1234 }));
        let k2 = TrafficKey::Tcp { local: ip("::ffff:10.0.0.2"), lport: 8080, remote: ip("::ffff:10.0.0.3"), rport: 40000 };
        assert_eq!(t.get(&k2), Some(&TrafficBytes { sent: 99, recv: 7 }), "옛 커널은 bytes_acked 로 대신한다");
        assert_eq!(t.len(), 2, "바이트 정보가 없는 소켓은 넣지 않는다");
        assert_eq!(parse_ss_endpoint("[fe80::1%eth0]:443"), Some((ip("fe80::1"), 443)));
    }

    /// Ubuntu 24.04 · 커널 7.0 의 실제 `ss -tinH` 원문(루프백 64KB 한 번) — 받기만 한 끝에는 bytes_sent · bytes_acked 칸이 없다.
    #[test]
    fn net_ss_tcp_info_real_ubuntu_output_keeps_receive_only_end() {
        let out = "ESTAB 0      0           127.0.0.1:47544     127.0.0.1:54017\n\
\t cubic wscale:10,10 rto:201 rtt:0.058/0.035 mss:47616 pmtu:65535 rcvmss:536 advmss:65483 cwnd:10 bytes_sent:65536 bytes_acked:65537 segs_out:5 segs_in:3 data_segs_out:3 send 65677241379bps lastsnd:599 lastrcv:600 lastack:599 pacing_rate 129954115136bps delivery_rate 7854185560bps delivered:4 rcv_space:65495 rcv_ssthresh:65495 minrtt:0.046 snd_wnd:95232   \n\
ESTAB 0      0           127.0.0.1:54017     127.0.0.1:47544\n\
\t cubic wscale:10,10 rto:201 rtt:0.036/0.018 ato:40 mss:32768 pmtu:65535 rcvmss:32741 advmss:65483 cwnd:10 bytes_received:65536 segs_out:2 segs_in:5 data_segs_in:3 send 72817777778bps lastsnd:602 lastrcv:601 lastack:601 pacing_rate 145635555552bps delivered:1 app_limited rcv_rtt:1 rcv_space:65483 rcv_ssthresh:94328 minrtt:0.036 snd_wnd:65536   \n";
        let t = parse_ss_tcp_info(out);
        let lo = ip("127.0.0.1");
        let sender = TrafficKey::Tcp { local: lo, lport: 47544, remote: lo, rport: 54017 };
        let receiver = TrafficKey::Tcp { local: lo, lport: 54017, remote: lo, rport: 47544 };
        assert_eq!(t.get(&sender), Some(&TrafficBytes { sent: 65536, recv: 0 }));
        assert_eq!(t.get(&receiver), Some(&TrafficBytes { sent: 0, recv: 65536 }), "받기만 한 끝도 받은 바이트가 보여야 한다");
    }

    #[test]
    fn net_nettop_csv_finds_columns_and_connection_rows() {
        // GitHub macos-latest 의 실제 출력(2026-12-09) 일부 + 그 회차에서 테스트가 연 루프백 두 끝
        let out = ",bytes_in,bytes_out,\n\
launchd.1,0,0,\n\
tcp6 *.22<->*.*,,,\n\
tcp4 *:22<->*:*,,,\n\
rtcreportingd.303,58979,3535,\n\
tcp4 192.168.64.3:60878<->17.253.17.209:443,58979,3535,\n\
Runner.Worker.1037,10946,195397,\n\
\n\
tcp4 127.0.0.1:49183<->127.0.0.1:49182,0,65536,\n\
tcp4 127.0.0.1:49182<->127.0.0.1:49183,65536,0,\n";
        let t = parse_nettop_csv(out);
        assert_eq!(t.len(), 3, "프로세스 요약 줄 · * 대기 소켓 · 빈 줄은 건너뛴다: {t:?}");
        let lo = ip("127.0.0.1");
        assert_eq!(t.get(&TrafficKey::Tcp { local: lo, lport: 49183, remote: lo, rport: 49182 }), Some(&TrafficBytes { sent: 65536, recv: 0 }));
        assert_eq!(t.get(&TrafficKey::Tcp { local: lo, lport: 49182, remote: lo, rport: 49183 }), Some(&TrafficBytes { sent: 0, recv: 65536 }));
        let remote = TrafficKey::Tcp { local: ip("192.168.64.3"), lport: 60878, remote: ip("17.253.17.209"), rport: 443 };
        assert_eq!(t.get(&remote), Some(&TrafficBytes { sent: 3535, recv: 58979 }));
        assert_eq!(parse_nettop_endpoint("fe80::1%en0.443"), Some((ip("fe80::1"), 443)), "IPv6 는 마지막 . 뒤가 포트");
    }

    /// Windows 실기(관리자 전용) — 승격 도우미의 전 경로: 앱 쪽처럼 파이프를 만들고 도우미 본체(`etw::serve`)를 붙여,
    /// 커널 ETW 세션이 이 테스트가 연 루프백 연결의 바이트를 세어 파이프로 보내는지, 파이프를 닫으면 도우미가 0 으로 끝나는지 본다.
    /// 관리자 셸에서 `cargo test --lib net_etw_live -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore = "관리자 전용 — 관리자 셸에서 --ignored 로 돌린다"]
    fn net_etw_live_helper_counts_own_loopback_over_pipe() {
        use tokio::io::AsyncBufReadExt;
        use tokio::net::windows::named_pipe::ServerOptions;
        const SENT: usize = 256 * 1024;
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("런타임");
        rt.block_on(async {
            let name = format!("{PIPE_PREFIX}{}-00000000000e7111", std::process::id());
            let server = ServerOptions::new().first_pipe_instance(true).access_outbound(false).create(&name).expect("파이프");
            let helper_name = name.clone();
            let helper = std::thread::spawn(move || etw::serve(&helper_name));
            server.connect().await.expect("도우미가 파이프에 붙기");
            let mut lines = tokio::io::BufReader::new(server).lines();
            let first: TrafficWire = serde_json::from_str(&lines.next_line().await.expect("첫 줄").expect("첫 줄 있음")).expect("JSON");
            assert!(first.error.is_none(), "세션을 못 열었다: {:?}", first.error);

            let (cport, sport, _c, _s) = crate::pc_care::net_connections::own_loopback_traffic(SENT);
            let lo = ip("127.0.0.1");
            // 보낸 쪽(클라이언트 끝)은 보냄으로, 받은 쪽(서버 끝)은 받음으로 잡혀야 한다.
            let client = TrafficKey::Tcp { local: lo, lport: cport, remote: lo, rport: sport };
            let server_end = TrafficKey::Tcp { local: lo, lport: sport, remote: lo, rport: cport };
            let (mut sent, mut recv) = (None, None);
            for _ in 0..15 {
                let w: TrafficWire = serde_json::from_str(&lines.next_line().await.expect("줄").expect("줄 있음")).expect("JSON");
                let find = |k: TrafficKey| w.rows.iter().find(|(r, _)| *r == k).map(|(_, b)| *b);
                sent = find(client).or(sent);
                recv = find(server_end).or(recv);
                if sent.is_some_and(|b| b.sent >= SENT as u64) && recv.is_some_and(|b| b.recv >= SENT as u64) {
                    break;
                }
            }
            println!("클라이언트 끝 :{cport} {sent:?} · 서버 끝 :{sport} {recv:?}");
            drop(lines); // 파이프를 닫는다 — 도우미의 다음 쓰기가 실패해 세션을 닫고 끝나야 한다
            let code = tokio::task::spawn_blocking(move || helper.join().expect("도우미 스레드")).await.expect("join");
            assert!(sent.is_some_and(|b| b.sent >= SENT as u64), "보냄이 덜 잡혔다: {sent:?}");
            assert!(recv.is_some_and(|b| b.recv >= SENT as u64), "받음이 덜 잡혔다: {recv:?}");
            assert_eq!(code, 0, "파이프를 닫으면 도우미는 0 으로 끝난다");
        });
    }

    #[test]
    fn net_traffic_helper_pipe_name_is_strict() {
        assert!(valid_helper_pipe(r"\\.\pipe\gpv-net-traffic-1234-00ff00ff00ff00ff"));
        assert!(!valid_helper_pipe(r"\\.\pipe\gpv-net-traffic-"));
        assert!(!valid_helper_pipe(r"\\.\pipe\other"));
        assert!(!valid_helper_pipe(r"\\.\pipe\gpv-net-traffic-1\..\x"));
        assert!(!valid_helper_pipe(r"C:\Windows\System32\x"));
    }
}
