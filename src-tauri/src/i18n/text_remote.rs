//! 원격 데스크톱(remote_host_link.rs · remote_viewer_link.rs · commands/remote.rs) 문구 — 호스트 net 프로세스 · 수신 상태 ·
//! 거절된 요청 · 뷰어 쪽 저장소 · 뷰어 창과 뷰어 net 프로세스 · 승인 요청 알림 —
//! 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4).
//!
//! net·도우미는 문구를 만들지 않는다(설계서 §9.5 — 서비스 계정에는 UI 언어가 없다). 코드(enum)로 올라온 실패를
//! 여기서 문장으로 바꾼다. 용어는 프런트 `src/i18n/text-remote.ts` 와 같다.

use super::{lang, Lang};
use std::fmt::Display;

fn with_remote_target(text: &str, target: Option<&str>) -> String {
    match target {
        Some(target) => format!("{text}: {target}"),
        None => text.to_string(),
    }
}

// ── 호스트 net 프로세스(remote_host_link.rs) ─────────────────────────────────

pub fn remote_binary_missing(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 구성 요소를 찾을 수 없습니다 — 앱을 다시 설치하세요: {path}"),
        Lang::En => format!("A remote access component is missing — reinstall the app: {path}"),
    }
}

/// 디버그 빌드 전용 — 두 실행 파일은 메인 패키지와 따로 빌드한다(remote/bins). 없는 것은 설치가 깨진 것이 아니다.
pub fn remote_binary_not_built(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 구성 요소가 아직 빌드되지 않았습니다 — 저장소 루트에서 `npm run build:remote-bins` 를 실행한 뒤 다시 시도하세요: {path}"),
        Lang::En => format!("The remote access components are not built yet — run `npm run build:remote-bins` in the repository root and try again: {path}"),
    }
}

pub fn remote_binary_copy_failed(dir: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 구성 요소를 복사하지 못했습니다({dir}): {err}"),
        Lang::En => format!("Could not copy the remote access components ({dir}): {err}"),
    }
}

pub fn remote_state_dir_unusable(dir: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 상태 폴더를 만들지 못했습니다({dir}): {err}"),
        Lang::En => format!("Could not create the remote access state folder ({dir}): {err}"),
    }
}

pub fn remote_e2e_tools_not_built() -> &'static str {
    match lang() {
        Lang::Ko => {
            "GPV_REMOTE_E2E=1 인데 이 빌드에는 원격 테스트 도구(remote-dev-tools 피처)가 없습니다 — \
             실제 화면과 입력을 건드리지 않도록 원격 수신 프로세스를 시작하지 않습니다"
        }
        Lang::En => {
            "GPV_REMOTE_E2E=1 is set but this build lacks the remote test tools (remote-dev-tools feature) — \
             the remote receiving process is not started so the real screen and input stay untouched"
        }
    }
}

pub fn remote_host_net_spawn_failed(path: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스를 시작하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not start the remote receiving process ({path}): {err}"),
    }
}

pub fn remote_host_net_version_mismatch(theirs: &str, ours: &str) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스의 버전({theirs})이 앱({ours})과 다릅니다 — 앱을 다시 설치하세요"),
        Lang::En => format!("The remote receiving process is version {theirs} but the app is {ours} — reinstall the app"),
    }
}

pub fn remote_host_net_no_handshake(secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스가 {secs}초 안에 시작을 알리지 않았습니다"),
        Lang::En => format!("The remote receiving process did not report ready within {secs} s"),
    }
}

pub fn remote_host_net_bad_handshake(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스의 첫 응답을 읽지 못했습니다: {err}"),
        Lang::En => format!("Could not read the first message of the remote receiving process: {err}"),
    }
}

pub fn remote_host_net_exited() -> &'static str {
    match lang() {
        Lang::Ko => "원격 수신 프로세스가 응답하기 전에 종료됐습니다",
        Lang::En => "The remote receiving process exited before it answered",
    }
}

