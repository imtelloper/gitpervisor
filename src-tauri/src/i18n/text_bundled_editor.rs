//! 함께 실린 별도 창 편집기(Figvisor · Filmvisor · Pdfvisor) 문구 — 실행 파일 찾기 · 띄우기 · 프로젝트 파일 열기. 문구 하나 = 함수 하나
//! (DOCS/i18n-design.md §4.4). `name` 은 화면에 보이는 도구 이름이다 — 모두 받침 없이 읽혀("바이저") 조사를 그대로 쓴다.

use super::{lang, Lang};
use std::fmt::Display;

pub fn exe_missing(name: &str, path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("설치 폴더에 {name} 구성 요소가 없습니다 — 앱을 다시 설치하세요: {path}"),
        Lang::En => format!("The {name} component is missing from the install folder — reinstall the app: {path}"),
    }
}

pub fn data_dir_create_failed(name: &str, dir: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("{name} 설정 폴더를 만들지 못했습니다: {dir} — {err}"),
        Lang::En => format!("Failed to create the {name} settings folder: {dir} — {err}"),
    }
}

pub fn launch_failed(name: &str, exe: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("{name} 를 실행하지 못했습니다: {exe} — {err}"),
        Lang::En => format!("Failed to start {name}: {exe} — {err}"),
    }
}

pub fn not_its_document(name: &str, ext: &str, path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("{name} 문서(.{ext})가 아닙니다: {path}"),
        Lang::En => format!("Not a {name} document (.{ext}): {path}"),
    }
}

pub fn doc_not_a_file(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("파일이 없거나 파일이 아닙니다: {path}"),
        Lang::En => format!("No such file, or not a file: {path}"),
    }
}

pub fn doc_is_symlink(name: &str, path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("링크(심볼릭 링크 · 정션)로 된 파일은 {name} 로 열 수 없습니다: {path}"),
        Lang::En => format!("Cannot open a linked file (symbolic link or junction) in {name}: {path}"),
    }
}
