//! 양쪽 창 파일 매니저(file_manager/ · commands/file_manager.rs · ssh/ssh_sftp.rs) 문구 — 창 가드 · 이 PC 파일 ·
//! SFTP 원격 · 전송. 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4).
//! 설계 DOCS/file-manager-design.md. 용어는 프런트 `src/i18n/text-file-manager.ts` 와 같다.

use super::{lang, Lang};
use std::fmt::Display;

// ── 창 · 연결 ───────────────────────────────────────────────────────────────

pub fn fm_window_not_allowed(label: &str) -> String {
    match lang() {
        Lang::Ko => format!("파일 매니저 창에서만 쓸 수 있는 기능입니다: {label}"),
        Lang::En => format!("This is only available in a file manager window: {label}"),
    }
}

pub fn fm_rd_info_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격 PC 의 파일 정보를 받지 못했습니다: {err}"),
        Lang::En => format!("Could not get file information from the remote PC: {err}"),
    }
}

pub fn fm_rd_reply_unexpected() -> &'static str {
    match lang() {
        Lang::Ko => "원격 PC 가 파일 요청에 맞지 않는 답을 보냈습니다",
        Lang::En => "The remote PC answered a file request with an unexpected reply",
    }
}

pub fn fm_remote_roots_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("원격의 드라이브 목록을 읽지 못했습니다: {err}"),
        Lang::En => format!("Could not read the drive list of the remote: {err}"),
    }
}

pub fn fm_remote_not_connected() -> &'static str {
    match lang() {
        Lang::Ko => "원격에 연결되어 있지 않습니다 — 다시 연결하세요",
        Lang::En => "Not connected to the remote — reconnect",
    }
}

pub fn fm_connect_cancelled() -> &'static str {
    match lang() {
        Lang::Ko => "접속을 취소했습니다",
        Lang::En => "Connection cancelled",
    }
}

pub fn fm_prompt_not_yours() -> &'static str {
    match lang() {
        Lang::Ko => "다른 창의 질문에는 답할 수 없습니다",
        Lang::En => "This question belongs to another window",
    }
}

pub fn fm_sftp_unavailable(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("서버가 SFTP 를 열어 주지 않았습니다: {err}"),
        Lang::En => format!("The server did not start SFTP: {err}"),
    }
}

pub fn fm_sftp_home_failed(err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("서버의 홈 폴더를 알 수 없습니다: {err}"),
        Lang::En => format!("Could not find the home folder on the server: {err}"),
    }
}

// ── 이 PC · 원격 파일 ────────────────────────────────────────────────────────

pub fn fm_local_home_not_found() -> &'static str {
    match lang() {
        Lang::Ko => "홈 폴더를 찾을 수 없습니다",
        Lang::En => "The home folder was not found",
    }
}

pub fn fm_path_not_absolute(path: &str) -> String {
    match lang() {
        Lang::Ko => format!("절대 경로가 아닙니다: {path}"),
        Lang::En => format!("Not an absolute path: {path}"),
    }
}

pub fn fm_list_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("폴더를 읽지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not read the folder ({path}): {err}"),
    }
}

pub fn fm_mkdir_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("폴더를 만들지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not create the folder ({path}): {err}"),
    }
}

pub fn fm_rename_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("이름을 바꾸지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not rename ({path}): {err}"),
    }
}

pub fn fm_delete_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("삭제하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not delete ({path}): {err}"),
    }
}

pub fn fm_name_exists(path: &str) -> String {
    match lang() {
        Lang::Ko => format!("같은 이름이 이미 있습니다: {path}"),
        Lang::En => format!("An item with the same name already exists: {path}"),
    }
}

// ── zip 묶기(이 PC · 폴더 창) ────────────────────────────────────────────────

pub fn fm_zip_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("압축하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not compress ({path}): {err}"),
    }
}

pub fn fm_zip_mixed_folders() -> &'static str {
    match lang() {
        Lang::Ko => "같은 폴더에 있는 항목만 함께 압축할 수 있습니다",
        Lang::En => "Only items in the same folder can be compressed together",
    }
}

// ── zip 풀기(이 PC) ──────────────────────────────────────────────────────────

pub fn fm_unzip_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("압축을 풀지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not extract ({path}): {err}"),
    }
}

