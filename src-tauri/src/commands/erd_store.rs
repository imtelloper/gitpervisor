//! ERD 저장 — 구조체(`src/lib/erd-types.ts` 와 1:1)·저장 경로·id 검증·읽기/쓰기·엔티티 조작 순수 함수.
//! 설계 DOCS/erd-design.md §3·§4. 엔티티 조작은 nexus `BACKEND/apiErd/erdService.py` 를 옮긴 것이다.
//!
//! 프로젝트 하나 = `<data_root>/erd/projects/<id>.json` 하나(테이블·관계·메모·썸네일 포함). 쓰기는 state.rs 와 같은
//! 원자적 쓰기(`save_bytes_at`)를 탄다. 읽고-고치고-쓰기 직렬화는 커맨드 쪽 `ERD_LOCK`(commands/erd.rs)이 맡는다.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_erd;

// ───────────────────────── 구조체(디스크·IPC) ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum ErdEndCount {
    #[default]
    One,
    Many,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum ErdViewMode {
    Logical,
    Physical,
    #[default]
    Both,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdColumn {
    pub id: String,
    pub table_id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub col_type: String,
    pub domain: Option<String>,
    pub is_primary_key: bool,
    pub is_nullable: bool,
    pub default_value: Option<String>,
    pub comment: Option<String>,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdTable {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub comment: Option<String>,
    pub color: Option<String>,
    pub pos_x: f64,
    pub pos_y: f64,
    pub columns: Vec<ErdColumn>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdRelation {
    pub id: String,
    pub project_id: String,
    pub from_table_id: String,
    pub from_column_id: String,
    pub to_table_id: String,
    pub to_column_id: String,
    pub from_count: ErdEndCount,
    pub from_optional: bool,
    pub to_count: ErdEndCount,
    pub to_optional: bool,
    pub identifying: bool,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdMemo {
    pub id: String,
    pub project_id: String,
    pub content: String,
    pub color: Option<String>,
    pub pos_x: f64,
    pub pos_y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdDbSource {
    pub connection_id: String,
    pub database: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdProject {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub tag: Option<String>,
    pub product_line_id: Option<String>,
    pub version: Option<String>,
    pub base_project_id: Option<String>,
    pub source: Option<ErdDbSource>,
    pub view_mode: ErdViewMode,
    pub canvas_width: i64,
    pub canvas_height: i64,
    pub display_domain: bool,
    pub display_type: bool,
    pub display_null: bool,
    pub display_default: bool,
    pub display_comment: bool,
    pub thumbnail: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// nexus `ErdProjectBase` 기본값.
impl Default for ErdProject {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: None,
            tag: None,
            product_line_id: None,
            version: None,
            base_project_id: None,
            source: None,
            view_mode: ErdViewMode::Both,
            canvas_width: 6000,
            canvas_height: 4000,
            display_domain: false,
            display_type: true,
            display_null: true,
            display_default: false,
            display_comment: false,
            thumbnail: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdProjectFull {
    #[serde(flatten)]
    pub project: ErdProject,
    #[serde(default)]
    pub tables: Vec<ErdTable>,
    #[serde(default)]
    pub relations: Vec<ErdRelation>,
    #[serde(default)]
    pub memos: Vec<ErdMemo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdProjectSummary {
    #[serde(flatten)]
    pub project: ErdProject,
    pub table_count: usize,
    pub product_line_name: Option<String>,
    pub product_line_sort_order: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdProductLine {
    pub id: String,
    pub name: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// 목록 응답 — `erdCount` 는 저장하지 않고 읽을 때 센다.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdProductLineView {
    #[serde(flatten)]
    pub line: ErdProductLine,
    pub erd_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ProductLinesFile {
    product_lines: Vec<ErdProductLine>,
}

// ───────────────────────── 요청 페이로드 ─────────────────────────

/// Patch 의 nullable 필드: 키 없음 = `None`(그대로), `null` = `Some(None)`(비움).
fn some_or_null<'de, D, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdProjectCreate {
    pub name: String,
    pub description: Option<String>,
    pub tag: Option<String>,
    pub product_line_id: Option<String>,
    pub version: Option<String>,
    pub source: Option<ErdDbSource>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdProjectPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub tag: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub product_line_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub version: Option<Option<String>>,
    #[serde(default)]
    pub view_mode: Option<ErdViewMode>,
    #[serde(default)]
    pub canvas_width: Option<i64>,
    #[serde(default)]
    pub canvas_height: Option<i64>,
    #[serde(default)]
    pub display_domain: Option<bool>,
    #[serde(default)]
    pub display_type: Option<bool>,
    #[serde(default)]
    pub display_null: Option<bool>,
    #[serde(default)]
    pub display_default: Option<bool>,
    #[serde(default)]
    pub display_comment: Option<bool>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub thumbnail: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdTableCreate {
    pub name: Option<String>,
    pub comment: Option<String>,
    pub color: Option<String>,
    pub pos_x: Option<f64>,
    pub pos_y: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdTablePatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub comment: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub color: Option<Option<String>>,
    #[serde(default)]
    pub pos_x: Option<f64>,
    #[serde(default)]
    pub pos_y: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdTableBulkPatch {
    pub table_id: String,
    pub patch: ErdTablePatch,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdColumnCreate {
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub col_type: Option<String>,
    pub domain: Option<String>,
    pub is_primary_key: Option<bool>,
    pub is_nullable: Option<bool>,
    pub default_value: Option<String>,
    pub comment: Option<String>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdColumnPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "type")]
    pub col_type: Option<String>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub domain: Option<Option<String>>,
    #[serde(default)]
    pub is_primary_key: Option<bool>,
    #[serde(default)]
    pub is_nullable: Option<bool>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub default_value: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub comment: Option<Option<String>>,
    #[serde(default)]
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdColumnOrder {
    pub column_id: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdRelationCreate {
    pub from_table_id: String,
    pub from_column_id: String,
    pub to_table_id: String,
    pub to_column_id: String,
    pub from_count: Option<ErdEndCount>,
    pub from_optional: Option<bool>,
    pub to_count: Option<ErdEndCount>,
    pub to_optional: Option<bool>,
    pub identifying: Option<bool>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdRelationPatch {
    #[serde(default)]
    pub from_count: Option<ErdEndCount>,
    #[serde(default)]
    pub from_optional: Option<bool>,
    #[serde(default)]
    pub to_count: Option<ErdEndCount>,
    #[serde(default)]
    pub to_optional: Option<bool>,
    #[serde(default)]
    pub identifying: Option<bool>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub label: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdMemoCreate {
    pub content: Option<String>,
    pub color: Option<String>,
    pub pos_x: Option<f64>,
    pub pos_y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdMemoPatch {
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub color: Option<Option<String>>,
    #[serde(default)]
    pub pos_x: Option<f64>,
    #[serde(default)]
    pub pos_y: Option<f64>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdImportColumn {
    pub id: String,
    #[serde(flatten)]
    pub column: ErdColumnCreate,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdImportTable {
    pub id: String,
    #[serde(flatten)]
    pub table: ErdTableCreate,
    #[serde(default)]
    pub columns: Vec<ErdImportColumn>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErdImportRelation {
    #[serde(flatten)]
    pub relation: ErdRelationCreate,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdImportRequest {
    pub project: ErdProjectCreate,
    pub tables: Vec<ErdImportTable>,
    pub relations: Vec<ErdImportRelation>,
    pub memos: Vec<ErdMemoCreate>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdProductLineCreate {
    pub name: String,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdProductLinePatch {
    pub name: Option<String>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdProductLineOrder {
    pub product_line_id: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ErdNewVersionRequest {
    pub version: String,
    pub product_line_id: Option<String>,
    pub name: Option<String>,
}

// ───────────────────────── id·시각·검증 ─────────────────────────

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn bad_input(msg: impl Into<String>) -> IpcError {
    IpcError::new(ErrorCode::Io, msg)
}

fn not_found(msg: String) -> IpcError {
    IpcError::new(ErrorCode::NotFound, msg)
}

/// 프로젝트 id 는 파일 이름이 된다 — `../x` 같은 값이 경로를 벗어나지 못하게 파일을 건드리기 전에 거른다.
pub fn validate_project_id(id: &str) -> Result<(), IpcError> {
    let ok = (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(bad_input(text_erd::invalid_project_id(id)))
    }
}

fn trimmed_name(name: &str) -> Result<String, IpcError> {
    let n = name.trim();
    if n.is_empty() {
        Err(bad_input(text_erd::name_required()))
    } else {
        Ok(n.to_string())
    }
}

// 편집기는 3MB 이하 파일을 받는다 — base64 로 4/3배(정확히 4MiB) + `data:image/...;base64,` 머리라 4MiB 상한이면 경계 파일이 거절된다.
const MAX_THUMBNAIL_BYTES: usize = 4 * 1024 * 1024 + 256;

// ponytail: 썸네일이 프로젝트 파일 안에 있어 위치 하나 바꿔도 통째로 다시 쓴다 — 쓰기 지연이 체감되면 분리 파일로.
fn validate_thumbnail(t: &Option<String>) -> Result<(), IpcError> {
    match t {
        None => Ok(()),
        Some(s) if !s.starts_with("data:image/") => Err(bad_input(text_erd::thumbnail_invalid())),
        Some(s) if s.len() > MAX_THUMBNAIL_BYTES => Err(bad_input(text_erd::thumbnail_too_large())),
        Some(_) => Ok(()),
    }
}

// ───────────────────────── 경로·읽기·쓰기 ─────────────────────────

pub fn projects_dir(erd_dir: &Path) -> PathBuf {
    erd_dir.join("projects")
}

pub fn project_path(erd_dir: &Path, id: &str) -> PathBuf {
    projects_dir(erd_dir).join(format!("{id}.json"))
}

fn product_lines_path(erd_dir: &Path) -> PathBuf {
    erd_dir.join("product-lines.json")
}

/// 손상 파일은 조용히 버리지 않는다(state.rs `load_json_at` 과 같은 이유) — `.corrupt` 로 옮겨 손으로 되살릴 수 있게 한다.
fn quarantine(path: &Path, why: &str) {
    let backup = path.with_extension("corrupt");
    let moved = std::fs::rename(path, &backup);
    log::error!(
        "[erd] {} 를 읽지 못했습니다({why}) — 원본 보관: {}", // i18n-ok: 로그
        path.display(),
        match moved {
            Ok(()) => backup.display().to_string(),
            Err(e) => format!("실패 {e}"), // i18n-ok: 로그
        },
    );
}

fn save_json_file<T: Serialize>(path: &Path, value: &T) -> Result<(), IpcError> {
    let fail = |e: String| IpcError::new(ErrorCode::Io, text_erd::file_save_failed(path.display(), e));
    let bytes = serde_json::to_vec(value).map_err(|e| fail(e.to_string()))?;
    crate::state::save_bytes_at(path, &bytes).map_err(|e| fail(e.to_string()))
}

pub fn load_project_at(path: &Path, id: &str) -> Result<ErdProjectFull, IpcError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found(text_erd::project_not_found(id))),
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_erd::file_read_failed(path.display(), e))),
    };
    serde_json::from_str(&text).map_err(|e| {
        quarantine(path, &e.to_string());
        IpcError::new(ErrorCode::Io, text_erd::file_corrupt(path.display()))
    })
}

pub fn save_project_at(erd_dir: &Path, full: &ErdProjectFull) -> Result<(), IpcError> {
    save_json_file(&project_path(erd_dir, &full.project.id), full)
}

pub fn delete_project_file(erd_dir: &Path, id: &str) -> Result<(), IpcError> {
    let path = project_path(erd_dir, id);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(not_found(text_erd::project_not_found(id))),
        Err(e) => Err(IpcError::new(ErrorCode::Io, text_erd::file_delete_failed(path.display(), e))),
    }
}

/// 모든 프로젝트 — 손상 파일은 격리하고 목록에서 뺀다(하나가 깨졌다고 목록 전체를 못 보게 하지 않는다).
pub fn load_all_projects(erd_dir: &Path) -> Result<Vec<ErdProjectFull>, IpcError> {
    let dir = projects_dir(erd_dir);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_erd::file_read_failed(dir.display(), e))),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| IpcError::new(ErrorCode::Io, text_erd::file_read_failed(dir.display(), e)))?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        match load_project_at(&path, &id) {
            Ok(p) => out.push(p),
            // 격리는 load_project_at 이 했다. 사라진 파일(동시 삭제)도 목록에서 빠지면 그만이다.
            Err(e) => log::warn!("[erd] 목록에서 뺌 {}: {}", path.display(), e.message), // i18n-ok: 로그
        }
    }
    Ok(out)
}

pub fn load_product_lines(erd_dir: &Path) -> Result<Vec<ErdProductLine>, IpcError> {
    let path = product_lines_path(erd_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_erd::file_read_failed(path.display(), e))),
    };
    match serde_json::from_str::<ProductLinesFile>(&text) {
        Ok(f) => Ok(f.product_lines),
        Err(e) => {
            quarantine(&path, &e.to_string());
            Err(IpcError::new(ErrorCode::Io, text_erd::file_corrupt(path.display())))
        }
    }
}

pub fn save_product_lines(erd_dir: &Path, lines: &[ErdProductLine]) -> Result<(), IpcError> {
    save_json_file(&product_lines_path(erd_dir), &ProductLinesFile { product_lines: lines.to_vec() })
}

// ───────────────────────── 목록 조립 ─────────────────────────

pub fn summarize(projects: Vec<ErdProjectFull>, lines: &[ErdProductLine]) -> Vec<ErdProjectSummary> {
    let by_id: HashMap<&str, &ErdProductLine> = lines.iter().map(|l| (l.id.as_str(), l)).collect();
    let mut out: Vec<ErdProjectSummary> = projects
        .into_iter()
        .map(|p| {
            let line = p.project.product_line_id.as_deref().and_then(|id| by_id.get(id));
            ErdProjectSummary {
                table_count: p.tables.len(),
                product_line_name: line.map(|l| l.name.clone()),
                product_line_sort_order: line.map(|l| l.sort_order),
                project: p.project,
            }
        })
        .collect();
    // RFC 3339(같은 UTC 표기)라 문자열 비교가 곧 시각 비교다.
    out.sort_by(|a, b| b.project.updated_at.cmp(&a.project.updated_at));
    out
}

pub fn product_line_views(lines: &[ErdProductLine], projects: &[ErdProjectFull]) -> Vec<ErdProductLineView> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for p in projects {
        if let Some(id) = p.project.product_line_id.as_deref() {
            *counts.entry(id).or_default() += 1;
        }
    }
    let mut out: Vec<ErdProductLineView> = lines
        .iter()
        .map(|l| ErdProductLineView { erd_count: counts.get(l.id.as_str()).copied().unwrap_or(0), line: l.clone() })
        .collect();
    out.sort_by(|a, b| a.line.sort_order.cmp(&b.line.sort_order).then_with(|| a.line.name.cmp(&b.line.name)));
    out
}

// ───────────────────────── 프로젝트 ─────────────────────────

pub fn new_project(input: ErdProjectCreate, now: &str) -> Result<ErdProjectFull, IpcError> {
    Ok(ErdProjectFull {
        project: ErdProject {
            id: new_id(),
            name: trimmed_name(&input.name)?,
            description: input.description,
            tag: input.tag,
            product_line_id: input.product_line_id.filter(|s| !s.trim().is_empty()),
            version: input.version,
            source: input.source,
            created_at: now.to_string(),
            updated_at: now.to_string(),
            ..ErdProject::default()
        },
        ..ErdProjectFull::default()
    })
}

pub fn apply_project_patch(p: &mut ErdProject, patch: ErdProjectPatch) -> Result<(), IpcError> {
    if let Some(t) = &patch.thumbnail {
        validate_thumbnail(t)?;
    }
    if let Some(n) = patch.name {
        p.name = trimmed_name(&n)?;
    }
    if let Some(v) = patch.description {
        p.description = v;
    }
    if let Some(v) = patch.tag {
        p.tag = v;
    }
    if let Some(v) = patch.product_line_id {
        p.product_line_id = v.filter(|s| !s.trim().is_empty());
    }
    if let Some(v) = patch.version {
        p.version = v;
    }
    if let Some(v) = patch.view_mode {
        p.view_mode = v;
    }
    if let Some(v) = patch.canvas_width {
        p.canvas_width = v;
    }
    if let Some(v) = patch.canvas_height {
        p.canvas_height = v;
    }
    if let Some(v) = patch.display_domain {
        p.display_domain = v;
    }
    if let Some(v) = patch.display_type {
        p.display_type = v;
    }
    if let Some(v) = patch.display_null {
        p.display_null = v;
    }
    if let Some(v) = patch.display_default {
        p.display_default = v;
    }
    if let Some(v) = patch.display_comment {
        p.display_comment = v;
    }
    if let Some(v) = patch.thumbnail {
        p.thumbnail = v;
    }
    Ok(())
}

/// nexus `_clone_children` — 테이블·컬럼·관계·메모를 새 id 로 깊은 복사한다. 매핑에 없는 참조를 가진 관계는 버린다.
fn clone_children(src: &ErdProjectFull, new_project_id: &str) -> (Vec<ErdTable>, Vec<ErdRelation>, Vec<ErdMemo>) {
    let mut table_map: HashMap<&str, String> = HashMap::new();
    let mut column_map: HashMap<&str, String> = HashMap::new();
    let mut tables = Vec::with_capacity(src.tables.len());
    for t in &src.tables {
        let tid = new_id();
        table_map.insert(t.id.as_str(), tid.clone());
        let columns = t
            .columns
            .iter()
            .map(|c| {
                let cid = new_id();
                column_map.insert(c.id.as_str(), cid.clone());
                ErdColumn { id: cid, table_id: tid.clone(), ..c.clone() }
            })
            .collect();
        tables.push(ErdTable { id: tid, project_id: new_project_id.to_string(), columns, ..t.clone() });
    }
    let relations = src
        .relations
        .iter()
        .filter_map(|r| {
            Some(ErdRelation {
                id: new_id(),
                project_id: new_project_id.to_string(),
                from_table_id: table_map.get(r.from_table_id.as_str())?.clone(),
                from_column_id: column_map.get(r.from_column_id.as_str())?.clone(),
                to_table_id: table_map.get(r.to_table_id.as_str())?.clone(),
                to_column_id: column_map.get(r.to_column_id.as_str())?.clone(),
                ..r.clone()
            })
        })
        .collect();
    let memos = src
        .memos
        .iter()
        .map(|m| ErdMemo { id: new_id(), project_id: new_project_id.to_string(), ..m.clone() })
        .collect();
    (tables, relations, memos)
}

/// 복제·새 버전 공통. `source` 는 복사하지 않는다 — "ERD 보기"가 재사용할 대상이 둘이 되지 않게.
fn deep_copy(src: &ErdProjectFull, project: ErdProject) -> ErdProjectFull {
    let (tables, relations, memos) = clone_children(src, &project.id);
    ErdProjectFull { project, tables, relations, memos }
}

pub fn duplicate_project(src: &ErdProjectFull, now: &str) -> ErdProjectFull {
    let project = ErdProject {
        id: new_id(),
        name: format!("{}{}", src.project.name, text_erd::project_copy_suffix()),
        base_project_id: None,
        source: None,
        created_at: now.to_string(),
        updated_at: now.to_string(),
        ..src.project.clone()
    };
    deep_copy(src, project)
}

pub fn new_version_project(
    src: &ErdProjectFull,
    req: ErdNewVersionRequest,
    now: &str,
) -> Result<ErdProjectFull, IpcError> {
    let version = req.version.trim();
    if version.is_empty() {
        return Err(bad_input(text_erd::version_required()));
    }
    let non_empty = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let project = ErdProject {
        id: new_id(),
        name: non_empty(req.name).unwrap_or_else(|| src.project.name.clone()),
        product_line_id: non_empty(req.product_line_id).or_else(|| src.project.product_line_id.clone()),
        version: Some(version.to_string()),
        base_project_id: Some(src.project.id.clone()),
        source: None,
        created_at: now.to_string(),
        updated_at: now.to_string(),
        ..src.project.clone()
    };
    Ok(deep_copy(src, project))
}

fn column_from_create(input: ErdColumnCreate, id: String, table_id: &str, sort_order: i64) -> ErdColumn {
    ErdColumn {
        id,
        table_id: table_id.to_string(),
        name: input.name.unwrap_or_else(|| "column".into()),
        col_type: input.col_type.unwrap_or_else(|| "VARCHAR".into()),
        domain: input.domain,
        is_primary_key: input.is_primary_key.unwrap_or(false),
        is_nullable: input.is_nullable.unwrap_or(true),
        default_value: input.default_value,
        comment: input.comment,
        sort_order,
    }
}

fn table_from_create(input: ErdTableCreate, id: String, project_id: &str) -> ErdTable {
    ErdTable {
        id,
        project_id: project_id.to_string(),
        name: input.name.unwrap_or_else(|| "table".into()),
        comment: input.comment,
        color: input.color,
        pos_x: input.pos_x.unwrap_or(0.0),
        pos_y: input.pos_y.unwrap_or(0.0),
        columns: Vec::new(),
    }
}

fn relation_from_create(input: ErdRelationCreate, project_id: &str) -> ErdRelation {
    ErdRelation {
        id: new_id(),
        project_id: project_id.to_string(),
        from_table_id: input.from_table_id,
        from_column_id: input.from_column_id,
        to_table_id: input.to_table_id,
        to_column_id: input.to_column_id,
        from_count: input.from_count.unwrap_or(ErdEndCount::Many),
        from_optional: input.from_optional.unwrap_or(true),
        to_count: input.to_count.unwrap_or(ErdEndCount::One),
        to_optional: input.to_optional.unwrap_or(false),
        identifying: input.identifying.unwrap_or(false),
        label: input.label,
    }
}

fn memo_from_create(input: ErdMemoCreate, project_id: &str) -> ErdMemo {
    ErdMemo {
        id: new_id(),
        project_id: project_id.to_string(),
        content: input.content.unwrap_or_default(),
        color: input.color,
        pos_x: input.pos_x.unwrap_or(0.0),
        pos_y: input.pos_y.unwrap_or(0.0),
        width: input.width.unwrap_or(220.0),
        height: input.height.unwrap_or(140.0),
    }
}

/// 가져온 테이블·관계를 새 id 로 — 반환은 (테이블, 임시 테이블 id → 새 id, 임시 컬럼 id → 새 id).
/// erd_sync 의 새 테이블 추가도 같은 길을 탄다.
pub fn materialize_import_tables(
    tables: Vec<ErdImportTable>,
    project_id: &str,
) -> (Vec<ErdTable>, HashMap<String, String>, HashMap<String, String>) {
    let mut table_map = HashMap::new();
    let mut column_map = HashMap::new();
    let mut out = Vec::with_capacity(tables.len());
    for t in tables {
        let tid = new_id();
        table_map.insert(t.id, tid.clone());
        let mut table = table_from_create(t.table, tid.clone(), project_id);
        for (i, c) in t.columns.into_iter().enumerate() {
            let cid = new_id();
            column_map.insert(c.id, cid.clone());
            let order = c.column.sort_order.unwrap_or(i as i64);
            table.columns.push(column_from_create(c.column, cid, &tid, order));
        }
        out.push(table);
    }
    (out, table_map, column_map)
}

/// 임시 id 의 관계를 매핑해 만든다 — 하나라도 매핑이 안 되면 None(버린다).
pub fn map_import_relation(
    r: ErdRelationCreate,
    project_id: &str,
    table_map: &HashMap<String, String>,
    column_map: &HashMap<String, String>,
) -> Option<ErdRelation> {
    let mapped = ErdRelationCreate {
        from_table_id: table_map.get(&r.from_table_id)?.clone(),
        from_column_id: column_map.get(&r.from_column_id)?.clone(),
        to_table_id: table_map.get(&r.to_table_id)?.clone(),
        to_column_id: column_map.get(&r.to_column_id)?.clone(),
        ..r
    };
    Some(relation_from_create(mapped, project_id))
}

/// nexus `import_project` — 클라이언트 id 는 임시값이라 전부 새로 발급하고 관계 참조를 바꾼다.
pub fn import_project(req: ErdImportRequest, now: &str) -> Result<ErdProjectFull, IpcError> {
    let mut full = new_project(req.project, now)?;
    let pid = full.project.id.clone();
    let (tables, table_map, column_map) = materialize_import_tables(req.tables, &pid);
    full.relations = req
        .relations
        .into_iter()
        .filter_map(|r| map_import_relation(r.relation, &pid, &table_map, &column_map))
        .collect();
    full.tables = tables;
    full.memos = req.memos.into_iter().map(|m| memo_from_create(m, &pid)).collect();
    Ok(full)
}

// ───────────────────────── 테이블 ─────────────────────────

fn table_mut<'a>(full: &'a mut ErdProjectFull, table_id: &str) -> Result<&'a mut ErdTable, IpcError> {
    full.tables
        .iter_mut()
        .find(|t| t.id == table_id)
        .ok_or_else(|| not_found(text_erd::table_not_found(table_id)))
}

fn apply_table_patch(t: &mut ErdTable, patch: ErdTablePatch) {
    if let Some(v) = patch.name {
        t.name = v;
    }
    if let Some(v) = patch.comment {
        t.comment = v;
    }
    if let Some(v) = patch.color {
        t.color = v;
    }
    if let Some(v) = patch.pos_x {
        t.pos_x = v;
    }
    if let Some(v) = patch.pos_y {
        t.pos_y = v;
    }
}

pub fn table_create(full: &mut ErdProjectFull, input: ErdTableCreate) -> ErdTable {
    let t = table_from_create(input, new_id(), &full.project.id);
    full.tables.push(t.clone());
    t
}

pub fn table_update(full: &mut ErdProjectFull, table_id: &str, patch: ErdTablePatch) -> Result<ErdTable, IpcError> {
    let t = table_mut(full, table_id)?;
    apply_table_patch(t, patch);
    Ok(t.clone())
}

/// 테이블 삭제 + 그 테이블이 물린 관계 정리.
pub fn table_delete(full: &mut ErdProjectFull, table_id: &str) -> Result<(), IpcError> {
    let before = full.tables.len();
    full.tables.retain(|t| t.id != table_id);
    if full.tables.len() == before {
        return Err(not_found(text_erd::table_not_found(table_id)));
    }
    full.relations.retain(|r| r.from_table_id != table_id && r.to_table_id != table_id);
    Ok(())
}

/// 자동 정렬·자동 색상 — 없는 tableId 는 건너뛴다(그 사이 다른 창이 지웠을 수 있다).
pub fn tables_update(full: &mut ErdProjectFull, items: Vec<ErdTableBulkPatch>) {
    for item in items {
        if let Some(t) = full.tables.iter_mut().find(|t| t.id == item.table_id) {
            apply_table_patch(t, item.patch);
        }
    }
}

// ───────────────────────── 컬럼 ─────────────────────────

fn column_mut<'a>(full: &'a mut ErdProjectFull, column_id: &str) -> Result<&'a mut ErdColumn, IpcError> {
    full.tables
        .iter_mut()
        .flat_map(|t| t.columns.iter_mut())
        .find(|c| c.id == column_id)
        .ok_or_else(|| not_found(text_erd::column_not_found(column_id)))
}

/// sortOrder 가 없거나 0 이면 그 테이블 마지막(최대 + 1, 빈 테이블이면 0) — nexus `ErdColumnService.create`.
pub fn column_create(full: &mut ErdProjectFull, table_id: &str, input: ErdColumnCreate) -> Result<ErdColumn, IpcError> {
    let t = table_mut(full, table_id)?;
    let order = match input.sort_order {
        Some(o) if o != 0 => o,
        _ => t.columns.iter().map(|c| c.sort_order).max().map_or(0, |m| m + 1),
    };
    let c = column_from_create(input, new_id(), table_id, order);
    t.columns.push(c.clone());
    Ok(c)
}

pub fn column_update(full: &mut ErdProjectFull, column_id: &str, patch: ErdColumnPatch) -> Result<ErdColumn, IpcError> {
    let c = column_mut(full, column_id)?;
    if let Some(v) = patch.name {
        c.name = v;
    }
    if let Some(v) = patch.col_type {
        c.col_type = v;
    }
    if let Some(v) = patch.domain {
        c.domain = v;
    }
    if let Some(v) = patch.is_primary_key {
        c.is_primary_key = v;
    }
    if let Some(v) = patch.is_nullable {
        c.is_nullable = v;
    }
    if let Some(v) = patch.default_value {
        c.default_value = v;
    }
    if let Some(v) = patch.comment {
        c.comment = v;
    }
    if let Some(v) = patch.sort_order {
        c.sort_order = v;
    }
    Ok(c.clone())
}

/// 컬럼 삭제 + 그 컬럼이 물린 관계 정리.
pub fn column_delete(full: &mut ErdProjectFull, column_id: &str) -> Result<(), IpcError> {
    let mut found = false;
    for t in &mut full.tables {
        let before = t.columns.len();
        t.columns.retain(|c| c.id != column_id);
        found |= t.columns.len() != before;
    }
    if !found {
        return Err(not_found(text_erd::column_not_found(column_id)));
    }
    full.relations.retain(|r| r.from_column_id != column_id && r.to_column_id != column_id);
    Ok(())
}

pub fn columns_reorder(full: &mut ErdProjectFull, table_id: &str, orders: Vec<ErdColumnOrder>) -> Result<(), IpcError> {
    let t = table_mut(full, table_id)?;
    for o in orders {
        if let Some(c) = t.columns.iter_mut().find(|c| c.id == o.column_id) {
            c.sort_order = o.sort_order;
        }
    }
    Ok(())
}

// ───────────────────────── 관계·메모 ─────────────────────────

pub fn relation_create(full: &mut ErdProjectFull, input: ErdRelationCreate) -> Result<ErdRelation, IpcError> {
    let has_col = |tid: &str, cid: &str| full.tables.iter().any(|t| t.id == tid && t.columns.iter().any(|c| c.id == cid));
    if !full.tables.iter().any(|t| t.id == input.from_table_id) {
        return Err(not_found(text_erd::table_not_found(&input.from_table_id)));
    }
    if !full.tables.iter().any(|t| t.id == input.to_table_id) {
        return Err(not_found(text_erd::table_not_found(&input.to_table_id)));
    }
    if !has_col(&input.from_table_id, &input.from_column_id) {
        return Err(not_found(text_erd::column_not_found(&input.from_column_id)));
    }
    if !has_col(&input.to_table_id, &input.to_column_id) {
        return Err(not_found(text_erd::column_not_found(&input.to_column_id)));
    }
    let r = relation_from_create(input, &full.project.id);
    full.relations.push(r.clone());
    Ok(r)
}

pub fn relation_update(full: &mut ErdProjectFull, relation_id: &str, patch: ErdRelationPatch) -> Result<ErdRelation, IpcError> {
    let r = full
        .relations
        .iter_mut()
        .find(|r| r.id == relation_id)
        .ok_or_else(|| not_found(text_erd::relation_not_found(relation_id)))?;
    if let Some(v) = patch.from_count {
        r.from_count = v;
    }
    if let Some(v) = patch.from_optional {
        r.from_optional = v;
    }
    if let Some(v) = patch.to_count {
        r.to_count = v;
    }
    if let Some(v) = patch.to_optional {
        r.to_optional = v;
    }
    if let Some(v) = patch.identifying {
        r.identifying = v;
    }
    if let Some(v) = patch.label {
        r.label = v;
    }
    Ok(r.clone())
}

pub fn relation_delete(full: &mut ErdProjectFull, relation_id: &str) -> Result<(), IpcError> {
    let before = full.relations.len();
    full.relations.retain(|r| r.id != relation_id);
    if full.relations.len() == before {
        return Err(not_found(text_erd::relation_not_found(relation_id)));
    }
    Ok(())
}

pub fn memo_create(full: &mut ErdProjectFull, input: ErdMemoCreate) -> ErdMemo {
    let m = memo_from_create(input, &full.project.id);
    full.memos.push(m.clone());
    m
}

pub fn memo_update(full: &mut ErdProjectFull, memo_id: &str, patch: ErdMemoPatch) -> Result<ErdMemo, IpcError> {
    let m = full
        .memos
        .iter_mut()
        .find(|m| m.id == memo_id)
        .ok_or_else(|| not_found(text_erd::memo_not_found(memo_id)))?;
    if let Some(v) = patch.content {
        m.content = v;
    }
    if let Some(v) = patch.color {
        m.color = v;
    }
    if let Some(v) = patch.pos_x {
        m.pos_x = v;
    }
    if let Some(v) = patch.pos_y {
        m.pos_y = v;
    }
    if let Some(v) = patch.width {
        m.width = v;
    }
    if let Some(v) = patch.height {
        m.height = v;
    }
    Ok(m.clone())
}

pub fn memo_delete(full: &mut ErdProjectFull, memo_id: &str) -> Result<(), IpcError> {
    let before = full.memos.len();
    full.memos.retain(|m| m.id != memo_id);
    if full.memos.len() == before {
        return Err(not_found(text_erd::memo_not_found(memo_id)));
    }
    Ok(())
}

// ───────────────────────── 제품군 ─────────────────────────

/// 같은 이름이면 새로 만들지 않고 기존 것을 돌려준다(nexus 와 같다). 반환 bool = 새로 만들었는가(저장 필요).
pub fn product_line_create(
    lines: &mut Vec<ErdProductLine>,
    input: ErdProductLineCreate,
    now: &str,
) -> Result<(ErdProductLine, bool), IpcError> {
    let name = trimmed_name(&input.name)?;
    if let Some(existing) = lines.iter().find(|l| l.name == name) {
        return Ok((existing.clone(), false));
    }
    let line = ErdProductLine {
        id: new_id(),
        name,
        sort_order: input.sort_order.unwrap_or(0),
        created_at: now.to_string(),
        updated_at: now.to_string(),
    };
    lines.push(line.clone());
    Ok((line, true))
}

/// 빈 이름은 nexus 처럼 무시(이름은 그대로), 다른 제품군과 같은 이름이면 Conflict.
pub fn product_line_update(
    lines: &mut [ErdProductLine],
    id: &str,
    patch: ErdProductLinePatch,
    now: &str,
) -> Result<ErdProductLine, IpcError> {
    let name = patch.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    if let Some(n) = &name {
        if lines.iter().any(|l| l.id != id && &l.name == n) {
            return Err(IpcError::new(ErrorCode::Conflict, text_erd::product_line_name_duplicate(n)));
        }
    }
    let line = lines
        .iter_mut()
        .find(|l| l.id == id)
        .ok_or_else(|| not_found(text_erd::product_line_not_found(id)))?;
    if let Some(n) = name {
        line.name = n;
    }
    if let Some(o) = patch.sort_order {
        line.sort_order = o;
    }
    line.updated_at = now.to_string();
    Ok(line.clone())
}

pub fn product_line_delete(lines: &mut Vec<ErdProductLine>, id: &str) -> Result<(), IpcError> {
    let before = lines.len();
    lines.retain(|l| l.id != id);
    if lines.len() == before {
        return Err(not_found(text_erd::product_line_not_found(id)));
    }
    Ok(())
}

pub fn product_lines_reorder(lines: &mut [ErdProductLine], orders: Vec<ErdProductLineOrder>, now: &str) {
    for o in orders {
        if let Some(l) = lines.iter_mut().find(|l| l.id == o.product_line_id) {
            l.sort_order = o.sort_order;
            l.updated_at = now.to_string();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn col(id: &str, table_id: &str, name: &str, order: i64) -> ErdColumn {
        ErdColumn {
            id: id.into(),
            table_id: table_id.into(),
            name: name.into(),
            col_type: "INT".into(),
            is_nullable: true,
            sort_order: order,
            ..ErdColumn::default()
        }
    }

    pub(crate) fn table(id: &str, name: &str, cols: Vec<ErdColumn>) -> ErdTable {
        ErdTable { id: id.into(), project_id: "p".into(), name: name.into(), columns: cols, ..ErdTable::default() }
    }

    pub(crate) fn rel(id: &str, ft: &str, fc: &str, tt: &str, tc: &str) -> ErdRelation {
        ErdRelation {
            id: id.into(),
            project_id: "p".into(),
            from_table_id: ft.into(),
            from_column_id: fc.into(),
            to_table_id: tt.into(),
            to_column_id: tc.into(),
            from_count: ErdEndCount::Many,
            ..ErdRelation::default()
        }
    }

    /// users(id) ← orders(id, user_id), 관계 하나·메모 하나.
    pub(crate) fn sample() -> ErdProjectFull {
        ErdProjectFull {
            project: ErdProject {
                id: "p".into(),
                name: "Shop".into(),
                source: Some(ErdDbSource { connection_id: "c".into(), database: "db".into() }),
                ..ErdProject::default()
            },
            tables: vec![
                table("t1", "users", vec![col("c1", "t1", "id", 0)]),
                table("t2", "orders", vec![col("c2", "t2", "id", 0), col("c3", "t2", "user_id", 1)]),
            ],
            relations: vec![rel("r1", "t2", "c3", "t1", "c1")],
            memos: vec![ErdMemo { id: "m1".into(), project_id: "p".into(), ..ErdMemo::default() }],
        }
    }

    #[test]
    fn erd_project_id_validation_blocks_path_escape() {
        assert!(validate_project_id("0f8f-AB12").is_ok());
        assert!(validate_project_id(&"a".repeat(64)).is_ok());
        for bad in ["", "../x", "a/b", "a\\b", "a.json", "가"] {
            assert!(validate_project_id(bad).is_err(), "{bad:?} 가 통과했다");
        }
        assert!(validate_project_id(&"a".repeat(65)).is_err());
    }

    fn all_ids(p: &ErdProjectFull) -> Vec<String> {
        let mut v = vec![p.project.id.clone()];
        for t in &p.tables {
            v.push(t.id.clone());
            v.extend(t.columns.iter().map(|c| c.id.clone()));
        }
        v.extend(p.relations.iter().map(|r| r.id.clone()));
        v.extend(p.memos.iter().map(|m| m.id.clone()));
        v
    }

    fn assert_relations_resolve(p: &ErdProjectFull) {
        for r in &p.relations {
            let ft = p.tables.iter().find(|t| t.id == r.from_table_id).expect("from 테이블");
            assert!(ft.columns.iter().any(|c| c.id == r.from_column_id));
            let tt = p.tables.iter().find(|t| t.id == r.to_table_id).expect("to 테이블");
            assert!(tt.columns.iter().any(|c| c.id == r.to_column_id));
            assert_eq!(r.project_id, p.project.id);
        }
    }

    #[test]
    fn erd_duplicate_remaps_every_id_and_drops_source() {
        let mut src = sample();
        src.relations.push(rel("broken", "t2", "nope", "t1", "c1"));
        let copy = duplicate_project(&src, "2026-01-01T00:00:00Z");
        let old = all_ids(&src);
        assert!(all_ids(&copy).iter().all(|id| !old.contains(id)), "옛 id 가 남았다");
        assert_eq!(copy.relations.len(), 1, "깨진 관계는 버려야 한다");
        assert_relations_resolve(&copy);
        assert!(copy.project.source.is_none());
        assert!(copy.project.name.starts_with("Shop") && copy.project.name.len() > 4);
        assert_eq!(copy.memos.len(), 1);
        assert!(copy.tables.iter().flat_map(|t| &t.columns).all(|c| copy.tables.iter().any(|t| t.id == c.table_id)));
    }

    #[test]
    fn erd_new_version_inherits_and_links_base() {
        let mut src = sample();
        src.project.product_line_id = Some("pl".into());
        let req = ErdNewVersionRequest { version: " 1.1 ".into(), product_line_id: Some(" ".into()), name: None };
        let v = new_version_project(&src, req, "now").unwrap();
        assert_eq!(v.project.version.as_deref(), Some("1.1"));
        assert_eq!(v.project.base_project_id.as_deref(), Some("p"));
        assert_eq!(v.project.product_line_id.as_deref(), Some("pl"));
        assert_eq!(v.project.name, "Shop");
        assert!(v.project.source.is_none());
        assert_relations_resolve(&v);
        let empty = ErdNewVersionRequest { version: "  ".into(), ..ErdNewVersionRequest::default() };
        assert!(new_version_project(&src, empty, "now").is_err());
    }

    #[test]
    fn erd_import_maps_temp_ids_and_drops_unmapped_relations() {
        let req: ErdImportRequest = serde_json::from_value(serde_json::json!({
            "project": { "name": " Imported ", "source": { "connectionId": "c", "database": "d" } },
            "tables": [
                { "id": "tmpA", "name": "a", "posX": 10, "columns": [ { "id": "ca", "name": "id", "isPrimaryKey": true } ] },
                { "id": "tmpB", "name": "b", "columns": [ { "id": "cb", "name": "a_id", "sortOrder": 5 } ] }
            ],
            "relations": [
                { "fromTableId": "tmpB", "fromColumnId": "cb", "toTableId": "tmpA", "toColumnId": "ca" },
                { "fromTableId": "tmpB", "fromColumnId": "missing", "toTableId": "tmpA", "toColumnId": "ca" }
            ],
            "memos": [ { "content": "hi" } ]
        }))
        .unwrap();
        let p = import_project(req, "now").unwrap();
        assert_eq!(p.project.name, "Imported");
        assert_eq!(p.project.source.as_ref().map(|s| s.database.as_str()), Some("d"));
        assert_eq!(p.relations.len(), 1);
        assert_relations_resolve(&p);
        assert!(all_ids(&p).iter().all(|id| !["tmpA", "tmpB", "ca", "cb"].contains(&id.as_str())));
        let a = &p.tables[0];
        assert_eq!((a.pos_x, a.columns[0].col_type.as_str(), a.columns[0].is_nullable), (10.0, "VARCHAR", true));
        assert_eq!(p.tables[1].columns[0].sort_order, 5);
        assert_eq!(p.relations[0].from_count, ErdEndCount::Many);
        assert_eq!((p.memos[0].width, p.memos[0].height), (220.0, 140.0));
    }

    #[test]
    fn erd_deletes_cascade_to_relations_and_column_order_defaults() {
        let mut p = sample();
        column_delete(&mut p, "c3").unwrap();
        assert!(p.relations.is_empty());
        let mut p = sample();
        table_delete(&mut p, "t1").unwrap();
        assert!(p.relations.is_empty());
        assert!(table_delete(&mut p, "t1").is_err());

        let mut p = sample();
        let c = column_create(&mut p, "t2", ErdColumnCreate::default()).unwrap();
        assert_eq!((c.sort_order, c.name.as_str()), (2, "column"));
        let t = table_create(&mut p, ErdTableCreate::default());
        let first = column_create(&mut p, &t.id, ErdColumnCreate::default()).unwrap();
        assert_eq!(first.sort_order, 0);
        let explicit = column_create(&mut p, &t.id, ErdColumnCreate { sort_order: Some(9), ..Default::default() }).unwrap();
        assert_eq!(explicit.sort_order, 9);
        assert_eq!(column_create(&mut p, "nope", ErdColumnCreate::default()).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn erd_relation_create_requires_all_refs() {
        let mut p = sample();
        let bad = ErdRelationCreate {
            from_table_id: "t2".into(),
            from_column_id: "c1".into(), // c1 은 t1 의 컬럼
            to_table_id: "t1".into(),
            to_column_id: "c1".into(),
            ..Default::default()
        };
        assert_eq!(relation_create(&mut p, bad).unwrap_err().code, ErrorCode::NotFound);
        let ok = ErdRelationCreate {
            from_table_id: "t2".into(),
            from_column_id: "c2".into(),
            to_table_id: "t1".into(),
            to_column_id: "c1".into(),
            ..Default::default()
        };
        let r = relation_create(&mut p, ok).unwrap();
        assert_eq!((r.from_count, r.from_optional, r.to_count, r.to_optional), (ErdEndCount::Many, true, ErdEndCount::One, false));
    }

    #[test]
    fn erd_patch_missing_key_keeps_and_null_clears() {
        let mut p = sample().project;
        p.description = Some("d".into());
        p.tag = Some("t".into());
        let patch: ErdProjectPatch = serde_json::from_str(r#"{"description": null, "canvasWidth": 100}"#).unwrap();
        apply_project_patch(&mut p, patch).unwrap();
        assert_eq!((p.description.as_deref(), p.tag.as_deref(), p.canvas_width), (None, Some("t"), 100));

        let mut full = sample();
        let patch: ErdColumnPatch = serde_json::from_str(r#"{"comment": "x"}"#).unwrap();
        column_update(&mut full, "c1", patch).unwrap();
        let patch: ErdColumnPatch = serde_json::from_str(r#"{"type": "BIGINT"}"#).unwrap();
        let c = column_update(&mut full, "c1", patch).unwrap();
        assert_eq!((c.comment.as_deref(), c.col_type.as_str()), (Some("x"), "BIGINT"));

        let bad: ErdProjectPatch = serde_json::from_str(r#"{"thumbnail": "http://x"}"#).unwrap();
        assert!(apply_project_patch(&mut p, bad).is_err());
        let blank: ErdProjectPatch = serde_json::from_str(r#"{"name": "  "}"#).unwrap();
        assert!(apply_project_patch(&mut p, blank).is_err());
    }

    #[test]
    fn erd_product_lines_dedupe_conflict_and_delete() {
        let mut lines = Vec::new();
        let (a, created) = product_line_create(&mut lines, ErdProductLineCreate { name: " A ".into(), sort_order: None }, "n").unwrap();
        assert!(created);
        let (again, created) = product_line_create(&mut lines, ErdProductLineCreate { name: "A".into(), sort_order: None }, "n").unwrap();
        assert!(!created);
        assert_eq!(again.id, a.id);
        let (b, _) = product_line_create(&mut lines, ErdProductLineCreate { name: "B".into(), sort_order: Some(1) }, "n").unwrap();
        let dup = product_line_update(&mut lines, &b.id, ErdProductLinePatch { name: Some("A".into()), sort_order: None }, "n");
        assert_eq!(dup.unwrap_err().code, ErrorCode::Conflict);
        let renamed = product_line_update(&mut lines, &b.id, ErdProductLinePatch { name: Some("C".into()), sort_order: None }, "n").unwrap();
        assert_eq!(renamed.name, "C");

        let mut proj = sample();
        proj.project.product_line_id = Some(a.id.clone());
        let views = product_line_views(&lines, std::slice::from_ref(&proj));
        assert_eq!(views.iter().map(|v| (v.line.name.as_str(), v.erd_count)).collect::<Vec<_>>(), vec![("A", 1), ("C", 0)]);
        product_line_delete(&mut lines, &a.id).unwrap();
        // 삭제 뒤 이름 붙이기에서 빠지면 미분류다(커맨드가 project.product_line_id 도 비운다).
        let s = summarize(vec![proj], &lines);
        assert_eq!(s[0].product_line_name, None);
    }

    #[test]
    fn erd_storage_leaves_no_tmp_and_quarantines_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let erd = dir.path();
        let p = sample();
        save_project_at(erd, &p).unwrap();
        std::fs::write(projects_dir(erd).join("bad.json"), b"{ not json").unwrap();
        let names: Vec<String> = std::fs::read_dir(projects_dir(erd))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");

        let all = load_all_projects(erd).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0], p, "왕복이 같지 않다");
        assert!(projects_dir(erd).join("bad.corrupt").exists());
        assert!(!projects_dir(erd).join("bad.json").exists());

        assert_eq!(load_project_at(&project_path(erd, "zzz"), "zzz").unwrap_err().code, ErrorCode::NotFound);
        delete_project_file(erd, "p").unwrap();
        assert!(load_all_projects(erd).unwrap().is_empty());

        let mut lines = Vec::new();
        product_line_create(&mut lines, ErdProductLineCreate { name: "X".into(), sort_order: None }, "n").unwrap();
        save_product_lines(erd, &lines).unwrap();
        assert_eq!(load_product_lines(erd).unwrap(), lines);
    }

    #[test]
    fn erd_thumbnail_accepts_editor_max_file_and_rejects_bigger() {
        // 편집기 상한(3MiB 파일)을 base64 로 실은 data URL 은 받아야 한다.
        let at_limit = format!("data:image/jpeg;base64,{}", "A".repeat(3 * 1024 * 1024 / 3 * 4));
        assert!(validate_thumbnail(&Some(at_limit)).is_ok());
        let over = format!("data:image/png;base64,{}", "A".repeat(4 * 1024 * 1024 + 256));
        assert!(validate_thumbnail(&Some(over)).is_err());
        assert!(validate_thumbnail(&Some("http://x/y.png".into())).is_err());
    }
}
