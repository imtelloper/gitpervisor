//! 사람이 옮기는 두 문자열 — 뷰어 ID 와 호스트 주소(설계서 §5.1) — 와 릴레이 URL 모양 검증(T12).
//!
//! 둘 다 비밀이 아니다(공개키와 릴레이 URL 뿐). IP 는 담지 않는다 — 낡는다.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

pub const ENDPOINT_ID_BYTES: usize = 32;
pub const VIEWER_ID_PREFIX: &str = "gpv-rv1:";
pub const HOST_ADDRESS_PREFIX: &str = "gpv-rh1:";
const HOST_ADDRESS_VERSION: u8 = 1;
pub const RELAY_URL_MAX_BYTES: usize = 200;
/// 보통 1개, 서버 이전 중에만 2개(§4.5).
pub const RELAY_URLS_MAX: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedHostAddress {
    pub endpoint_id: [u8; ENDPOINT_ID_BYTES],
    pub relay_urls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayUrlError {
    TooLong { len: usize },
    NotHttps,
    HasPathOrQuery,
    HasUserinfo,
    PortNot443,
    InvalidHost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAddressError {
    WrongPrefix,
    InvalidBase64,
    WrongLength { len: usize },
    UnsupportedVersion(u8),
    TooManyRelayUrls { count: usize },
    RelayUrl(RelayUrlError),
}

impl std::fmt::Display for RelayUrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLong { len } => write!(f, "relay URL of {len} bytes exceeds {RELAY_URL_MAX_BYTES} bytes"),
            Self::NotHttps => f.write_str("relay URL must start with https://"),
            Self::HasPathOrQuery => f.write_str("relay URL must not carry a path, query or fragment"),
            Self::HasUserinfo => f.write_str("relay URL must not carry user info"),
            Self::PortNot443 => f.write_str("relay URL port must be 443"),
            Self::InvalidHost => f.write_str("relay URL host must be a plain ASCII DNS name, not an IP address or localhost"),
        }
    }
}

impl std::fmt::Display for HostAddressError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPrefix => write!(f, "expected a string starting with {VIEWER_ID_PREFIX} or {HOST_ADDRESS_PREFIX}"),
            Self::InvalidBase64 => f.write_str("remote ID is not valid base64url"),
            Self::WrongLength { len } => write!(f, "remote ID decodes to an unexpected length of {len} bytes"),
            Self::UnsupportedVersion(version) => write!(f, "host address version {version} is not supported"),
            Self::TooManyRelayUrls { count } => write!(f, "{count} relay URLs given, at most {RELAY_URLS_MAX} allowed"),
            Self::RelayUrl(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for RelayUrlError {}
impl std::error::Error for HostAddressError {}

impl From<RelayUrlError> for HostAddressError {
    fn from(e: RelayUrlError) -> Self {
        Self::RelayUrl(e)
    }
}

/// `EndpointId` 의 base64url — 뷰어가 저장한 호스트 목록의 키(`hostId`)가 이 표기다.
pub fn encode_endpoint_id(endpoint_id: &[u8; ENDPOINT_ID_BYTES]) -> String {
    URL_SAFE_NO_PAD.encode(endpoint_id)
}

pub fn decode_endpoint_id(text: &str) -> Result<[u8; ENDPOINT_ID_BYTES], HostAddressError> {
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| HostAddressError::InvalidBase64)?;
    <[u8; ENDPOINT_ID_BYTES]>::try_from(bytes.as_slice()).map_err(|_| HostAddressError::WrongLength { len: bytes.len() })
}

pub fn encode_viewer_id(endpoint_id: &[u8; ENDPOINT_ID_BYTES]) -> String {
    format!("{VIEWER_ID_PREFIX}{}", encode_endpoint_id(endpoint_id))
}

pub fn decode_viewer_id(text: &str) -> Result<[u8; ENDPOINT_ID_BYTES], HostAddressError> {
    decode_endpoint_id(text.trim().strip_prefix(VIEWER_ID_PREFIX).ok_or(HostAddressError::WrongPrefix)?)
}

