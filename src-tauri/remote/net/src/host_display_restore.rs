//! 세션이 바꾼 모니터 해상도의 복구 파일(원격 도입 설계서 §8-N) — net 쪽: 적기 · 남은 파일로 도우미 돌리기 · 지우기.
//!
//! 되돌리는 정본은 도우미의 세션 끝 정리다(`RestoreDisplayModes` 단계). 도우미가 `SessionEnded` 로 답했으면 그 정리가 돌았으니 파일만
//! 지운다. 답 없이 죽었으면(강제 종료 · 패닉 중 죽음) 도우미를 `--restore-displays <파일>` 로 한 번 돌리고 지운다. net 까지 죽었으면 다음에
//! 호스트 net 이 뜰 때(`serve` 처음) 같은 일을 한다. 세션은 한 번에 하나라(정책) 파일을 두 세션이 나눠 쓰지 않는다 — 앞 세션의 연결
//! 태스크가 끝난(이 정리를 마친) 뒤에야 다음 세션이 선다.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use gpv_remote_core::display_restore_file::{encode_display_restore_file, parse_display_restore_file, with_first_display_mode, AGENT_RESTORE_DISPLAYS_ARG};
use gpv_remote_core::wire::RemoteDisplayMode;

use crate::host_agent_link::HostAgentCommandLine;
use crate::host_peers::write_file_atomically;

pub use gpv_remote_core::display_restore_file::DISPLAY_RESTORE_FILE_NAME as HOST_DISPLAY_RESTORE_FILE_NAME;

/// 복구 파일 경로를 받아 해상도를 되돌린다. 제품은 도우미 실행 파일을 그 모드로 돌리고(`agent_display_restorer`), 통합 테스트는 부른 것만 센다.
pub type HostDisplayRestorer = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// 도우미가 바꿨다고 알린 모니터의 **처음** 해상도를 파일에 더한다 — 이미 적힌 모니터는 그대로 둔다. 임시 파일 + rename 으로 쓴다.
pub(crate) fn record_display_mode_original(path: &Path, device: &str, original: RemoteDisplayMode) -> io::Result<()> {
    let mut entries = match std::fs::read(path) {
        Ok(bytes) => parse_display_restore_file(&bytes).unwrap_or_else(|problem| {
            // 읽지 못하는 파일은 되돌리는 데도 못 쓴다 — 새 항목으로 덮는다
            eprintln!("remote-net: {} was replaced: {problem}", path.display());
            Vec::new()
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    if !with_first_display_mode(&mut entries, device, original) {
        return Err(io::Error::other(format!("display {device} has an unusable name or mode, or the file is full")));
    }
    write_file_atomically(path, &encode_display_restore_file(&entries))
}

/// 파일이 남아 있으면 `restorer` 를 한 번 돌리고 지운다. 되돌리기가 실패해도 지운다 — 다음 시작마다 같은 실패를 되풀이하지 않게(로그에 남는다).
pub(crate) async fn restore_displays_from_leftover_file(path: PathBuf, restorer: HostDisplayRestorer) {
    match std::fs::metadata(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(e) => eprintln!("remote-net: {} could not be checked, trying to restore from it anyway: {e}", path.display()),
    }
    let restore_path = path.clone();
    match tokio::task::spawn_blocking(move || restorer(&restore_path)).await {
        Ok(Ok(())) => eprintln!("remote-net: display modes left by a session were restored from {}", path.display()),
        Ok(Err(e)) => eprintln!("remote-net: display modes in {} were not restored: {e}", path.display()),
        Err(e) => eprintln!("remote-net: the display restore task for {} ended abnormally: {e}", path.display()),
    }
    remove_display_restore_file(&path);
}

pub(crate) fn remove_display_restore_file(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("remote-net: {} could not be removed: {e}", path.display()),
    }
}

/// 도우미를 `--restore-displays <파일>` 로 돌린다(가짜 도우미면 같은 기록 파일을 붙인다). 끝날 때까지 기다린다 — 그 모드는 해상도를 되돌리고
/// 곧바로 끝난다.
// ponytail: 기한 없이 기다린다(승격 토큰 검사 `ask_agent_whether_token_is_elevated` 와 같다). 드라이버가 모드 변경에서 멈추는 일이 실제로
// 보이면 wait_timeout 으로 감싼다.
pub fn agent_display_restorer(command_line: HostAgentCommandLine) -> HostDisplayRestorer {
    Arc::new(move |path| {
        let mut command = std::process::Command::new(&command_line.agent_exe);
        command.arg(AGENT_RESTORE_DISPLAYS_ARG).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit());
        #[cfg(feature = "local-test-relay")]
        if let Some(log) = &command_line.fake_input_log {
            command.arg("--fake").arg("--fake-input-log").arg(log);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let status = command.status().map_err(|e| io::Error::other(format!("agent {} could not be run to restore display modes: {e}", command_line.agent_exe.display())))?;
        if !status.success() {
            return Err(io::Error::other(format!("agent {} restoring display modes exited with {status}", command_line.agent_exe.display())));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_peers::scratch_state_dir;
    use std::sync::Mutex;

    fn mode(width: u32, height: u32) -> RemoteDisplayMode {
        RemoteDisplayMode { width, height }
    }

    #[test]
    fn the_file_keeps_the_first_mode_of_each_display_and_replaces_an_unreadable_file() {
        let dir = scratch_state_dir("display-restore-record");
        let path = dir.join(HOST_DISPLAY_RESTORE_FILE_NAME);
        record_display_mode_original(&path, r"\\.\DISPLAY1", mode(1024, 768)).unwrap();
        record_display_mode_original(&path, r"\\.\DISPLAY1", mode(1600, 900)).unwrap();
        record_display_mode_original(&path, r"\\.\DISPLAY2", mode(1920, 1080)).unwrap();
        let entries = parse_display_restore_file(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(entries.iter().map(|entry| (entry.device.as_str(), entry.mode())).collect::<Vec<_>>(), [(r"\\.\DISPLAY1", mode(1024, 768)), (r"\\.\DISPLAY2", mode(1920, 1080))]);
        assert!(record_display_mode_original(&path, "bad\u{0}name", mode(800, 600)).is_err());

        std::fs::write(&path, b"{broken").unwrap();
        record_display_mode_original(&path, "HDMI-1", mode(800, 600)).unwrap();
        assert_eq!(parse_display_restore_file(&std::fs::read(&path).unwrap()).unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_leftover_file_is_restored_once_and_removed_even_when_the_restore_fails() {
        let dir = scratch_state_dir("display-restore-leftover");
        let path = dir.join(HOST_DISPLAY_RESTORE_FILE_NAME);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let restorer = |result: io::Result<()>| -> HostDisplayRestorer {
            let calls = calls.clone();
            let result = Mutex::new(Some(result));
            Arc::new(move |path: &Path| {
                calls.lock().unwrap_or_else(|e| e.into_inner()).push(path.to_path_buf());
                result.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or(Ok(()))
            })
        };
        // 파일이 없으면 돌리지 않는다
        restore_displays_from_leftover_file(path.clone(), restorer(Ok(()))).await;
        assert!(calls.lock().unwrap_or_else(|e| e.into_inner()).is_empty());

        record_display_mode_original(&path, "HDMI-1", mode(800, 600)).unwrap();
        restore_displays_from_leftover_file(path.clone(), restorer(Err(io::Error::other("agent missing")))).await;
        assert_eq!(*calls.lock().unwrap_or_else(|e| e.into_inner()), [path.clone()]);
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
