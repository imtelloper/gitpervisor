//! 프로젝트(작업 관리) IPC 커맨드(DOCS/project-tasks-design.md §7) — 얇게: 잠금 → pm_store 의 읽기·순수 함수·쓰기 → 이벤트.
//!
//! 변경은 전부 `pm_mutate` 를 탄다. 6단계 MCP 도구(mcp.rs)는 같은 함수를 `PmActor::Agent`, origin "mcp" 로 부른다(§8.1) —
//! 검증과 이력 기록이 한 곳에 있게.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::{AppHandle, Emitter};

use super::pm_store::*;
use crate::error::{ErrorCode, IpcError};
use crate::i18n::{text_files, text_git_net, text_pm};

/// 읽고-고치고-쓰기를 직렬화한다 — 모달과 별도 창이 동시에 보낸 변경이 서로를 덮지 않게.
// ponytail: 전역 락 — 프로젝트별 락은 체감 지연이 생기면.
static PM_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn pm_dir(app: &AppHandle) -> Result<PathBuf, IpcError> {
    crate::state::data_root(app)
        .map(|d| d.join("pm"))
        .ok_or_else(|| IpcError::new(ErrorCode::Io, text_git_net::data_folder_not_found()))
}

/// 신호일 뿐 진실은 다시 읽은 파일이다 — 실패해도 저장은 끝났으므로 로그만 남긴다.
fn pm_emit_changed(app: &AppHandle, project_id: Option<&str>, rev: u64, origin: &str) {
    let ev = PmChangedEvent { project_id: project_id.map(str::to_string), rev, origin: origin.to_string() };
    if let Err(e) = app.emit("pm://changed", ev) {
        log::warn!("[pm] pm://changed 알림 실패({project_id:?}): {e}"); // i18n-ok: 로그
    }
}

/// 잠금 → 읽기 → f(순수 함수) → 저장 → 이력 → 이벤트. 바뀐 게 없으면 저장·이력·이벤트 없이 현재 프로젝트를 돌려준다.
pub(crate) fn pm_mutate(
    app: &AppHandle,
    actor: PmActor,
    origin: &str,
    project_id: &str,
    f: impl FnOnce(&mut PmProject, PmActor, &str) -> Result<Vec<PmActivity>, IpcError>,
) -> Result<PmProject, IpcError> {
    let _guard = PM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = pm_dir(app)?;
    let (p, changed) = pm_mutate_project_at(&dir, project_id, chrono::Utc::now(), |p, now| f(p, actor, now))?;
    if changed {
        pm_emit_changed(app, Some(project_id), p.rev, origin);
    }
    Ok(p)
}

/// MCP 쓰기 도구(mcp_pm_tools.rs) 몫 — 프로젝트 · 작업 키 해석과 변경을 한 잠금 안에서 한다(해석과 저장 사이에 다른 창이
/// 키를 바꿔 엉뚱한 작업을 고치지 않게). f 는 pm 폴더에서 `pm_mutate_project_at` 을 부르고 (저장 뒤 프로젝트, 저장했는가, 결과)를 돌려준다.
pub(crate) fn pm_write_locked<T>(
    app: &AppHandle,
    origin: &str,
    f: impl FnOnce(&Path) -> Result<(PmProject, bool, T), String>,
) -> Result<T, String> {
    let _guard = PM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = pm_dir(app).map_err(|e| e.to_string())?;
    let (p, changed, out) = f(&dir)?;
    if changed {
        pm_emit_changed(app, Some(&p.id), p.rev, origin);
    }
    Ok(out)
}

// ───────────────────────── 조회 ─────────────────────────

#[tauri::command(async)]
pub fn pm_list_projects(app: AppHandle) -> Result<Vec<PmProjectSummary>, IpcError> {
    let today = chrono::Local::now().date_naive().format("%Y-%m-%d").to_string();
    Ok(pm_list_projects_at(&pm_dir(&app)?)?.iter().map(|p| pm_summary(p, &today)).collect())
}

