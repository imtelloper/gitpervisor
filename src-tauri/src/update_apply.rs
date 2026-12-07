//! 업데이트 적용 — Windows 권한 창 경로(DOCS/windows-silent-update-design.md §4.2 · U1).
//!
//! 플러그인의 Windows `install()` 은 설치 프로그램을 ShellExecuteW 로 띄우고 UAC 승인 여부와 무관하게 곧바로 프로세스를
//! 끝낸다(tauri-plugin-updater 2.10.1 updater.rs `install_inner`). 게다가 프런트는 그 전에 자식 정리(원격 수신 포함)를
//! 먼저 했다 — 2026-12-07 원격으로 쓰던 PC 에서 아무도 UAC 를 누르지 못해 설치는 시작도 안 되고 앱 · 원격 수신만 꺼진 채
//! 남았다(설계서 §1). 그래서 내려받기 · 서명 검증까지만 플러그인에 맡기고 실행은 여기서 직접 한 뒤, **설치 프로그램
//! 프로세스가 만들어진 것을 확인하고 나서야** 자식을 정리하고 끝낸다(K6 · K7). 거절 · 실패면 아무것도 끄지 않는다.

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::AppHandle;

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_update;

/// TS `UpdateApplyEvent`(src/lib/ipc.ts). 끝은 이벤트가 아니라 반환값이다 — 성공이면 반환하지 않는다(프로세스가 끝난다).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UpdateApplyEvent {
    DownloadStarted { total: Option<u64> },
    /// 누적 바이트.
    Progress { downloaded: u64 },
    /// ShellExecuteExW 는 UAC 결정까지 돌아오지 않는다 — 이 이벤트부터 InstallerStarted 까지가 권한 창 대기다.
    LaunchingInstaller,
    InstallerStarted,
}

#[tauri::command(async)]
pub async fn update_download_and_launch_installer(app: AppHandle, on_event: Channel<UpdateApplyEvent>) -> Result<(), IpcError> {
    // dev 창에서 누른 설치가 지금 쓰고 있는 설치본을 갈아엎지 않게(CLAUDE.md "여기 손대지 마라" — App.tsx 의 업데이트 확인 가드와 같은 이유).
    if cfg!(debug_assertions) {
        return Err(IpcError::new(ErrorCode::Unsupported, text_update::update_refused_in_dev_build()));
    }
    download_and_launch(app, on_event).await
}

#[cfg(not(windows))]
async fn download_and_launch(_app: AppHandle, _on_event: Channel<UpdateApplyEvent>) -> Result<(), IpcError> {
    Err(IpcError::new(ErrorCode::Unsupported, text_update::update_installer_windows_only()))
}

