//! 로그온 화면 서비스 사본의 회수 요청 형식(DOCS/remote-logon-screen-design.md §3.3 · 검토 H3) — 쓰는 쪽(사용자 GUI 가 `revoke-queue\` 에
//! 남기는 파일)과 읽는 쪽(도우미의 서비스 본체)이 같은 모양을 쓰게 core 에 둔다.

use crate::host_address::decode_viewer_id;
use crate::logon_store_check::LOGON_REVOKE_REQUEST_MAX_BYTES;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_address::{encode_viewer_id, ENDPOINT_ID_BYTES};

    fn viewer(byte: u8) -> String {
        encode_viewer_id(&[byte; ENDPOINT_ID_BYTES])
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
}