/// 호스트 net 이 승격된 토큰이라 시작을 거부했다(설계서 §7.5 · §13-Q38). 앱을 다시 띄우기 전에는 바뀌지 않는다.
pub fn remote_host_elevated_token_refused() -> &'static str {
    match lang() {
        Lang::Ko => "관리자 권한으로 실행된 Gitpervisor 에서는 원격 접속 받기를 켤 수 없습니다 — Gitpervisor 를 일반 권한으로 다시 실행하세요. UAC 를 끈 PC 나 내장 Administrator 계정에서는 모든 프로그램이 관리자 권한으로 돌아 이 PC 가 원격 접속을 받을 수 없습니다",
        Lang::En => "Remote access can't be received while Gitpervisor runs with administrator rights — restart Gitpervisor without them. On a PC with UAC turned off, or in the built-in Administrator account, every program runs with administrator rights, so this PC can't receive remote access",
    }
}

pub fn remote_host_config_unreadable(path: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 받기 설정을 읽지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not read the remote access receiving settings ({path}): {err}"),
    }
}

pub fn remote_host_net_send_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스에 요청을 보내지 못했습니다: {err}"),
        Lang::En => format!("Could not send the request to the remote receiving process: {err}"),
    }
}

pub fn remote_host_net_reply_timed_out(secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스가 {secs}초 안에 응답하지 않았습니다"),
        Lang::En => format!("The remote receiving process did not answer within {secs} s"),
    }
}

pub fn remote_host_net_keeps_failing(failures: u32, retry_secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스가 연달아 {failures}번 실패했습니다 — {retry_secs}초 뒤에 다시 시도할 수 있습니다"),
        Lang::En => format!("The remote receiving process failed {failures} times in a row — you can retry in {retry_secs} s"),
    }
}

pub fn remote_host_net_unexpected_reply(request: &str) -> String {
    match lang() {
        Lang::Ko => format!("원격 수신 프로세스가 {request} 요청에 맞지 않는 응답을 보냈습니다"),
        Lang::En => format!("The remote receiving process sent a reply that does not match the {request} request"),
    }
}

pub fn remote_app_shutting_down() -> &'static str {
    match lang() {
        Lang::Ko => "앱을 종료하는 중이라 원격 접속 요청을 처리하지 않습니다",
        Lang::En => "The app is shutting down — remote access requests are no longer handled",
    }
}

// ── 수신 상태(RemoteHostStatus.error — 켜져 있는데 못 받는 사유) ─────────────

pub fn remote_listen_endpoint_bind_failed() -> &'static str {
    match lang() {
        Lang::Ko => "네트워크 소켓을 열지 못해 접속을 받을 수 없습니다",
        Lang::En => "Could not open a network socket — this PC cannot receive connections",
    }
}

pub fn remote_listen_relay_unreachable() -> &'static str {
    match lang() {
        Lang::Ko => "릴레이에 연결할 수 없습니다 — 릴레이 URL과 네트워크를 확인하세요",
        Lang::En => "Cannot reach the relay — check the relay URL and your network",
    }
}

pub fn remote_listen_relay_refused() -> &'static str {
    match lang() {
        Lang::Ko => "릴레이가 이 PC를 받아 주지 않습니다 — 릴레이의 allowlist 에 아래 줄을 넣고 릴레이를 다시 시작하세요",
        Lang::En => "The relay does not accept this PC — add the line below to the relay's allowlist and restart the relay",
    }
}

pub fn remote_listen_state_store_unusable() -> &'static str {
    match lang() {
        Lang::Ko => "원격 접속 상태 파일을 읽거나 쓰지 못해 접속을 받을 수 없습니다",
        Lang::En => "Could not read or write the remote access state files — this PC cannot receive connections",
    }
}

// ── 호스트 net 이 거절한 요청(HostControlFailureCode) ────────────────────────
// target 은 무엇에 대한 실패인지(기기의 뷰어 ID 끝자리 · 승인 요청 · 릴레이 URL · 파일 이름)다.

pub fn remote_host_request_not_found(target: Option<&str>) -> String {
    with_remote_target(
        match lang() {
            Lang::Ko => "대상을 찾을 수 없습니다 — 이미 삭제됐거나 요청이 끝났습니다",
            Lang::En => "Not found — it was already removed or the request has ended",
        },
        target,
    )
}

pub fn remote_host_request_already_exists(target: Option<&str>) -> String {
    with_remote_target(
        match lang() {
            Lang::Ko => "이미 등록된 기기입니다",
            Lang::En => "This device is already added",
        },
        target,
    )
}