#[tauri::command(async)]
pub fn pm_get_project(app: AppHandle, project_id: String) -> Result<PmProject, IpcError> {
    let dir = pm_dir(&app)?;
    pm_load_project_at(&pm_project_path(&dir, &project_id)?, &project_id)
}

#[tauri::command(async)]
pub fn pm_get_task_activity(app: AppHandle, project_id: String, task_id: String) -> Result<Vec<PmActivity>, IpcError> {
    pm_read_task_activity(&pm_dir(&app)?, &project_id, &task_id)
}

// ───────────────────────── 프로젝트 ─────────────────────────

#[tauri::command(async)]
pub fn pm_create_project(
    app: AppHandle,
    window: tauri::Window,
    project_id: String,
    name: String,
    copy_from: Option<String>,
) -> Result<PmProject, IpcError> {
    let _guard = PM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = pm_create_project_at(&pm_dir(&app)?, &project_id, &name, copy_from.as_deref(), &chrono::Utc::now().to_rfc3339())?;
    pm_emit_changed(&app, None, 0, window.label());
    Ok(p)
}

#[tauri::command(async)]
pub fn pm_update_project(
    app: AppHandle,
    window: tauri::Window,
    project_id: String,
    changes: Vec<PmProjectChange>,
) -> Result<PmProject, IpcError> {
    let dir = pm_dir(&app)?;
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, actor, now| {
        // 키 유일성은 다른 프로젝트 파일을 읽어야 안다 — 키를 바꿀 때만 읽는다(잠금 안이라 그 사이 생성과 겹치지 않는다).
        let other_keys = if changes.iter().any(|c| matches!(c, PmProjectChange::Key(_))) {
            pm_other_project_keys(&dir, &p.id)?
        } else {
            Default::default()
        };
        pm_apply_project_changes(p, &changes, &other_keys, actor, now)
    })
}

#[tauri::command(async)]
pub fn pm_delete_project(app: AppHandle, window: tauri::Window, project_id: String) -> Result<(), IpcError> {
    let _guard = PM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%3fZ").to_string();
    pm_delete_project_at(&pm_dir(&app)?, &project_id, &stamp)?;
    pm_emit_changed(&app, None, 0, window.label());
    Ok(())
}

#[tauri::command(async)]
pub fn pm_reorder_projects(app: AppHandle, window: tauri::Window, project_ids: Vec<String>) -> Result<(), IpcError> {
    for id in &project_ids {
        pm_validate_id(id)?;
    }
    let _guard = PM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pm_save_index(&pm_dir(&app)?, &project_ids)?;
    pm_emit_changed(&app, None, 0, window.label());
    Ok(())
}

// ───────────────────────── 작업 ─────────────────────────

#[tauri::command(async)]
pub fn pm_create_task(app: AppHandle, window: tauri::Window, project_id: String, draft: PmTaskDraft) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, actor, now| {
        super::pm_store::pm_create_task(p, &draft, actor, now)
    })
}

#[tauri::command(async)]
pub fn pm_change_tasks(
    app: AppHandle,
    window: tauri::Window,
    project_id: String,
    task_ids: Vec<String>,
    changes: Vec<PmTaskChange>,
) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, actor, now| {
        super::pm_store::pm_change_tasks(p, &task_ids, &changes, actor, now)
    })
}

#[tauri::command(async)]
pub fn pm_move_tasks(
    app: AppHandle,
    window: tauri::Window,
    project_id: String,
    task_ids: Vec<String>,
    before_id: Option<String>,
    changes: Vec<PmTaskChange>,
) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, actor, now| {
        super::pm_store::pm_move_tasks(p, &task_ids, before_id.as_deref(), &changes, actor, now)
    })
}

#[tauri::command(async)]
pub fn pm_delete_tasks(app: AppHandle, window: tauri::Window, project_id: String, task_ids: Vec<String>) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, actor, now| {
        super::pm_store::pm_delete_tasks(p, &task_ids, actor, now)
    })
}

