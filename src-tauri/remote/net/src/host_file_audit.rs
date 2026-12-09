//! 파일 감사 기록 `file-audit.log`(DOCS/remote-file-transfer-design.md §6 · FT8) — JSON Lines, 4MiB 에서 한 세대 회전.
//!
//! 접속 기록(`audit.log`)과 가른 이유: 폴더 하나를 보내면 수천 줄이라 접속 기록을 밀어낸다. 경로를 통째로 남기는 곳은 이 파일뿐이다 —
//! 일반 로그(stderr → GUI 로그)에는 건수 · 바이트만 적는다. 조회만 하는 `list` · `stat` · `info` · `roots` 는 적지 않는다.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;

use crate::host_audit::append_audit_json_line;

/// 호스트 GUI 의 "파일 기록"이 같은 이름을 읽는다(core `file_audit_lines`).
pub const HOST_FILE_AUDIT_FILE_NAME: &str = gpv_remote_core::file_audit_lines::FILE_AUDIT_FILE_NAME;
pub const HOST_FILE_AUDIT_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HostFileAuditOp {
    Download,
    Upload,
    Mkdir,
    Rename,
    Trash,
    /// 경로 = 만든 zip(완성본 이름), 바이트 = 그 zip 의 크기.
    Zip,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostFileAuditLine<'a> {
    at_utc_ms: u64,
    viewer_id: &'a str,
    op: HostFileAuditOp,
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    ok: bool,
}

/// 세션 하나의 기록기. RPC 와 전송이 다른 태스크에서 같이 적어 락으로 줄을 세운다(회전과 붙이기가 섞이지 않게).
pub struct HostFileAuditLog {
    path: PathBuf,
    viewer_id: String,
    writing: Mutex<()>,
}

impl HostFileAuditLog {
    pub fn new(path: PathBuf, viewer_id: String) -> Self {
        Self { path, viewer_id, writing: Mutex::new(()) }
    }

    /// 쓰지 못해도 파일 작업은 이미 일어났다 — 되돌릴 수 없으니 실패만 남긴다(경로는 적지 않는다).
    pub fn record(&self, op: HostFileAuditOp, path: &str, bytes: Option<u64>, ok: bool) {
        let at_utc_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
        let line = HostFileAuditLine { at_utc_ms, viewer_id: &self.viewer_id, op, path, bytes, ok };
        let _writing = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = append_audit_json_line(&self.path, &line, HOST_FILE_AUDIT_LOG_MAX_BYTES) {
            eprintln!("remote-net: a {op:?} line could not be written to {HOST_FILE_AUDIT_FILE_NAME}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_audit::rotated_audit_path;
    use crate::host_peers::scratch_state_dir;

    #[test]
    fn file_audit_lines_carry_the_path_and_rotate_one_generation_at_four_mib() {
        let dir = scratch_state_dir("file-audit");
        let path = dir.join(HOST_FILE_AUDIT_FILE_NAME);
        let log = HostFileAuditLog::new(path.clone(), "gpv-rv1:AA".into());
        log.record(HostFileAuditOp::Upload, r"C:\Users\me\a.txt", Some(12), true);
        log.record(HostFileAuditOp::Trash, "/home/me/b", None, false);
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0]["viewerId"].as_str(), lines[0]["op"].as_str(), lines[0]["path"].as_str(), lines[0]["bytes"].as_u64(), lines[0]["ok"].as_bool()), (Some("gpv-rv1:AA"), Some("upload"), Some(r"C:\Users\me\a.txt"), Some(12), Some(true)));
        assert!(lines[0]["atUtcMs"].as_u64().is_some_and(|at| at > 0));
        assert_eq!((lines[1]["op"].as_str(), lines[1].get("bytes"), lines[1]["ok"].as_bool()), (Some("trash"), None, Some(false)));

        let long_path = format!("/{}", "p".repeat(4000));
        while !rotated_audit_path(&path).exists() {
            log.record(HostFileAuditOp::Download, &long_path, Some(1), true);
        }
        let rotated_len = std::fs::metadata(rotated_audit_path(&path)).unwrap().len();
        assert!(rotated_len <= HOST_FILE_AUDIT_LOG_MAX_BYTES && rotated_len > HOST_FILE_AUDIT_LOG_MAX_BYTES - 8_000, "{rotated_len}");
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 쓰는 쪽(여기)과 호스트 GUI 가 읽는 쪽(core `file_audit_lines`)의 줄 모양이 맞는다 — 동작마다.
    #[test]
    fn file_audit_lines_read_back_through_the_gui_parser() {
        use gpv_remote_core::file_audit_lines::{file_audit_tail, FileAuditOp};
        // 동작을 더하면 여기서 컴파일이 멈춘다 — 읽는 쪽 enum 에도 더하라(안 더하면 GUI 에 "기타"로 보인다)
        let read_side = |op: HostFileAuditOp| match op {
            HostFileAuditOp::Download => FileAuditOp::Download,
            HostFileAuditOp::Upload => FileAuditOp::Upload,
            HostFileAuditOp::Mkdir => FileAuditOp::Mkdir,
            HostFileAuditOp::Rename => FileAuditOp::Rename,
            HostFileAuditOp::Trash => FileAuditOp::Trash,
            HostFileAuditOp::Zip => FileAuditOp::Zip,
        };
        let ops = [HostFileAuditOp::Download, HostFileAuditOp::Upload, HostFileAuditOp::Mkdir, HostFileAuditOp::Rename, HostFileAuditOp::Trash, HostFileAuditOp::Zip];
        let dir = scratch_state_dir("file-audit-read");
        let path = dir.join(HOST_FILE_AUDIT_FILE_NAME);
        let log = HostFileAuditLog::new(path.clone(), "gpv-rv1:AA".into());
        for (i, op) in ops.iter().enumerate() {
            log.record(*op, &format!("/p{i}"), (i % 2 == 0).then_some(i as u64), i != 3);
        }
        let tail = file_audit_tail(&std::fs::read_to_string(&path).unwrap(), "", 100);
        assert_eq!(tail.len(), ops.len());
        for (entry, (i, op)) in tail.iter().zip(ops.iter().enumerate().rev()) {
            assert_eq!(entry.op, read_side(*op));
            assert_eq!((entry.viewer_id.as_str(), entry.path.clone(), entry.bytes, entry.ok), ("gpv-rv1:AA", format!("/p{i}"), (i % 2 == 0).then_some(i as u64), i != 3));
            assert!(entry.at_utc_ms > 0);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
