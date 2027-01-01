//! Filmvisor — 기능 모음의 영상 편집기. FilmCraft(MIT OR Apache-2.0)를 고쳐 빌드한 실행 파일 `filmvisor` 를 띄운다
//! (출처 · 패치 scripts/filmvisor-native/PROVENANCE.md). 찾기 · 띄우기 · 문서 검사는 bundled_editor.rs.

use tauri::{AppHandle, State};

use super::bundled_editor::BundledEditor;
use crate::error::IpcError;
use crate::state::AppState;

pub(super) const FILMVISOR: BundledEditor = BundledEditor {
    bin: "filmvisor",
    name: "Filmvisor",
    doc_ext: "fcproj",
    debug_exe_env: "GPV_FILMVISOR_EXE",
    data_dir_env: "FILMCRAFT_DATA_DIR",
    ffmpeg_env: "FILMVISOR_FFMPEG",
    notices_new_ffmpeg: true,
    open_file_args: &[],
};

#[tauri::command(async)]
pub fn filmvisor_available() -> Result<bool, IpcError> {
    Ok(FILMVISOR.is_available())
}

#[tauri::command(async)]
pub fn filmvisor_launch(app: AppHandle) -> Result<(), IpcError> {
    FILMVISOR.launch(&app, None)
}

/// 프로젝트 안의 `.fcproj` 파일을 Filmvisor 로 연다.
#[tauri::command(async)]
pub fn filmvisor_open_project_file(app: AppHandle, state: State<'_, AppState>, project_id: String, rel_path: String) -> Result<(), IpcError> {
    FILMVISOR.open_project_file(&app, &state, &project_id, &rel_path)
}