#[cfg(windows)]
async fn download_and_launch(app: AppHandle, on_event: Channel<UpdateApplyEvent>) -> Result<(), IpcError> {
    use std::os::windows::ffi::OsStrExt;
    use tauri_plugin_updater::UpdaterExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW;

    let update = app
        .updater()
        .map_err(|e| IpcError::new(ErrorCode::Network, text_update::update_check_failed(&e)))?
        .check()
        .await
        .map_err(|e| IpcError::new(ErrorCode::Network, text_update::update_check_failed(&e)))?
        .ok_or_else(|| IpcError::new(ErrorCode::NotFound, text_update::update_not_available()))?;

    // 채널 전송 실패는 창이 닫혀 받을 쪽이 없다는 뜻이다 — 진행 표시일 뿐이고 결과는 invoke 반환으로 간다.
    let mut started = false;
    let mut downloaded: u64 = 0;
    let bytes = update
        .download(
            |chunk, total| {
                if !started {
                    started = true;
                    let _ = on_event.send(UpdateApplyEvent::DownloadStarted { total });
                }
                downloaded += chunk as u64;
                let _ = on_event.send(UpdateApplyEvent::Progress { downloaded });
            },
            || {},
        )
        .await
        // 플러그인이 내장 공개키로 서명을 검증한 뒤에만 바이트를 돌려준다 — 서명이 틀리면 여기서 끝난다.
        .map_err(|e| IpcError::new(ErrorCode::Io, text_update::update_download_failed(&e)))?;
    let installer = write_installer(&update.version, &bytes)?;

    let _ = on_event.send(UpdateApplyEvent::LaunchingInstaller);
    let launch_path = installer.clone();
    let launched = tokio::task::spawn_blocking(move || -> Result<(), IpcError> {
        let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let file: Vec<u16> = launch_path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // 인자는 고정이다. 플러그인은 앱의 실행 인자를 `/ARGS` 로 넘기지만 우리는 넘기지 않는다 — 이 경로는 나중에 관리자 권한
        // 도우미(설계서 §6)와 같은 규칙(요청에서 인자를 받지 않는다 · K5)을 쓴다. `/P /R` 은 tauri.conf.json 의 installMode
        // "passive" 에 플러그인이 붙이는 값 그대로다(tauri-plugin-updater 2.10.1 config.rs `nsis_args`), `/UPDATE` 도 플러그인과 같다.
        let params: Vec<u16> = "/P /R /UPDATE".encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: 구조체는 전부 0으로 시작해 필요한 필드만 채운다(Win32 관례). 문자열 버퍼는 호출이 끝날 때까지 산다.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_SHOW;
        // SAFETY: info 는 위에서 유효하게 채웠다. 설치 프로그램의 매니페스트가 승격을 청하므로 동사는 "open" 이고,
        // 이 호출은 UAC 결정까지 돌아오지 않는다[미실측 — 설계서 §11 A5].
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_CANCELLED {
                return Err(IpcError::new(ErrorCode::Cancelled, text_update::update_installer_cancelled()));
            }
            return Err(IpcError::new(
                ErrorCode::Io,
                text_update::update_installer_launch_failed(launch_path.display(), std::io::Error::from_raw_os_error(err as i32)),
            ));
        }
        if info.hProcess.is_null() {
            // 실행이 다른 프로세스로 넘겨졌다(DDE 등) — exe 에선 생기지 않지만, 설치가 시작됐다는 확인 없이는 앱을 내리지 않는다(G2).
            return Err(IpcError::new(ErrorCode::Io, text_update::update_installer_no_process(launch_path.display())));
        }
        // SAFETY: SEE_MASK_NOCLOSEPROCESS 로 받은 유효 핸들이고 한 번만 닫는다. 기다리지 않는다 — 설치 프로그램은 이 앱이
        // 끝나기를 기다린다(installer-hooks.nsh 의 업데이트 모드 대기).
        unsafe { CloseHandle(info.hProcess) };
        Ok(())
    })
    .await
    .map_err(|e| IpcError::new(ErrorCode::Io, text_update::update_installer_launch_failed(installer.display(), e)))?;
    if let Err(e) = launched {
        if e.code == ErrorCode::Cancelled {
            remove_installer(&installer);
        }
        return Err(e);
    }

    let _ = on_event.send(UpdateApplyEvent::InstallerStarted);
    // 끝내기는 플러그인과 같다(process::exit). shutdown_children 이 원격 수신까지 내리고 마지막에 session::mark_clean 을 찍는다
    // (lib.rs 의 shutdown_children · prepare_relaunch 주석). kill_all 이 자식 종료를 join 으로 기다리므로 블로킹 스레드에서 돈다.
    let shutdown_app = app.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || crate::shutdown_children(&shutdown_app)).await {
        log::error!("[update] shutdown before installer handoff failed: {e}");
    }
    std::process::exit(0);
}

