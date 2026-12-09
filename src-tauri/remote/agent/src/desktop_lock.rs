//! 데스크톱 잠그기(원격 도입 설계서 §8-K — 뷰어의 [잠그기] · "끝나면 잠그기"). OS 를 부르는 쪽(Windows `LockWorkStation` · Linux
//! `loginctl`)과 판정(잠긴 것을 기다리는 기한 · 명령 순서 · `LockedHint` 읽기)을 떼어 둔다 — 테스트는 판정만 부르고 이 PC 를 잠그지
//! 않는다. 각 백엔드는 테스트 백엔드(`recording_inputs`)에서 OS 쪽을 부르지 않는다. macOS 는 비공개 API 라 `desktop_macos.rs` 에 있다.

use std::time::Duration;

/// 잠금은 비동기다 — `LockWorkStation` 은 요청만 하고 돌아오고, logind 의 잠금 화면도 따로 뜬다. 잠긴 것이 보일 때까지 이만큼 본다.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) const DESKTOP_LOCK_CONFIRM_TIMEOUT: Duration = Duration::from_millis(2_000);
const DESKTOP_LOCK_CONFIRM_POLL: Duration = Duration::from_millis(100);

/// `is_locked` 가 참이 될 때까지 기한 안에서 다시 본다. 첫 질의는 기다리지 않는다.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn desktop_locked_within(timeout: Duration, mut is_locked: impl FnMut() -> bool, mut sleep: impl FnMut(Duration)) -> bool {
    let mut waited = Duration::ZERO;
    loop {
        if is_locked() {
            return true;
        }
        if waited >= timeout {
            return false;
        }
        sleep(DESKTOP_LOCK_CONFIRM_POLL);
        waited += DESKTOP_LOCK_CONFIRM_POLL;
    }
}

/// Linux 에서 시도할 잠금 명령을 순서대로(설계서 §8-K 표): 세션 번호가 있으면 logind, 그다음 xdg-screensaver. 앞의 것이 성공하면 멈춘다.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn linux_lock_commands(session_id: Option<&str>) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    if let Some(id) = session_id.map(str::trim).filter(|id| !id.is_empty()) {
        commands.push(vec!["loginctl".to_string(), "lock-session".to_string(), id.to_string()]);
    }
    commands.push(vec!["xdg-screensaver".to_string(), "lock".to_string()]);
    commands
}

/// `loginctl show-session <id> -p LockedHint` 의 출력(`LockedHint=yes`) → 잠겼는가. 그 줄이 없으면 None(잴 수 없다).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_logind_locked_hint(output: &str) -> Option<bool> {
    output.lines().find_map(|line| match line.trim().strip_prefix("LockedHint=")? {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    })
}

/// 이 세션을 잠근다(Windows 10 · 11 · Server 공통). 도우미는 사용자 세션의 사용자 토큰으로 돈다 — `LockWorkStation` 은 그 세션의 대화형
/// 데스크톱에서 부른 프로세스만 된다. 잠겼는지는 `windows_session_is_locked` 로 본다.
#[cfg(windows)]
pub(crate) fn lock_windows_workstation() {
    // SAFETY: 인자 없는 요청이다 — 실패하면 0 을 돌려준다.
    if unsafe { windows_sys::Win32::System::Shutdown::LockWorkStation() } == 0 {
        agent_log!("the desktop was not locked: LockWorkStation failed: {}", std::io::Error::last_os_error());
    } else {
        agent_log!("the desktop lock was requested (LockWorkStation)");
    }
}

#[cfg(target_os = "linux")]
fn linux_program_on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(target_os = "linux")]
fn linux_session_id() -> Option<String> {
    std::env::var("XDG_SESSION_ID").ok().filter(|id| !id.trim().is_empty())
}

/// 잠글 명령이 하나라도 있는가 — `HelloAck.can_lock` 의 재료.
#[cfg(target_os = "linux")]
pub(crate) fn linux_can_lock() -> bool {
    linux_lock_commands(linux_session_id().as_deref()).iter().any(|command| linux_program_on_path(&command[0]))
}

