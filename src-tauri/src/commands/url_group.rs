//! URL 묶음(타이틀바 기능 모음) — 등록해 둔 주소들을 크롬 새 창 하나에 탭으로 한꺼번에 연다.
//! 목록 자체는 `Settings.url_groups` 에 있고, 여기는 "여는 일"만 한다.

use std::path::PathBuf;
use std::process::Command;

use serde::Serialize;
use tauri::Url;

use super::browser::open_external;
use super::open::spawn_launcher;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_git_net;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UrlsOpenedWith {
    Chrome,
    /// 크롬을 못 찾았거나 띄우지 못해 OS 기본 브라우저로 하나씩 넘겼다.
    Default,
}

/// 빈 줄은 건너뛰고, 나머지는 전부 http/https 여야 한다 — 하나라도 아니면 통째로 거절한다(일부만 열면 무엇이 빠졌는지 모른다).
/// 스킴 검사가 곧 인자 주입 방어다: 주소는 크롬 명령줄 인자로 들어가 `--` 로 시작하면 스위치로 읽힌다.
fn parse_url_group(urls: &[String]) -> Result<Vec<Url>, IpcError> {
    let mut out = Vec::new();
    for raw in urls.iter().map(|u| u.trim()).filter(|u| !u.is_empty()) {
        let parsed = Url::parse(raw)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .ok_or_else(|| IpcError::new(ErrorCode::InvalidUrl, text_git_net::url_group_invalid(raw)))?;
        out.push(parsed);
    }
    if out.is_empty() {
        return Err(IpcError::new(ErrorCode::InvalidUrl, text_git_net::url_group_empty()));
    }
    Ok(out)
}

#[cfg(windows)]
fn find_chrome() -> Option<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|base| PathBuf::from(base).join(r"Google\Chrome\Application\chrome.exe"))
        .find(|p| p.is_file())
}

#[cfg(target_os = "macos")]
fn find_chrome() -> Option<PathBuf> {
    const APP: &str = "Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(APP));
    std::iter::once(PathBuf::from("/").join(APP)).chain(home).find(|p| p.is_file())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn find_chrome() -> Option<PathBuf> {
    ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"]
        .iter()
        .find_map(|name| crate::tools::runner::find_on_path(name))
}

/// 크롬이 이미 떠 있으면 새 프로세스는 주소를 그쪽에 넘기고 곧바로 끝난다 — 새 창 하나에 탭이 줄줄이 생긴다.
#[tauri::command(async)]
pub fn open_urls_in_chrome(urls: Vec<String>) -> Result<UrlsOpenedWith, IpcError> {
    let parsed = parse_url_group(&urls)?;
    if let Some(chrome) = find_chrome() {
        let mut cmd = Command::new(&chrome);
        cmd.arg("--new-window").args(parsed.iter().map(Url::as_str));
        match spawn_launcher(cmd, "크롬") { // i18n-ok: 로그 라벨
            Ok(()) => return Ok(UrlsOpenedWith::Chrome),
            Err(e) => log::warn!("[url-group] 크롬 실행 실패({}): {e} — 기본 브라우저로 연다", chrome.display()),
        }
    }
    for u in &parsed {
        open_external(u.as_str());
    }
    Ok(UrlsOpenedWith::Default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn url_group_keeps_http_skips_blank_lines() {
        let got = parse_url_group(&strings(&["  https://a.example/x  ", "", "http://b.example"])).unwrap();
        assert_eq!(got.iter().map(Url::as_str).collect::<Vec<_>>(), ["https://a.example/x", "http://b.example/"]);
    }

    #[test]
    fn url_group_rejects_non_http_and_switches() {
        for bad in ["javascript:alert(1)", "file:///C:/Windows", "--disable-web-security", "example.com"] {
            assert!(parse_url_group(&strings(&["https://ok.example", bad])).is_err(), "{bad}");
        }
    }

    #[test]
    fn url_group_rejects_empty() {
        assert!(parse_url_group(&strings(&["", "   "])).is_err());
    }
}
