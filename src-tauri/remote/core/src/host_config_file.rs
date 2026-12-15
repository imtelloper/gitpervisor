//! 호스트 `host.json` 의 스키마 — net(자식 모드)과 도우미 서비스가 같은 모양을 읽도록 core 에 둔다(설계서 remote-logon-screen §8.2).
//! 파일 I/O 는 net 의 `HostStateDir` 몫이다.

use serde::{Deserialize, Serialize};

use crate::host_address::{decode_viewer_id, ENDPOINT_ID_BYTES};
use crate::host_control_messages::{RemoteHostPeer, DEFAULT_HOST_RELAY_URLS};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPeerRecord {
    #[serde(flatten)]
    pub peer: RemoteHostPeer,
    /// 이 기기에 제어를 허용한 적이 있는가 — 없으면 승인 창이 [제어 허용]을 10초 묶는다(§5.4).
    #[serde(default)]
    pub control_granted_before: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostConfigFile {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub relay_urls: Vec<String>,
    #[serde(default)]
    pub peers: Vec<HostPeerRecord>,
    /// 제어 세션 유휴 끊김(분, 0 = 끔). 이 필드 전의 파일은 끔으로 읽는다.
    #[serde(default)]
    pub idle_disconnect_minutes: u32,
    /// 공유기에 UDP 포트를 열어 달라고 요청한다(UPnP · NAT-PMP · PCP). 기본 끔 — 사용자 모르게 라우터 설정을 바꾸지 않는다(설계서 §13-Q11).
    #[serde(default)]
    pub port_mapping: bool,
}

impl HostConfigFile {
    pub fn never_enabled() -> Self {
        Self { relay_urls: DEFAULT_HOST_RELAY_URLS.iter().map(|url| url.to_string()).collect(), ..Self::default() }
    }

    pub fn peer_index_of_key(&self, viewer_key: &[u8; ENDPOINT_ID_BYTES]) -> Option<usize> {
        self.peers.iter().position(|record| decode_viewer_id(&record.peer.viewer_id).as_ref() == Ok(viewer_key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_address::encode_viewer_id;

    #[test]
    fn config_json_shape_and_defaults_and_peer_lookup() {
        let key = [7u8; ENDPOINT_ID_BYTES];
        let config = HostConfigFile {
            enabled: true,
            relay_urls: vec!["https://relay.example.com".into()],
            peers: vec![HostPeerRecord {
                peer: RemoteHostPeer { viewer_id: encode_viewer_id(&key), name: "desk".into(), allow_control: true, added_at_ms: 5, last_connected_at_ms: None, auto_approve: false, logon_access: false },
                control_granted_before: false,
            }],
            idle_disconnect_minutes: 15,
            port_mapping: true,
        };
        let json: serde_json::Value = serde_json::to_value(&config).unwrap();
        assert_eq!(json["peers"][0]["name"], "desk");
        assert_eq!(json["peers"][0]["controlGrantedBefore"], false);
        assert_eq!(json["relayUrls"][0], "https://relay.example.com");
        assert_eq!(json["idleDisconnectMinutes"], 15);
        assert_eq!(json["portMapping"], true);
        assert_eq!(serde_json::from_value::<HostConfigFile>(json).unwrap(), config);
        assert_eq!(config.peer_index_of_key(&key), Some(0));
        assert_eq!(config.peer_index_of_key(&[8u8; ENDPOINT_ID_BYTES]), None);
        assert_eq!(serde_json::from_str::<HostConfigFile>(r#"{"enabled":true,"futureField":1}"#).unwrap(), HostConfigFile { enabled: true, ..HostConfigFile::default() });
    }
}