/// 항목 이름이 풀 폴더 밖을 가리키거나(`..`·절대 경로·드라이브) 이 PC 에 만들 수 없는 이름이다 — 하나라도 있으면 전체를 풀지 않는다.
pub fn fm_unzip_entry_unsafe(name: &str) -> String {
    match lang() {
        Lang::Ko => format!("폴더 밖을 가리키거나 이 PC 에 만들 수 없는 이름이 들어 있습니다: {name}"),
        Lang::En => format!("The archive has a name that points outside the folder or can't be created on this PC: {name}"),
    }
}

pub fn fm_unzip_entry_symlink(name: &str) -> String {
    match lang() {
        Lang::Ko => format!("심볼릭 링크가 들어 있어 풀지 않았습니다: {name}"),
        Lang::En => format!("The archive has a symbolic link, so it was not extracted: {name}"),
    }
}

pub fn fm_unzip_entry_failed(name: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("항목을 풀지 못했습니다({name}): {err}"),
        Lang::En => format!("Could not extract an item ({name}): {err}"),
    }
}

// ── 전송 ────────────────────────────────────────────────────────────────────

pub fn fm_transfer_busy() -> &'static str {
    match lang() {
        Lang::Ko => "이 창에서 전송이 이미 진행 중입니다 — 끝난 뒤에 다시 시도하세요",
        Lang::En => "A transfer is already running in this window — try again when it finishes",
    }
}

pub fn fm_transfer_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("진행 중인 전송이 아닙니다: {id}"),
        Lang::En => format!("No such transfer in progress: {id}"),
    }
}

pub fn fm_walk_too_many(max: usize) -> String {
    match lang() {
        Lang::Ko => format!("항목이 {max}개를 넘어 전송을 시작하지 않았습니다 — 더 작은 폴더로 나눠 보내세요"),
        Lang::En => format!("More than {max} items, so the transfer did not start — send smaller folders"),
    }
}

/// 받기: 원격이 준 이름이 경로 조각 하나가 아니거나 이 PC 가 쓸 수 없는 이름(`..`·`a/b`·`CON` …).
pub fn fm_name_not_creatable_here() -> &'static str {
    match lang() {
        Lang::Ko => "이 PC 에 만들 수 없는 이름입니다",
        Lang::En => "This name can't be created on this PC",
    }
}

pub fn fm_name_not_creatable_remote() -> &'static str {
    match lang() {
        Lang::Ko => "원격에 만들 수 없는 이름입니다",
        Lang::En => "This name can't be created on the remote",
    }
}

pub fn fm_read_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("읽지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not read ({path}): {err}"),
    }
}

pub fn fm_write_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("쓰지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not write ({path}): {err}"),
    }
}

pub fn fm_finish_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("받은 파일을 제 이름으로 옮기지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not move the received file to its name ({path}): {err}"),
    }
}

pub fn fm_check_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("받는 쪽을 확인하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not check the destination ({path}): {err}"),
    }
}

/// 원격 데스크톱 받기 · 보내기를 뷰어 net 이 실패로 끝냈다 — `err` 는 뷰어 net(또는 호스트)이 준 사유 문구.
pub fn fm_rd_transfer_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("전송하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not transfer ({path}): {err}"),
    }
}

/// 원격 데스크톱 호스트(또는 뷰어 net)가 권한 거부로 끝냈을 때 사유 뒤에 붙인다 — OS 문구("액세스가 거부되었습니다")만으로는 왜 막혔는지 모른다.
pub fn fm_permission_denied_hint() -> &'static str {
    match lang() {
        Lang::Ko => "관리자 권한이 필요한 위치일 수 있습니다 — 내 사용자 폴더(바탕 화면 · 다운로드 등)를 쓰세요",
        Lang::En => "This location may need administrator rights — use a folder in your user profile (Desktop, Downloads, …)",
    }
}

pub fn fm_zip_ssh_unsupported() -> &'static str {
    match lang() {
        Lang::Ko => "zip 으로 압축은 원격 데스크톱 원격에서만 됩니다 — SSH 원격은 지원하지 않습니다",
        Lang::En => "Compressing to zip works only on a remote desktop remote — SSH remotes are not supported",
    }
}

pub fn fm_zip_nothing_selected() -> &'static str {
    match lang() {
        Lang::Ko => "압축할 항목을 고르세요",
        Lang::En => "Select the items to compress",
    }
}

/// 원격 데스크톱 호스트가 zip 을 실패로 끝냈다 — `err` 는 뷰어 net(또는 호스트)이 준 사유 문구.
pub fn fm_rd_zip_failed(path: &str, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("zip 으로 압축하지 못했습니다({path}): {err}"),
        Lang::En => format!("Could not compress to zip ({path}): {err}"),
    }
}
