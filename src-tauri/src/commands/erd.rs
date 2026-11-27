//! ERD IPC 커맨드(DOCS/erd-design.md §5) — 얇게: 락 → 읽기 → erd_store/erd_compare/erd_sync 순수 함수 → 원자적 쓰기.
//! nexus 의 엔티티 단위 REST(BACKEND/apiErd/erdRouter.py)를 1:1 로 옮겼다. 파일이 프로젝트 단위라 엔티티 커맨드에 projectId 가 먼저 붙는다.

use std::path::PathBuf;
use std::sync::Mutex;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::Deserialize;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use super::erd_compare::{compare, ErdCompareResult};
use super::erd_store::*;
use super::erd_sync::{sync_schema, ErdSyncSummary};
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_erd, text_files, text_git_net};

/// 읽고-고치고-쓰기를 직렬화한다 — 두 창이나 `Promise.all` 로 동시에 온 패치가 서로를 덮지 않게.
// ponytail: 전역 락 — 프로젝트별 락은 체감 지연이 생기면.
static ERD_LOCK: Mutex<()> = Mutex::new(());

fn erd_dir(app: &AppHandle) -> Result<PathBuf, IpcError> {
    crate::state::data_root(app)
        .map(|d| d.join("erd"))
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::data_folder_not_found()))
}

/// 프로젝트 하나를 고치고 저장한다. updatedAt 은 f 보다 먼저 갱신한다 — f 가 돌려주는 프로젝트에도 새 시각이 실린다
/// (f 가 실패하면 저장하지 않으니 시각만 바뀌는 일은 없다).
fn mutate_project<T>(
    app: &AppHandle,
    project_id: &str,
    f: impl FnOnce(&mut ErdProjectFull) -> Result<T, IpcError>,
) -> Result<T, IpcError> {
    validate_project_id(project_id)?;
    let _guard = ERD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = erd_dir(app)?;
    let mut full = load_project_at(&project_path(&dir, project_id), project_id)?;
    full.project.updated_at = now();
    let out = f(&mut full)?;
    save_project_at(&dir, &full)?;
    Ok(out)
}

fn read_project(app: &AppHandle, project_id: &str) -> Result<ErdProjectFull, IpcError> {
    validate_project_id(project_id)?;
    let dir = erd_dir(app)?;
    load_project_at(&project_path(&dir, project_id), project_id)
}

/// 새 프로젝트를 저장하고 목록용 메타를 돌려준다.
fn insert_project(app: &AppHandle, full: ErdProjectFull) -> Result<ErdProject, IpcError> {
    let _guard = ERD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    save_project_at(&erd_dir(app)?, &full)?;
    Ok(full.project)
}

// ───────────────────────── 제품군 ─────────────────────────

#[tauri::command(async)]
pub fn erd_product_lines_list(app: AppHandle) -> Result<Vec<ErdProductLineView>, IpcError> {
    let dir = erd_dir(&app)?;
    Ok(product_line_views(&load_product_lines(&dir)?, &load_all_projects(&dir)?))
}

#[tauri::command(async)]
pub fn erd_product_line_create(app: AppHandle, input: ErdProductLineCreate) -> Result<ErdProductLineView, IpcError> {
    let _guard = ERD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = erd_dir(&app)?;
    let mut lines = load_product_lines(&dir)?;
    let (line, created) = product_line_create(&mut lines, input, &now())?;
    if created {
        save_product_lines(&dir, &lines)?;
    }
    let erd_count = load_all_projects(&dir)?
        .iter()
        .filter(|p| p.project.product_line_id.as_deref() == Some(line.id.as_str()))
        .count();
    Ok(ErdProductLineView { line, erd_count })
}

#[tauri::command(async)]
pub fn erd_product_line_update(
    app: AppHandle,
    product_line_id: String,
    patch: ErdProductLinePatch,
) -> Result<ErdProductLineView, IpcError> {
    let _guard = ERD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = erd_dir(&app)?;
    let mut lines = load_product_lines(&dir)?;
    let line = product_line_update(&mut lines, &product_line_id, patch, &now())?;
    save_product_lines(&dir, &lines)?;
    let erd_count = load_all_projects(&dir)?
        .iter()
        .filter(|p| p.project.product_line_id.as_deref() == Some(product_line_id.as_str()))
        .count();
    Ok(ErdProductLineView { line, erd_count })
}

/// 이 제품군을 쓰던 ERD 는 미분류로 — 제품군을 먼저 지우면 중간에 실패해도 남는 건 "이름 없는 참조"뿐이고
/// 목록이 그것을 미분류로 보여 준다(summarize 가 이름을 못 찾으면 null).
#[tauri::command(async)]
pub fn erd_product_line_delete(app: AppHandle, product_line_id: String) -> Result<(), IpcError> {
    let _guard = ERD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = erd_dir(&app)?;
    let mut lines = load_product_lines(&dir)?;
    product_line_delete(&mut lines, &product_line_id)?;
    save_product_lines(&dir, &lines)?;
    for mut p in load_all_projects(&dir)? {
        if p.project.product_line_id.as_deref() == Some(product_line_id.as_str()) {
            p.project.product_line_id = None;
            p.project.updated_at = now();
            save_project_at(&dir, &p)?;
        }
    }
    Ok(())
}