/// 서명 검증을 마친 바이트를 새 임시 폴더에 쓴다. tempfile 크레이트는 dev-dependency 라 쓸 수 없어 프로세스 id + 시각으로
/// 폴더 이름을 가르고 `create_dir`(이미 있으면 실패)로 만든다 — 남이 미리 만들어 둔 폴더에 쓰지 않는다.
#[cfg(windows)]
fn write_installer(version: &str, bytes: &[u8]) -> Result<std::path::PathBuf, IpcError> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        // 시계가 1970 이전이면 pid 만으로 가른다 — 겹치면 아래 create_dir 가 실패로 알린다.
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("Gitpervisor-update-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|e| IpcError::new(ErrorCode::Io, text_update::update_installer_write_failed(dir.display(), &e)))?;
    // version 은 플러그인이 semver 로 파싱한 값이라 경로 구분자가 들어올 수 없다.
    let path = dir.join(format!("Gitpervisor-{version}-setup.exe"));
    std::fs::write(&path, bytes).map_err(|e| IpcError::new(ErrorCode::Io, text_update::update_installer_write_failed(path.display(), &e)))?;
    Ok(path)
}

/// 취소된 설치 파일 정리 — 우리가 만든 파일 하나와 그 빈 폴더만 지운다(재귀 삭제 없음). 실패는 임시 폴더에 남을 뿐이라 로그만.
#[cfg(windows)]
fn remove_installer(path: &std::path::Path) {
    if let Err(e) = std::fs::remove_file(path) {
        log::warn!("[update] failed to remove cancelled installer {}: {e}", path.display());
        return;
    }
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::remove_dir(dir) {
            log::warn!("[update] failed to remove installer folder {}: {e}", dir.display());
        }
    }
}

/// `first` 의 첫 등장이 `then` 의 첫 등장보다 앞이면 참. 어느 하나라도 없으면 거짓 — 토큰이 사라진 소스가 통과하지 않게.
#[cfg_attr(not(test), allow(dead_code))]
fn appears_in_order(source: &str, first: &str, then: &str) -> bool {
    match (source.find(first), source.find(then)) {
        (Some(a), Some(b)) => a < b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::appears_in_order;

    /// 주석 줄을 걷어낸 본문 — 순서를 설명하는 주석의 토큰에 걸려 단언이 항상 참이 되지 않게.
    fn code_lines(src: &str) -> String {
        src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn update_order_helper_rejects_wrong_or_missing_tokens() {
        assert!(appears_in_order("launch(); stop();", "launch(", "stop("));
        assert!(!appears_in_order("stop(); launch();", "launch(", "stop("));
        assert!(!appears_in_order("launch();", "launch(", "stop("));
        assert!(!appears_in_order("stop();", "launch(", "stop("));
        // 뒤 토큰이 앞에도 한 번 있으면 거짓 — 정리가 실행보다 먼저 도는 경로가 하나라도 있으면 잡는다.
        assert!(!appears_in_order("stop(); launch(); stop();", "launch(", "stop("));
    }

    /// 사고(설계서 §1)의 본체: 설치 프로그램이 떠지기 전에 원격 수신을 내리면, UAC 를 누를 사람이 없을 때 PC 가 끊긴 채 남는다.
    #[test]
    fn update_windows_launches_installer_before_shutting_down() {
        let src = include_str!("update_apply.rs");
        // 이 파일의 cfg(test) 속성은 테스트 모듈 하나뿐이다 — 그 앞이 본문이다(i18n.rs 의 user_facing_korean_lines 와 같은 자르기).
        let body = src.find("#[cfg(test)]").map_or(src, |at| &src[..at]);
        assert!(
            appears_in_order(&code_lines(body), "ShellExecuteExW(&mut", "shutdown_children(&"),
            "update_apply.rs: 설치 프로그램 실행(ShellExecuteExW)이 자식 정리(shutdown_children)보다 앞이어야 한다"
        );
    }

    /// macOS · Linux: install()(Linux deb 는 그 안에서 pkexec 암호 창)이 돌아온 뒤에야 원격 수신을 포함한 자식을 정리한다.
    #[test]
    fn update_frontend_installs_before_prepare_relaunch() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/stores/updater.ts");
        let src = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path} 읽기 실패: {e}"));
        assert!(
            appears_in_order(&code_lines(&src), "await update.install()", "invoke(\"prepare_relaunch\")"),
            "src/stores/updater.ts: update.install() 이 prepare_relaunch 보다 앞이어야 한다"
        );
    }
}
