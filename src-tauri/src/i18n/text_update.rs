//! 업데이트 적용(update_apply.rs) 문구 — 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4).
//! 한 플랫폼에서만 부르는 문구는 호출처와 같은 `#[cfg]`를 단다.

#[cfg(windows)]
use std::fmt::Display;

use super::{lang, Lang};

pub fn update_refused_in_dev_build() -> &'static str {
    match lang() {
        Lang::Ko => "개발 빌드에서는 업데이트를 설치하지 않습니다 — 설치본이 덮어써집니다",
        Lang::En => "Development builds do not install updates — it would overwrite the installed app",
    }
}

#[cfg(not(windows))]
pub fn update_installer_windows_only() -> &'static str {
    match lang() {
        Lang::Ko => "이 업데이트 경로는 Windows 전용입니다",
        Lang::En => "This update path is Windows-only",
    }
}

#[cfg(windows)]
pub fn update_check_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("업데이트 확인 실패: {err}"),
        Lang::En => format!("Update check failed: {err}"),
    }
}

#[cfg(windows)]
pub fn update_not_available() -> &'static str {
    match lang() {
        Lang::Ko => "설치할 새 버전이 없습니다",
        Lang::En => "No new version to install",
    }
}

#[cfg(windows)]
pub fn update_download_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("업데이트 내려받기 실패: {err}"),
        Lang::En => format!("Failed to download the update: {err}"),
    }
}

#[cfg(windows)]
pub fn update_installer_write_failed(path: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("설치 파일을 쓰지 못했습니다 ({path}): {err}"),
        Lang::En => format!("Failed to write the installer ({path}): {err}"),
    }
}

#[cfg(windows)]
pub fn update_installer_cancelled() -> &'static str {
    match lang() {
        Lang::Ko => "업데이트가 취소됐습니다 — 앱은 그대로 실행 중입니다",
        Lang::En => "Update cancelled — the app is still running",
    }
}

#[cfg(windows)]
pub fn update_installer_launch_failed(path: impl Display, err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("설치 프로그램을 실행하지 못했습니다 ({path}): {err}"),
        Lang::En => format!("Failed to start the installer ({path}): {err}"),
    }
}

#[cfg(windows)]
pub fn update_installer_no_process(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("설치 프로그램이 시작됐는지 확인할 수 없습니다 ({path}) — 앱을 끄지 않았습니다"),
        Lang::En => format!("Could not confirm the installer started ({path}) — the app was left running"),
    }
}

#[cfg(windows)]
pub fn update_silent_path_check_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("권한 창 없는 업데이트를 쓸 수 있는지 확인하지 못했습니다: {err}"),
        Lang::En => format!("Could not check whether updates can install without a permission prompt: {err}"),
    }
}

#[cfg(windows)]
pub fn update_request_dir_unavailable() -> &'static str {
    match lang() {
        Lang::Ko => "업데이트 요청 폴더(앱 로컬 데이터)를 찾지 못했습니다",
        Lang::En => "Could not locate the update request folder (app local data)",
    }
}

#[cfg(windows)]
pub fn update_silent_outside_program_files() -> &'static str {
    match lang() {
        Lang::Ko => "권한 창 없이 설치하지 못했습니다 — 앱이 Program Files 아래에 설치돼 있지 않습니다",
        Lang::En => "Couldn't install without a permission prompt — the app is not installed under Program Files",
    }
}

#[cfg(windows)]
pub fn update_silent_task_run_failed(err: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("권한 창 없이 설치하지 못했습니다 — 업데이트 예약 작업을 실행하지 못했습니다: {err}"),
        Lang::En => format!("Couldn't install without a permission prompt — failed to run the update scheduled task: {err}"),
    }
}

#[cfg(windows)]
pub fn update_silent_helper_rejected(reason: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("권한 창 없이 설치하지 못했습니다 — 업데이트 도우미가 설치를 거절했습니다 (사유: {reason})"),
        Lang::En => format!("Couldn't install without a permission prompt — the update helper refused the installer (reason: {reason})"),
    }
}

#[cfg(windows)]
pub fn update_silent_no_response(secs: u64) -> String {
    match lang() {
        Lang::Ko => format!("권한 창 없이 설치하지 못했습니다 — 업데이트 도우미가 {secs}초 안에 응답하지 않았습니다"),
        Lang::En => format!("Couldn't install without a permission prompt — the update helper did not respond within {secs} seconds"),
    }
}
