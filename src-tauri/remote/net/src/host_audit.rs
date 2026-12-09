//! 접속 기록 `audit.log`(설계서 §5.7) — JSON Lines, 추가만, 1MiB 에서 한 세대 회전.
//!
//! 시각은 UTC epoch ms 이고 필드 이름에 `Utc` 를 넣었다: `session.json` 은 로컬 시각이라 섞어 읽으면 9시간 어긋난다.
//! 미등록 키의 접속은 한 줄씩 적지 않는다 — 잡음으로 증거(기기 추가·세션 기록)를 밀어낼 수 있으면 로그가 무의미하다.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use gpv_remote_core::host_control_messages::{RemoteAuditEntry, RemoteAuditEvent};
use gpv_remote_core::local_frame::LogonNetToServiceMessage;
use serde::{Deserialize, Serialize};

use crate::host_control::HostGuiSender;

pub const AUDIT_LOG_MAX_BYTES: u64 = 1024 * 1024;
pub const AUDIT_TAIL_LIMIT_MAX: usize = 500;
/// 거절 건수(미등록 키 · 연결 한도)는 다음 기록·조회·종료 때 줄로 내려간다. 그런 계기가 없어도 이 주기로는 내린다
/// — 폭주가 이어져도 미등록 키는 하루 24줄, 연결 한도는 기기마다 하루 24줄이다.
pub const REFUSAL_COUNTS_FLUSH_INTERVAL_MS: u64 = 60 * 60 * 1000;

/// 디스크의 한 줄. GUI 로 올리는 `RemoteAuditEntry` 와는 시각 필드 이름만 다르다.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostAuditLine {
    at_utc_ms: u64,
    #[serde(flatten)]
    event: RemoteAuditEvent,
}

/// 등록된 기기의 접속을 연결 한도 때문에 거절한 건수. GUI 타입(`RemoteAuditEvent`)에 아직 없는 kind 라 디스크에만 남는다 —
/// `tail` 은 모르는 줄로 건너뛴다. core 의 enum 과 프런트 타입에 같은 kind 를 더하면 이미 적힌 줄까지 그대로 화면에 오른다.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostAuditConnectionLimitLine<'a> {
    at_utc_ms: u64,
    kind: &'static str,
    name: &'a str,
    viewer_id: &'a str,
    count: u32,
}

pub const AUDIT_KIND_CONNECTION_LIMIT_REFUSED: &str = "connectionLimitRefused";

struct ConnectionLimitRefusals {
    name: String,
    viewer_id: String,
    count: u32,
}

enum HostAuditDestination {
    File(PathBuf),
    /// 로그온 모드 — 디스크에 쓰지 않고 줄마다 서비스에 넘긴다(remote-logon-screen §3.4). 조회(`tail`)할 것이 없다.
    LogonService(HostGuiSender),
}

pub struct HostAuditLog {
    destination: HostAuditDestination,
    unknown_key_refusals: u32,
    /// 기기마다 한 칸 — 한도에 걸리는 것은 등록된 키뿐이라 칸 수가 페어 목록을 넘지 않는다.
    connection_limit_refusals: Vec<ConnectionLimitRefusals>,
    /// 아직 내리지 않은 건수 중 가장 오래된 것의 시각.
    refusal_counts_since_ms: u64,
}

impl HostAuditLog {
    pub fn new(path: PathBuf) -> Self {
        Self::with_destination(HostAuditDestination::File(path))
    }

    pub fn to_logon_service(service: HostGuiSender) -> Self {
        Self::with_destination(HostAuditDestination::LogonService(service))
    }

    fn with_destination(destination: HostAuditDestination) -> Self {
        Self { destination, unknown_key_refusals: 0, connection_limit_refusals: Vec::new(), refusal_counts_since_ms: 0 }
    }

    pub fn record(&mut self, at_ms: u64, event: RemoteAuditEvent) -> io::Result<()> {
        // 순서를 지킨다: 쌓인 거절 건수는 이 기록보다 앞선 일이다
        self.flush_refusal_counts(at_ms)?;
        self.append_event(at_ms, event)
    }

