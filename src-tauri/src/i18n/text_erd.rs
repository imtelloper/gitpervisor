//! ERD(commands/erd*.rs·db/erd_schema.rs) 문구 — 문구 하나 = 함수 하나, 모든 `Lang`을 `match`로 적는다(DOCS/i18n-design.md §4.4).

use std::fmt::Display;

use super::{lang, Lang};

/// 복제한 ERD 이름 뒤에 붙는다 — nexus `f"{name} (복사본)"`.
pub fn project_copy_suffix() -> &'static str {
    match lang() {
        Lang::Ko => " (복사본)",
        Lang::En => " (copy)",
    }
}

pub fn name_required() -> &'static str {
    match lang() {
        Lang::Ko => "이름을 입력하세요",
        Lang::En => "Enter a name",
    }
}

pub fn version_required() -> &'static str {
    match lang() {
        Lang::Ko => "버전을 입력하세요",
        Lang::En => "Enter a version",
    }
}

pub fn invalid_project_id(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("잘못된 ERD id 입니다: {id}"),
        Lang::En => format!("Invalid ERD id: {id}"),
    }
}

pub fn project_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("ERD 를 찾을 수 없습니다: {id}"),
        Lang::En => format!("ERD not found: {id}"),
    }
}

pub fn table_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("테이블을 찾을 수 없습니다: {id}"),
        Lang::En => format!("Table not found: {id}"),
    }
}

pub fn column_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("컬럼을 찾을 수 없습니다: {id}"),
        Lang::En => format!("Column not found: {id}"),
    }
}

pub fn relation_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("관계를 찾을 수 없습니다: {id}"),
        Lang::En => format!("Relation not found: {id}"),
    }
}

pub fn memo_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("메모를 찾을 수 없습니다: {id}"),
        Lang::En => format!("Memo not found: {id}"),
    }
}

pub fn product_line_not_found(id: &str) -> String {
    match lang() {
        Lang::Ko => format!("제품군을 찾을 수 없습니다: {id}"),
        Lang::En => format!("Product line not found: {id}"),
    }
}

pub fn product_line_name_duplicate(name: &str) -> String {
    match lang() {
        Lang::Ko => format!("같은 이름의 제품군이 이미 있습니다: {name}"),
        Lang::En => format!("A product line with this name already exists: {name}"),
    }
}

pub fn thumbnail_invalid() -> &'static str {
    match lang() {
        Lang::Ko => "썸네일은 data:image/ URL 이어야 합니다",
        Lang::En => "The thumbnail must be a data:image/ URL",
    }
}

pub fn thumbnail_too_large() -> &'static str {
    match lang() {
        Lang::Ko => "썸네일이 너무 큽니다(최대 4MB)",
        Lang::En => "The thumbnail is too large (max 4 MB)",
    }
}

pub fn file_read_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("ERD 파일을 읽지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to read the ERD file ({path}): {e}"),
    }
}

pub fn file_corrupt(path: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("ERD 파일이 손상돼 .corrupt 로 옮겼습니다: {path}"),
        Lang::En => format!("The ERD file is corrupt and was moved aside as .corrupt: {path}"),
    }
}

pub fn file_save_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("ERD 를 저장하지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to save the ERD ({path}): {e}"),
    }
}

pub fn file_delete_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("ERD 를 지우지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to delete the ERD ({path}): {e}"),
    }
}

pub fn export_dialog_title() -> &'static str {
    match lang() {
        Lang::Ko => "ERD 내보내기",
        Lang::En => "Export ERD",
    }
}

pub fn export_filter_sql() -> &'static str {
    match lang() {
        Lang::Ko => "SQL 스크립트",
        Lang::En => "SQL script",
    }
}

pub fn export_filter_json() -> &'static str {
    match lang() {
        Lang::Ko => "JSON 파일",
        Lang::En => "JSON file",
    }
}

pub fn export_filter_png() -> &'static str {
    match lang() {
        Lang::Ko => "PNG 이미지",
        Lang::En => "PNG image",
    }
}

pub fn export_filter_text() -> &'static str {
    match lang() {
        Lang::Ko => "텍스트 파일",
        Lang::En => "Text file",
    }
}

pub fn export_png_decode_failed(e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("PNG 데이터를 해석하지 못했습니다: {e}"),
        Lang::En => format!("Failed to decode the PNG data: {e}"),
    }
}

pub fn export_write_failed(path: impl Display, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("내보내기 파일을 쓰지 못했습니다({path}): {e}"),
        Lang::En => format!("Failed to write the export file ({path}): {e}"),
    }
}

pub fn schema_sql_only() -> &'static str {
    match lang() {
        Lang::Ko => "ERD 는 SQL 데이터베이스(SQL Server·PostgreSQL·MySQL·SQLite)에서만 만들 수 있습니다",
        Lang::En => "ERDs can only be built from SQL databases (SQL Server, PostgreSQL, MySQL, SQLite)",
    }
}

pub fn schema_query_failed(database: &str, e: impl Display) -> String {
    match lang() {
        Lang::Ko => format!("스키마를 읽지 못했습니다({database}): {e}"),
        Lang::En => format!("Failed to read the schema ({database}): {e}"),
    }
}
