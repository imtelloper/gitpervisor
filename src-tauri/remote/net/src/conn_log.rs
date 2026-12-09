//! 접속 단계 로그(DOCS/remote-rustdesk-adoption-design.md §2 B-2 · conn-2) — "느리다 · 직결이 안 된다"를 로그 한 묶음으로 가른다.
//!
//! 한 줄 = `[remote-conn] stage=<이름> ms=<이 접속의 시작부터> sid=<v뷰어 net pid | h호스트 연결 번호> <값들>`. stderr 로 내면 GUI 가
//! 앱 로그로 옮긴다(`[remote-viewer-net]` · `[remote-host-net]` 머리가 붙는다). 뷰어의 pid 는 GUI 의 "viewer net started (pid N, … session #S)"
//! 줄이 세션 번호와 잇는다. 주소 · 키 · EndpointId 는 싣지 않는다 — 경로는 종류(direct/relayed)만 적는다.

use std::time::Instant;

use gpv_remote_core::wire::RemoteConnectionPath;
use iroh::endpoint::Connection;

use crate::net_endpoint::selected_connection_path;

/// 세션 중 경로 통계를 남기는 주기 — `conn.stats()` 는 연결 뮤텍스를 잡으므로 촘촘하게 부르지 않는다.
pub(crate) const CONN_STATS_LOG_INTERVAL_MS: u64 = 30_000;

#[derive(Debug, Clone, Copy)]
pub(crate) struct RemoteConnLog {
    started: Instant,
    side: char,
    id: u64,
}

impl RemoteConnLog {
    /// 뷰어 net — 프로세스 하나가 접속 하나다.
    pub(crate) fn viewer() -> Self {
        Self { started: Instant::now(), side: 'v', id: u64::from(std::process::id()) }
    }

    /// 호스트 net — 받아들인 연결 하나(`conn_serial`).
    pub(crate) fn host(conn_serial: u64) -> Self {
        Self { started: Instant::now(), side: 'h', id: conn_serial }
    }

    pub(crate) fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// `detail` 은 `key=value` 를 공백으로 이은 것(없으면 빈 문자열).
    pub(crate) fn stage(&self, stage: &str, detail: &str) {
        eprintln!("{}", conn_log_line(stage, self.elapsed_ms(), self.side, self.id, detail));
    }
}

fn conn_log_line(stage: &str, ms: u64, side: char, id: u64, detail: &str) -> String {
    if detail.is_empty() {
        format!("[remote-conn] stage={stage} ms={ms} sid={side}{id}")
    } else {
        format!("[remote-conn] stage={stage} ms={ms} sid={side}{id} {detail}")
    }
}

/// 사유 같은 enum 을 공백 없는 한 낱말로(serde 모양 그대로 — `{"kind":"bye","reason":"hostStopped"}`).
pub(crate) fn conn_log_value(value: &impl serde::Serialize) -> String {
    // 이 빌드의 타입이라 실패하지 않는다 — 실패해도 로그 한 칸일 뿐이라 자리만 남긴다
    serde_json::to_string(value).unwrap_or_else(|_| "?".to_string())
}

pub(crate) fn conn_path_name(path: RemoteConnectionPath) -> &'static str {
    match path {
        RemoteConnectionPath::Direct => "direct",
        RemoteConnectionPath::Relayed => "relayed",
    }
}

/// 선택된 경로의 종류 · RTT — 아직 경로가 없으면 `path=none`.
pub(crate) fn conn_path_detail(conn: &Connection) -> String {
    match selected_connection_path(conn) {
        Some((path, rtt_ms)) => format!("path={} rtt={rtt_ms}", conn_path_name(path)),
        None => "path=none".to_string(),
    }
}

/// 30초 주기 통계: 선택 경로의 종류 · RTT · 혼잡 창, 연결 전체의 잃은/보낸 패킷과 UDP 로 보낸/받은 바이트(iroh 가 주는 것만).
pub(crate) fn conn_stats_detail(conn: &Connection) -> String {
    let paths = conn.paths();
    let cwnd = paths.iter().find(|path| path.is_selected()).map(|path| path.stats().cwnd);
    let stats = conn.stats();
    format!(
        "{} cwnd={} lost={}/{} tx={} rx={}",
        conn_path_detail(conn),
        cwnd.map_or_else(|| "none".to_string(), |cwnd| cwnd.to_string()),
        stats.lost_packets,
        stats.sent_packets,
        stats.udp_tx.bytes,
        stats.udp_rx.bytes
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_line_carries_the_stage_time_and_session_for_one_grep() {
        assert_eq!(conn_log_line("quic", 812, 'v', 4321, "path=relayed rtt=48"), "[remote-conn] stage=quic ms=812 sid=v4321 path=relayed rtt=48");
        assert_eq!(conn_log_line("hello", 3, 'h', 7, ""), "[remote-conn] stage=hello ms=3 sid=h7");
    }
}