    fn append_event(&self, at_ms: u64, event: RemoteAuditEvent) -> io::Result<()> {
        match &self.destination {
            HostAuditDestination::File(path) => append_audit_json_line(path, &HostAuditLine { at_utc_ms: at_ms, event }, AUDIT_LOG_MAX_BYTES),
            HostAuditDestination::LogonService(service) => {
                service.send_to_logon_service(LogonNetToServiceMessage::LogonAuditLine { entry: RemoteAuditEntry { at_ms, event } });
                Ok(())
            }
        }
    }

    fn has_refusal_counts(&self) -> bool {
        self.unknown_key_refusals > 0 || !self.connection_limit_refusals.is_empty()
    }

    pub fn count_unknown_key_refusal(&mut self, now_ms: u64) {
        if !self.has_refusal_counts() {
            self.refusal_counts_since_ms = now_ms;
        }
        self.unknown_key_refusals = self.unknown_key_refusals.saturating_add(1);
    }

    /// 등록된 기기가 연결 한도에 걸렸다. 한 줄씩 적지 않는 이유는 미등록 키와 같다 — 그 기기가 기록을 밀어내지 못하게.
    pub fn count_connection_limit_refusal(&mut self, name: &str, viewer_id: &str, now_ms: u64) {
        if !self.has_refusal_counts() {
            self.refusal_counts_since_ms = now_ms;
        }
        match self.connection_limit_refusals.iter_mut().find(|refusals| refusals.viewer_id == viewer_id) {
            Some(refusals) => refusals.count = refusals.count.saturating_add(1),
            None => self.connection_limit_refusals.push(ConnectionLimitRefusals { name: name.to_string(), viewer_id: viewer_id.to_string(), count: 1 }),
        }
    }

    pub fn refusal_counts_are_due(&self, now_ms: u64) -> bool {
        self.has_refusal_counts() && now_ms.saturating_sub(self.refusal_counts_since_ms) >= REFUSAL_COUNTS_FLUSH_INTERVAL_MS
    }

    /// 쓰지 못한 건수는 남겨 두고 오류를 돌려준다 — 다음 계기에 다시 내린다.
    pub fn flush_refusal_counts(&mut self, now_ms: u64) -> io::Result<()> {
        if self.unknown_key_refusals > 0 {
            self.append_event(now_ms, RemoteAuditEvent::UnknownKeyRefused { count: self.unknown_key_refusals })?;
            self.unknown_key_refusals = 0;
        }
        while let Some(refusals) = self.connection_limit_refusals.first() {
            match &self.destination {
                HostAuditDestination::File(path) => {
                    let line = HostAuditConnectionLimitLine { at_utc_ms: now_ms, kind: AUDIT_KIND_CONNECTION_LIMIT_REFUSED, name: &refusals.name, viewer_id: &refusals.viewer_id, count: refusals.count };
                    append_audit_json_line(path, &line, AUDIT_LOG_MAX_BYTES)?;
                }
                // 서비스에 넘기는 줄(`RemoteAuditEntry`)에 이 kind 가 없다 — 남길 곳은 stderr 뿐이다
                HostAuditDestination::LogonService(_) => eprintln!("remote-net: device {} ({}) was refused {} time(s) over the connection limit", refusals.name, refusals.viewer_id, refusals.count),
            }
            self.connection_limit_refusals.remove(0);
        }
        Ok(())
    }

    /// 최신이 먼저. 지금 파일로 모자라면 회전된 한 세대까지 읽는다.
    pub fn tail(&mut self, limit: usize, now_ms: u64) -> io::Result<Vec<RemoteAuditEntry>> {
        self.flush_refusal_counts(now_ms)?;
        let HostAuditDestination::File(audit_path) = &self.destination else { return Ok(Vec::new()) };
        let limit = limit.min(AUDIT_TAIL_LIMIT_MAX);
        let mut entries = Vec::new();
        for path in [audit_path.clone(), rotated_audit_path(audit_path)] {
            if entries.len() >= limit {
                break;
            }
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            // 읽히지 않는 줄(쓰는 도중 죽어 잘린 마지막 줄 · GUI 타입에 없는 kind)은 건너뛴다 — 그 한 줄 때문에 기록 전체를 못 보게 하지 않는다
            entries.extend(
                text.lines()
                    .rev()
                    .filter_map(|line| serde_json::from_str::<HostAuditLine>(line).ok())
                    .map(|line| RemoteAuditEntry { at_ms: line.at_utc_ms, event: line.event })
                    .take(limit - entries.len()),
            );
        }
        Ok(entries)
    }
}

