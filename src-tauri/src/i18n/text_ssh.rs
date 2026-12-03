//! 내장 SSH(ssh/ · commands/ssh.rs) 문구 — 호스트 저장 검사 · config 가져오기 · 터미널 칸 안에서 보이는 접속 안내와 질문.
//! 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4). 설계 DOCS/ssh-manager-design.md.
//!
//! 터미널 안 문구의 줄바꿈은 `\n` 으로 적는다 — 출력할 때 `\r\n` 으로 바꾼다(ssh_terminal.rs).

use super::{lang, Lang};
use std::fmt::Display;

// ── 호스트 저장 검사(ssh_hosts.rs) ───────────────────────────────────────────

pub fn ssh_field_label() -> &'static str {
    match lang() {
        Lang::Ko => "이름",
        Lang::En => "Name",
    }
}

pub fn ssh_field_group() -> &'static str {
    match lang() {
        Lang::Ko => "그룹",
        Lang::En => "Group",
    }
}

pub fn ssh_field_host() -> &'static str {
    match lang() {
        Lang::Ko => "주소",
        Lang::En => "Address",
    }
}

pub fn ssh_field_user() -> &'static str {
    match lang() {
        Lang::Ko => "사용자",
        Lang::En => "User",
    }
}

pub fn ssh_field_identity_file() -> &'static str {
    match lang() {
        Lang::Ko => "키 파일",
        Lang::En => "Key file",
    }
}

pub fn ssh_host_field_empty(field: &str) -> String {
    match lang() {
        Lang::Ko => format!("{field}을(를) 입력하세요"),
        Lang::En => format!("Enter the {field}"),
    }
}

pub fn ssh_host_field_has_space_or_control(field: &str) -> String {
    match lang() {
        Lang::Ko => format!("{field}에 공백이나 제어 문자를 쓸 수 없습니다"),
        Lang::En => format!("The {field} can't contain spaces or control characters"),
    }
}

pub fn ssh_host_field_has_control(field: &str) -> String {
    match lang() {
        Lang::Ko => format!("{field}에 제어 문자를 쓸 수 없습니다"),
        Lang::En => format!("The {field} can't contain control characters"),
    }
}

pub fn ssh_host_field_too_long(field: &str, max: usize) -> String {
    match lang() {
        Lang::Ko => format!("{field}이(가) 너무 깁니다 — {max}바이트까지 쓸 수 있습니다"),
        Lang::En => format!("The {field} is too long — up to {max} bytes"),
    }
}

pub fn ssh_host_port_invalid() -> &'static str {
    match lang() {
        Lang::Ko => "포트는 1~65535 사이여야 합니다",
        Lang::En => "The port must be between 1 and 65535",
    }
}

pub fn ssh_host_identity_not_absolute(path: &str) -> String {
    match lang() {
        Lang::Ko => format!("키 파일은 전체 경로로 적으세요(~/ 로 시작해도 됩니다): {path}"),
        Lang::En => format!("Enter the key file as a full path (starting with ~/ is fine): {path}"),
    }
}

pub fn ssh_host_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("SSH 호스트를 찾을 수 없습니다 — 다른 창에서 지웠을 수 있습니다: {id}"),
        Lang::En => format!("SSH host not found — it may have been deleted in another window: {id}"),
    }
}

pub fn ssh_hosts_save_label() -> &'static str {
    match lang() {
        Lang::Ko => "SSH 호스트 목록",
        Lang::En => "the SSH host list",
    }
}

pub fn ssh_home_not_found() -> &'static str {
    match lang() {
        Lang::Ko => "홈 폴더를 찾을 수 없어 ~/.ssh 를 쓸 수 없습니다",
        Lang::En => "The home folder was not found, so ~/.ssh can't be used",
    }
}

pub fn ssh_config_read_failed(path: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("SSH 설정 파일을 읽지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not read the SSH config file ({path}): {err}"),
    }
}

pub fn ssh_pty_reader_taken() -> &'static str {
    match lang() {
        Lang::Ko => "SSH 세션의 출력은 한 곳에서만 읽을 수 있습니다",
        Lang::En => "The output of an SSH session can be read from only one place",
    }
}

