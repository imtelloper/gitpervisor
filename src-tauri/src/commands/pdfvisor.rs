//! Pdfvisor — 기능 모음의 PDF 편집기. PdfCraft(MIT OR Apache-2.0)를 고쳐 빌드한 실행 파일 `pdfvisor` 를 띄운다
//! (출처 · 패치 scripts/pdfvisor-native/PROVENANCE.md). 찾기 · 띄우기 · 문서 검사는 bundled_editor.rs. 앱 안 PDF 뷰어
//! (src/components/pdf)와 따로다 — 파일 트리의 더블클릭은 그쪽, 우클릭 메뉴가 이쪽을 연다.

use tauri::{AppHandle, State};

use super::bundled_editor::BundledEditor;
use crate::error::IpcError;
use crate::state::AppState;

pub(super) const PDFVISOR: BundledEditor = BundledEditor {
    bin: "pdfvisor",
    name: "Pdfvisor",
    doc_ext: "pdf",
    debug_exe_env: "GPV_PDFVISOR_EXE",
    data_dir_env: "PDFCRAFT_CONFIG_DIR",
    ffmpeg_env: "PDFVISOR_FFMPEG",
    notices_new_ffmpeg: false,
    // 옵션을 하나라도 붙이면 떠 있는 창에 파일을 넘기지 않고 파일마다 새 프로세스가 뜬다(업스트림 startup.rs 의 may_hand_off).
    open_file_args: &[],
};

#[tauri::command(async)]
pub fn pdfvisor_available() -> Result<bool, IpcError> {
    Ok(PDFVISOR.is_available())
}

#[tauri::command(async)]
pub fn pdfvisor_launch(app: AppHandle) -> Result<(), IpcError> {
    PDFVISOR.launch(&app, None)
}

/// 프로젝트 안의 `.pdf` 파일을 Pdfvisor 로 연다.
#[tauri::command(async)]
pub fn pdfvisor_open_project_file(app: AppHandle, state: State<'_, AppState>, project_id: String, rel_path: String) -> Result<(), IpcError> {
    PDFVISOR.open_project_file(&app, &state, &project_id, &rel_path)
}
