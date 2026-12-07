//! 프로젝트(작업 관리, commands/pm*.rs) 문구 — 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4).

use std::fmt::Display;

use super::{lang, Lang};

// ───────────────────────── 기본값(새 프로젝트) ─────────────────────────

pub fn status_todo_name() -> &'static str {
    match lang() {
        Lang::Ko => "할 일",
        Lang::En => "To do",
    }
}

pub fn status_active_name() -> &'static str {
    match lang() {
        Lang::Ko => "진행 중",
        Lang::En => "In progress",
    }
}

pub fn status_done_name() -> &'static str {
    match lang() {
        Lang::Ko => "완료",
        Lang::En => "Done",
    }
}

pub fn default_view_name() -> &'static str {
    match lang() {
        Lang::Ko => "목록",
        Lang::En => "List",
    }
}

// ───────────────────────── 대상 없음·중복 ─────────────────────────

pub fn invalid_id(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("잘못된 id 입니다(영문·숫자·_·- 1~64자): {id}"),
        Lang::En => format!("Invalid id (1-64 letters, digits, _ or -): {id}"),
    }
}

pub fn project_not_found(project_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("프로젝트를 찾을 수 없습니다: {project_id}"),
        Lang::En => format!("Project not found: {project_id}"),
    }
}

pub fn project_exists(project_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("이미 있는 프로젝트 id 입니다: {project_id}"),
        Lang::En => format!("A project with this id already exists: {project_id}"),
    }
}

pub fn task_not_found(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("작업을 찾을 수 없습니다: {project_id}/{task_id}"),
        Lang::En => format!("Task not found: {project_id}/{task_id}"),
    }
}

pub fn task_exists(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("이미 있는 작업 id 입니다: {project_id}/{task_id}"),
        Lang::En => format!("A task with this id already exists: {project_id}/{task_id}"),
    }
}

pub fn task_in_trash(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("휴지통에 있는 작업입니다: {project_id}/{task_id}"),
        Lang::En => format!("The task is in the trash: {project_id}/{task_id}"),
    }
}

pub fn parent_in_trash(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("상위 작업이 휴지통에 있어 되살릴 수 없습니다: {project_id}/{task_id}"),
        Lang::En => format!("Cannot restore while the parent task is in the trash: {project_id}/{task_id}"),
    }
}

pub fn comment_not_found(task_id: &str, comment_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("댓글을 찾을 수 없습니다: {task_id}/{comment_id}"),
        Lang::En => format!("Comment not found: {task_id}/{comment_id}"),
    }
}

pub fn comment_exists(task_id: &str, comment_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("이미 있는 댓글 id 입니다: {task_id}/{comment_id}"),
        Lang::En => format!("A comment with this id already exists: {task_id}/{comment_id}"),
    }
}

pub fn status_not_found(project_id: &str, status_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("상태를 찾을 수 없습니다: {project_id}/{status_id}"),
        Lang::En => format!("Status not found: {project_id}/{status_id}"),
    }
}

pub fn label_not_found(project_id: &str, label_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("태그·담당자를 찾을 수 없습니다: {project_id}/{label_id}"),
        Lang::En => format!("Tag or assignee not found: {project_id}/{label_id}"),
    }
}

pub fn duplicate_id(project_id: &str, id: &str) -> String {
    match lang() {
        Lang::Ko => format!("id 가 겹칩니다: {project_id}/{id}"),
        Lang::En => format!("Duplicate id: {project_id}/{id}"),
    }
}

// ───────────────────────── 값 검증 ─────────────────────────

pub fn project_name_length() -> &'static str {
    match lang() {
        Lang::Ko => "프로젝트 이름은 1~100자여야 합니다",
        Lang::En => "Project name must be 1-100 characters",
    }
}

pub fn key_invalid(key: &str) -> String {
    match lang() {
        Lang::Ko => format!("작업 번호 접두어는 영문 대문자로 시작하는 영문 대문자·숫자 1~6자여야 합니다: {key}"),
        Lang::En => format!("The task key must be 1-6 uppercase letters or digits, starting with a letter: {key}"),
    }
}

pub fn key_taken(key: &str) -> String {
    match lang() {
        Lang::Ko => format!("다른 프로젝트가 이미 쓰는 접두어입니다: {key}"),
        Lang::En => format!("Another project already uses this key: {key}"),
    }
}

pub fn statuses_empty(project_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("상태가 하나 이상 있어야 합니다: {project_id}"),
        Lang::En => format!("A project needs at least one status: {project_id}"),
    }
}

pub fn statuses_missing_kind(project_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("할 일·진행 중·완료 종류의 상태가 각각 하나 이상 있어야 합니다: {project_id}"),
        Lang::En => format!("Each of the to-do, in-progress and done kinds needs at least one status: {project_id}"),
    }
}

pub fn status_remap_missing(project_id: &str, status_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("지우는 상태에 작업이 남아 있습니다 — 옮길 상태를 고르세요: {project_id}/{status_id}"),
        Lang::En => format!("Tasks remain in the removed status; choose where to move them: {project_id}/{status_id}"),
    }
}