/// JSON 한 줄을 붙인다. 붙이면 `max_bytes` 를 넘는 파일은 먼저 `.1` 로 돌린다(한 세대 — 앞 세대는 덮인다).
/// 접속 기록과 파일 감사(`host_file_audit`)가 같이 쓴다.
pub(crate) fn append_audit_json_line(path: &Path, line: &impl Serialize, max_bytes: u64) -> io::Result<()> {
    let mut line = serde_json::to_vec(line).map_err(io::Error::other)?;
    line.push(b'\n');
    let current_len = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e),
    };
    if current_len > 0 && current_len + line.len() as u64 > max_bytes {
        std::fs::rename(path, rotated_audit_path(path))?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(&line)
}

pub(crate) fn rotated_audit_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".1");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_peers::{scratch_state_dir, HOST_AUDIT_FILE_NAME};

    fn peer_added(name: &str) -> RemoteAuditEvent {
        RemoteAuditEvent::PeerAdded { name: name.into(), viewer_id: "gpv-rv1:AA".into(), allow_control: true }
    }

    #[test]
    fn lines_carry_utc_ms_and_tail_returns_newest_first() {
        let dir = scratch_state_dir("audit");
        let mut log = HostAuditLog::new(dir.join(HOST_AUDIT_FILE_NAME));
        assert_eq!(log.tail(10, 0).unwrap(), vec![]);
        log.record(1_000, peer_added("first")).unwrap();
        log.record(2_000, RemoteAuditEvent::HostEnabled).unwrap();
        log.record(3_000, peer_added("third")).unwrap();

        let text = std::fs::read_to_string(dir.join(HOST_AUDIT_FILE_NAME)).unwrap();
        assert_eq!(text.lines().next().unwrap(), r#"{"atUtcMs":1000,"kind":"peerAdded","name":"first","viewerId":"gpv-rv1:AA","allowControl":true}"#);
        assert_eq!(
            log.tail(2, 3_000).unwrap(),
            vec![RemoteAuditEntry { at_ms: 3_000, event: peer_added("third") }, RemoteAuditEntry { at_ms: 2_000, event: RemoteAuditEvent::HostEnabled }]
        );
        assert_eq!(log.tail(0, 3_000).unwrap(), vec![]);

        // 잘린 마지막 줄이 있어도 나머지는 읽힌다
        std::fs::OpenOptions::new().append(true).open(dir.join(HOST_AUDIT_FILE_NAME)).unwrap().write_all(br#"{"atUtcMs":4000,"kind":"peerAd"#).unwrap();
        assert_eq!(log.tail(10, 4_000).unwrap().len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_key_floods_collapse_into_one_counted_line() {
        let dir = scratch_state_dir("audit-flood");
        let mut log = HostAuditLog::new(dir.join(HOST_AUDIT_FILE_NAME));
        for attempt in 0..10_000u64 {
            log.count_unknown_key_refusal(5_000 + attempt);
        }
        // 세는 것만으로는 파일이 생기지도 자라지도 않는다
        assert!(!dir.join(HOST_AUDIT_FILE_NAME).exists());
        assert!(!log.refusal_counts_are_due(5_000 + REFUSAL_COUNTS_FLUSH_INTERVAL_MS - 1));
        assert!(log.refusal_counts_are_due(5_000 + REFUSAL_COUNTS_FLUSH_INTERVAL_MS));

        // 다음 기록 앞에 건수 한 줄로 내려간다
        log.record(20_000, RemoteAuditEvent::HostDisabled).unwrap();
        assert_eq!(
            log.tail(10, 20_000).unwrap(),
            vec![
                RemoteAuditEntry { at_ms: 20_000, event: RemoteAuditEvent::HostDisabled },
                RemoteAuditEntry { at_ms: 20_000, event: RemoteAuditEvent::UnknownKeyRefused { count: 10_000 } },
            ]
        );
        assert!(!log.refusal_counts_are_due(u64::MAX));
        // 조회도 쌓인 건수를 내린다 — 방금 일어난 시도가 기록 화면에 보여야 한다
        log.count_unknown_key_refusal(30_000);
        assert_eq!(log.tail(1, 31_000).unwrap(), vec![RemoteAuditEntry { at_ms: 31_000, event: RemoteAuditEvent::UnknownKeyRefused { count: 1 } }]);
        assert_eq!(std::fs::read_to_string(dir.join(HOST_AUDIT_FILE_NAME)).unwrap().lines().count(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn connection_limit_refusals_collapse_into_one_counted_line_per_device() {
        let dir = scratch_state_dir("audit-limit");
        let mut log = HostAuditLog::new(dir.join(HOST_AUDIT_FILE_NAME));
        for attempt in 0..300u64 {
            log.count_connection_limit_refusal("desk", "gpv-rv1:AA", 5_000 + attempt);
        }
        log.count_connection_limit_refusal("laptop", "gpv-rv1:BB", 6_000);
        assert!(!dir.join(HOST_AUDIT_FILE_NAME).exists());
        assert!(!log.refusal_counts_are_due(5_000 + REFUSAL_COUNTS_FLUSH_INTERVAL_MS - 1));
        assert!(log.refusal_counts_are_due(5_000 + REFUSAL_COUNTS_FLUSH_INTERVAL_MS));

        log.record(20_000, RemoteAuditEvent::HostDisabled).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(HOST_AUDIT_FILE_NAME)).unwrap().lines().collect::<Vec<_>>(),
            [
                r#"{"atUtcMs":20000,"kind":"connectionLimitRefused","name":"desk","viewerId":"gpv-rv1:AA","count":300}"#,
                r#"{"atUtcMs":20000,"kind":"connectionLimitRefused","name":"laptop","viewerId":"gpv-rv1:BB","count":1}"#,
                r#"{"atUtcMs":20000,"kind":"hostDisabled"}"#,
            ]
        );
        assert!(!log.refusal_counts_are_due(u64::MAX));
        // GUI 타입에 없는 kind 라 조회에는 아직 오르지 않는다. 다른 기록을 가리지도 않는다
        assert_eq!(log.tail(10, 20_000).unwrap(), vec![RemoteAuditEntry { at_ms: 20_000, event: RemoteAuditEvent::HostDisabled }]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn log_rotates_one_generation_at_the_size_limit() {
        let dir = scratch_state_dir("audit-rotate");
        let path = dir.join(HOST_AUDIT_FILE_NAME);
        let mut log = HostAuditLog::new(path.clone());
        let long_name = "n".repeat(4_000);
        let mut written = 0u64;
        while !rotated_audit_path(&path).exists() {
            log.record(written, peer_added(&long_name)).unwrap();
            written += 1;
            assert!(written < 1_000, "회전이 일어나지 않는다");
        }
        // 회전 직전 파일은 상한 안이었고, 새 파일에는 방금 쓴 한 줄만 있다
        assert!(std::fs::metadata(rotated_audit_path(&path)).unwrap().len() <= AUDIT_LOG_MAX_BYTES);
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        // 조회는 회전된 세대까지 이어서 읽는다
        let tail = log.tail(5, written).unwrap();
        assert_eq!(tail.iter().map(|entry| entry.at_ms).collect::<Vec<_>>(), (written - 5..written).rev().collect::<Vec<_>>());
        // 한 세대만 남는다: 두 번째 회전이 첫 세대를 덮는다
        let first_generation_len = std::fs::metadata(rotated_audit_path(&path)).unwrap().len();
        for _ in 0..written + 5 {
            log.record(written, peer_added(&long_name)).unwrap();
        }
        assert!(std::fs::metadata(rotated_audit_path(&path)).unwrap().len() <= first_generation_len + 5_000);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