#[tauri::command(async)]
pub fn erd_product_lines_reorder(app: AppHandle, orders: Vec<ErdProductLineOrder>) -> Result<(), IpcError> {
    let _guard = ERD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = erd_dir(&app)?;
    let mut lines = load_product_lines(&dir)?;
    product_lines_reorder(&mut lines, orders, &now());
    save_product_lines(&dir, &lines)
}

// ───────────────────────── 프로젝트 ─────────────────────────

#[tauri::command(async)]
pub fn erd_projects_list(app: AppHandle) -> Result<Vec<ErdProjectSummary>, IpcError> {
    let dir = erd_dir(&app)?;
    Ok(summarize(load_all_projects(&dir)?, &load_product_lines(&dir)?))
}

#[tauri::command(async)]
pub fn erd_project_get(app: AppHandle, project_id: String) -> Result<ErdProjectFull, IpcError> {
    read_project(&app, &project_id)
}

#[tauri::command(async)]
pub fn erd_project_create(app: AppHandle, input: ErdProjectCreate) -> Result<ErdProject, IpcError> {
    insert_project(&app, new_project(input, &now())?)
}

#[tauri::command(async)]
pub fn erd_project_update(app: AppHandle, project_id: String, patch: ErdProjectPatch) -> Result<ErdProject, IpcError> {
    mutate_project(&app, &project_id, |full| {
        apply_project_patch(&mut full.project, patch)?;
        Ok(full.project.clone())
    })
}

/// 이 프로젝트를 직전 버전(base)으로 가리키던 프로젝트의 baseProjectId 를 비운다(nexus 와 같다).
#[tauri::command(async)]
pub fn erd_project_delete(app: AppHandle, project_id: String) -> Result<(), IpcError> {
    validate_project_id(&project_id)?;
    let _guard = ERD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = erd_dir(&app)?;
    delete_project_file(&dir, &project_id)?;
    for mut p in load_all_projects(&dir)? {
        if p.project.base_project_id.as_deref() == Some(project_id.as_str()) {
            p.project.base_project_id = None;
            save_project_at(&dir, &p)?;
        }
    }
    Ok(())
}

#[tauri::command(async)]
pub fn erd_project_duplicate(app: AppHandle, project_id: String) -> Result<ErdProject, IpcError> {
    let src = read_project(&app, &project_id)?;
    insert_project(&app, duplicate_project(&src, &now()))
}

#[tauri::command(async)]
pub fn erd_project_new_version(
    app: AppHandle,
    project_id: String,
    input: ErdNewVersionRequest,
) -> Result<ErdProject, IpcError> {
    let src = read_project(&app, &project_id)?;
    insert_project(&app, new_version_project(&src, input, &now())?)
}

#[tauri::command(async)]
pub fn erd_project_compare(app: AppHandle, base_id: String, target_id: String) -> Result<ErdCompareResult, IpcError> {
    Ok(compare(&read_project(&app, &base_id)?, &read_project(&app, &target_id)?))
}

#[tauri::command(async)]
pub fn erd_project_import(app: AppHandle, input: ErdImportRequest) -> Result<ErdProject, IpcError> {
    insert_project(&app, import_project(input, &now())?)
}

#[tauri::command(async)]
pub fn erd_project_sync_schema(
    app: AppHandle,
    project_id: String,
    input: ErdImportRequest,
) -> Result<ErdSyncSummary, IpcError> {
    mutate_project(&app, &project_id, |full| Ok(sync_schema(full, input)))
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ErdExportPayload {
    Text { text: String },
    Png { base64: String },
}

/// 저장 대화상자를 Rust 가 띄우고 고른 경로에 쓴다 — 경로는 프런트에서 받지 않는다(보안 경계). 취소 = None.
#[tauri::command(async)]
pub async fn erd_export_save(
    app: AppHandle,
    suggested_name: String,
    payload: ErdExportPayload,
) -> Result<Option<String>, IpcError> {
    let bytes = match &payload {
        ErdExportPayload::Text { text } => text.clone().into_bytes(),
        ErdExportPayload::Png { base64 } => B64
            .decode(base64.trim())
            .map_err(|e| IpcError::new(ErrorCode::Io, text_erd::export_png_decode_failed(e)))?,
    };
    let lower = suggested_name.to_ascii_lowercase();
    let (filter_name, exts): (&str, &[&str]) = match &payload {
        ErdExportPayload::Png { .. } => (text_erd::export_filter_png(), &["png"]),
        ErdExportPayload::Text { .. } if lower.ends_with(".sql") => (text_erd::export_filter_sql(), &["sql"]),
        ErdExportPayload::Text { .. } if lower.ends_with(".json") => (text_erd::export_filter_json(), &["json"]),
        ErdExportPayload::Text { .. } => (text_erd::export_filter_text(), &["txt"]),
    };
    // blocking_save_file 은 대화상자가 닫힐 때까지 async 워커를 붙잡는다 — 콜백 + oneshot(image_doc::asset_pick_file 과 같은 방식).
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(text_erd::export_dialog_title())
        .set_file_name(&suggested_name)
        .add_filter(filter_name, exts)
        .save_file(move |picked| {
            // 받는 쪽이 사라졌으면(창이 닫힘) 쓸 곳도 없다 — 버려도 된다.
            let _ = tx.send(picked);
        });
    let picked = rx
        .await
        .map_err(|_| IpcError::new(ErrorCode::Io, text_files::file_dialog_no_response()))?;
    let Some(file) = picked else {
        return Ok(None);
    };
    let path = file
        .into_path()
        .map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_path_read_failed(e)))?;
    tokio::fs::write(&path, &bytes)
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_erd::export_write_failed(path.display(), e)))?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

