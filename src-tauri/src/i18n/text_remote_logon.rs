//! 로그온 화면 원격 접속(remote_logon_access.rs — DOCS/remote-logon-screen-design.md §3.2 · §5) 문구 — 승격 단계의 확인 창과,
//! 승격 단계가 종료 코드로만 알린 실패를 GUI 가 문장으로 바꾼 것. 문구 하나 = 함수 하나(DOCS/i18n-design.md §4.4).
//! 용어는 `text_remote` · 프런트 `src/i18n/text-remote.ts` 와 같다("로그아웃 상태에서도 접속").

use super::{lang, Lang};
use std::fmt::Display;

// ── 승격 단계의 확인 창(Win32 메시지 상자) ─────────────────────────────────

pub fn remote_logon_confirm_title() -> &'static str {
    match lang() {
        Lang::Ko => "Gitpervisor — 로그아웃 상태에서도 접속",
        Lang::En => "Gitpervisor — Access while signed out",
    }
}

/// 설계서 §3.2 의 고정 문구 — 이 창이 사용자가 기기 목록을 보고 고르는 유일한 자리다.
pub fn remote_logon_confirm_intro() -> &'static str {
    match lang() {
        Lang::Ko => "이 기기들은 이 PC에 아무도 로그인하지 않았을 때 로그인 화면을 보고 조작할 수 있습니다:",
        Lang::En => "These devices will be able to see and control the sign-in screen while no one is signed in to this PC:",
    }
}

/// 다른 사용자가 켜 둔 사본을 이번 사용자의 것으로 바꿀 때(§3.3 다중 사용자).
pub fn remote_logon_confirm_owner_change() -> &'static str {
    match lang() {
        Lang::Ko => "이 PC의 다른 사용자가 켜 둔 로그아웃 상태 접속 설정은 지워지고 이 설정으로 바뀝니다.",
        Lang::En => "The access-while-signed-out setting another user of this PC turned on will be removed and replaced with this one.",
    }
}

pub fn remote_logon_confirm_question() -> &'static str {
    match lang() {
        Lang::Ko => "계속할까요?",
        Lang::En => "Continue?",
    }
}

// ── 승격 단계의 종료 코드(RemoteLogonAccessExit) ───────────────────────────

pub fn remote_logon_access_not_elevated() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 설정이 관리자 권한으로 실행되지 않았습니다",
        Lang::En => "The access-while-signed-out setup did not run with administrator rights",
    }
}

pub fn remote_logon_access_agent_missing() -> &'static str {
    match lang() {
        Lang::Ko => "설치 폴더에 원격 접속 구성 요소(gitpervisor-remote-agent.exe)가 없습니다 — 앱을 다시 설치하세요",
        Lang::En => "The remote access component (gitpervisor-remote-agent.exe) is missing from the install folder — reinstall the app",
    }
}

/// dev 빌드 · Program Files 밖에 놓인 실행 파일 — 서비스는 설치본으로만 등록한다(§5.3).
pub fn remote_logon_access_outside_program_files() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속은 Program Files 에 설치된 Gitpervisor 에서만 켜고 끌 수 있습니다",
        Lang::En => "Access while signed out can only be turned on or off from Gitpervisor installed under Program Files",
    }
}

pub fn remote_logon_access_bad_arguments() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 설정 요청의 형식이 맞지 않습니다",
        Lang::En => "The access-while-signed-out request was malformed",
    }
}

pub fn remote_logon_access_owner_unverified() -> &'static str {
    match lang() {
        Lang::Ko => "요청한 Gitpervisor 창의 사용자를 확인하지 못했습니다 — 앱을 다시 실행한 뒤 시도하세요",
        Lang::En => "Could not verify the user of the Gitpervisor window that asked — restart the app and try again",
    }
}

pub fn remote_logon_access_profile_unavailable() -> &'static str {
    match lang() {
        Lang::Ko => "사용자 프로필의 앱 데이터 폴더를 찾지 못했습니다",
        Lang::En => "Could not find the app data folder in the user profile",
    }
}

pub fn remote_logon_access_host_config_unreadable() -> &'static str {
    match lang() {
        Lang::Ko => "원격 접속 받기 설정(host.json)을 읽지 못했습니다 — 링크 · 너무 큰 파일 · 깨진 파일은 쓰지 않습니다",
        Lang::En => "Could not read the remote access receiving settings (host.json) — links, oversized files and broken files are not used",
    }
}

pub fn remote_logon_access_host_key_unreadable() -> &'static str {
    match lang() {
        Lang::Ko => "이 PC의 원격 접속 키(host.key)를 읽지 못했습니다 — 원격 접속 받기를 한 번 켠 뒤 다시 시도하세요",
        Lang::En => "Could not read this PC's remote access key (host.key) — turn on receiving remote access once and try again",
    }
}

pub fn remote_logon_access_no_logon_peers() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태에서도 접속을 켠 기기가 없습니다 — 승인 없이 바로 접속 · 제어 허용인 기기에서 먼저 켜세요",
        Lang::En => "No device has access while signed out turned on — turn it on first for a device that connects without approval and may control",
    }
}

pub fn remote_logon_access_declined() -> &'static str {
    match lang() {
        Lang::Ko => "확인 창에서 취소했습니다 — 아무것도 바꾸지 않았습니다",
        Lang::En => "Cancelled in the confirmation window — nothing was changed",
    }
}

