//! 리소스 모니터 [네트워크] 탭 문구(pc_care/net_connections.rs) — 문구 하나 = 함수 하나(DOCS/i18n-design.md §4.4).
//! 한 플랫폼에서만 부르는 문구는 호출처와 같은 `#[cfg]`를 단다.

use std::fmt::Display;

use super::{lang, Lang};

pub fn net_bad_address(s: &str) -> String {
    match lang() {
        Lang::Ko => format!("IP 주소가 아닙니다: {s}"),
        Lang::En => format!("Not an IP address: {s}"),
    }
}

pub fn net_bad_quad(local: &str, local_port: u16, remote: &str, remote_port: u16) -> String {
    match lang() {
        Lang::Ko => format!("끊을 수 있는 연결이 아닙니다: {local}:{local_port} → {remote}:{remote_port}"),
        Lang::En => format!("Not a connection that can be closed: {local}:{local_port} → {remote}:{remote_port}"),
    }
}

pub fn net_list_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("연결 목록을 읽지 못했습니다: {err}"),
        Lang::En => format!("Could not read the connection list: {err}"),
    }
}

pub fn net_close_no_effect() -> &'static str {
    match lang() {
        Lang::Ko => "연결을 끊지 못했습니다 — 끊는 명령은 끝났지만 연결이 그대로 남아 있습니다",
        Lang::En => "The connection was not closed — the command finished but the connection is still there",
    }
}

pub fn net_close_needs_admin() -> &'static str {
    match lang() {
        Lang::Ko => "연결을 끊으려면 관리자 권한이 필요합니다",
        Lang::En => "Closing a connection requires administrator rights",
    }
}

#[cfg(windows)]
pub fn net_api_failed(api: &str, code: u32) -> String {
    let os = std::io::Error::from_raw_os_error(code as i32);
    match lang() {
        Lang::Ko => format!("{api} 실패(코드 {code}): {os}"),
        Lang::En => format!("{api} failed (code {code}): {os}"),
    }
}

#[cfg(windows)]
pub fn net_close_ipv6_unsupported() -> &'static str {
    match lang() {
        Lang::Ko => "Windows는 IPv6 연결을 끊는 기능을 제공하지 않습니다(IPv4만 끊을 수 있습니다)",
        Lang::En => "Windows offers no way to close an IPv6 connection (only IPv4 can be closed)",
    }
}

#[cfg(target_os = "linux")]
pub fn net_read_failed(file: &str, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("{file}을(를) 읽지 못했습니다: {err}"),
        Lang::En => format!("Could not read {file}: {err}"),
    }
}

#[cfg(target_os = "linux")]
pub fn net_note_pid_hidden(count: usize) -> String {
    match lang() {
        Lang::Ko => format!("다른 사용자 프로세스의 소켓 {count}개는 관리자 권한이 없어 프로세스를 알 수 없습니다"),
        Lang::En => format!("{count} sockets belong to other users' processes — their process is hidden without root"),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn net_tool_failed(tool: &str, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("{tool}을(를) 실행하지 못했습니다: {err}"),
        Lang::En => format!("Could not run {tool}: {err}"),
    }
}

#[cfg(target_os = "macos")]
pub fn net_note_lsof_own_only() -> &'static str {
    match lang() {
        Lang::Ko => "macOS에서는 내 계정 프로세스의 연결만 보입니다",
        Lang::En => "On macOS only your own processes' connections are shown",
    }
}

#[cfg(target_os = "macos")]
pub fn net_close_unsupported_macos() -> &'static str {
    match lang() {
        Lang::Ko => "macOS에는 연결 하나만 끊는 도구가 없습니다 — 프로세스를 끝내 주세요",
        Lang::En => "macOS has no tool to close a single connection — end the process instead",
    }
}

pub fn net_resolve_too_many(n: usize, max: usize) -> String {
    match lang() {
        Lang::Ko => format!("이름을 풀 주소가 너무 많습니다({n}개 — 한 번에 {max}개까지)"),
        Lang::En => format!("Too many addresses to resolve ({n} — up to {max} at a time)"),
    }
}

pub fn net_whois_not_public(addr: &str) -> String {
    match lang() {
        Lang::Ko => format!("{addr}은(는) 공인 주소가 아니라 Whois 로 물을 수 없습니다(사설 · 루프백 · 링크로컬 등)"),
        Lang::En => format!("{addr} is not a public address, so there is no Whois record (private, loopback, link-local …)"),
    }
}

pub fn net_whois_failed(server: &str, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("Whois 서버 {server}에 묻지 못했습니다: {err}"),
        Lang::En => format!("Could not query the Whois server {server}: {err}"),
    }
}

pub fn net_whois_timeout(server: &str, secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("Whois 서버 {server}가 {secs}초 안에 답하지 않았습니다"),
        Lang::En => format!("The Whois server {server} did not answer within {secs} s"),
    }
}

#[cfg(windows)]
pub fn net_traffic_pipe_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("바이트 수집 도우미와 연결하지 못했습니다: {err}"),
        Lang::En => format!("Could not talk to the traffic helper: {err}"),
    }
}

#[cfg(windows)]
pub fn net_traffic_helper_silent() -> &'static str {
    match lang() {
        Lang::Ko => "바이트 수집 도우미가 응답하지 않습니다",
        Lang::En => "The traffic helper did not respond",
    }
}

#[cfg(windows)]
pub fn net_traffic_helper_ended() -> &'static str {
    match lang() {
        Lang::Ko => "바이트 수집 도우미가 끝났습니다 — 다시 켜 주세요",
        Lang::En => "The traffic helper stopped — turn it on again",
    }
}

#[cfg(windows)]
pub fn net_traffic_etw_failed(api: &str, code: u32) -> String {
    let os = std::io::Error::from_raw_os_error(code as i32);
    match lang() {
        Lang::Ko => format!("커널 네트워크 추적을 시작하지 못했습니다 — {api} 코드 {code}: {os}"),
        Lang::En => format!("Could not start kernel network tracing — {api} code {code}: {os}"),
    }
}
