//! 앱이 받아 두는 Git(Git for Windows 의 MinGit) — git 이 없는 Windows PC 에서 버튼 하나로 Git 기능을 켠다.
//!
//! 설치 파일에 넣지 않고 필요할 때만 받는다: 대부분의 사용자는 git 이 이미 있어 50MB 를 늘 끌고 다닐 이유가 없다.
//! 관리자 권한 없이 앱 데이터 폴더(`<app_local_data>/git/mingit-<판>`)에 푼다. 시스템 git 이 있으면 늘 그쪽이 먼저다
//! (`runner::git_path`). MinGit 은 bash 가 없는 최소판이다 — 앱의 git 호출 · 훅(sh.exe) · HTTPS 인증(GCM)까지는 된다.
//!
//! macOS · Linux 는 OS 가 git 을 준다 — macOS 는 Apple 설치 창을 띄우고(`git_mac_install_tools`), Linux 는 deb · rpm 의존성으로
//! 같이 깔리며 AppImage 만 안내 띠가 배포판별 명령을 보인다(`check_git` 의 install_hint).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_git_net;

/// 판을 올릴 때는 셋을 함께 바꾼다 — 해시는 GitHub 릴리스 API 의 `digest`(sha256)와 같다.
pub const MINGIT_VERSION: &str = "2.56.1.2";
const MINGIT_TAG: &str = "v2.56.1.windows.2";
#[cfg(target_arch = "aarch64")]
const MINGIT_ASSET: (&str, &str) = (
    "MinGit-2.56.1.2-arm64.zip",
    "84ae1d8b39131a6ad363004a3681cc9fa7490ce8eb82bc4f956fa047a2701caf",
);
#[cfg(not(target_arch = "aarch64"))]
const MINGIT_ASSET: (&str, &str) = (
    "MinGit-2.56.1.2-64-bit.zip",
    "e9a9cad9be796c049d2bf709aadb728d85615011675b8e0c67548bda66f30d28",
);

/// `<app_local_data>/git` — 부팅 때 한 번 정한다(AppHandle 없이 `runner::git_path` 가 읽어야 한다).
static GIT_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub fn init(app_local_data: &Path) {
    let _ = GIT_ROOT.set(app_local_data.join("git"));
}

fn install_dir(root: &Path) -> PathBuf {
    root.join(format!("mingit-{MINGIT_VERSION}"))
}

/// `.ok` 는 해제가 끝까지 된 뒤에만 쓴다 — 중간에 앱이 꺼져 반쯤 풀린 폴더를 설치됨으로 읽지 않게.
fn installed_git_exe(root: &Path) -> Option<PathBuf> {
    let dir = install_dir(root);
    let exe = dir.join("cmd").join("git.exe");
    (dir.join(".ok").is_file() && exe.is_file()).then_some(exe)
}

pub fn portable_git_exe() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    installed_git_exe(GIT_ROOT.get()?)
}

/// 앱이 지금 받아 둔 MinGit 을 쓰는 중이면 그 cmd 폴더 — PTY 셸의 PATH 앞에 붙여 터미널 · 에이전트에서도 `git` 이 되게 한다.
pub fn active_cmd_dir() -> Option<PathBuf> {
    let exe = portable_git_exe()?;
    if crate::git::runner::git_path().as_deref() != Some(exe.as_path()) {
        return None; // 시스템 git · 설정의 git 경로가 있으면 그쪽이 PATH 에 있다
    }
    exe.parent().map(Path::to_path_buf)
}

/// 받은 바이트를 해시로 확인하고 임시 폴더에 푼 뒤 제자리로 옮긴다. 네트워크와 떼어 둔 이유는 테스트다.
fn install_from_bytes(bytes: &[u8], expected_sha256: &str, root: &Path) -> Result<PathBuf, IpcError> {
    let io = |m: String| IpcError::new(ErrorCode::Io, m);
    if crate::lsp::acquire::sha256_hex(bytes) != expected_sha256 {
        return Err(io(text_git_net::portable_git_integrity_failed().to_string()));
    }
    std::fs::create_dir_all(root).map_err(|e| io(text_git_net::portable_git_write_failed(root, &e)))?;
    let temp = root.join(format!(".tmp-mingit-{MINGIT_VERSION}"));
    let dest = install_dir(root);
    // 지난번에 끊긴 흔적 — 지우지 못해도 아래 create/rename 이 실패하며 이유를 알린다.
    let _ = std::fs::remove_dir_all(&temp);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&temp).map_err(|e| io(text_git_net::portable_git_write_failed(&temp, &e)))?;
    // MinGit zip 은 최상위 폴더 없이 cmd/ · mingw64/ … 가 바로 들어 있다 — temp 가 통째로 설치 폴더가 된다.
    crate::lsp::acquire::extract_zip(bytes, &temp)?;
    std::fs::rename(&temp, &dest).map_err(|e| io(text_git_net::portable_git_write_failed(&dest, &e)))?;
    let marker = dest.join(".ok");
    std::fs::write(&marker, MINGIT_VERSION).map_err(|e| io(text_git_net::portable_git_write_failed(&marker, &e)))?;
    installed_git_exe(root).ok_or_else(|| io(text_git_net::portable_git_exe_missing(&dest)))
}

