//! 터미널에서 `gitpervisor` 로 앱을 여는 명령 — macOS 몫. Windows 는 NSIS 훅이 설치 폴더를 PATH 에 넣고
//! (windows/installer-hooks.nsh), Linux deb/rpm 은 /usr/bin/gitpervisor 로 깔린다. macOS 는 .app 을 끌어다 놓는 설치라
//! 설치 스크립트가 돌 자리가 없어서 앱이 켜질 때마다 만든다(없거나 옛 내용일 때만 쓴다).
//!
//! 바이너리를 링크하지 않고 `open -b` 를 부르는 이유: 바이너리를 셸에서 직접 띄우면 앱이 그 셸의 자식이 돼 터미널을 닫거나
//! Ctrl+C 를 누르면 같이 죽고, 터미널의 환경변수까지 물려받는다. `open` 은 Dock 실행과 같은 경로이고 떠 있으면 그 창을 앞으로 가져온다.
//! 번들 식별자로 찾으므로 앱을 ~/Applications 등으로 옮겨도 그대로 맞는다.
//!
//! sudo 는 쓰지 않는다 — 첫 실행에 느닷없이 비밀번호 창을 띄우지 않기로 했다(2026-12-04 사용자 선택). 그래서 쓸 수 있는 폴더가
//! 없는 맥(Homebrew 없는 Apple Silicon 등)에서는 명령이 생기지 않고 로그만 남는다.

use std::path::{Path, PathBuf};

const MARKER: &str = "# gitpervisor-shell-launcher";

/// /usr/local/bin 이 먼저다 — macOS 기본 /etc/paths 에 들어 있어 어느 셸에서든 PATH 에 있다. /opt/homebrew/bin 은
/// Homebrew 설치가 셸 프로필에 넣어 둔 경우에만 PATH 에 있다(Apple Silicon 에서 /usr/local/bin 이 root 소유일 때의 차선).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn mac_shell_launcher_dirs() -> Vec<PathBuf> {
    vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/opt/homebrew/bin")]
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn mac_shell_launcher_script(bundle_identifier: &str) -> String {
    format!("#!/bin/sh\n{MARKER} (written by Gitpervisor on launch)\nexec open -b {bundle_identifier}\n")
}

#[derive(Debug, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum MacShellLauncherOutcome {
    AlreadyCurrent(PathBuf),
    Written(PathBuf),
    /// 사용자가 직접 만든 `gitpervisor`(바이너리 링크 · 별도 스크립트)가 있다 — 덮지 않는다.
    ForeignCommandExists(PathBuf),
    NoWritableDir(Vec<String>),
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn ensure_mac_shell_launcher(dirs: &[PathBuf], script: &str) -> MacShellLauncherOutcome {
    use MacShellLauncherOutcome::*;
    // 이미 있는 것이 먼저 — 어느 폴더든 `gitpervisor` 가 있으면 그게 PATH 에서 잡히므로 다른 폴더에 하나 더 만들지 않는다.
    for dir in dirs {
        let path = dir.join("gitpervisor");
        if std::fs::symlink_metadata(&path).is_err() {
            continue;
        }
        return match std::fs::read_to_string(&path) {
            Ok(cur) if cur == script => AlreadyCurrent(path),
            // 우리 것인데 내용이 옛 판(번들 식별자 변경 등) — 고쳐 쓴다. 실패하면 남의 것처럼 두고 끝낸다.
            Ok(cur) if cur.contains(MARKER) => match write_launcher(&path, script) {
                Ok(()) => Written(path),
                Err(e) => NoWritableDir(vec![e]),
            },
            _ => ForeignCommandExists(path),
        };
    }
    let mut errors = Vec::new();
    for dir in dirs {
        // 폴더는 만들지 않는다 — /usr/local/bin 이 없는 맥이면 그 상위는 root 소유라 어차피 못 만든다.
        if !dir.is_dir() {
            continue;
        }
        let path = dir.join("gitpervisor");
        match write_launcher(&path, script) {
            Ok(()) => return Written(path),
            Err(e) => errors.push(e),
        }
    }
    NoWritableDir(errors)
}

fn write_launcher(path: &Path, script: &str) -> Result<(), String> {
    std::fs::write(path, script).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: chmod: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use MacShellLauncherOutcome::*;

    fn dirs(t: &tempfile::TempDir) -> (PathBuf, PathBuf) {
        let a = t.path().join("usr-local-bin");
        let b = t.path().join("homebrew-bin");
        (a, b)
    }

    #[test]
    fn mac_shell_launcher_prefers_first_existing_dir_and_is_idempotent() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = dirs(&t);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let s = mac_shell_launcher_script("com.example.app");
        assert!(s.contains("exec open -b com.example.app"));
        assert_eq!(ensure_mac_shell_launcher(&[a.clone(), b.clone()], &s), Written(a.join("gitpervisor")));
        assert_eq!(std::fs::read_to_string(a.join("gitpervisor")).unwrap(), s);
        assert_eq!(ensure_mac_shell_launcher(&[a.clone(), b.clone()], &s), AlreadyCurrent(a.join("gitpervisor")));
        assert!(!b.join("gitpervisor").exists());
    }

    #[test]
    fn mac_shell_launcher_skips_missing_dir_and_rewrites_own_stale_script() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = dirs(&t);
        std::fs::create_dir_all(&b).unwrap();
        let old = mac_shell_launcher_script("com.example.old");
        assert_eq!(ensure_mac_shell_launcher(&[a.clone(), b.clone()], &old), Written(b.join("gitpervisor")));
        let new = mac_shell_launcher_script("com.example.new");
        assert_eq!(ensure_mac_shell_launcher(&[a.clone(), b.clone()], &new), Written(b.join("gitpervisor")));
        assert_eq!(std::fs::read_to_string(b.join("gitpervisor")).unwrap(), new);
    }

    #[test]
    fn mac_shell_launcher_leaves_user_command_alone() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = dirs(&t);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("gitpervisor"), "#!/bin/sh\nexec /my/own/thing\n").unwrap();
        let s = mac_shell_launcher_script("com.example.app");
        assert_eq!(ensure_mac_shell_launcher(&[a.clone(), b.clone()], &s), ForeignCommandExists(b.join("gitpervisor")));
        assert!(!a.join("gitpervisor").exists());
        assert_eq!(std::fs::read_to_string(b.join("gitpervisor")).unwrap(), "#!/bin/sh\nexec /my/own/thing\n");
    }

    #[test]
    fn mac_shell_launcher_reports_when_no_dir_exists() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = dirs(&t);
        let s = mac_shell_launcher_script("com.example.app");
        assert_eq!(ensure_mac_shell_launcher(&[a, b], &s), NoWritableDir(vec![]));
    }
}