/// `gpv-rh1:` + base64url( 버전 1B ‖ EndpointId 32B ‖ URL 개수 1B ‖ (길이 1B ‖ URL)* ).
pub fn encode_host_address(address: &DecodedHostAddress) -> Result<String, HostAddressError> {
    validate_relay_urls(&address.relay_urls)?;
    let mut payload = vec![HOST_ADDRESS_VERSION];
    payload.extend_from_slice(&address.endpoint_id);
    payload.push(address.relay_urls.len() as u8);
    for url in &address.relay_urls {
        // 길이가 1바이트에 드는 것은 validate_relay_urls 가 200바이트 이하를 보장해서다
        payload.push(url.len() as u8);
        payload.extend_from_slice(url.as_bytes());
    }
    Ok(format!("{HOST_ADDRESS_PREFIX}{}", URL_SAFE_NO_PAD.encode(payload)))
}

pub fn decode_host_address(text: &str) -> Result<DecodedHostAddress, HostAddressError> {
    let encoded = text.trim().strip_prefix(HOST_ADDRESS_PREFIX).ok_or(HostAddressError::WrongPrefix)?;
    let payload = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| HostAddressError::InvalidBase64)?;
    let wrong_length = || HostAddressError::WrongLength { len: payload.len() };
    let (&version, rest) = payload.split_first().ok_or_else(wrong_length)?;
    if version != HOST_ADDRESS_VERSION {
        return Err(HostAddressError::UnsupportedVersion(version));
    }
    let (endpoint_id, rest) = rest.split_first_chunk::<ENDPOINT_ID_BYTES>().ok_or_else(wrong_length)?;
    let (&count, mut rest) = rest.split_first().ok_or_else(wrong_length)?;
    if count as usize > RELAY_URLS_MAX {
        return Err(HostAddressError::TooManyRelayUrls { count: count as usize });
    }
    let mut relay_urls = Vec::new();
    for _ in 0..count {
        let (&url_len, after_len) = rest.split_first().ok_or_else(wrong_length)?;
        if after_len.len() < url_len as usize {
            return Err(wrong_length());
        }
        let (url, after_url) = after_len.split_at(url_len as usize);
        relay_urls.push(String::from_utf8(url.to_vec()).map_err(|_| RelayUrlError::InvalidHost)?);
        rest = after_url;
    }
    if !rest.is_empty() {
        return Err(wrong_length());
    }
    validate_relay_urls(&relay_urls)?;
    Ok(DecodedHostAddress { endpoint_id: *endpoint_id, relay_urls })
}

pub fn validate_relay_urls(urls: &[String]) -> Result<(), HostAddressError> {
    if urls.len() > RELAY_URLS_MAX {
        return Err(HostAddressError::TooManyRelayUrls { count: urls.len() });
    }
    for url in urls {
        validate_relay_url(url)?;
    }
    Ok(())
}

/// T12: 주소 문자열에 실린 URL 로 내부망 요청을 유도하지 못하게 모양을 묶는다 —
/// `https` · 포트 443 · userinfo·경로·쿼리 없음 · IP 리터럴과 localhost 아님. URL 파서 대신 허용 문자만 통과시킨다:
/// 여기서 통과한 문자열을 net 의 URL 파서가 다르게 읽을 여지(파서 차이)를 남기지 않는다.
pub fn validate_relay_url(url: &str) -> Result<(), RelayUrlError> {
    if url.len() > RELAY_URL_MAX_BYTES {
        return Err(RelayUrlError::TooLong { len: url.len() });
    }
    let rest = url.strip_prefix("https://").ok_or(RelayUrlError::NotHttps)?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.contains(['/', '?', '#']) {
        return Err(RelayUrlError::HasPathOrQuery);
    }
    if authority.contains('@') {
        return Err(RelayUrlError::HasUserinfo);
    }
    let (host, is_dev_loopback) = match authority.split_once(':') {
        Some((host, port)) if is_dev_loopback_relay_port(host, port) => (host, true),
        Some((host, "443")) => (host, false),
        Some(_) => return Err(RelayUrlError::PortNot443),
        None => (authority, false),
    };
    let label_ok = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    if host.is_empty() || !host.split('.').all(label_ok) {
        return Err(RelayUrlError::InvalidHost);
    }
    // IP 리터럴과 이 PC 를 가리키는 이름(localhost · *.localhost)은 받지 않는다. net 의 URL 파서(WHATWG)는 마지막 라벨이 숫자면
    // 호스트 전체를 IPv4 로 읽는다 — `2130706433` · `0x7f.1` · `127.1` 이 전부 127.0.0.1 이다. 그 숫자 판정(10진 · 0x 16진 · 0 8진)을
    // 흉내 내지 않고 마지막 라벨의 첫 글자만 본다: 숫자로 시작하는 TLD 는 없다.
    let last_label = host.rsplit('.').next().unwrap_or(host);
    if !is_dev_loopback && (last_label.starts_with(|first: char| first.is_ascii_digit()) || last_label.eq_ignore_ascii_case("localhost")) {
        return Err(RelayUrlError::InvalidHost);
    }
    Ok(())
}

