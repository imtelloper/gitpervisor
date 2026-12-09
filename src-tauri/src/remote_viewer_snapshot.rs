//! 뷰어 창의 스냅샷 파일 저장(DOCS/remote-rustdesk-adoption-design.md H · session-18).
//!
//! 뷰어 창은 상대가 보낸 비트스트림을 푸는 창이라 저장 대화상자 · 파일 쓰기 권한을 받지 않는다(T11). 그래서 창은 PNG 바이트만
//! 넘기고, 대화상자와 쓰기는 이 커맨드가 한다 — 경로는 사용자가 대화상자에서 고른 것뿐이다(창이 정하지 않는다).
//! 화면 내용(바이트)은 로그에 남기지 않는다.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::ipc::Request;
use tauri::Manager;

use crate::commands::request_body_bytes;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_files, text_remote};

/// 창이 보낼 수 있는 PNG 의 상한. 4K 화면 PNG 가 수 MB 이므로 넉넉한 값이다 — 넘는 본문은 창이 이상한 것이다.
const SNAPSHOT_MAX_BYTES: usize = 64 * 1024 * 1024;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// 대화상자가 떠 있는 동안 또 부르면 거절한다 — 악성 창이 대화상자를 겹겹이 띄우지 못하게.
static SNAPSHOT_DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Debug, PartialEq, Eq)]
enum SnapshotRejection {
    TooLarge(usize),
    NotPng,
}

fn check_snapshot_png(bytes: &[u8]) -> Result<(), SnapshotRejection> {
    if bytes.len() > SNAPSHOT_MAX_BYTES {
        return Err(SnapshotRejection::TooLarge(bytes.len()));
    }
    if !bytes.starts_with(&PNG_SIGNATURE) {
        return Err(SnapshotRejection::NotPng);
    }
    Ok(())
}

/// 대화상자가 닫힐 때(어느 길로든) 잠금을 푼다.
struct DialogOpenGuard;

impl Drop for DialogOpenGuard {
    fn drop(&mut self) {
        SNAPSHOT_DIALOG_OPEN.store(false, Ordering::Release);
    }
}

/// 요청 본문(PNG)을 저장 대화상자에서 고른 곳에 쓴다. 취소하면 None, 썼으면 그 경로.
#[tauri::command(async)]
pub async fn remote_viewer_save_snapshot(webview: tauri::Webview, request: Request<'_>) -> Result<Option<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    let Some(bytes) = request_body_bytes(request.body()) else {
        return Err(IpcError::new(ErrorCode::Io, text_files::raw_body_required()));
    };
    check_snapshot_png(&bytes).map_err(|rejection| match rejection {
        SnapshotRejection::TooLarge(len) => IpcError::new(ErrorCode::Io, text_remote::remote_viewer_snapshot_too_large(len, SNAPSHOT_MAX_BYTES)),
        SnapshotRejection::NotPng => IpcError::new(ErrorCode::Io, text_remote::remote_viewer_snapshot_not_png()),
    })?;
    if SNAPSHOT_DIALOG_OPEN.swap(true, Ordering::AcqRel) {
        return Err(IpcError::new(ErrorCode::Busy, text_remote::remote_viewer_snapshot_busy()));
    }
    let _open = DialogOpenGuard;

    // blocking_save_file 은 대화상자가 닫힐 때까지 async 워커를 붙잡는다 — 콜백 + oneshot(pm_export_csv 와 같은 방식).
    let (tx, rx) = tokio::sync::oneshot::channel();
    webview
        .app_handle()
        .dialog()
        .file()
        .set_parent(&webview.window())
        .set_title(text_remote::remote_viewer_snapshot_dialog_title())
        .set_file_name("remote-screen.png")
        .add_filter(text_remote::remote_viewer_snapshot_filter(), &["png"])
        .save_file(move |picked| {
            // 받는 쪽이 사라졌으면(창이 닫힘) 쓸 곳도 없다 — 버려도 된다.
            let _ = tx.send(picked);
        });
    let picked = rx.await.map_err(|_| IpcError::new(ErrorCode::Io, text_files::file_dialog_no_response()))?;
    let Some(file) = picked else {
        return Ok(None);
    };
    let path = file.into_path().map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_path_read_failed(e)))?;
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_remote::remote_viewer_snapshot_write_failed(path.display(), e)))?;
    log::info!("[remote-viewer] snapshot saved: {} ({} bytes)", path.display(), bytes.len());
    Ok(Some(path.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(len: usize) -> Vec<u8> {
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.resize(len, 0);
        bytes
    }

    #[test]
    fn snapshot_accepts_only_png_within_the_size_cap() {
        assert_eq!(check_snapshot_png(&png_of(8)), Ok(()));
        assert_eq!(check_snapshot_png(&png_of(SNAPSHOT_MAX_BYTES)), Ok(()));
        assert_eq!(check_snapshot_png(&png_of(SNAPSHOT_MAX_BYTES + 1)), Err(SnapshotRejection::TooLarge(SNAPSHOT_MAX_BYTES + 1)));
        assert_eq!(check_snapshot_png(&[]), Err(SnapshotRejection::NotPng));
        assert_eq!(check_snapshot_png(&PNG_SIGNATURE[..7]), Err(SnapshotRejection::NotPng));
        // JPEG · 실행 파일 머리는 PNG 가 아니다
        assert_eq!(check_snapshot_png(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0, 0]), Err(SnapshotRejection::NotPng));
        assert_eq!(check_snapshot_png(b"MZ\x90\x00\x03\x00\x00\x00\x04"), Err(SnapshotRejection::NotPng));
    }
}
