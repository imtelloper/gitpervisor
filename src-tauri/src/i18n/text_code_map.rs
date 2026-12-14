//! 코드 지도(commands/code_map.rs) 문구 — 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4).

use std::fmt::Display;

use super::{lang, Lang};

pub fn code_map_not_a_git_repository(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("git 저장소가 아닙니다: {path}"),
        Lang::En => format!("Not a git repository: {path}"),
    }
}

pub fn code_map_project_folder_missing(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("프로젝트 폴더가 없습니다: {path}"),
        Lang::En => format!("The project folder is missing: {path}"),
    }
}

pub fn code_map_task_failed(e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("코드 지도 만들기 작업이 중단됐습니다: {e}"),
        Lang::En => format!("The code map task was interrupted: {e}"),
    }
}