/// 피처 `dev-relay-urls` 에서만 참이 된다: 로컬 테스트 릴레이는 127.0.0.1 의 임시 포트에 뜬다. 루프백 밖의 호스트는
/// 이 피처가 켜져 있어도 443 만 받는다 — dev 빌드가 받은 주소 문자열로 내부망의 아무 포트나 두드리게 두지 않는다.
fn is_dev_loopback_relay_port(host: &str, port: &str) -> bool {
    cfg!(feature = "dev-relay-urls")
        && matches!(host, "127.0.0.1" | "localhost")
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|port| port != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_endpoint_id() -> [u8; ENDPOINT_ID_BYTES] {
        std::array::from_fn(|i| (i as u8).wrapping_mul(37).wrapping_add(250))
    }

    #[test]
    fn viewer_id_and_host_address_round_trip() {
        let id = sample_endpoint_id();
        let viewer_id = encode_viewer_id(&id);
        assert!(viewer_id.starts_with("gpv-rv1:"));
        assert_eq!(viewer_id.len(), 8 + 43);
        assert_eq!(decode_viewer_id(&viewer_id), Ok(id));
        // 붙여 넣을 때 딸려 온 공백·줄바꿈
        assert_eq!(decode_viewer_id(&format!("  {viewer_id}\r\n")), Ok(id));
        assert_eq!(decode_endpoint_id(&encode_endpoint_id(&id)), Ok(id));

        for relay_urls in [vec![], vec!["https://relay.example.com".to_string()], vec!["https://a.example.com".to_string(), "https://b.example.org:443/".to_string()]] {
            let address = DecodedHostAddress { endpoint_id: id, relay_urls };
            let text = encode_host_address(&address).unwrap();
            assert!(text.starts_with("gpv-rh1:"));
            assert_eq!(decode_host_address(&text), Ok(address));
        }

        // 뷰어 ID 칸에 호스트 주소를(또는 그 반대로) 붙여 넣은 경우
        let host_address = encode_host_address(&DecodedHostAddress { endpoint_id: id, relay_urls: vec![] }).unwrap();
        assert_eq!(decode_viewer_id(&host_address), Err(HostAddressError::WrongPrefix));
        assert_eq!(decode_host_address(&viewer_id), Err(HostAddressError::WrongPrefix));
        assert_eq!(decode_viewer_id("gpv-rv1:AAAA"), Err(HostAddressError::WrongLength { len: 3 }));
        assert_eq!(decode_viewer_id("gpv-rv1:!!!!"), Err(HostAddressError::InvalidBase64));
    }

    #[test]
    fn host_address_of_another_version_is_rejected() {
        let mut payload = vec![2u8];
        payload.extend_from_slice(&sample_endpoint_id());
        payload.push(0);
        let other_version = format!("{HOST_ADDRESS_PREFIX}{}", URL_SAFE_NO_PAD.encode(&payload));
        assert_eq!(decode_host_address(&other_version), Err(HostAddressError::UnsupportedVersion(2)));

        payload[0] = HOST_ADDRESS_VERSION;
        let this_version = URL_SAFE_NO_PAD.encode(&payload);
        assert!(decode_host_address(&format!("gpv-rh1:{this_version}")).is_ok());
        assert_eq!(decode_host_address(&format!("gpv-rh2:{this_version}")), Err(HostAddressError::WrongPrefix));
        assert_eq!(decode_viewer_id(&format!("gpv-rv2:{}", encode_endpoint_id(&sample_endpoint_id()))), Err(HostAddressError::WrongPrefix));
    }

    #[test]
    fn loopback_relay_ports_pass_only_with_the_dev_feature() {
        let dev = cfg!(feature = "dev-relay-urls");
        for url in ["https://127.0.0.1:38211", "https://127.0.0.1:38211/", "https://localhost:1"] {
            assert_eq!(validate_relay_url(url), if dev { Ok(()) } else { Err(RelayUrlError::PortNot443) }, "{url}");
        }
        // 피처가 켜져 있어도: 루프백이 아닌 호스트 · 포트 모양이 아닌 것 · 스킴과 경로 규칙은 그대로다
        for (url, expected) in [
            ("https://10.0.0.5:8443", RelayUrlError::PortNot443),
            ("https://127.0.0.2:8443", RelayUrlError::PortNot443),
            ("https://localhost.example.com:8443", RelayUrlError::PortNot443),
            ("https://127.0.0.1:0", RelayUrlError::PortNot443),
            ("https://127.0.0.1:+80", RelayUrlError::PortNot443),
            ("https://127.0.0.1:65536", RelayUrlError::PortNot443),
            ("https://127.0.0.1:", RelayUrlError::PortNot443),
            ("http://127.0.0.1:38211", RelayUrlError::NotHttps),
            ("https://127.0.0.1:38211/x", RelayUrlError::HasPathOrQuery),
        ] {
            assert_eq!(validate_relay_url(url), Err(expected), "{url}");
        }
        let address = DecodedHostAddress { endpoint_id: sample_endpoint_id(), relay_urls: vec!["https://127.0.0.1:38211/".into()] };
        assert_eq!(encode_host_address(&address).is_ok(), dev);
        // 예외는 포트를 적은 루프백 URL 까지다 — 포트 없는 루프백은 dev 빌드에서도 받지 않는다
        for url in ["https://127.0.0.1:443", "https://localhost:443"] {
            assert_eq!(validate_relay_url(url), if dev { Ok(()) } else { Err(RelayUrlError::InvalidHost) }, "{url}");
        }
    }

    #[test]
    fn relay_url_hosts_that_are_ip_literals_or_this_pc_are_rejected() {
        for url in [
            "https://127.0.0.1",
            "https://127.0.0.1/",
            "https://10.0.0.5",
            "https://10.0.0.5:443",
            "https://192.168.0.1",
            "https://169.254.169.254:443",
            "https://8.8.8.8",
            // net 의 URL 파서(WHATWG)는 마지막 라벨이 숫자면 호스트 전체를 IPv4 로 읽는다 — 아래는 전부 127.0.0.1 이다
            "https://2130706433",
            "https://0x7f000001",
            "https://0x7f.1",
            "https://0X7F.0.0.1",
            "https://127.1",
            "https://0177.0.0.1",
            "https://017700000001",
            // 숫자로 끝나지만 주소가 못 되는 것 — 그 파서가 오류로 버린다
            "https://1.2.3.4.5",
            "https://relay.example.com.1",
            "https://0x",
            "https://localhost",
            "https://LOCALHOST",
            "https://relay.localhost",
            "https://a.b.LocalHost:443",
        ] {
            assert_eq!(validate_relay_url(url), Err(RelayUrlError::InvalidHost), "{url}");
        }
        // IPv6 리터럴은 허용 문자 밖이라 포트 자리에서 먼저 걸린다
        for url in ["https://[::1]", "https://[::1]:443", "https://[fe80::1]"] {
            assert_eq!(validate_relay_url(url), Err(RelayUrlError::PortNot443), "{url}");
        }
        // 숫자가 섞였을 뿐인 이름은 그대로 받는다
        for url in ["https://relay1.example.com", "https://1.example.com", "https://127.0.0.1.example.com", "https://localhost.example.com", "https://notlocalhost"] {
            assert_eq!(validate_relay_url(url), Ok(()), "{url}");
        }
        let address = DecodedHostAddress { endpoint_id: sample_endpoint_id(), relay_urls: vec!["https://192.168.0.1".into()] };
        assert_eq!(encode_host_address(&address), Err(HostAddressError::RelayUrl(RelayUrlError::InvalidHost)));
    }

    #[test]
    fn relay_url_shape_rules_reject_everything_but_plain_https_443() {
        for ok in ["https://relay.example.com", "https://relay.example.com/", "https://relay.example.com:443", "https://xn--9t4b11yi5a.example"] {
            assert_eq!(validate_relay_url(ok), Ok(()), "{ok}");
        }
        let long = format!("https://{}.example.com", "a".repeat(RELAY_URL_MAX_BYTES));
        for (url, expected) in [
            ("http://relay.example.com", RelayUrlError::NotHttps),
            ("relay.example.com", RelayUrlError::NotHttps),
            ("https://relay.example.com:8443", RelayUrlError::PortNot443),
            ("https://relay.example.com:80", RelayUrlError::PortNot443),
            ("https://user@relay.example.com", RelayUrlError::HasUserinfo),
            ("https://user:pw@relay.example.com", RelayUrlError::HasUserinfo),
            ("https://relay.example.com/admin", RelayUrlError::HasPathOrQuery),
            ("https://relay.example.com//", RelayUrlError::HasPathOrQuery),
            ("https://relay.example.com?to=10.0.0.1", RelayUrlError::HasPathOrQuery),
            ("https://relay.example.com/?x=1", RelayUrlError::HasPathOrQuery),
            ("https://relay.example.com#frag", RelayUrlError::HasPathOrQuery),
            ("https://", RelayUrlError::InvalidHost),
            ("https://relay..example.com", RelayUrlError::InvalidHost),
            ("https://relay.example.com\\@evil.example", RelayUrlError::HasUserinfo),
            ("https://relay example.com", RelayUrlError::InvalidHost),
            ("https://릴레이.example.com", RelayUrlError::InvalidHost),
            (long.as_str(), RelayUrlError::TooLong { len: long.len() }),
        ] {
            assert_eq!(validate_relay_url(url), Err(expected), "{url}");
        }

        let three: Vec<String> = ["a", "b", "c"].iter().map(|h| format!("https://{h}.example.com")).collect();
        assert_eq!(validate_relay_urls(&three), Err(HostAddressError::TooManyRelayUrls { count: 3 }));
        assert!(validate_relay_urls(&three[..2]).is_ok());
        // 인코딩도 디코딩도 같은 규칙을 지난다
        let id = sample_endpoint_id();
        assert_eq!(
            encode_host_address(&DecodedHostAddress { endpoint_id: id, relay_urls: vec!["http://relay.example.com".into()] }),
            Err(HostAddressError::RelayUrl(RelayUrlError::NotHttps))
        );
        let mut payload = vec![HOST_ADDRESS_VERSION];
        payload.extend_from_slice(&id);
        payload.push(1);
        let bad_url = b"https://relay.example.com:8443";
        payload.push(bad_url.len() as u8);
        payload.extend_from_slice(bad_url);
        assert_eq!(
            decode_host_address(&format!("{HOST_ADDRESS_PREFIX}{}", URL_SAFE_NO_PAD.encode(&payload))),
            Err(HostAddressError::RelayUrl(RelayUrlError::PortNot443))
        );
        payload[1 + ENDPOINT_ID_BYTES] = 3;
        assert_eq!(
            decode_host_address(&format!("{HOST_ADDRESS_PREFIX}{}", URL_SAFE_NO_PAD.encode(&payload))),
            Err(HostAddressError::TooManyRelayUrls { count: 3 })
        );
    }
}
