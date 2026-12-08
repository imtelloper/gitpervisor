use crate::git::runner;
use crate::git::types::GitCheck;
use crate::i18n::text_git_net;

/// 앱 시작 게이트: git 실행 파일 존재 여부와 버전을 확인한다.
#[tauri::command]
pub async fn check_git() -> GitCheck {
    let Some(path) = runner::git_path() else {
        return GitCheck {
            found: false,
            version: None,
            path: None,
            reason: Some(text_git_net::git_not_found_on_system().into()),
            install_hint: linux_install_hint(),
        };
    };

    match runner::run_git(None, &["--version"], runner::READ_TIMEOUT_SECS).await {
        Ok(out) if out.code == 0 => GitCheck {
            found: true,
            version: Some(out.stdout_str().trim().to_string()),
            path: Some(path.display().to_string()),
            reason: None,
            install_hint: None,
        },
        Ok(out) => {
            let detail = out.stderr.trim();
            let reason = if detail.is_empty() {
                text_git_net::git_version_check_failed(out.code)
            } else {
                text_git_net::git_version_check_failed_with_detail(out.code, detail)
            };
            GitCheck {
                found: false,
                version: None,
                path: Some(path.display().to_string()),
                reason: Some(reason),
                install_hint: None,
            }
        }
        Err(e) => GitCheck {
            found: false,
            version: None,
            path: Some(path.display().to_string()),
            reason: Some(text_git_net::git_exec_error(&e.message)),
            install_hint: None,
        },
    }
}

/// AppImage 로 깐 경우(deb · rpm 은 패키지 의존성으로 git 이 같이 깔린다) 안내 띠가 보여 줄 명령.
fn linux_install_hint() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    // 못 읽으면 명령 대신 git-scm.com 주소를 보인다 — 실패를 숨기는 게 아니라 안내 수단을 바꾸는 것뿐이다.
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    install_command_for_os_release(&text).map(str::to_string)
}

/// `/etc/os-release` 의 ID · ID_LIKE 로 패키지 관리자를 고른다(우분투 파생 · RHEL 계열은 ID_LIKE 로 잡힌다).
fn install_command_for_os_release(text: &str) -> Option<&'static str> {
    let ids: Vec<String> = text
        .lines()
        .filter_map(|l| l.strip_prefix("ID=").or_else(|| l.strip_prefix("ID_LIKE=")))
        .flat_map(|v| v.trim_matches('"').split_whitespace().map(str::to_lowercase).collect::<Vec<_>>())
        .collect();
    let has = |id: &str| ids.iter().any(|x| x == id);
    if has("debian") || has("ubuntu") {
        Some("sudo apt install git")
    } else if has("fedora") || has("rhel") || has("centos") {
        Some("sudo dnf install git")
    } else if has("arch") {
        Some("sudo pacman -S git")
    } else if has("suse") || has("opensuse") {
        Some("sudo zypper install git")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::install_command_for_os_release as cmd;

    #[test]
    fn git_install_hint_follows_os_release() {
        assert_eq!(cmd("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n"), Some("sudo apt install git"));
        assert_eq!(cmd("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"), Some("sudo apt install git"));
        assert_eq!(cmd("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"), Some("sudo dnf install git"));
        assert_eq!(cmd("ID=manjaro\nID_LIKE=arch\n"), Some("sudo pacman -S git"));
        assert_eq!(cmd("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n"), Some("sudo zypper install git"));
        assert_eq!(cmd("ID=nixos\n"), None);
        assert_eq!(cmd("VERSION_ID=\"24.04\"\n"), None, "VERSION_ID 를 ID 로 읽지 않는다");
    }
}