pub fn ssh_session_ended() -> &'static str {
    match lang() {
        Lang::Ko => "SSH 세션이 이미 끝났습니다",
        Lang::En => "The SSH session has already ended",
    }
}

// ── 터미널 칸 안 접속 안내(ssh_connect.rs · ssh_terminal.rs) ─────────────────

pub fn ssh_term_connecting(label: &str, target: &str) -> String {
    match lang() {
        Lang::Ko => format!("{label} ({target}) 에 접속하는 중…\n"),
        Lang::En => format!("Connecting to {label} ({target})…\n"),
    }
}

pub fn ssh_term_ask_user(host: &str) -> String {
    match lang() {
        Lang::Ko => format!("{host} 에 접속할 사용자 이름: "),
        Lang::En => format!("User name for {host}: "),
    }
}

pub fn ssh_term_connect_failed(target: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("{target} 에 접속하지 못했습니다: {err}\n"),
        Lang::En => format!("Could not connect to {target}: {err}\n"),
    }
}

pub fn ssh_term_connect_timed_out(target: &str, secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("{target} 이(가) {secs}초 안에 응답하지 않아 접속을 멈췄습니다\n"),
        Lang::En => format!("{target} did not answer within {secs} s, so the connection was stopped\n"),
    }
}

pub fn ssh_term_hostkey_unknown(host: &str, algorithm: &str, fingerprint: &str) -> String {
    match lang() {
        Lang::Ko => format!(
            "처음 접속하는 호스트입니다: {host}\n{algorithm} 키 지문: {fingerprint}\n이 지문이 서버의 것이 맞으면 yes 를 입력하세요. 계속 접속할까요? (yes/no): "
        ),
        Lang::En => format!(
            "This host has not been connected to before: {host}\n{algorithm} key fingerprint: {fingerprint}\nType yes if this fingerprint belongs to the server. Continue connecting? (yes/no): "
        ),
    }
}

pub fn ssh_term_answer_yes_or_no() -> &'static str {
    match lang() {
        Lang::Ko => "yes 또는 no 로 답하세요: ",
        Lang::En => "Please type yes or no: ",
    }
}

pub fn ssh_term_hostkey_declined() -> &'static str {
    match lang() {
        Lang::Ko => "호스트 키를 받아들이지 않아 접속하지 않았습니다\n",
        Lang::En => "The host key was not accepted, so no connection was made\n",
    }
}

pub fn ssh_term_hostkey_learned(host: &str, path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("{host} 의 호스트 키를 알려진 호스트 목록에 추가했습니다({path})\n"),
        Lang::En => format!("Added the host key of {host} to the known hosts ({path})\n"),
    }
}

pub fn ssh_term_hostkey_learn_failed(path: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("호스트 키를 알려진 호스트 목록에 적지 못했습니다 — 다음 접속 때 다시 묻습니다({path}): {err}\n"),
        Lang::En => format!("Could not write the host key to the known hosts — you will be asked again next time ({path}): {err}\n"),
    }
}

pub fn ssh_term_hostkey_changed(host: &str, path: &dyn Display, line: usize, algorithm: &str, fingerprint: &str) -> String {
    match lang() {
        Lang::Ko => format!(
            "경고: {host} 의 호스트 키가 바뀌었습니다!\n누군가 중간에서 접속을 가로채고 있을 수 있습니다(중간자 공격). 서버 키가 정말 바뀌었을 수도 있습니다.\n서버가 보낸 {algorithm} 키 지문: {fingerprint}\n기록된 키: {path} 의 {line}번째 줄\n접속하지 않습니다. 서버 관리자에게 키가 바뀐 것을 확인한 뒤 그 줄을 지우고 다시 접속하세요.\n"
        ),
        Lang::En => format!(
            "WARNING: the host key of {host} has changed!\nSomeone could be intercepting the connection (a man-in-the-middle attack). The server key may also really have changed.\n{algorithm} key fingerprint sent by the server: {fingerprint}\nRecorded key: line {line} of {path}\nNot connecting. Confirm the key change with the server administrator, then delete that line and connect again.\n"
        ),
    }
}

