//! 화면 끄기(타이틀바 기능 모음) — macOS 에서 `pmset displaysleepnow` 를 누른 것과 같다.
//! 화면만 잠들고 Mac 은 깨어 있다(터미널 · 빌드는 계속 돈다). 버튼은 macOS 에서만 보인다.

use crate::error::{ErrorCode, IpcError};

#[tauri::command(async)]
pub fn display_sleep_now() -> Result<(), IpcError> {
    #[cfg(target_os = "macos")]
    {
        // 절대 경로 — GUI 로 띄운 앱의 PATH 에 기대지 않는다. pmset 은 곧바로 끝난다(관리자 권한도 필요 없다).
        let out = std::process::Command::new("/usr/bin/pmset")
            .arg("displaysleepnow")
            .output()
            .map_err(|e| IpcError::new(ErrorCode::Io, crate::i18n::text_tools::display_sleep_failed(&e)))?;
        if out.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let reason = format!("{} {}", out.status, stderr.trim());
        Err(IpcError::new(ErrorCode::Io, crate::i18n::text_tools::display_sleep_failed(&reason.trim())))
    }
    #[cfg(not(target_os = "macos"))]
    Err(IpcError::new(ErrorCode::ToolNotFound, crate::i18n::text_tools::display_sleep_macos_only()))
}