pub fn view_name_length(project_id: &str, view_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("뷰 이름은 1~100자여야 합니다: {project_id}/{view_id}"),
        Lang::En => format!("View name must be 1-100 characters: {project_id}/{view_id}"),
    }
}

pub fn view_too_large(project_id: &str, view_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("뷰 설정이 너무 큽니다(필터 50 · 값 50 · 값 200자 · 정렬 5 · 열 30): {project_id}/{view_id}"),
        Lang::En => format!("View config is too large (50 rules, 50 values, 200 chars each, 5 sorts, 30 columns): {project_id}/{view_id}"),
    }
}

pub fn view_not_found(project_id: &str, view_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("뷰를 찾을 수 없습니다: {project_id}/{view_id}"),
        Lang::En => format!("View not found: {project_id}/{view_id}"),
    }
}

pub fn view_last(project_id: &str, view_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("마지막 뷰는 지울 수 없습니다: {project_id}/{view_id}"),
        Lang::En => format!("The last view cannot be deleted: {project_id}/{view_id}"),
    }
}

pub fn view_order_mismatch(project_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("뷰 순서에는 지금 있는 뷰가 빠짐없이 한 번씩 들어 있어야 합니다: {project_id}"),
        Lang::En => format!("The view order must list every current view exactly once: {project_id}"),
    }
}

pub fn task_title_length(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("작업 제목은 1~500자여야 합니다: {project_id}/{task_id}"),
        Lang::En => format!("Task title must be 1-500 characters: {project_id}/{task_id}"),
    }
}

pub fn description_too_large(project_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("설명이 1MB 를 넘습니다: {project_id}"),
        Lang::En => format!("The description is larger than 1 MB: {project_id}"),
    }
}

pub fn date_invalid(value: &str) -> String {
    match lang() {
        Lang::Ko => format!("날짜는 YYYY-MM-DD 형식의 실제 날짜여야 합니다: {value}"),
        Lang::En => format!("Dates must be real dates in YYYY-MM-DD form: {value}"),
    }
}

/// task = 사용자가 알아볼 표시(`KEY-seq 제목`, 만드는 중이면 제목) — 내부 id 는 UUID 라 읽을 수 없다.
pub fn start_after_due(task: &str) -> String {
    match lang() {
        Lang::Ko => format!("시작일이 마감일보다 늦습니다: {task}"),
        Lang::En => format!("The start date is after the due date: {task}"),
    }
}

pub fn estimate_out_of_range(value: i64) -> String {
    match lang() {
        Lang::Ko => format!("예상 시간은 0~525600분이어야 합니다: {value}"),
        Lang::En => format!("The estimate must be 0-525600 minutes: {value}"),
    }
}

pub fn checklist_too_long(project_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("체크리스트는 500개, 항목 글은 500자까지입니다: {project_id}"),
        Lang::En => format!("A checklist holds up to 500 items of up to 500 characters: {project_id}"),
    }
}

pub fn depends_on_self(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("작업이 자기 자신에 의존할 수 없습니다: {project_id}/{task_id}"),
        Lang::En => format!("A task cannot depend on itself: {project_id}/{task_id}"),
    }
}

pub fn depends_on_cycle(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("의존 관계가 순환합니다: {project_id}/{task_id}"),
        Lang::En => format!("Dependencies form a cycle: {project_id}/{task_id}"),
    }
}

pub fn move_before_selected(project_id: &str, task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("옮기는 작업 자신의 앞으로는 옮길 수 없습니다: {project_id}/{task_id}"),
        Lang::En => format!("Cannot move tasks in front of one of themselves: {project_id}/{task_id}"),
    }
}

pub fn comment_length(task_id: &str) -> String {
    match lang() {
        Lang::Ko => format!("댓글은 1~100,000자여야 합니다: {task_id}"),
        Lang::En => format!("Comments must be 1-100,000 characters: {task_id}"),
    }
}

// ───────────────────────── 파일 ─────────────────────────

pub fn schema_too_new(path: impl Display, schema: u32) -> String {
    match lang() {
        Lang::Ko => format!("더 새 버전의 앱이 만든 프로젝트라 이 버전에서는 고칠 수 없습니다(형식 {schema}): {path}"),
        Lang::En => format!("This project was made by a newer app version and cannot be edited here (schema {schema}): {path}"),
    }
}

pub fn file_read_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("프로젝트 파일을 읽지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to read the project file ({path}): {e}"),
    }
}

pub fn file_corrupt(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("프로젝트 파일이 손상됐습니다({path}): {e}"),
        Lang::En => format!("The project file is corrupt ({path}): {e}"),
    }
}

pub fn file_save_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("프로젝트를 저장하지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to save the project ({path}): {e}"),
    }
}

pub fn file_move_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("프로젝트 파일을 휴지통으로 옮기지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to move the project file to the trash ({path}): {e}"),
    }
}

pub fn export_dialog_title() -> &'static str {
    match lang() {
        Lang::Ko => "작업 목록 내보내기",
        Lang::En => "Export tasks",
    }
}

pub fn export_filter_csv() -> &'static str {
    match lang() {
        Lang::Ko => "CSV 파일",
        Lang::En => "CSV file",
    }
}

pub fn export_write_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("내보내기 파일을 쓰지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to write the export file ({path}): {e}"),
    }
}