/// 두 번 눌러도 내려받기는 한 번 — 둘째 호출은 첫째가 끝나길 기다렸다가 설치된 것을 본다.
static INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn download_and_install(root: PathBuf) -> Result<PathBuf, IpcError> {
    let _guard = INSTALL_LOCK.lock().await;
    if let Some(exe) = installed_git_exe(&root) {
        return Ok(exe);
    }
    let (file, sha256) = MINGIT_ASSET;
    let url = format!("https://github.com/git-for-windows/git/releases/download/{MINGIT_TAG}/{file}");
    let net = |m: String| IpcError::new(ErrorCode::Network, m);
    let client = reqwest::Client::builder()
        .user_agent("gitpervisor")
        .build()
        .map_err(|e| net(text_git_net::portable_git_download_failed(&e)))?;
    let bytes = client
        .get(&url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| net(text_git_net::portable_git_download_failed(&e)))?
        .bytes()
        .await
        .map_err(|e| net(text_git_net::portable_git_download_failed(&e)))?;
    log::info!("[portable-git] {file} 받음 {}MB — 해제", bytes.len() / 1_000_000);
    // 파일 300여 개 · 130MB 쓰기 — 비동기 스레드를 막지 않게 따로 돈다.
    tokio::task::spawn_blocking(move || install_from_bytes(&bytes, sha256, &root))
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, e.to_string()))?
}

/// 이미 받아 둔 것이 있으면 내려받지 않는다. 끝나면 git 확인 결과를 돌려준다 — 프런트는 그걸로 안내 띠를 걷는다.
#[tauri::command(async)]
pub async fn git_portable_install(app: tauri::AppHandle) -> Result<crate::git::types::GitCheck, IpcError> {
    if !cfg!(windows) {
        return Err(IpcError::new(ErrorCode::ToolNotFound, text_git_net::portable_git_windows_only()));
    }
    let root = {
        use tauri::Manager;
        app.path()
            .app_local_data_dir()
            .map_err(|e| IpcError::new(ErrorCode::Io, e.to_string()))?
            .join("git")
    };
    let exe = download_and_install(root).await?;
    log::info!("[portable-git] 설치됨: {}", exe.display());
    Ok(crate::commands::check_git().await)
}

/// Xcode 명령줄 도구 설치 창(Apple 이 git 을 준다). 창만 띄우고 곧바로 돌아온다 — 설치는 몇 분 걸리고 끝나면 사용자가 [다시 확인]을 누른다.
#[tauri::command(async)]
pub fn git_mac_install_tools() -> Result<(), IpcError> {
    if !cfg!(target_os = "macos") {
        return Err(IpcError::new(ErrorCode::ToolNotFound, text_git_net::git_mac_install_tools_macos_only()));
    }
    let mut cmd = std::process::Command::new("xcode-select");
    cmd.arg("--install");
    crate::commands::spawn_launcher(cmd, "xcode-select")
        .map_err(|e| IpcError::new(ErrorCode::Io, text_git_net::git_mac_install_tools_failed(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fake_mingit_zip() -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("cmd/git.exe", opts).unwrap();
        zip.write_all(b"MZ").unwrap();
        zip.start_file("etc/gitconfig", opts).unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn temp_root(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("gpv-portable-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn portable_git_installs_only_with_matching_hash() {
        let bytes = fake_mingit_zip();
        let root = temp_root("hash");

        assert!(install_from_bytes(&bytes, "00", &root).is_err());
        assert_eq!(installed_git_exe(&root), None, "해시가 틀리면 아무것도 설치되지 않는다");

        let sha = crate::lsp::acquire::sha256_hex(&bytes);
        let exe = install_from_bytes(&bytes, &sha, &root).unwrap();
        assert_eq!(exe, install_dir(&root).join("cmd").join("git.exe"));
        assert_eq!(installed_git_exe(&root), Some(exe));
        assert!(!root.join(format!(".tmp-mingit-{MINGIT_VERSION}")).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn portable_git_half_extracted_dir_is_not_installed() {
        let root = temp_root("half");
        let dir = install_dir(&root).join("cmd");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("git.exe"), b"MZ").unwrap();
        assert_eq!(installed_git_exe(&root), None, ".ok 없이는 설치로 치지 않는다");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