pub fn remote_host_request_busy() -> &'static str {
    match lang() {
        Lang::Ko => "원격 접속 중이거나 제어 세션이 끝난 지 10분이 지나지 않아 지금은 바꿀 수 없습니다",
        Lang::En => "This cannot be changed during a remote session or within 10 minutes after a control session ends",
    }
}

pub fn remote_host_request_permission_denied(target: Option<&str>) -> String {
    with_remote_target(
        match lang() {
            Lang::Ko => "허용되지 않은 요청입니다 — 이 기기는 제어 허용이 꺼져 있습니다",
            Lang::En => "Not allowed — control is turned off for this device",
        },
        target,
    )
}

pub fn remote_host_request_unsupported() -> &'static str {
    match lang() {
        Lang::Ko => "원격 수신 프로세스가 지원하지 않는 요청입니다",
        Lang::En => "The remote receiving process does not support this request",
    }
}

pub fn remote_host_request_invalid_viewer_id(target: Option<&str>) -> String {
    with_remote_target(
        match lang() {
            Lang::Ko => "뷰어 ID 형식이 올바르지 않습니다 — gpv-rv1: 로 시작하는 문자열을 그대로 붙여 넣으세요",
            Lang::En => "Not a valid viewer ID — paste the string starting with gpv-rv1: as is",
        },
        target,
    )
}

pub fn remote_host_request_invalid_relay_url(target: Option<&str>) -> String {
    with_remote_target(
        match lang() {
            Lang::Ko => "릴레이 URL 형식이 올바르지 않습니다 — https://호스트 형식만 받습니다(포트는 443, 경로 없음)",
            Lang::En => "Not a valid relay URL — only https://host is accepted (port 443, no path)",
        },
        target,
    )
}

pub fn remote_host_request_io_failed(target: Option<&str>) -> String {
    with_remote_target(
        match lang() {
            Lang::Ko => "원격 접속 상태 파일을 읽거나 쓰지 못했습니다",
            Lang::En => "Could not read or write the remote access state files",
        },
        target,
    )
}

// ── 뷰어 쪽 저장소(commands/remote.rs — 내가 접속하는 PC) ────────────────────

pub fn remote_viewer_hosts_label() -> &'static str {
    match lang() {
        Lang::Ko => "저장된 PC 목록",
        Lang::En => "saved PC list",
    }
}

pub fn remote_host_address_invalid(detail: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("호스트 주소 형식이 올바르지 않습니다 — gpv-rh1: 로 시작하는 문자열을 그대로 붙여 넣으세요({detail})"),
        Lang::En => format!("Not a valid host address — paste the string starting with gpv-rh1: as is ({detail})"),
    }
}

pub fn remote_relay_urls_invalid(detail: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("릴레이 URL 형식이 올바르지 않습니다 — https://호스트 형식으로 최대 2개까지 받습니다({detail})"),
        Lang::En => format!("Not a valid relay URL — up to two https://host URLs are accepted ({detail})"),
    }
}

pub fn remote_saved_host_not_found(host_id_tail: &str) -> String {
    match lang() {
        Lang::Ko => format!("저장된 PC를 찾을 수 없습니다 — 이미 삭제됐습니다: …{host_id_tail}"),
        Lang::En => format!("Saved PC not found — it was already deleted: …{host_id_tail}"),
    }
}

pub fn remote_viewer_id_unavailable(detail: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("이 기기의 뷰어 ID를 확인하지 못했습니다: {detail}"),
        Lang::En => format!("Could not determine this device's viewer ID: {detail}"),
    }
}

pub fn remote_viewer_id_timed_out(secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("{secs}초 안에 끝나지 않았습니다"),
        Lang::En => format!("did not finish within {secs} s"),
    }
}

pub fn remote_saved_host_unusable(detail: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("저장된 PC의 주소를 쓸 수 없습니다 — 삭제하고 호스트 주소를 다시 추가하세요({detail})"),
        Lang::En => format!("The saved PC's address is not usable — delete it and add the host address again ({detail})"),
    }
}

// ── 뷰어 창 · 뷰어 net 프로세스(remote_viewer_link.rs — 내가 다른 PC 에 접속) ──

pub fn remote_viewer_display_window_title(host_name: &str, display_number: u32) -> String {
    match lang() {
        Lang::Ko => format!("원격 — {host_name} · 모니터 {display_number}"),
        Lang::En => format!("Remote — {host_name} · display {display_number}"),
    }
}

