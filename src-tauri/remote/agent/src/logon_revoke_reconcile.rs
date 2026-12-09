//! 로그온 화면 서비스 사본의 "내리는 변경" — `Acquire` 스냅숏 대조와 회수 요청(DOCS/remote-logon-screen-design.md §3.3 · 검토 H3).
//!
//! 사본의 기기는 승격 단계에서만 늘어난다. 여기 있는 길은 전부 **줄이기만** 한다 — 같은 사용자 권한의 프로그램이 스냅숏이나 회수
//! 요청을 꾸며도 할 수 있는 것은 회수 · 끄기뿐이게. 파일 I/O 는 P4b 서비스 본체 몫이다(읽기 전 검사는 `logon_store_check`).

// P4b 서비스 본체가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

use gpv_remote_core::host_address::decode_viewer_id;
use gpv_remote_core::host_config_file::HostPeerRecord;

use gpv_remote_core::logon_store_check::LOGON_REVOKE_REQUEST_MAX_BYTES;

/// 매 `Acquire` 에 GUI 가 싣는 것(§3.3 2 · §4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonAcquireSnapshot {
    pub endpoint_id: String,
    /// 지금 `logonAccess` 가 켜진 기기의 뷰어 ID.
    pub logon_peers: Vec<String>,
    pub relay_urls_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogonCopyReconcileOutcome {
    /// 사용자 호스트 키가 바뀌었다 — 로그온 접속을 끄고 사본을 지운다(감사).
    DisableAndDeleteCopy,
    Reconciled {
        kept_peers: Vec<HostPeerRecord>,
        removed_viewer_ids: Vec<String>,
        /// 릴레이가 다르면 받지 않고 어긋남으로 보고한다 — 올리는 쪽 차이라 자동으로 맞추지 않는다(승격 [다시 적용]).
        relay_mismatch: bool,
    },
}

/// 뷰어 ID 는 문자열이 아니라 키로 비교한다(앞뒤 공백 등 표기 차이로 남기거나 지우지 않게). 키로 못 읽는 사본 항목은
/// 어느 스냅숏과도 맞지 않으므로 빠진다 — 줄이는 쪽으로만 틀린다.
fn snapshot_contains_viewer(snapshot_viewer_ids: &[String], viewer_id: &str) -> bool {
    let Ok(key) = decode_viewer_id(viewer_id) else { return false };
    snapshot_viewer_ids.iter().any(|candidate| decode_viewer_id(candidate).as_ref() == Ok(&key))
}

pub fn reconcile_logon_copy_with_snapshot(
    copy_endpoint_id: &str,
    copy_relay_urls_hash: &str,
    copy_peers: &[HostPeerRecord],
    snapshot: &LogonAcquireSnapshot,
) -> LogonCopyReconcileOutcome {
    if copy_endpoint_id.trim() != snapshot.endpoint_id.trim() {
        return LogonCopyReconcileOutcome::DisableAndDeleteCopy;
    }
    let (kept_peers, removed): (Vec<HostPeerRecord>, Vec<HostPeerRecord>) =
        copy_peers.iter().cloned().partition(|record| snapshot_contains_viewer(&snapshot.logon_peers, &record.peer.viewer_id));
    LogonCopyReconcileOutcome::Reconciled {
        kept_peers,
        removed_viewer_ids: removed.into_iter().map(|record| record.peer.viewer_id).collect(),
        relay_mismatch: copy_relay_urls_hash != snapshot.relay_urls_hash,
    }
}

/// `revoke-queue\` 파일 하나의 내용이자 임대 파이프의 `RevokePeer` · `Disable`. 늘리는 요청은 형식에 없다 — 심어도 회수뿐이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogonRevokeRequest {
    RevokePeer { viewer_id: String },
    Disable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogonRevokeRequestError {
    TooLarge { size_bytes: usize },
    NotJsonObject(String),
    UnknownKind(String),
    UnexpectedField(String),
    InvalidViewerId(String),
}

