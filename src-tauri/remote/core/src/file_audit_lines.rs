//! 파일 감사 기록 `file-audit.log`의 읽는 쪽(DOCS/remote-file-transfer-design.md §6 · FT8) — 호스트 GUI 의 "파일 기록"이 최근 줄을
//! 보인다. 쓰는 쪽은 net 의 `host_file_audit`(메인 exe 는 net 을 링크하지 않아 줄 모양을 여기서 다시 읽는다 — 두 쪽이 맞는지는 net 의
//! 왕복 테스트가 본다).

use serde::{Deserialize, Serialize};

pub const FILE_AUDIT_FILE_NAME: &str = "file-audit.log";
/// 한 번에 보이는 줄 상한 — 두 세대(4MiB × 2)를 다 읽어도 화면에는 이만큼만 간다.
pub const FILE_AUDIT_TAIL_LIMIT_MAX: usize = 500;

/// TS `RemoteFileAuditOp`(src/lib/ipc.ts). 모르는 동작(새 판의 net 이 적은 줄)은 `Unknown` 으로 보인다 — 줄 하나 때문에 기록 전체를
/// 버리지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileAuditOp {
    Download,
    Upload,
    Mkdir,
    Rename,
    Trash,
    Zip,
    #[serde(other)]
    Unknown,
}

/// TS `RemoteFileAuditEntry`. `path` 는 호스트 쪽 경로다(이 PC 의 경로 — 감사 파일과 같은 정보).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAuditEntry {
    pub at_utc_ms: u64,
    pub viewer_id: String,
    pub op: FileAuditOp,
    pub path: String,
    #[serde(default)]
    pub bytes: Option<u64>,
    pub ok: bool,
}

/// 최신이 먼저, 최대 `limit`(상한 `FILE_AUDIT_TAIL_LIMIT_MAX`)줄. `current` = 지금 파일, `rotated` = 한 세대 전(`.1`) — 지금 파일로
/// 모자랄 때만 이어 읽는다. 읽히지 않는 줄(쓰는 도중 죽어 잘린 마지막 줄)은 건너뛴다.
pub fn file_audit_tail(current: &str, rotated: &str, limit: usize) -> Vec<FileAuditEntry> {
    let limit = limit.min(FILE_AUDIT_TAIL_LIMIT_MAX);
    current
        .lines()
        .rev()
        .chain(rotated.lines().rev())
        .filter_map(|line| serde_json::from_str::<FileAuditEntry>(line).ok())
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(at: u64, op: &str, path: &str) -> String {
        format!(r#"{{"atUtcMs":{at},"viewerId":"gpv-rv1:AA","op":"{op}","path":"{path}","bytes":3,"ok":true}}"#)
    }

    #[test]
    fn tail_is_newest_first_across_the_rotated_generation_and_skips_broken_lines() {
        let current = [line(3, "upload", "/c"), line(4, "trash", "/d"), r#"{"atUtcMs":5,"vie"#.to_string()].join("\n");
        let rotated = [line(1, "download", "/a"), line(2, "mkdir", "/b")].join("\n");
        let ats: Vec<u64> = file_audit_tail(&current, &rotated, 10).iter().map(|e| e.at_utc_ms).collect();
        assert_eq!(ats, [4, 3, 2, 1], "잘린 마지막 줄은 건너뛴다");
        let ats: Vec<u64> = file_audit_tail(&current, &rotated, 3).iter().map(|e| e.at_utc_ms).collect();
        assert_eq!(ats, [4, 3, 2]);
        assert!(file_audit_tail(&current, &rotated, 0).is_empty());
        assert!(file_audit_tail("", "", 10).is_empty());
    }

    #[test]
    fn entries_keep_their_fields_and_unknown_ops_still_show() {
        let current = [
            r#"{"atUtcMs":7,"viewerId":"gpv-rv1:BB","op":"rename","path":"C:\\x\\y.txt","ok":false}"#.to_string(),
            line(8, "someFutureOp", "/z"),
        ]
        .join("\r\n");
        let tail = file_audit_tail(&current, "", 10);
        assert_eq!(tail[0], FileAuditEntry { at_utc_ms: 8, viewer_id: "gpv-rv1:AA".into(), op: FileAuditOp::Unknown, path: "/z".into(), bytes: Some(3), ok: true });
        assert_eq!(tail[1], FileAuditEntry { at_utc_ms: 7, viewer_id: "gpv-rv1:BB".into(), op: FileAuditOp::Rename, path: r"C:\x\y.txt".into(), bytes: None, ok: false });
        // GUI 로 가는 모양(TS 타입과 같다)
        assert_eq!(
            serde_json::to_string(&tail[1]).unwrap(),
            r#"{"atUtcMs":7,"viewerId":"gpv-rv1:BB","op":"rename","path":"C:\\x\\y.txt","bytes":null,"ok":false}"#
        );
    }

    #[test]
    fn tail_is_capped() {
        let current: Vec<String> = (0..(FILE_AUDIT_TAIL_LIMIT_MAX as u64 + 20)).map(|i| line(i, "zip", "/p")).collect();
        assert_eq!(file_audit_tail(&current.join("\n"), "", usize::MAX).len(), FILE_AUDIT_TAIL_LIMIT_MAX);
    }
}