pub fn remote_viewer_display_windows_full(max: u8) -> String {
    match lang() {
        Lang::Ko => format!("모니터 창은 {max}개까지 열 수 있습니다 — 열린 창 하나를 닫고 다시 시도하세요"),
        Lang::En => format!("Up to {max} display windows can be open — close one and try again"),
    }
}

pub fn remote_viewer_display_window_gone() -> &'static str {
    match lang() {
        Lang::Ko => "이 모니터 창의 연결이 이미 끝났습니다",
        Lang::En => "The connection behind this display window has already ended",
    }
}

pub fn remote_viewer_window_title(host_name: &str) -> String {
    match lang() {
        Lang::Ko => format!("원격 — {host_name}"),
        Lang::En => format!("Remote — {host_name}"),
    }
}

pub fn remote_viewer_window_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 창을 열지 못했습니다: {err}"),
        Lang::En => format!("Could not open the remote window: {err}"),
    }
}

pub fn remote_viewer_window_close_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 창을 닫지 못했습니다: {err}"),
        Lang::En => format!("Could not close the remote window: {err}"),
    }
}

pub fn remote_viewer_connect_cancelled() -> &'static str {
    match lang() {
        Lang::Ko => "원격 탭이 닫혔거나 앱이 종료되는 중이라 이 접속을 시작하지 않습니다",
        Lang::En => "The remote tab was closed or the app is shutting down — this connection is not started",
    }
}

pub fn remote_viewer_tab_not_found(session_id: u64) -> String {
    match lang() {
        Lang::Ko => format!("원격 탭이 이미 닫혔습니다 — 원격 패널에서 다시 접속하세요(세션 #{session_id})"),
        Lang::En => format!("The remote tab is already closed — connect again from the Remote panel (session #{session_id})"),
    }
}

pub fn remote_viewer_tab_not_yours(session_id: u64) -> String {
    match lang() {
        Lang::Ko => format!("다른 원격 창의 탭은 다룰 수 없습니다(세션 #{session_id})"),
        Lang::En => format!("This tab belongs to another remote window (session #{session_id})"),
    }
}

pub fn remote_viewer_command_not_allowed(command: &str) -> String {
    match lang() {
        Lang::Ko => format!("원격 창에서는 쓸 수 없는 기능입니다: {command}"),
        Lang::En => format!("This feature is not available in the remote window: {command}"),
    }
}

pub fn remote_viewer_snapshot_dialog_title() -> &'static str {
    match lang() {
        Lang::Ko => "원격 화면 저장",
        Lang::En => "Save remote screen",
    }
}

pub fn remote_viewer_snapshot_filter() -> &'static str {
    match lang() {
        Lang::Ko => "PNG 이미지",
        Lang::En => "PNG image",
    }
}

pub fn remote_viewer_snapshot_not_png() -> &'static str {
    match lang() {
        Lang::Ko => "PNG 이미지가 아니라 저장하지 않았습니다",
        Lang::En => "Not saved: the data is not a PNG image",
    }
}

pub fn remote_viewer_snapshot_too_large(bytes: usize, max_bytes: usize) -> String {
    match lang() {
        Lang::Ko => format!("이미지가 너무 커서 저장하지 않았습니다 ({bytes}바이트, 최대 {max_bytes}바이트)"),
        Lang::En => format!("Not saved: the image is too large ({bytes} bytes, max {max_bytes} bytes)"),
    }
}

pub fn remote_viewer_snapshot_busy() -> &'static str {
    match lang() {
        Lang::Ko => "저장 창이 이미 열려 있습니다",
        Lang::En => "A save dialog is already open",
    }
}

pub fn remote_viewer_snapshot_write_failed(path: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 화면을 저장하지 못했습니다 ({path}): {err}"),
        Lang::En => format!("Could not save the remote screen ({path}): {err}"),
    }
}

pub fn remote_viewer_connect_wrong_window() -> &'static str {
    match lang() {
        Lang::Ko => "원격 접속은 원격 창에서만 시작할 수 있습니다",
        Lang::En => "A remote connection can only be started from the remote window",
    }
}

pub fn remote_viewer_not_connected() -> &'static str {
    match lang() {
        Lang::Ko => "원격 PC에 연결돼 있지 않습니다",
        Lang::En => "Not connected to a remote PC",
    }
}