pub fn remote_logon_access_store_write_failed() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 설정을 %ProgramData%\\Gitpervisor\\remote-logon 에 쓰지 못했습니다",
        Lang::En => "Could not write the access-while-signed-out settings to %ProgramData%\\Gitpervisor\\remote-logon",
    }
}

pub fn remote_logon_access_store_delete_failed() -> &'static str {
    match lang() {
        Lang::Ko => "%ProgramData%\\Gitpervisor\\remote-logon 의 사본을 지우지 못했습니다",
        Lang::En => "Could not delete the copy in %ProgramData%\\Gitpervisor\\remote-logon",
    }
}

pub fn remote_logon_access_event_source_failed() -> &'static str {
    match lang() {
        Lang::Ko => "Windows 이벤트 로그 원본(GitpervisorRemoteLogon)을 등록하거나 지우지 못했습니다",
        Lang::En => "Could not register or remove the Windows event log source (GitpervisorRemoteLogon)",
    }
}

pub fn remote_logon_access_service_manager_failed() -> &'static str {
    match lang() {
        Lang::Ko => "Windows 서비스 관리자에 연결하지 못했습니다",
        Lang::En => "Could not connect to the Windows service manager",
    }
}

pub fn remote_logon_access_service_missing() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 서비스가 등록돼 있지 않습니다 — 다시 켜세요",
        Lang::En => "The access-while-signed-out service is not registered — turn it on again",
    }
}

/// 무서명 빌드라 백신이 서비스를 막을 수 있다(설계서 §6 백신 줄 · Q9).
pub fn remote_logon_access_service_create_failed() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 서비스를 등록하지 못했습니다 — 백신이 막았다면 예외에 추가하거나 끄세요",
        Lang::En => "Could not register the access-while-signed-out service — if antivirus blocked it, add an exception or turn it off",
    }
}

pub fn remote_logon_access_service_configure_failed() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 서비스의 설정(시작 유형 · 실패 동작 · 권한)을 맞추지 못했습니다",
        Lang::En => "Could not set up the access-while-signed-out service (start type, failure actions, permissions)",
    }
}

pub fn remote_logon_access_service_start_failed() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 서비스를 시작하거나 설정을 다시 읽히지 못했습니다 — 백신이 막았다면 예외에 추가하거나 끄세요",
        Lang::En => "Could not start the access-while-signed-out service or make it reload — if antivirus blocked it, add an exception or turn it off",
    }
}

pub fn remote_logon_access_service_stop_failed() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 서비스를 멈추지 못했습니다",
        Lang::En => "Could not stop the access-while-signed-out service",
    }
}

pub fn remote_logon_access_service_delete_failed() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 서비스를 지우지 못했습니다",
        Lang::En => "Could not remove the access-while-signed-out service",
    }
}

/// 이 판이 모르는 종료 코드 — 승격 단계가 패닉했거나(101) 강제로 끝났다.
pub fn remote_logon_access_unknown_exit(code: i64) -> String {
    match lang() {
        Lang::Ko => format!("로그아웃 상태 접속 설정이 실패했습니다(종료 코드 {code})"),
        Lang::En => format!("The access-while-signed-out setup failed (exit code {code})"),
    }
}

// ── GUI 쪽 ─────────────────────────────────────────────────────────────────

#[cfg_attr(windows, allow(dead_code))]
pub fn remote_logon_access_unsupported_os() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속은 아직 Windows 에서만 됩니다",
        Lang::En => "Access while signed out is only available on Windows for now",
    }
}

/// 사본의 `endpointId` 는 지금 받고 있는 호스트 net 의 주소에서 온다 — 받기가 꺼져 있으면 주소가 없다.
pub fn remote_logon_access_address_unknown() -> &'static str {
    match lang() {
        Lang::Ko => "이 PC의 원격 접속 주소를 아직 모릅니다 — 원격 접속 받기를 먼저 켜세요",
        Lang::En => "This PC's remote access address is not known yet — turn on receiving remote access first",
    }
}

pub fn remote_logon_access_status_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("로그아웃 상태 접속 서비스의 상태를 읽지 못했습니다: {err}"),
        Lang::En => format!("Could not read the state of the access-while-signed-out service: {err}"),
    }
}

// ── 임대(remote_logon_lease.rs · remote_host_link.rs — §4.4) ─────────────────

/// 호스트 net 을 띄우기 전에 서비스에서 받기를 넘겨받는 동안(최대 15초)의 상태 줄 · 그동안 기다리다 넘긴 요청의 오류.
pub fn remote_logon_lease_starting() -> &'static str {
    match lang() {
        Lang::Ko => "로그아웃 상태 접속 서비스에서 받기를 넘겨받는 중입니다(최대 15초)",
        Lang::En => "Taking over receiving from the access-while-signed-out service (up to 15 seconds)",
    }
}

/// 이 GUI 의 세션이 끊겨(빠른 사용자 전환 · RDP 닫음) net 을 내리고 받기를 서비스에 넘긴 동안의 상태 줄 · 그동안 net 을 부른 요청의 오류(§9-Q12).
pub fn remote_logon_lease_parked() -> &'static str {
    match lang() {
        Lang::Ko => "이 세션의 연결이 끊겨 원격 접속 받기를 로그아웃 상태 접속 서비스에 넘겼습니다 — 다시 연결하면 이어받습니다",
        Lang::En => "This session is disconnected, so receiving remote access was handed to the access-while-signed-out service — it is taken back when you reconnect",
    }
}
