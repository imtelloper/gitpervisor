//! Figvisor(인터페이스 디자인 도구) 문구 — 실행 파일 찾기 · 띄우기 · 프로젝트 파일 열기. 문구 하나 = 함수 하나(DOCS/i18n-design.md §4.4).

use super::{lang, Lang};
use std::fmt::Display;

pub fn exe_missing(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("설치 폴더에 Figvisor 구성 요소가 없습니다 — 앱을 다시 설치하세요: {path}"),
        Lang::En => format!("The Figvisor component is missing from the install folder — reinstall the app: {path}"),
    }
}

pub fn config_dir_create_failed(dir: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("Figvisor 설정 폴더를 만들지 못했습니다: {dir} — {err}"),
        Lang::En => format!("Failed to create the Figvisor settings folder: {dir} — {err}"),
    }
}

pub fn launch_failed(exe: &dyn Display, err: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("Figvisor 를 실행하지 못했습니다: {exe} — {err}"),
        Lang::En => format!("Failed to start Figvisor: {exe} — {err}"),
    }
}

pub fn not_a_figvisor_doc(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("Figvisor 문서(.figcraft)가 아닙니다: {path}"),
        Lang::En => format!("Not a Figvisor document (.figcraft): {path}"),
    }
}

pub fn doc_not_a_file(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("파일이 없거나 파일이 아닙니다: {path}"),
        Lang::En => format!("No such file, or not a file: {path}"),
    }
}

pub fn doc_is_symlink(path: &dyn Display) -> String {
    match lang() {
        Lang::Ko => format!("링크(심볼릭 링크 · 정션)로 된 파일은 Figvisor 로 열 수 없습니다: {path}"),
        Lang::En => format!("Cannot open a linked file (symbolic link or junction) in Figvisor: {path}"),
    }
}