/// `{"kind":"revokePeer","viewerId":"gpv-rv1:…"}` 또는 `{"kind":"disable"}`. 모르는 필드 · 종류는 거절한다 — 서비스는 거절한 파일도
/// 지우고 감사에 남긴다.
pub fn parse_logon_revoke_request(bytes: &[u8]) -> Result<LogonRevokeRequest, LogonRevokeRequestError> {
    if bytes.len() as u64 > LOGON_REVOKE_REQUEST_MAX_BYTES {
        return Err(LogonRevokeRequestError::TooLarge { size_bytes: bytes.len() });
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| LogonRevokeRequestError::NotJsonObject(e.to_string()))?;
    let Some(object) = value.as_object() else { return Err(LogonRevokeRequestError::NotJsonObject("top level is not an object".into())) };
    let kind = object.get("kind").and_then(|kind| kind.as_str()).unwrap_or_default();
    let allowed_fields: &[&str] = match kind {
        "revokePeer" => &["kind", "viewerId"],
        "disable" => &["kind"],
        other => return Err(LogonRevokeRequestError::UnknownKind(other.to_string())),
    };
    if let Some(field) = object.keys().find(|field| !allowed_fields.contains(&field.as_str())) {
        return Err(LogonRevokeRequestError::UnexpectedField(field.clone()));
    }
    if kind == "disable" {
        return Ok(LogonRevokeRequest::Disable);
    }
    let viewer_id = object.get("viewerId").and_then(|id| id.as_str()).unwrap_or_default();
    if decode_viewer_id(viewer_id).is_err() {
        return Err(LogonRevokeRequestError::InvalidViewerId(viewer_id.to_string()));
    }
    Ok(LogonRevokeRequest::RevokePeer { viewer_id: viewer_id.to_string() })
}