pub fn remote_viewer_net_spawn_failed(path: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 프로세스를 시작하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not start the remote connection process ({path}): {err}"),
    }
}

pub fn remote_viewer_net_version_mismatch(theirs: &str, ours: &str) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 프로세스의 버전({theirs})이 앱({ours})과 다릅니다 — 앱을 다시 설치하세요"),
        Lang::En => format!("The remote connection process is version {theirs} but the app is {ours} — reinstall the app"),
    }
}

pub fn remote_viewer_net_no_handshake(secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 프로세스가 {secs}초 안에 시작을 알리지 않았습니다"),
        Lang::En => format!("The remote connection process did not report ready within {secs} s"),
    }
}

pub fn remote_viewer_net_bad_handshake(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 접속 프로세스와 첫 메시지를 주고받지 못했습니다: {err}"),
        Lang::En => format!("Could not exchange the first message with the remote connection process: {err}"),
    }
}

pub fn remote_viewer_net_exited() -> &'static str {
    match lang() {
        Lang::Ko => "원격 접속 프로세스가 접속을 시작하기 전에 종료됐습니다",
        Lang::En => "The remote connection process exited before the connection started",
    }
}

pub fn remote_viewer_net_not_reading() -> &'static str {
    match lang() {
        Lang::Ko => "원격 접속 프로세스가 응답하지 않아 요청을 보내지 못했습니다",
        Lang::En => "The remote connection process is not responding — the request was not sent",
    }
}

// ── 파일 창(원격 데스크톱 파일 전송 — DOCS/remote-file-transfer-design.md) ──

pub fn remote_viewer_files_session_ended() -> &'static str {
    match lang() {
        Lang::Ko => "원격 세션이 끝났습니다",
        Lang::En => "The remote session has ended",
    }
}

pub fn remote_viewer_files_not_allowed() -> &'static str {
    match lang() {
        Lang::Ko => "이 원격 세션에서는 파일을 주고받을 수 없습니다 — 제어 권한으로 접속한 세션에서만 됩니다",
        Lang::En => "Files can't be exchanged in this remote session — only in a session connected with control",
    }
}

// ── 승인 요청 OS 알림(§5.4 — 앱이 뒤에 있을 때) ──────────────────────────────

pub fn remote_approval_notification_title() -> &'static str {
    match lang() {
        Lang::Ko => "원격 접속 요청",
        Lang::En => "Remote connection request",
    }
}

pub fn remote_approval_notification_body(device_name: &str) -> String {
    match lang() {
        Lang::Ko => format!("\"{device_name}\" 기기가 이 PC에 접속을 요청합니다 — Gitpervisor 창에서 허용하거나 거절하세요"),
        Lang::En => format!("The device \"{device_name}\" asks to connect to this PC — allow or reject it in the Gitpervisor window"),
    }
}

// ── macOS: 뷰어 창이 앞에 있는 동안의 단축키 없는 앱 메뉴(remote_viewer_menu.rs) ─────────────

pub fn remote_viewer_menu_hide() -> &'static str {
    match lang() {
        Lang::Ko => "Gitpervisor 가리기",
        Lang::En => "Hide Gitpervisor",
    }
}

pub fn remote_viewer_menu_quit() -> &'static str {
    match lang() {
        Lang::Ko => "Gitpervisor 종료",
        Lang::En => "Quit Gitpervisor",
    }
}

pub fn remote_viewer_menu_window() -> &'static str {
    match lang() {
        Lang::Ko => "윈도우",
        Lang::En => "Window",
    }
}

pub fn remote_viewer_menu_minimize() -> &'static str {
    match lang() {
        Lang::Ko => "최소화",
        Lang::En => "Minimize",
    }
}

pub fn remote_viewer_menu_close_window() -> &'static str {
    match lang() {
        Lang::Ko => "창 닫기",
        Lang::En => "Close Window",
    }
}

pub fn remote_panic_stop_register_failed() -> &'static str {
    match lang() {
        Lang::Ko => "Ctrl+Alt+Shift+F12 를 다른 프로그램이 쓰고 있어 원격 접속 긴급 끊기 단축키를 등록하지 못했습니다 — 원격 패널의 [끊기]를 쓰세요",
        Lang::En => "Could not register the remote session emergency disconnect shortcut — another program is using Ctrl+Alt+Shift+F12. Use [Disconnect] in the remote panel.",
    }
}

