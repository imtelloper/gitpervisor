//! 로그온 화면 서비스 사본의 "내리는 변경" — `Acquire` 스냅숏 대조와 회수 요청(DOCS/remote-logon-screen-design.md §3.3 · 검토 H3).
//!
//! 사본의 기기는 승격 단계에서만 늘어난다. 여기 있는 길은 전부 **줄이기만** 한다 — 같은 사용자 권한의 프로그램이 스냅숏이나 회수
//! 요청을 꾸며도 할 수 있는 것은 회수 · 끄기뿐이게. 파일 I/O 는 P4b 서비스 본체 몫이다(읽기 전 검사는 `logon_store_check`).

// P4b 서비스 본체가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

use gpv_remote_core::host_address::decode_viewer_id;
use gpv_remote_core::host_config_file::HostPeerRecord;
use gpv_remote_core::logon_revoke_request::LogonRevokeRequest;

/// 매 `Acquire` 에 GUI 가 싣는 것(§3.3 2 · §4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonAcquireSnapshot {
    /// None · 빈 값 = GUI 가 이번 실행에 자기 키를 아직 모른다 — "모름"이지 "바뀜"이 아니다.
    pub endpoint_id: Option<String>,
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
    // 키를 모르는 스냅숏은 기기 집합만 줄인다 — 진짜 키 바뀜은 net 이 뜬 뒤 GUI 가 주소와 대조해 `Disable` 을 보낸다
    let snapshot_endpoint = snapshot.endpoint_id.as_deref().map(str::trim).filter(|endpoint| !endpoint.is_empty());
    if snapshot_endpoint.is_some_and(|endpoint| endpoint != copy_endpoint_id.trim()) {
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
        LogonAcquireSnapshot { endpoint_id: Some("ENDPOINT".into()), logon_peers: peers.to_vec(), relay_urls_hash: "H1".into() }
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
    fn unknown_endpoint_only_shrinks_and_keeps_the_copy() {
        // GUI 재시작 직후 net 이 아직 주소를 알려 주지 않은 Acquire(0.95.7 VM: 빈 값으로 사본이 지워졌다)
        let copy = [record(1), record(2)];
        for endpoint_id in [None, Some(String::new()), Some("  ".into())] {
            let unknown = LogonAcquireSnapshot { endpoint_id, ..snapshot(&[viewer(1)]) };
            assert_eq!(
                reconcile_logon_copy_with_snapshot("ENDPOINT", "H1", &copy, &unknown),
                LogonCopyReconcileOutcome::Reconciled { kept_peers: vec![record(1)], removed_viewer_ids: vec![viewer(2)], relay_mismatch: false }
            );
        }
        // 알려진 키가 다르면 여전히 지운다 — 앞뒤 공백은 표기 차이다
        let changed = LogonAcquireSnapshot { endpoint_id: Some(" OTHER ".into()), ..snapshot(&[viewer(1)]) };
        assert_eq!(reconcile_logon_copy_with_snapshot("ENDPOINT", "H1", &copy, &changed), LogonCopyReconcileOutcome::DisableAndDeleteCopy);
        let same = LogonAcquireSnapshot { endpoint_id: Some(" ENDPOINT ".into()), ..snapshot(&[viewer(1), viewer(2)]) };
        assert!(matches!(reconcile_logon_copy_with_snapshot("ENDPOINT", "H1", &copy, &same), LogonCopyReconcileOutcome::Reconciled { .. }));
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