pub fn encode_logon_revoke_request(request: &LogonRevokeRequest) -> String {
    match request {
        LogonRevokeRequest::RevokePeer { viewer_id } => serde_json::json!({ "kind": "revokePeer", "viewerId": viewer_id }).to_string(),
        LogonRevokeRequest::Disable => serde_json::json!({ "kind": "disable" }).to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogonRevokeOutcome {
    /// 로그온 접속을 끈다 — 같은 묶음의 다른 요청은 볼 필요가 없다.
    Disable,
    Peers { kept_peers: Vec<HostPeerRecord>, removed_viewer_ids: Vec<String> },
}

pub fn apply_logon_revoke_requests(copy_peers: &[HostPeerRecord], requests: &[LogonRevokeRequest]) -> LogonRevokeOutcome {
    if requests.contains(&LogonRevokeRequest::Disable) {
        return LogonRevokeOutcome::Disable;
    }
    let revoked: Vec<String> = requests
        .iter()
        .filter_map(|request| match request {
            LogonRevokeRequest::RevokePeer { viewer_id } => Some(viewer_id.clone()),
            LogonRevokeRequest::Disable => None,
        })
        .collect();
    let (removed, kept_peers): (Vec<HostPeerRecord>, Vec<HostPeerRecord>) =
        copy_peers.iter().cloned().partition(|record| snapshot_contains_viewer(&revoked, &record.peer.viewer_id));
    LogonRevokeOutcome::Peers { kept_peers, removed_viewer_ids: removed.into_iter().map(|record| record.peer.viewer_id).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_address::{encode_viewer_id, ENDPOINT_ID_BYTES};

    fn viewer(byte: u8) -> String {
        encode_viewer_id(&[byte; ENDPOINT_ID_BYTES])
    }

    /// JSON 으로 만든다 — P2 가 페어에 더하는 필드(`logonAccess`)는 기본값으로 채워져 이 테스트가 그 필드에 묶이지 않는다.
    fn record(byte: u8) -> HostPeerRecord {
        serde_json::from_value(serde_json::json!({
            "viewerId": viewer(byte),
            "name": format!("pc-{byte}"),
            "allowControl": true,
            "addedAtMs": 1,
            "lastConnectedAtMs": null,
            "autoApprove": true,
            "controlGrantedBefore": true,
        }))
        .unwrap()
    }

    fn snapshot(peers: &[String]) -> LogonAcquireSnapshot {
        LogonAcquireSnapshot { endpoint_id: "ENDPOINT".into(), logon_peers: peers.to_vec(), relay_urls_hash: "H1".into() }
    }

    #[test]
    fn snapshot_only_shrinks_the_copy() {
        let copy = [record(1), record(2), record(3)];
        // 스냅숏에 있는 기기만 남는다 — 사본에 없던 기기(4)는 스냅숏에 있어도 생기지 않는다
        let outcome = reconcile_logon_copy_with_snapshot("ENDPOINT", "H1", &copy, &snapshot(&[viewer(1), format!("  {}  ", viewer(3)), viewer(4)]));
        assert_eq!(outcome, LogonCopyReconcileOutcome::Reconciled { kept_peers: vec![record(1), record(3)], removed_viewer_ids: vec![viewer(2)], relay_mismatch: false });
        // 빈 집합이면 전부 빠진다
        let outcome = reconcile_logon_copy_with_snapshot("ENDPOINT", "H1", &copy, &snapshot(&[]));
        assert_eq!(
            outcome,
            LogonCopyReconcileOutcome::Reconciled { kept_peers: vec![], removed_viewer_ids: vec![viewer(1), viewer(2), viewer(3)], relay_mismatch: false }
        );
        // 키로 못 읽는 사본 항목 · 스냅숏 항목은 서로 맞지 않는다
        let mut broken = record(5);
        broken.peer.viewer_id = "not-a-viewer".into();
        let outcome = reconcile_logon_copy_with_snapshot("ENDPOINT", "H1", &[broken], &snapshot(&["not-a-viewer".into()]));
        assert_eq!(outcome, LogonCopyReconcileOutcome::Reconciled { kept_peers: vec![], removed_viewer_ids: vec!["not-a-viewer".into()], relay_mismatch: false });
    }

    #[test]
    fn endpoint_change_deletes_copy_and_relay_change_is_reported() {
        let copy = [record(1)];
        assert_eq!(reconcile_logon_copy_with_snapshot("OTHER", "H1", &copy, &snapshot(&[viewer(1)])), LogonCopyReconcileOutcome::DisableAndDeleteCopy);
        assert_eq!(
            reconcile_logon_copy_with_snapshot("ENDPOINT", "H2", &copy, &snapshot(&[viewer(1)])),
            LogonCopyReconcileOutcome::Reconciled { kept_peers: vec![record(1)], removed_viewer_ids: vec![], relay_mismatch: true }
        );
    }

    #[test]
    fn revoke_request_round_trip_and_rejections() {
        for request in [LogonRevokeRequest::RevokePeer { viewer_id: viewer(7) }, LogonRevokeRequest::Disable] {
            assert_eq!(parse_logon_revoke_request(encode_logon_revoke_request(&request).as_bytes()), Ok(request.clone()), "{request:?}");
        }
        assert_eq!(encode_logon_revoke_request(&LogonRevokeRequest::Disable), r#"{"kind":"disable"}"#);
        let id = viewer(7);
        let cases: Vec<(String, LogonRevokeRequestError)> = vec![
            (r#"{"kind":"addPeer","viewerId":"x"}"#.into(), LogonRevokeRequestError::UnknownKind("addPeer".into())),
            (r#"{"viewerId":"x"}"#.into(), LogonRevokeRequestError::UnknownKind(String::new())),
            (format!(r#"{{"kind":"revokePeer","viewerId":"{id}","allowControl":true}}"#), LogonRevokeRequestError::UnexpectedField("allowControl".into())),
            (r#"{"kind":"disable","peers":[]}"#.into(), LogonRevokeRequestError::UnexpectedField("peers".into())),
            (r#"{"kind":"revokePeer","viewerId":"gpv-rv1:short"}"#.into(), LogonRevokeRequestError::InvalidViewerId("gpv-rv1:short".into())),
            (r#"{"kind":"revokePeer"}"#.into(), LogonRevokeRequestError::InvalidViewerId(String::new())),
        ];
        for (text, error) in cases {
            assert_eq!(parse_logon_revoke_request(text.as_bytes()), Err(error), "{text}");
        }
        assert!(matches!(parse_logon_revoke_request(b"[1]"), Err(LogonRevokeRequestError::NotJsonObject(_))));
        assert!(matches!(parse_logon_revoke_request(b"{"), Err(LogonRevokeRequestError::NotJsonObject(_))));
        let oversized = format!(r#"{{"kind":"disable"}}{}"#, " ".repeat(LOGON_REVOKE_REQUEST_MAX_BYTES as usize));
        assert!(matches!(parse_logon_revoke_request(oversized.as_bytes()), Err(LogonRevokeRequestError::TooLarge { .. })));
    }

    #[test]
    fn applying_revoke_requests_removes_or_disables() {
        let copy = [record(1), record(2)];
        assert_eq!(
            apply_logon_revoke_requests(&copy, &[LogonRevokeRequest::RevokePeer { viewer_id: viewer(2) }, LogonRevokeRequest::RevokePeer { viewer_id: viewer(9) }]),
            LogonRevokeOutcome::Peers { kept_peers: vec![record(1)], removed_viewer_ids: vec![viewer(2)] }
        );
        assert_eq!(apply_logon_revoke_requests(&copy, &[]), LogonRevokeOutcome::Peers { kept_peers: copy.to_vec(), removed_viewer_ids: vec![] });
        assert_eq!(
            apply_logon_revoke_requests(&copy, &[LogonRevokeRequest::RevokePeer { viewer_id: viewer(1) }, LogonRevokeRequest::Disable]),
            LogonRevokeOutcome::Disable
        );
    }
}