// ───────────────────────── 테이블 ─────────────────────────

#[tauri::command(async)]
pub fn erd_table_create(app: AppHandle, project_id: String, input: ErdTableCreate) -> Result<ErdTable, IpcError> {
    mutate_project(&app, &project_id, |full| Ok(table_create(full, input)))
}

#[tauri::command(async)]
pub fn erd_table_update(
    app: AppHandle,
    project_id: String,
    table_id: String,
    patch: ErdTablePatch,
) -> Result<ErdTable, IpcError> {
    mutate_project(&app, &project_id, |full| table_update(full, &table_id, patch))
}

#[tauri::command(async)]
pub fn erd_table_delete(app: AppHandle, project_id: String, table_id: String) -> Result<(), IpcError> {
    mutate_project(&app, &project_id, |full| table_delete(full, &table_id))
}

#[tauri::command(async)]
pub fn erd_tables_update(app: AppHandle, project_id: String, items: Vec<ErdTableBulkPatch>) -> Result<(), IpcError> {
    mutate_project(&app, &project_id, |full| {
        tables_update(full, items);
        Ok(())
    })
}

// ───────────────────────── 컬럼 ─────────────────────────

#[tauri::command(async)]
pub fn erd_column_create(
    app: AppHandle,
    project_id: String,
    table_id: String,
    input: ErdColumnCreate,
) -> Result<ErdColumn, IpcError> {
    mutate_project(&app, &project_id, |full| column_create(full, &table_id, input))
}

#[tauri::command(async)]
pub fn erd_column_update(
    app: AppHandle,
    project_id: String,
    column_id: String,
    patch: ErdColumnPatch,
) -> Result<ErdColumn, IpcError> {
    mutate_project(&app, &project_id, |full| column_update(full, &column_id, patch))
}

#[tauri::command(async)]
pub fn erd_column_delete(app: AppHandle, project_id: String, column_id: String) -> Result<(), IpcError> {
    mutate_project(&app, &project_id, |full| column_delete(full, &column_id))
}

#[tauri::command(async)]
pub fn erd_columns_reorder(
    app: AppHandle,
    project_id: String,
    table_id: String,
    orders: Vec<ErdColumnOrder>,
) -> Result<(), IpcError> {
    mutate_project(&app, &project_id, |full| columns_reorder(full, &table_id, orders))
}

// ───────────────────────── 관계·메모 ─────────────────────────

#[tauri::command(async)]
pub fn erd_relation_create(app: AppHandle, project_id: String, input: ErdRelationCreate) -> Result<ErdRelation, IpcError> {
    mutate_project(&app, &project_id, |full| relation_create(full, input))
}

#[tauri::command(async)]
pub fn erd_relation_update(
    app: AppHandle,
    project_id: String,
    relation_id: String,
    patch: ErdRelationPatch,
) -> Result<ErdRelation, IpcError> {
    mutate_project(&app, &project_id, |full| relation_update(full, &relation_id, patch))
}

#[tauri::command(async)]
pub fn erd_relation_delete(app: AppHandle, project_id: String, relation_id: String) -> Result<(), IpcError> {
    mutate_project(&app, &project_id, |full| relation_delete(full, &relation_id))
}

#[tauri::command(async)]
pub fn erd_memo_create(app: AppHandle, project_id: String, input: ErdMemoCreate) -> Result<ErdMemo, IpcError> {
    mutate_project(&app, &project_id, |full| Ok(memo_create(full, input)))
}

#[tauri::command(async)]
pub fn erd_memo_update(
    app: AppHandle,
    project_id: String,
    memo_id: String,
    patch: ErdMemoPatch,
) -> Result<ErdMemo, IpcError> {
    mutate_project(&app, &project_id, |full| memo_update(full, &memo_id, patch))
}

#[tauri::command(async)]
pub fn erd_memo_delete(app: AppHandle, project_id: String, memo_id: String) -> Result<(), IpcError> {
    mutate_project(&app, &project_id, |full| memo_delete(full, &memo_id))
}