#[tauri::command(async)]
pub fn pm_restore_tasks(app: AppHandle, window: tauri::Window, project_id: String, task_ids: Vec<String>) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, actor, now| {
        super::pm_store::pm_restore_tasks(p, &task_ids, actor, now)
    })
}

// ───────────────────────── 댓글 ─────────────────────────

#[tauri::command(async)]
pub fn pm_add_comment(
    app: AppHandle,
    window: tauri::Window,
    project_id: String,
    task_id: String,
    comment_id: String,
    body: String,
) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, actor, now| {
        super::pm_store::pm_add_comment(p, &task_id, &comment_id, &body, actor, now)
    })
}

#[tauri::command(async)]
pub fn pm_edit_comment(
    app: AppHandle,
    window: tauri::Window,
    project_id: String,
    task_id: String,
    comment_id: String,
    body: String,
) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, _actor, now| {
        super::pm_store::pm_edit_comment(p, &task_id, &comment_id, &body, now)
    })
}

#[tauri::command(async)]
pub fn pm_delete_comment(
    app: AppHandle,
    window: tauri::Window,
    project_id: String,
    task_id: String,
    comment_id: String,
) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, _actor, _now| {
        super::pm_store::pm_delete_comment(p, &task_id, &comment_id)
    })
}

// ───────────────────────── 뷰 ─────────────────────────

#[tauri::command(async)]
pub fn pm_save_view(app: AppHandle, window: tauri::Window, project_id: String, view: PmView) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, _actor, _now| super::pm_store::pm_save_view(p, &view))
}

#[tauri::command(async)]
pub fn pm_delete_view(app: AppHandle, window: tauri::Window, project_id: String, view_id: String) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, _actor, _now| super::pm_store::pm_delete_view(p, &view_id))
}

#[tauri::command(async)]
pub fn pm_reorder_views(app: AppHandle, window: tauri::Window, project_id: String, view_ids: Vec<String>) -> Result<PmProject, IpcError> {
    pm_mutate(&app, PmActor::User, window.label(), &project_id, |p, _actor, _now| super::pm_store::pm_reorder_views(p, &view_ids))
}

// ───────────────────────── 내보내기 ─────────────────────────

/// 표 뷰의 CSV 를 파일로 — 저장 대화상자를 Rust 가 띄우고 고른 경로에 쓴다. 경로는 프런트에서 받지 않는다(보안 경계).
/// 취소 = None. `erd_export_save` 와 같은 방식이고, 그걸 빌려 쓰지 않는 이유는 대화상자 제목 · 형식 필터가 ERD 것이라서다.
#[tauri::command(async)]
pub async fn pm_export_csv(app: AppHandle, suggested_name: String, text: String) -> Result<Option<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    // blocking_save_file 은 대화상자가 닫힐 때까지 async 워커를 붙잡는다 — 콜백 + oneshot.
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(text_pm::export_dialog_title())
        .set_file_name(&suggested_name)
        .add_filter(text_pm::export_filter_csv(), &["csv"])
        .save_file(move |picked| {
            // 받는 쪽이 사라졌으면(창이 닫힘) 쓸 곳도 없다 — 버려도 된다.
            let _ = tx.send(picked);
        });
    let picked = rx.await.map_err(|_| IpcError::new(ErrorCode::Io, text_files::file_dialog_no_response()))?;
    let Some(file) = picked else {
        return Ok(None);
    };
    let path = file.into_path().map_err(|e| IpcError::new(ErrorCode::Io, text_files::file_path_read_failed(e)))?;
    tokio::fs::write(&path, text.as_bytes())
        .await
        .map_err(|e| IpcError::new(ErrorCode::Io, text_pm::export_write_failed(path.display(), e)))?;
    Ok(Some(path.to_string_lossy().into_owned()))
}