pub fn remote_host_file_audit_read_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("파일 기록을 읽지 못했습니다({path}): {e}"),
        Lang::En => format!("Could not read the file history ({path}): {e}"),
    }
}

// ── Cisco OpenH264 코덱 받기(remote_openh264_codec.rs) ─────────────────────────

pub fn remote_openh264_no_binary_for_this_pc() -> &'static str {
    match lang() {
        Lang::Ko => "Cisco 가 이 운영체제 · CPU 용 OpenH264 를 배포하지 않습니다",
        Lang::En => "Cisco does not publish OpenH264 for this operating system and CPU",
    }
}

pub fn remote_openh264_turned_off() -> &'static str {
    match lang() {
        Lang::Ko => "설정 › 원격에서 OpenH264 코덱 받기가 꺼져 있습니다",
        Lang::En => "Downloading the OpenH264 codec is turned off in Settings › Remote",
    }
}

pub fn remote_openh264_folder_unusable(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("OpenH264 코덱을 둘 폴더를 찾지 못했습니다: {err}"),
        Lang::En => format!("Could not find the folder for the OpenH264 codec: {err}"),
    }
}

pub fn remote_openh264_download_failed(url: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("OpenH264 코덱을 받지 못했습니다({url}): {err}"),
        Lang::En => format!("Could not download the OpenH264 codec ({url}): {err}"),
    }
}

pub fn remote_openh264_too_large(what: impl Display, limit_bytes: u64) -> String {
    match lang() {
        Lang::Ko => format!("OpenH264 코덱 파일이 상한({limit_bytes} 바이트)보다 커서 받지 않았습니다: {what}"),
        Lang::En => format!("The OpenH264 codec file is larger than the limit ({limit_bytes} bytes) and was not used: {what}"),
    }
}

pub fn remote_openh264_unpack_failed(url: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("받은 OpenH264 코덱의 압축을 풀지 못했습니다({url}): {err}"),
        Lang::En => format!("Could not unpack the downloaded OpenH264 codec ({url}): {err}"),
    }
}

pub fn remote_openh264_hash_mismatch(url: impl Display, got: impl Display, expected: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("받은 OpenH264 코덱이 Cisco 가 배포한 파일과 다릅니다 — 쓰지 않았습니다({url}): SHA-256 {got}, 기대 {expected}"),
        Lang::En => format!("The downloaded OpenH264 codec is not the file Cisco published and was not used ({url}): SHA-256 {got}, expected {expected}"),
    }
}

pub fn remote_openh264_import_read_failed(path: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("OpenH264 코덱 파일을 읽지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not read the OpenH264 codec file ({path}): {err}"),
    }
}

pub fn remote_openh264_import_not_a_file(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("파일이 아닙니다 — Cisco 에서 받은 OpenH264 코덱 파일을 고르세요: {path}"),
        Lang::En => format!("Not a file — choose the OpenH264 codec file downloaded from Cisco: {path}"),
    }
}

pub fn remote_openh264_import_unpack_failed(path: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("고른 OpenH264 코덱 파일의 압축을 풀지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not unpack the chosen OpenH264 codec file ({path}): {err}"),
    }
}

/// 다른 OS · CPU 용 Cisco 파일을 고른 경우가 대부분이다 — 이 PC 가 받아야 할 주소(곧 파일 이름)를 같이 보인다.
pub fn remote_openh264_import_hash_mismatch(path: impl Display, expected_url: impl Display, got: impl Display, expected: impl Display) -> String {
    match lang() {
        Lang::Ko => format!(
            "고른 파일이 이 PC 용 Cisco OpenH264 코덱이 아닙니다 — 쓰지 않았습니다({path}). 이 PC 에는 {expected_url} 파일이 필요합니다: SHA-256 {got}, 기대 {expected}"
        ),
        Lang::En => format!(
            "The chosen file is not the Cisco OpenH264 codec for this PC and was not used ({path}). This PC needs {expected_url}: SHA-256 {got}, expected {expected}"
        ),
    }
}

pub fn remote_openh264_install_failed(path: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("OpenH264 코덱을 저장하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not save the OpenH264 codec ({path}): {err}"),
    }
}
