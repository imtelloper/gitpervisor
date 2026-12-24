//! Figvisor — 기능 모음의 인터페이스 디자인 도구. FigCraft(MIT OR Apache-2.0)를 고쳐 빌드한 실행 파일 `figvisor` 를 띄운다
//! (출처 · 패치 scripts/figvisor-native/PROVENANCE.md). 찾기 · 띄우기 · 문서 검사는 bundled_editor.rs.

use tauri::{AppHandle, State};

use super::bundled_editor::BundledEditor;
use crate::error::IpcError;
use crate::state::AppState;

pub(super) const FIGVISOR: BundledEditor = BundledEditor {
    bin: "figvisor",
    name: "Figvisor",
    doc_ext: "figcraft",
    debug_exe_env: "GPV_FIGVISOR_EXE",
    data_dir_env: "FIGCRAFT_CONFIG_DIR",
    ffmpeg_env: None,
    // 이미 떠 있는 프로세스에 파일을 넘기지 못해 따로 뜰 때 지난 세션까지 복원하면 같은 문서가 두 창에 열려 나중 저장이 앞 편집을 덮는다.
    open_file_args: &["--fresh"],
};

#[tauri::command(async)]
pub fn figvisor_available() -> Result<bool, IpcError> {
    Ok(FIGVISOR.is_available())
}

#[tauri::command(async)]
pub fn figvisor_launch(app: AppHandle) -> Result<(), IpcError> {
    FIGVISOR.launch(&app, None)
}

/// 프로젝트 안의 `.figcraft` 파일을 Figvisor 로 연다.
#[tauri::command(async)]
pub fn figvisor_open_project_file(app: AppHandle, state: State<'_, AppState>, project_id: String, rel_path: String) -> Result<(), IpcError> {
    FIGVISOR.open_project_file(&app, &state, &project_id, &rel_path)
}