/// X11 · Wayland 공통. 명령이 끝날 때까지 기다린다(짧다) — 자식이 남지 않는다.
#[cfg(target_os = "linux")]
pub(crate) fn lock_linux_session() {
    for command in linux_lock_commands(linux_session_id().as_deref()) {
        match std::process::Command::new(&command[0]).args(&command[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).status() {
            Ok(status) if status.success() => {
                agent_log!("the desktop lock was requested ({})", command.join(" "));
                return;
            }
            Ok(status) => agent_log!("{} failed with {status}", command.join(" ")),
            Err(error) => agent_log!("{} could not be run: {error}", command.join(" ")),
        }
    }
    agent_log!("the desktop was not locked: no lock command succeeded");
}

/// logind 가 이 세션을 잠겼다고 보는가. 세션 번호 · loginctl 이 없으면 잴 수 없다 — 잠겼다고 하지 않는다.
#[cfg(target_os = "linux")]
pub(crate) fn linux_session_is_locked() -> bool {
    let Some(id) = linux_session_id() else { return false };
    match std::process::Command::new("loginctl").args(["show-session", &id, "-p", "LockedHint"]).stdin(std::process::Stdio::null()).output() {
        // 출력은 ASCII 속성 줄이다
        Ok(output) => match parse_logind_locked_hint(&String::from_utf8_lossy(&output.stdout)) {
            Some(locked) => locked,
            None => {
                agent_log!("loginctl did not report LockedHint for session {id} ({})", output.status);
                false
            }
        },
        Err(error) => {
            agent_log!("whether session {id} is locked could not be read: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_lock_is_awaited_up_to_the_deadline_and_no_longer() {
        // 세 번째 질의에 잠긴다 — 두 번만 기다린다
        let asked = Cell::new(0);
        let slept = Cell::new(Duration::ZERO);
        assert!(desktop_locked_within(DESKTOP_LOCK_CONFIRM_TIMEOUT, || { asked.set(asked.get() + 1); asked.get() == 3 }, |d| slept.set(slept.get() + d)));
        assert_eq!((asked.get(), slept.get()), (3, DESKTOP_LOCK_CONFIRM_POLL * 2));
        // 끝내 안 잠기면 기한만큼 기다리고 false
        let slept = Cell::new(Duration::ZERO);
        assert!(!desktop_locked_within(DESKTOP_LOCK_CONFIRM_TIMEOUT, || false, |d| slept.set(slept.get() + d)));
        assert_eq!(slept.get(), DESKTOP_LOCK_CONFIRM_TIMEOUT);
        // 이미 잠겨 있으면 기다리지 않는다
        assert!(desktop_locked_within(DESKTOP_LOCK_CONFIRM_TIMEOUT, || true, |_| panic!("no wait when already locked")));
    }

    #[test]
    fn linux_tries_logind_with_the_session_then_xdg_screensaver() {
        let as_strs = |commands: Vec<Vec<String>>| commands.into_iter().map(|c| c.join(" ")).collect::<Vec<_>>();
        assert_eq!(as_strs(linux_lock_commands(Some("c2"))), ["loginctl lock-session c2", "xdg-screensaver lock"]);
        assert_eq!(as_strs(linux_lock_commands(Some("  "))), ["xdg-screensaver lock"]);
        assert_eq!(as_strs(linux_lock_commands(None)), ["xdg-screensaver lock"]);
    }

    #[test]
    fn the_logind_locked_hint_is_read_from_its_property_line() {
        assert_eq!(parse_logind_locked_hint("LockedHint=yes\n"), Some(true));
        assert_eq!(parse_logind_locked_hint("Id=2\nLockedHint=no\n"), Some(false));
        assert_eq!(parse_logind_locked_hint(""), None);
        assert_eq!(parse_logind_locked_hint("LockedHint=maybe"), None);
    }
}