pub fn ssh_term_known_hosts_unreadable(path: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("알려진 호스트 목록을 읽지 못해 접속하지 않습니다({path}): {err}\n"),
        Lang::En => format!("Could not read the known hosts, so no connection was made ({path}): {err}\n"),
    }
}

pub fn ssh_term_passphrase_prompt(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("키 {path} 의 패스프레이즈(건너뛰려면 Enter): "),
        Lang::En => format!("Passphrase for key {path} (Enter to skip): "),
    }
}

pub fn ssh_term_passphrase_wrong() -> &'static str {
    match lang() {
        Lang::Ko => "패스프레이즈가 맞지 않습니다\n",
        Lang::En => "Wrong passphrase\n",
    }
}

pub fn ssh_term_key_unreadable(path: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("키 파일을 쓸 수 없어 건너뜁니다({path}): {err}\n"),
        Lang::En => format!("Skipping a key file that can't be used ({path}): {err}\n"),
    }
}

pub fn ssh_term_password_prompt(user: &str, host: &str) -> String {
    match lang() {
        Lang::Ko => format!("{user}@{host} 의 비밀번호: "),
        Lang::En => format!("{user}@{host}'s password: "),
    }
}

pub fn ssh_term_password_denied() -> &'static str {
    match lang() {
        Lang::Ko => "비밀번호가 맞지 않습니다. 다시 입력하세요.\n",
        Lang::En => "Permission denied, please try again.\n",
    }
}

// ── 키체인에 저장된 비밀(S3, ssh_secrets.rs) ───────────────────────────────────

pub fn ssh_term_password_stored_used() -> &'static str {
    match lang() {
        Lang::Ko => "저장된 비밀번호로 인증했습니다\n",
        Lang::En => "Signed in with the saved password\n",
    }
}

pub fn ssh_term_password_stored_wrong() -> &'static str {
    match lang() {
        Lang::Ko => "저장된 비밀번호가 맞지 않아 지웠습니다\n",
        Lang::En => "The saved password was rejected and has been removed\n",
    }
}

pub fn ssh_term_passphrase_stored_used() -> &'static str {
    match lang() {
        Lang::Ko => "저장된 패스프레이즈로 키를 풀었습니다\n",
        Lang::En => "Unlocked the key with the saved passphrase\n",
    }
}

pub fn ssh_term_passphrase_stored_wrong() -> &'static str {
    match lang() {
        Lang::Ko => "저장된 패스프레이즈가 맞지 않아 지웠습니다\n",
        Lang::En => "The saved passphrase was wrong and has been removed\n",
    }
}

pub fn ssh_term_stored_secret_forget_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("저장된 값이 맞지 않는데 키체인에서 지우지 못했습니다: {err}\n"),
        Lang::En => format!("The saved value was wrong but couldn't be removed from the keychain: {err}\n"),
    }
}

pub fn ssh_secret_empty() -> &'static str {
    match lang() {
        Lang::Ko => "빈 값은 저장할 수 없습니다",
        Lang::En => "An empty value can't be saved",
    }
}

pub fn ssh_secret_save_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("키체인에 저장하지 못했습니다: {err}"),
        Lang::En => format!("Couldn't save to the keychain: {err}"),
    }
}

pub fn ssh_secret_delete_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("키체인에서 지우지 못했습니다: {err}"),
        Lang::En => format!("Couldn't remove from the keychain: {err}"),
    }
}

pub fn ssh_term_auth_failed(methods: &str) -> String {
    match lang() {
        Lang::Ko => format!("인증에 실패했습니다 — 서버가 받는 방식: {methods}\n"),
        Lang::En => format!("Authentication failed — methods the server accepts: {methods}\n"),
    }
}

pub fn ssh_term_cancelled() -> &'static str {
    match lang() {
        Lang::Ko => "접속을 취소했습니다\n",
        Lang::En => "Connection cancelled\n",
    }
}

pub fn ssh_term_session_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("SSH 세션을 열지 못했습니다: {err}\n"),
        Lang::En => format!("Could not open the SSH session: {err}\n"),
    }
}

pub fn ssh_term_connection_lost(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("SSH 연결이 끊겼습니다: {err}\n"),
        Lang::En => format!("The SSH connection was lost: {err}\n"),
    }
}
