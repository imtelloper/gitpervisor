//! 프로젝트(작업 관리) 저장 — 구조체(`src/lib/pm-types.ts` 와 1:1)·경로·id 검증·읽기/쓰기·변경 적용 순수 함수.
//! 설계 DOCS/project-tasks-design.md §5·§7. 읽고-고치고-쓰기 직렬화(`PM_LOCK`)와 이벤트는 commands/pm.rs 가 맡는다.
//!
//! 프로젝트 하나 = `<data_root>/pm/projects/<id>.json`(본문) + `<id>.activity.jsonl`(이력, 덧붙이기만).
//! 변경 함수는 MCP(§8.1)도 같은 것을 부른다 — 검증은 전부 여기 한 곳에 둔다.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{ErrorCode, IpcError};
use crate::i18n::text_pm;

/// 이 빌드가 아는 파일 형식. 더 큰 값의 파일은 읽기만 한다 — 옛 빌드가 모르는 필드를 깎아 저장하지 않게.
pub const PM_SCHEMA: u32 = 1;

const PM_NAME_MAX: usize = 100;
const PM_TITLE_MAX: usize = 500;
const PM_DESCRIPTION_MAX_BYTES: usize = 1024 * 1024;
const PM_ESTIMATE_MAX_MIN: i64 = 525_600;
const PM_CHECKLIST_MAX_ITEMS: usize = 500;
const PM_CHECKLIST_TEXT_MAX: usize = 500;
const PM_COMMENT_MAX: usize = 100_000;
const PM_TRASH_KEEP_DAYS: i64 = 30;

const PM_PALETTE: &[&str] = &["#6366f1", "#0ea5e9", "#10b981", "#f59e0b", "#ef4444", "#ec4899", "#8b5cf6", "#14b8a6"];

// ───────────────────────── 구조체(디스크·IPC) ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmStatusKind {
    #[default]
    Todo,
    Active,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PmPriority {
    Urgent,
    High,
    Normal,
    Low,
}

impl PmPriority {
    pub(crate) fn key(self) -> &'static str {
        match self {
            PmPriority::Urgent => "urgent",
            PmPriority::High => "high",
            PmPriority::Normal => "normal",
            PmPriority::Low => "low",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmActor {
    #[default]
    User,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmStatus {
    pub id: String,
    pub name: String,
    pub color: String,
    pub kind: PmStatusKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmLabel {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmChecklistItem {
    pub id: String,
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmComment {
    pub id: String,
    pub body: String,
    pub actor: PmActor,
    pub created_at: String,
    pub edited_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmTask {
    pub id: String,
    pub seq: u64,
    pub parent_id: Option<String>,
    pub title: String,
    pub description: String,
    pub status_id: String,
    pub priority: Option<PmPriority>,
    pub assignee_ids: Vec<String>,
    pub tag_ids: Vec<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub estimate_min: Option<i64>,
    pub checklist: Vec<PmChecklistItem>,
    pub comments: Vec<PmComment>,
    pub depends_on: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub deleted_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmViewKind {
    #[default]
    List,
    Board,
    Calendar,
    Gantt,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PmFieldKey {
    #[default]
    Title,
    Status,
    Priority,
    Assignees,
    Tags,
    StartDate,
    DueDate,
    Estimate,
    Seq,
    CreatedAt,
    UpdatedAt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PmFilterCmp {
    #[default]
    Is,
    IsNot,
    Contains,
    Before,
    After,
    Empty,
    NotEmpty,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmFilterRule {
    pub field: PmFieldKey,
    pub cmp: PmFilterCmp,
    pub value: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmFilterOp {
    #[default]
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmViewFilter {
    pub op: PmFilterOp,
    pub rules: Vec<PmFilterRule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmSortDir {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmViewSort {
    pub field: PmFieldKey,
    pub dir: PmSortDir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmSubtasksMode {
    Hidden,
    #[default]
    Nested,
    Flat,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmViewColumn {
    pub field: PmFieldKey,
    pub width: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmCalendarMode {
    #[default]
    Month,
    Week,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmGanttScale {
    Day,
    #[default]
    Week,
    Month,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmViewConfig {
    pub filter: PmViewFilter,
    pub sort: Vec<PmViewSort>,
    pub group_by: Option<PmFieldKey>,
    pub subtasks: PmSubtasksMode,
    pub show_done: bool,
    pub columns: Vec<PmViewColumn>,
    pub calendar_mode: PmCalendarMode,
    pub gantt_scale: PmGanttScale,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmView {
    pub id: String,
    pub name: String,
    pub kind: PmViewKind,
    pub config: PmViewConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmProject {
    pub schema: u32,
    pub rev: u64,
    pub id: String,
    pub name: String,
    pub key: String,
    pub color: String,
    pub next_seq: u64,
    pub statuses: Vec<PmStatus>,
    pub tags: Vec<PmLabel>,
    pub members: Vec<PmLabel>,
    pub views: Vec<PmView>,
    pub tasks: Vec<PmTask>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PmProjectSummary {
    pub id: String,
    pub name: String,
    pub key: String,
    pub color: String,
    pub open_count: usize,
    pub overdue_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PmTaskDraft {
    pub id: String,
    pub title: String,
    pub parent_id: Option<String>,
    /// None = 하위 작업이면 부모와 같은 상태(부모가 완료면 첫 todo), 아니면 첫 todo.
    pub status_id: Option<String>,
    /// 날짜와 함께 만들기(캘린더 빈 칸) — 따로 changeTasks 를 부르면 저장이 두 번이고, 두 번째가 실패하면 날짜 없는 작업이 남는다.
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
}

/// 변경 한 갈래 = 이력 한 줄. 작업 통째로 받지 않는다 — 다른 창의 낡은 사본이 방금 고친 필드를 덮지 않게(§7.1).
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "camelCase")]
pub enum PmTaskChange {
    Title(String),
    Description(String),
    Status(String),
    Priority(Option<PmPriority>),
    Assignees(Vec<String>),
    Tags(Vec<String>),
    StartDate(Option<String>),
    DueDate(Option<String>),
    EstimateMin(Option<i64>),
    Checklist(Vec<PmChecklistItem>),
    DependsOn(Vec<String>),
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmStatusesChange {
    pub statuses: Vec<PmStatus>,
    pub remap: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "camelCase")]
pub enum PmProjectChange {
    Name(String),
    Key(String),
    Color(String),
    Statuses(PmStatusesChange),
    Tags(Vec<PmLabel>),
    Members(Vec<PmLabel>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PmActivityKind {
    #[default]
    Created,
    Changed,
    Deleted,
    Restored,
    Commented,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PmActivity {
    pub at: String,
    pub task_id: String,
    pub actor: PmActor,
    pub kind: PmActivityKind,
    pub field: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PmChangedEvent {
    pub project_id: Option<String>,
    pub rev: u64,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct PmIndex {
    project_order: Vec<String>,
}

// ───────────────────────── id·검증 헬퍼 ─────────────────────────

fn pm_bad_input(msg: impl Into<String>) -> IpcError {
    IpcError::new(ErrorCode::Io, msg)
}

fn pm_not_found(msg: String) -> IpcError {
    IpcError::new(ErrorCode::NotFound, msg)
}

fn pm_already_exists(msg: String) -> IpcError {
    IpcError::new(ErrorCode::AlreadyExists, msg)
}

/// 프로젝트·작업·댓글·상태·이름표·체크리스트 항목 id 공통. 프로젝트 id 는 파일 이름이 된다 — 경로 탈출 차단.
pub fn pm_validate_id(id: &str) -> Result<(), IpcError> {
    let ok = (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(pm_bad_input(text_pm::invalid_id(id)))
    }
}

fn pm_validate_key(key: &str) -> Result<(), IpcError> {
    let b = key.as_bytes();
    let ok = (1..=6).contains(&b.len())
        && b[0].is_ascii_uppercase()
        && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if ok {
        Ok(())
    } else {
        Err(pm_bad_input(text_pm::key_invalid(key)))
    }
}

pub(crate) fn pm_validate_date(value: &str) -> Result<(), IpcError> {
    // 길이를 먼저 본다 — chrono 는 "2026-1-5" 처럼 0 없는 값도 받아 준다.
    if value.len() == 10 && NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok() {
        Ok(())
    } else {
        Err(pm_bad_input(text_pm::date_invalid(value)))
    }
}

fn pm_trimmed_name(name: &str) -> Result<String, IpcError> {
    let n = name.trim();
    if (1..=PM_NAME_MAX).contains(&n.chars().count()) {
        Ok(n.to_string())
    } else {
        Err(pm_bad_input(text_pm::project_name_length()))
    }
}

fn pm_unique_ids<'a>(project_id: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), IpcError> {
    let mut seen = HashSet::new();
    for id in ids {
        pm_validate_id(id)?;
        if !seen.insert(id) {
            return Err(pm_bad_input(text_pm::duplicate_id(project_id, id)));
        }
    }
    Ok(())
}

// ───────────────────────── 경로·읽기·쓰기 ─────────────────────────

pub fn pm_projects_dir(pm_dir: &Path) -> PathBuf {
    pm_dir.join("projects")
}

/// 경로를 만들기 전에 id 를 거른다 — 이 함수 밖에서 프로젝트 경로를 조립하지 않는다.
pub fn pm_project_path(pm_dir: &Path, project_id: &str) -> Result<PathBuf, IpcError> {
    pm_validate_id(project_id)?;
    Ok(pm_projects_dir(pm_dir).join(format!("{project_id}.json")))
}

fn pm_activity_path(pm_dir: &Path, project_id: &str) -> Result<PathBuf, IpcError> {
    pm_validate_id(project_id)?;
    Ok(pm_projects_dir(pm_dir).join(format!("{project_id}.activity.jsonl")))
}

fn pm_index_path(pm_dir: &Path) -> PathBuf {
    pm_dir.join("index.json")
}

fn pm_trash_dir(pm_dir: &Path) -> PathBuf {
    pm_dir.join("trash")
}

/// 손상 파일은 지우지도 옮기지도 않는다 — 에러만 올리고 목록은 건너뛴다(사용자가 손으로 고칠 수 있게).
pub fn pm_load_project_at(path: &Path, project_id: &str) -> Result<PmProject, IpcError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(pm_not_found(text_pm::project_not_found(project_id)))
        }
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_pm::file_read_failed(path.display(), e))),
    };
    serde_json::from_str(&text).map_err(|e| IpcError::new(ErrorCode::Io, text_pm::file_corrupt(path.display(), e)))
}

fn pm_save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), IpcError> {
    let fail = |e: String| IpcError::new(ErrorCode::Io, text_pm::file_save_failed(path.display(), e));
    let bytes = serde_json::to_vec(value).map_err(|e| fail(e.to_string()))?;
    crate::state::save_bytes_at(path, &bytes).map_err(|e| fail(e.to_string()))
}

fn pm_check_writable(path: &Path, p: &PmProject) -> Result<(), IpcError> {
    if p.schema > PM_SCHEMA {
        Err(pm_bad_input(text_pm::schema_too_new(path.display(), p.schema)))
    } else {
        Ok(())
    }
}

pub fn pm_save_project_at(pm_dir: &Path, p: &PmProject) -> Result<(), IpcError> {
    let path = pm_project_path(pm_dir, &p.id)?;
    pm_check_writable(&path, p)?;
    pm_save_json(&path, p)
}

pub fn pm_append_activity(pm_dir: &Path, project_id: &str, items: &[PmActivity]) -> Result<(), IpcError> {
    if items.is_empty() {
        return Ok(());
    }
    let path = pm_activity_path(pm_dir, project_id)?;
    let fail = |e: String| IpcError::new(ErrorCode::Io, text_pm::file_save_failed(path.display(), e));
    let mut buf = Vec::new();
    for a in items {
        serde_json::to_writer(&mut buf, a).map_err(|e| fail(e.to_string()))?;
        buf.push(b'\n');
    }
    // 한 번의 write_all — 줄이 다른 쓰기와 섞여 반쪽으로 남지 않게.
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(&buf))
        .map_err(|e| fail(e.to_string()))
}

pub fn pm_read_task_activity(pm_dir: &Path, project_id: &str, task_id: &str) -> Result<Vec<PmActivity>, IpcError> {
    let path = pm_activity_path(pm_dir, project_id)?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_pm::file_read_failed(path.display(), e))),
    };
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<PmActivity>(line) {
            Ok(a) if a.task_id == task_id => out.push(a),
            Ok(_) => {}
            // 이력은 보조 기록이다 — 끊긴 마지막 줄 하나 때문에 나머지 이력까지 못 보게 하지 않는다.
            Err(e) => log::warn!("[pm] 이력 줄을 건너뜀 {}:{}: {e}", path.display(), n + 1), // i18n-ok: 로그
        }
    }
    Ok(out)
}

/// 모든 프로젝트 — 손상 파일은 로그만 남기고 뺀다(하나가 깨졌다고 목록 전체를 못 보게 하지 않는다).
pub fn pm_load_all_projects(pm_dir: &Path) -> Result<Vec<PmProject>, IpcError> {
    let dir = pm_projects_dir(pm_dir);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(IpcError::new(ErrorCode::Io, text_pm::file_read_failed(dir.display(), e))),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| IpcError::new(ErrorCode::Io, text_pm::file_read_failed(dir.display(), e)))?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        if pm_validate_id(&id).is_err() {
            log::warn!("[pm] id 규칙에 맞지 않는 파일은 건너뜀: {}", path.display()); // i18n-ok: 로그
            continue;
        }
        match pm_load_project_at(&path, &id) {
            Ok(p) => out.push(p),
            Err(e) => log::warn!("[pm] 목록에서 뺌 {}: {}", path.display(), e.message), // i18n-ok: 로그
        }
    }
    Ok(out)
}

/// 순서 파일은 참고용이다 — 읽지 못하면 로그를 남기고 만든 순서로 보여 준다(프로젝트 본문은 멀쩡하다).
fn pm_load_index(pm_dir: &Path) -> Vec<String> {
    let path = pm_index_path(pm_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            log::warn!("[pm] 순서 파일을 읽지 못함 {}: {e}", path.display()); // i18n-ok: 로그
            return Vec::new();
        }
    };
    match serde_json::from_str::<PmIndex>(&text) {
        Ok(i) => i.project_order,
        Err(e) => {
            log::warn!("[pm] 순서 파일이 손상됨 {}: {e}", path.display()); // i18n-ok: 로그
            Vec::new()
        }
    }
}

pub fn pm_save_index(pm_dir: &Path, order: &[String]) -> Result<(), IpcError> {
    pm_save_json(&pm_index_path(pm_dir), &PmIndex { project_order: order.to_vec() })
}

/// 순서 파일에 있는 것부터, 없는 것은 뒤에 만든 순서로. 순서 파일의 없는 id 는 무시한다.
pub fn pm_order_projects(mut projects: Vec<PmProject>, order: &[String]) -> Vec<PmProject> {
    let rank: HashMap<&str, usize> = order.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    projects.sort_by(|a, b| {
        let ra = rank.get(a.id.as_str()).copied().unwrap_or(usize::MAX);
        let rb = rank.get(b.id.as_str()).copied().unwrap_or(usize::MAX);
        ra.cmp(&rb).then_with(|| a.created_at.cmp(&b.created_at))
    });
    projects
}

pub fn pm_list_projects_at(pm_dir: &Path) -> Result<Vec<PmProject>, IpcError> {
    Ok(pm_order_projects(pm_load_all_projects(pm_dir)?, &pm_load_index(pm_dir)))
}

pub fn pm_summary(p: &PmProject, today: &str) -> PmProjectSummary {
    let done: HashSet<&str> =
        p.statuses.iter().filter(|s| s.kind == PmStatusKind::Done).map(|s| s.id.as_str()).collect();
    let open: Vec<&PmTask> =
        p.tasks.iter().filter(|t| t.deleted_at.is_none() && !done.contains(t.status_id.as_str())).collect();
    PmProjectSummary {
        id: p.id.clone(),
        name: p.name.clone(),
        key: p.key.clone(),
        color: p.color.clone(),
        open_count: open.len(),
        // "YYYY-MM-DD" 는 문자열 비교가 곧 날짜 비교다.
        overdue_count: open.iter().filter(|t| t.due_date.as_deref().is_some_and(|d| d < today)).count(),
    }
}

pub fn pm_other_project_keys(pm_dir: &Path, except_id: &str) -> Result<HashSet<String>, IpcError> {
    Ok(pm_load_all_projects(pm_dir)?.into_iter().filter(|p| p.id != except_id).map(|p| p.key).collect())
}

// ───────────────────────── 프로젝트 생성·삭제 ─────────────────────────

/// 이름의 ASCII 영숫자 앞 3자(대문자). 영문자로 시작하지 않으면 "PM". 겹치면 숫자를 붙인다.
fn pm_derive_key(name: &str, taken: &HashSet<String>) -> String {
    let base: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).take(3).collect::<String>().to_ascii_uppercase();
    let base = if base.starts_with(|c: char| c.is_ascii_alphabetic()) { base } else { "PM".to_string() };
    if !taken.contains(&base) {
        return base;
    }
    // 바탕 3자 + 숫자 3자리까지가 6자 상한 안이다. 999개가 다 차는 일은 없다고 보고 그 뒤는 마지막 값을 쓴다.
    (2..1000).map(|n| format!("{base}{n}")).find(|k| !taken.contains(k)).unwrap_or_else(|| format!("{base}999"))
}

pub fn pm_new_project(
    project_id: &str,
    name: &str,
    copy_from: Option<&PmProject>,
    existing: &[PmProject],
    now: &str,
) -> Result<PmProject, IpcError> {
    pm_validate_id(project_id)?;
    let name = pm_trimmed_name(name)?;
    let taken: HashSet<String> = existing.iter().map(|p| p.key.clone()).collect();
    let status = |id: &str, name: &str, color: &str, kind| PmStatus { id: id.into(), name: name.into(), color: color.into(), kind };
    let (statuses, tags, members) = match copy_from {
        Some(src) => (src.statuses.clone(), src.tags.clone(), src.members.clone()),
        None => (
            vec![
                status("todo", text_pm::status_todo_name(), "#94a3b8", PmStatusKind::Todo),
                status("active", text_pm::status_active_name(), "#3b82f6", PmStatusKind::Active),
                status("done", text_pm::status_done_name(), "#22c55e", PmStatusKind::Done),
            ],
            Vec::new(),
            Vec::new(),
        ),
    };
    let column = |field| PmViewColumn { field, width: None };
    Ok(PmProject {
        schema: PM_SCHEMA,
        rev: 1,
        id: project_id.to_string(),
        key: pm_derive_key(&name, &taken),
        name,
        color: PM_PALETTE[existing.len() % PM_PALETTE.len()].to_string(),
        next_seq: 1,
        statuses,
        tags,
        members,
        views: vec![PmView {
            id: "default".into(),
            name: text_pm::default_view_name().into(),
            kind: PmViewKind::List,
            config: PmViewConfig {
                filter: PmViewFilter { op: PmFilterOp::And, rules: Vec::new() },
                sort: Vec::new(),
                group_by: Some(PmFieldKey::Status),
                subtasks: PmSubtasksMode::Nested,
                show_done: true,
                columns: vec![column(PmFieldKey::DueDate), column(PmFieldKey::Priority), column(PmFieldKey::Status)],
                calendar_mode: PmCalendarMode::Month,
                gantt_scale: PmGanttScale::Week,
            },
        }],
        tasks: Vec::new(),
        created_at: now.to_string(),
    })
}

/// 새 프로젝트를 쓰고 순서 파일 끝에 붙인다. 잠금은 호출자.
pub fn pm_create_project_at(
    pm_dir: &Path,
    project_id: &str,
    name: &str,
    copy_from: Option<&str>,
    now: &str,
) -> Result<PmProject, IpcError> {
    let path = pm_project_path(pm_dir, project_id)?;
    if path.exists() {
        return Err(pm_already_exists(text_pm::project_exists(project_id)));
    }
    let src = match copy_from {
        Some(id) => Some(pm_load_project_at(&pm_project_path(pm_dir, id)?, id)?),
        None => None,
    };
    let existing = pm_load_all_projects(pm_dir)?;
    let p = pm_new_project(project_id, name, src.as_ref(), &existing, now)?;
    pm_save_project_at(pm_dir, &p)?;
    let mut order = pm_load_index(pm_dir);
    order.push(p.id.clone());
    // 순서 파일은 참고용이다 — 빠져도 목록이 만든 순서로 뒤에 붙여 보여 주므로 생성을 실패로 돌리지 않는다.
    if let Err(e) = pm_save_index(pm_dir, &order) {
        log::warn!("[pm] 순서 파일 갱신 실패({project_id}): {}", e.message); // i18n-ok: 로그
    }
    Ok(p)
}

fn pm_move_to_trash(from: &Path, to: &Path) -> Result<(), IpcError> {
    std::fs::rename(from, to).map_err(|e| IpcError::new(ErrorCode::Io, text_pm::file_move_failed(from.display(), e)))
}

/// 본문·이력 파일을 `pm/trash/<id>-<stamp>.*` 로 옮긴다 — 지우지 않는다. 이력을 먼저 옮긴다:
/// 본문 이동이 실패해도 프로젝트는 그대로 보이고, 이력은 휴지통에서 되살릴 수 있다.
pub fn pm_delete_project_at(pm_dir: &Path, project_id: &str, stamp: &str) -> Result<(), IpcError> {
    let body = pm_project_path(pm_dir, project_id)?;
    if !body.exists() {
        return Err(pm_not_found(text_pm::project_not_found(project_id)));
    }
    let trash = pm_trash_dir(pm_dir);
    std::fs::create_dir_all(&trash)
        .map_err(|e| IpcError::new(ErrorCode::Io, text_pm::file_move_failed(trash.display(), e)))?;
    let activity = pm_activity_path(pm_dir, project_id)?;
    if activity.exists() {
        pm_move_to_trash(&activity, &trash.join(format!("{project_id}-{stamp}.activity.jsonl")))?;
    }
    pm_move_to_trash(&body, &trash.join(format!("{project_id}-{stamp}.json")))?;
    let order: Vec<String> = pm_load_index(pm_dir).into_iter().filter(|id| id != project_id).collect();
    // 순서 파일의 없는 id 는 목록이 무시한다 — 갱신 실패로 이미 끝난 삭제를 실패로 돌리지 않는다.
    if let Err(e) = pm_save_index(pm_dir, &order) {
        log::warn!("[pm] 순서 파일 갱신 실패({project_id}): {}", e.message); // i18n-ok: 로그
    }
    Ok(())
}

// ───────────────────────── 읽기-고치기-쓰기 코어 ─────────────────────────

/// 읽기 → f → (바뀌었으면) 휴지통 정리 · rev+1 · 저장 · 이력. 잠금·이벤트는 호출자(commands/pm.rs).
/// 반환의 bool = 실제로 저장했는가. f 가 실패하면 고치던 사본을 버린다 — 부분 적용이 디스크에 남지 않는다.
pub fn pm_mutate_project_at(
    pm_dir: &Path,
    project_id: &str,
    now: DateTime<Utc>,
    f: impl FnOnce(&mut PmProject, &str) -> Result<Vec<PmActivity>, IpcError>,
) -> Result<(PmProject, bool), IpcError> {
    let path = pm_project_path(pm_dir, project_id)?;
    let before = pm_load_project_at(&path, project_id)?;
    pm_check_writable(&path, &before)?;
    let mut p = before.clone();
    let activities = f(&mut p, &now.to_rfc3339())?;
    if p == before {
        return Ok((before, false));
    }
    pm_purge_trash(&mut p, now);
    p.schema = PM_SCHEMA;
    p.rev += 1;
    pm_save_project_at(pm_dir, &p)?;
    // 본문은 이미 저장됐다 — 보조 기록인 이력 때문에 사용자의 수정을 실패로 돌리지 않는다.
    if let Err(e) = pm_append_activity(pm_dir, project_id, &activities) {
        log::warn!("[pm] 이력 기록 실패({project_id}): {}", e.message); // i18n-ok: 로그
    }
    Ok((p, true))
}

/// 30일 지난 휴지통 작업을 버리고 남은 작업의 의존에서 그 id 를 지운다.
pub fn pm_purge_trash(p: &mut PmProject, now: DateTime<Utc>) {
    let cutoff = now - chrono::Duration::days(PM_TRASH_KEEP_DAYS);
    let expired: HashSet<String> = p
        .tasks
        .iter()
        .filter(|t| {
            // 읽을 수 없는 시각이면 남긴다 — 버리는 쪽으로 틀리면 되돌릴 수 없다.
            t.deleted_at.as_deref().and_then(|d| DateTime::parse_from_rfc3339(d).ok()).is_some_and(|d| d < cutoff)
        })
        .map(|t| t.id.clone())
        .collect();
    if expired.is_empty() {
        return;
    }
    p.tasks.retain(|t| !expired.contains(&t.id));
    for t in &mut p.tasks {
        t.depends_on.retain(|d| !expired.contains(d));
    }
}

// ───────────────────────── 이력 글 ─────────────────────────

fn pm_activity(task_id: &str, actor: PmActor, kind: PmActivityKind, now: &str) -> PmActivity {
    PmActivity { at: now.to_string(), task_id: task_id.to_string(), actor, kind, field: None, from: None, to: None }
}

fn pm_status_name(statuses: &[PmStatus], id: &str) -> String {
    statuses.iter().find(|s| s.id == id).map_or_else(|| id.to_string(), |s| s.name.clone())
}

/// 이름표 id 목록 → "이름, 이름". 비면 None. 이름을 못 찾으면 id 를 그대로 적는다.
fn pm_label_names(labels: &[PmLabel], ids: &[String]) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let names: Vec<&str> =
        ids.iter().map(|id| labels.iter().find(|l| &l.id == id).map_or(id.as_str(), |l| l.name.as_str())).collect();
    Some(names.join(", "))
}

fn pm_status_kind(statuses: &[PmStatus], id: &str) -> Option<PmStatusKind> {
    statuses.iter().find(|s| s.id == id).map(|s| s.kind)
}

/// done 종류로 들어갈 때만 찍고, 나오면 지운다. done → done 은 처음 시각을 지킨다.
fn pm_apply_closed_at(task: &mut PmTask, was_done: bool, is_done: bool, now: &str) {
    match (was_done, is_done) {
        (false, true) => task.closed_at = Some(now.to_string()),
        (true, false) => task.closed_at = None,
        _ => {}
    }
}

// ───────────────────────── 프로젝트 변경 ─────────────────────────

pub fn pm_apply_project_changes(
    p: &mut PmProject,
    changes: &[PmProjectChange],
    other_keys: &HashSet<String>,
    actor: PmActor,
    now: &str,
) -> Result<Vec<PmActivity>, IpcError> {
    let mut acts = Vec::new();
    for change in changes {
        match change {
            PmProjectChange::Name(v) => p.name = pm_trimmed_name(v)?,
            PmProjectChange::Key(v) => {
                pm_validate_key(v)?;
                if other_keys.contains(v) {
                    return Err(pm_already_exists(text_pm::key_taken(v)));
                }
                p.key = v.clone();
            }
            PmProjectChange::Color(v) => p.color = v.clone(),
            PmProjectChange::Statuses(v) => acts.extend(pm_apply_statuses(p, v, actor, now)?),
            PmProjectChange::Tags(v) => {
                pm_unique_ids(&p.id, v.iter().map(|l| l.id.as_str()))?;
                let keep: HashSet<&str> = v.iter().map(|l| l.id.as_str()).collect();
                for t in &mut p.tasks {
                    t.tag_ids.retain(|id| keep.contains(id.as_str()));
                }
                p.tags = v.clone();
            }
            PmProjectChange::Members(v) => {
                pm_unique_ids(&p.id, v.iter().map(|l| l.id.as_str()))?;
                let keep: HashSet<&str> = v.iter().map(|l| l.id.as_str()).collect();
                for t in &mut p.tasks {
                    t.assignee_ids.retain(|id| keep.contains(id.as_str()));
                }
                p.members = v.clone();
            }
        }
    }
    Ok(acts)
}

/// 상태 세트 교체. 빠지는 상태의 작업(휴지통 포함)은 remap 대상으로 옮긴다. 남는 상태의 종류가 바뀐 경우도
/// 같은 규칙으로 closedAt 을 맞춘다 — closedAt 은 "지금 done 종류에 있는가"와 어긋나면 안 된다.
fn pm_apply_statuses(
    p: &mut PmProject,
    change: &PmStatusesChange,
    actor: PmActor,
    now: &str,
) -> Result<Vec<PmActivity>, IpcError> {
    let next = &change.statuses;
    if next.is_empty() {
        return Err(pm_bad_input(text_pm::statuses_empty(&p.id)));
    }
    pm_unique_ids(&p.id, next.iter().map(|s| s.id.as_str()))?;
    let has = |k| next.iter().any(|s| s.kind == k);
    if !(has(PmStatusKind::Todo) && has(PmStatusKind::Active) && has(PmStatusKind::Done)) {
        return Err(pm_bad_input(text_pm::statuses_missing_kind(&p.id)));
    }
    let next_ids: HashSet<&str> = next.iter().map(|s| s.id.as_str()).collect();
    // 먼저 전부 검사한다 — 옮길 곳 없는 작업이 하나라도 있으면 아무것도 바꾸지 않는다.
    let mut target_of: HashMap<String, String> = HashMap::new();
    for t in &p.tasks {
        if next_ids.contains(t.status_id.as_str()) || target_of.contains_key(&t.status_id) {
            continue;
        }
        match change.remap.get(&t.status_id) {
            Some(to) if next_ids.contains(to.as_str()) => {
                target_of.insert(t.status_id.clone(), to.clone());
            }
            _ => return Err(pm_bad_input(text_pm::status_remap_missing(&p.id, &t.status_id))),
        }
    }
    let mut acts = Vec::new();
    for t in &mut p.tasks {
        let was_done = pm_status_kind(&p.statuses, &t.status_id) == Some(PmStatusKind::Done);
        if let Some(to) = target_of.get(&t.status_id) {
            let mut a = pm_activity(&t.id, actor, PmActivityKind::Changed, now);
            a.field = Some("status".into());
            a.from = Some(pm_status_name(&p.statuses, &t.status_id));
            a.to = Some(pm_status_name(next, to));
            acts.push(a);
            t.status_id = to.clone();
            t.updated_at = now.to_string();
        }
        let is_done = pm_status_kind(next, &t.status_id) == Some(PmStatusKind::Done);
        pm_apply_closed_at(t, was_done, is_done, now);
    }
    p.statuses = next.clone();
    Ok(acts)
}

// ───────────────────────── 작업 생성 ─────────────────────────

fn pm_trimmed_title(project_id: &str, task_id: &str, title: &str) -> Result<String, IpcError> {
    let t = title.trim();
    if (1..=PM_TITLE_MAX).contains(&t.chars().count()) {
        Ok(t.to_string())
    } else {
        Err(pm_bad_input(text_pm::task_title_length(project_id, task_id)))
    }
}

fn pm_task_index(p: &PmProject, task_id: &str) -> Result<usize, IpcError> {
    p.tasks.iter().position(|t| t.id == task_id).ok_or_else(|| pm_not_found(text_pm::task_not_found(&p.id, task_id)))
}

/// 있고 휴지통이 아닌 작업의 위치. 중복 id 는 한 번만.
fn pm_live_task_indexes(p: &PmProject, task_ids: &[String]) -> Result<Vec<usize>, IpcError> {
    let index: HashMap<&str, usize> = p.tasks.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in task_ids {
        let Some(&i) = index.get(id.as_str()) else {
            return Err(pm_not_found(text_pm::task_not_found(&p.id, id)));
        };
        if p.tasks[i].deleted_at.is_some() {
            return Err(pm_bad_input(text_pm::task_in_trash(&p.id, id)));
        }
        if seen.insert(i) {
            out.push(i);
        }
    }
    Ok(out)
}

pub fn pm_create_task(p: &mut PmProject, draft: &PmTaskDraft, actor: PmActor, now: &str) -> Result<Vec<PmActivity>, IpcError> {
    pm_validate_id(&draft.id)?;
    if p.tasks.iter().any(|t| t.id == draft.id) {
        return Err(pm_already_exists(text_pm::task_exists(&p.id, &draft.id)));
    }
    let title = pm_trimmed_title(&p.id, &draft.id, &draft.title)?;
    for d in [&draft.start_date, &draft.due_date].into_iter().flatten() {
        pm_validate_date(d)?;
    }
    if let (Some(s), Some(d)) = (&draft.start_date, &draft.due_date) {
        if s > d {
            return Err(pm_bad_input(text_pm::start_after_due(&title)));
        }
    }
    let parent_status = match &draft.parent_id {
        Some(pid) => {
            let parent = &p.tasks[pm_task_index(p, pid)?];
            if parent.deleted_at.is_some() {
                return Err(pm_bad_input(text_pm::task_in_trash(&p.id, pid)));
            }
            Some(parent.status_id.clone())
        }
        None => None,
    };
    let status_id = match (&draft.status_id, parent_status) {
        (Some(s), _) => {
            if pm_status_kind(&p.statuses, s).is_none() {
                return Err(pm_bad_input(text_pm::status_not_found(&p.id, s)));
            }
            s.clone()
        }
        // 완료된 부모를 물려받으면 새 하위 작업이 태어날 때부터 완료로 닫힌다 — 그때는 첫 todo 로.
        (None, Some(parent)) if pm_status_kind(&p.statuses, &parent) != Some(PmStatusKind::Done) => parent,
        (None, _) => p
            .statuses
            .iter()
            .find(|s| s.kind == PmStatusKind::Todo)
            .map(|s| s.id.clone())
            .ok_or_else(|| pm_bad_input(text_pm::statuses_missing_kind(&p.id)))?,
    };
    let is_done = pm_status_kind(&p.statuses, &status_id) == Some(PmStatusKind::Done);
    p.tasks.push(PmTask {
        id: draft.id.clone(),
        seq: p.next_seq,
        parent_id: draft.parent_id.clone(),
        title,
        status_id,
        start_date: draft.start_date.clone(),
        due_date: draft.due_date.clone(),
        created_at: now.to_string(),
        updated_at: now.to_string(),
        closed_at: is_done.then(|| now.to_string()),
        ..PmTask::default()
    });
    p.next_seq += 1;
    Ok(vec![pm_activity(&draft.id, actor, PmActivityKind::Created, now)])
}

// ───────────────────────── 작업 변경 ─────────────────────────

/// 작업과 무관한 검사·정규화(앞뒤 공백·중복 제거)를 먼저 끝낸다 — 작업마다 같은 일을 반복하지 않게.
fn pm_normalize_task_change(p: &PmProject, task_id_hint: &str, change: &PmTaskChange) -> Result<PmTaskChange, IpcError> {
    let ids_known = |ids: &[String], labels: &[PmLabel]| -> Result<Vec<String>, IpcError> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for id in ids {
            if !labels.iter().any(|l| &l.id == id) {
                return Err(pm_bad_input(text_pm::label_not_found(&p.id, id)));
            }
            if seen.insert(id.as_str()) {
                out.push(id.clone());
            }
        }
        Ok(out)
    };
    Ok(match change {
        PmTaskChange::Title(v) => PmTaskChange::Title(pm_trimmed_title(&p.id, task_id_hint, v)?),
        PmTaskChange::Description(v) => {
            if v.len() > PM_DESCRIPTION_MAX_BYTES {
                return Err(pm_bad_input(text_pm::description_too_large(&p.id)));
            }
            change.clone()
        }
        PmTaskChange::Status(v) => {
            if pm_status_kind(&p.statuses, v).is_none() {
                return Err(pm_bad_input(text_pm::status_not_found(&p.id, v)));
            }
            change.clone()
        }
        PmTaskChange::Priority(_) => change.clone(),
        PmTaskChange::Assignees(v) => PmTaskChange::Assignees(ids_known(v, &p.members)?),
        PmTaskChange::Tags(v) => PmTaskChange::Tags(ids_known(v, &p.tags)?),
        PmTaskChange::StartDate(v) | PmTaskChange::DueDate(v) => {
            if let Some(d) = v {
                pm_validate_date(d)?;
            }
            change.clone()
        }
        PmTaskChange::EstimateMin(v) => {
            if let Some(m) = *v {
                if !(0..=PM_ESTIMATE_MAX_MIN).contains(&m) {
                    return Err(pm_bad_input(text_pm::estimate_out_of_range(m)));
                }
            }
            change.clone()
        }
        PmTaskChange::Checklist(v) => {
            if v.len() > PM_CHECKLIST_MAX_ITEMS || v.iter().any(|c| c.text.chars().count() > PM_CHECKLIST_TEXT_MAX) {
                return Err(pm_bad_input(text_pm::checklist_too_long(&p.id)));
            }
            pm_unique_ids(&p.id, v.iter().map(|c| c.id.as_str()))?;
            change.clone()
        }
        PmTaskChange::DependsOn(v) => {
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for id in v {
                pm_task_index(p, id)?;
                if seen.insert(id.as_str()) {
                    out.push(id.clone());
                }
            }
            PmTaskChange::DependsOn(out)
        }
    })
}

/// 한 작업에 한 갈래를 적용한다. 값이 실제로 바뀌었으면 (field, from, to) 를 돌려준다.
fn pm_apply_one(
    task: &mut PmTask,
    change: &PmTaskChange,
    statuses: &[PmStatus],
    tags: &[PmLabel],
    members: &[PmLabel],
    now: &str,
) -> Option<(&'static str, Option<String>, Option<String>)> {
    fn set<T: PartialEq + Clone>(slot: &mut T, v: &T) -> bool {
        if slot == v {
            return false;
        }
        *slot = v.clone();
        true
    }
    match change {
        PmTaskChange::Title(v) => {
            let from = task.title.clone();
            set(&mut task.title, v).then(|| ("title", Some(from), Some(v.clone())))
        }
        PmTaskChange::Description(v) => set(&mut task.description, v).then_some(("description", None, None)),
        PmTaskChange::Status(v) => {
            let from = task.status_id.clone();
            if !set(&mut task.status_id, v) {
                return None;
            }
            let was_done = pm_status_kind(statuses, &from) == Some(PmStatusKind::Done);
            let is_done = pm_status_kind(statuses, v) == Some(PmStatusKind::Done);
            pm_apply_closed_at(task, was_done, is_done, now);
            Some(("status", Some(pm_status_name(statuses, &from)), Some(pm_status_name(statuses, v))))
        }
        PmTaskChange::Priority(v) => {
            let from = task.priority;
            set(&mut task.priority, v).then(|| ("priority", from.map(|x| x.key().to_string()), v.map(|x| x.key().to_string())))
        }
        PmTaskChange::Assignees(v) => {
            let from = pm_label_names(members, &task.assignee_ids);
            set(&mut task.assignee_ids, v).then(|| ("assignees", from, pm_label_names(members, v)))
        }
        PmTaskChange::Tags(v) => {
            let from = pm_label_names(tags, &task.tag_ids);
            set(&mut task.tag_ids, v).then(|| ("tags", from, pm_label_names(tags, v)))
        }
        PmTaskChange::StartDate(v) => {
            let from = task.start_date.clone();
            set(&mut task.start_date, v).then(|| ("startDate", from, v.clone()))
        }
        PmTaskChange::DueDate(v) => {
            let from = task.due_date.clone();
            set(&mut task.due_date, v).then(|| ("dueDate", from, v.clone()))
        }
        PmTaskChange::EstimateMin(v) => {
            let from = task.estimate_min;
            set(&mut task.estimate_min, v).then(|| ("estimateMin", from.map(|m| m.to_string()), v.map(|m| m.to_string())))
        }
        PmTaskChange::Checklist(v) => set(&mut task.checklist, v).then_some(("checklist", None, None)),
        PmTaskChange::DependsOn(v) => set(&mut task.depends_on, v).then_some(("dependsOn", None, None)),
    }
}

/// 의존 그래프에서 순환에 걸린 작업 id 하나. 사슬이 길 수 있어 재귀 대신 명시적 스택으로 돈다.
fn pm_find_dependency_cycle(tasks: &[PmTask]) -> Option<String> {
    let index: HashMap<&str, usize> = tasks.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    // 0 = 아직, 1 = 지금 경로 위, 2 = 끝
    let mut state = vec![0u8; tasks.len()];
    for start in 0..tasks.len() {
        if state[start] != 0 {
            continue;
        }
        state[start] = 1;
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some(top) = stack.last_mut() {
            let (node, next) = *top;
            match tasks[node].depends_on.get(next) {
                Some(dep) => {
                    top.1 += 1;
                    let Some(&d) = index.get(dep.as_str()) else { continue };
                    match state[d] {
                        0 => {
                            state[d] = 1;
                            stack.push((d, 0));
                        }
                        1 => return Some(tasks[d].id.clone()),
                        _ => {}
                    }
                }
                None => {
                    state[node] = 2;
                    stack.pop();
                }
            }
        }
    }
    None
}

/// 여러 작업에 같은 변경 묶음을 적용한다. 하나라도 없거나 휴지통이면 아무것도 바꾸지 않는다.
/// 작업별 검사(시작 > 마감·순환)는 적용 뒤에 하므로, 실패하면 호출자가 p 를 버려야 한다(pm_mutate_project_at 이 그렇게 한다).
pub fn pm_change_tasks(
    p: &mut PmProject,
    task_ids: &[String],
    changes: &[PmTaskChange],
    actor: PmActor,
    now: &str,
) -> Result<Vec<PmActivity>, IpcError> {
    let targets = pm_live_task_indexes(p, task_ids)?;
    let hint = task_ids.first().map_or("", String::as_str);
    let changes: Vec<PmTaskChange> = changes.iter().map(|c| pm_normalize_task_change(p, hint, c)).collect::<Result<_, _>>()?;
    for c in &changes {
        if let PmTaskChange::DependsOn(deps) = c {
            if let Some(&i) = targets.iter().find(|&&i| deps.contains(&p.tasks[i].id)) {
                return Err(pm_bad_input(text_pm::depends_on_self(&p.id, &p.tasks[i].id)));
            }
        }
    }
    let mut acts = Vec::new();
    let (statuses, tags, members) = (p.statuses.clone(), p.tags.clone(), p.members.clone());
    for &i in &targets {
        let task = &mut p.tasks[i];
        for c in &changes {
            if let Some((field, from, to)) = pm_apply_one(task, c, &statuses, &tags, &members, now) {
                task.updated_at = now.to_string();
                let mut a = pm_activity(&task.id, actor, PmActivityKind::Changed, now);
                a.field = Some(field.to_string());
                a.from = from;
                a.to = to;
                acts.push(a);
            }
        }
        if let (Some(s), Some(d)) = (&task.start_date, &task.due_date) {
            if s > d {
                return Err(pm_bad_input(text_pm::start_after_due(&format!("{}-{} {}", p.key, task.seq, task.title))));
            }
        }
    }
    if changes.iter().any(|c| matches!(c, PmTaskChange::DependsOn(_))) {
        if let Some(id) = pm_find_dependency_cycle(&p.tasks) {
            return Err(pm_bad_input(text_pm::depends_on_cycle(&p.id, &id)));
        }
    }
    Ok(acts)
}

/// taskIds 를 빼서(서로의 상대 순서 유지) beforeId 앞에 넣는다(None = 맨 끝). changes 도 같은 저장에서 적용.
pub fn pm_move_tasks(
    p: &mut PmProject,
    task_ids: &[String],
    before_id: Option<&str>,
    changes: &[PmTaskChange],
    actor: PmActor,
    now: &str,
) -> Result<Vec<PmActivity>, IpcError> {
    let targets: HashSet<usize> = pm_live_task_indexes(p, task_ids)?.into_iter().collect();
    if let Some(b) = before_id {
        let bi = pm_task_index(p, b)?;
        if targets.contains(&bi) {
            return Err(pm_bad_input(text_pm::move_before_selected(&p.id, b)));
        }
    }
    let acts = if changes.is_empty() { Vec::new() } else { pm_change_tasks(p, task_ids, changes, actor, now)? };
    let (moving, mut rest): (Vec<(usize, PmTask)>, Vec<(usize, PmTask)>) =
        std::mem::take(&mut p.tasks).into_iter().enumerate().partition(|(i, _)| targets.contains(i));
    let at = match before_id {
        Some(b) => rest.iter().position(|(_, t)| t.id == b).unwrap_or(rest.len()),
        None => rest.len(),
    };
    rest.splice(at..at, moving);
    p.tasks = rest.into_iter().map(|(_, t)| t).collect();
    Ok(acts)
}

fn pm_children_map(tasks: &[PmTask]) -> HashMap<&str, Vec<usize>> {
    let mut m: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, t) in tasks.iter().enumerate() {
        if let Some(pid) = &t.parent_id {
            m.entry(pid.as_str()).or_default().push(i);
        }
    }
    m
}

/// 대상과 모든 자손 중 아직 휴지통이 아닌 것에 같은 deletedAt 을 찍는다 — 같은 시각이 "함께 들어간 묶음"의 표시다.
pub fn pm_delete_tasks(p: &mut PmProject, task_ids: &[String], actor: PmActor, now: &str) -> Result<Vec<PmActivity>, IpcError> {
    let mut stack = Vec::new();
    for id in task_ids {
        stack.push(pm_task_index(p, id)?);
    }
    let children = pm_children_map(&p.tasks);
    let mut hit = HashSet::new();
    while let Some(i) = stack.pop() {
        if !hit.insert(i) {
            continue;
        }
        if let Some(c) = children.get(p.tasks[i].id.as_str()) {
            stack.extend(c.iter().copied());
        }
    }
    let mut hit: Vec<usize> = hit.into_iter().filter(|&i| p.tasks[i].deleted_at.is_none()).collect();
    hit.sort_unstable();
    let mut acts = Vec::new();
    for i in hit {
        p.tasks[i].deleted_at = Some(now.to_string());
        acts.push(pm_activity(&p.tasks[i].id, actor, PmActivityKind::Deleted, now));
    }
    Ok(acts)
}

/// 대상과, 대상과 같은 deletedAt 을 가진 자손을 되살린다. 부모가 휴지통에 남는다면 거절한다.
pub fn pm_restore_tasks(p: &mut PmProject, task_ids: &[String], actor: PmActor, now: &str) -> Result<Vec<PmActivity>, IpcError> {
    let children = pm_children_map(&p.tasks);
    let mut restore = HashSet::new();
    let mut roots = Vec::new();
    for id in task_ids {
        let i = pm_task_index(p, id)?;
        let Some(stamp) = p.tasks[i].deleted_at.clone() else { continue };
        roots.push(i);
        let mut stack = vec![i];
        while let Some(j) = stack.pop() {
            if !restore.insert(j) {
                continue;
            }
            for &c in children.get(p.tasks[j].id.as_str()).map_or(&[][..], Vec::as_slice) {
                if p.tasks[c].deleted_at.as_deref() == Some(stamp.as_str()) {
                    stack.push(c);
                }
            }
        }
    }
    let index: HashMap<&str, usize> = p.tasks.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    for &i in &roots {
        // 부모가 이미 버려졌으면(30일 정리) 최상위 작업처럼 되살린다.
        if let Some(&pi) = p.tasks[i].parent_id.as_deref().and_then(|pid| index.get(pid)) {
            if p.tasks[pi].deleted_at.is_some() && !restore.contains(&pi) {
                return Err(pm_bad_input(text_pm::parent_in_trash(&p.id, &p.tasks[i].id)));
            }
        }
    }
    let mut restore: Vec<usize> = restore.into_iter().collect();
    restore.sort_unstable();
    let mut acts = Vec::new();
    for i in restore {
        p.tasks[i].deleted_at = None;
        acts.push(pm_activity(&p.tasks[i].id, actor, PmActivityKind::Restored, now));
    }
    Ok(acts)
}

// ───────────────────────── 댓글 ─────────────────────────

fn pm_trimmed_comment(task_id: &str, body: &str) -> Result<String, IpcError> {
    let b = body.trim();
    if (1..=PM_COMMENT_MAX).contains(&b.chars().count()) {
        Ok(b.to_string())
    } else {
        Err(pm_bad_input(text_pm::comment_length(task_id)))
    }
}

pub fn pm_add_comment(
    p: &mut PmProject,
    task_id: &str,
    comment_id: &str,
    body: &str,
    actor: PmActor,
    now: &str,
) -> Result<Vec<PmActivity>, IpcError> {
    pm_validate_id(comment_id)?;
    let body = pm_trimmed_comment(task_id, body)?;
    let i = pm_task_index(p, task_id)?;
    let task = &mut p.tasks[i];
    if task.comments.iter().any(|c| c.id == comment_id) {
        return Err(pm_already_exists(text_pm::comment_exists(task_id, comment_id)));
    }
    task.comments.push(PmComment { id: comment_id.to_string(), body, actor, created_at: now.to_string(), edited_at: None });
    Ok(vec![pm_activity(task_id, actor, PmActivityKind::Commented, now)])
}

fn pm_comment_mut<'a>(p: &'a mut PmProject, task_id: &str, comment_id: &str) -> Result<&'a mut PmComment, IpcError> {
    let i = pm_task_index(p, task_id)?;
    p.tasks[i]
        .comments
        .iter_mut()
        .find(|c| c.id == comment_id)
        .ok_or_else(|| pm_not_found(text_pm::comment_not_found(task_id, comment_id)))
}

pub fn pm_edit_comment(p: &mut PmProject, task_id: &str, comment_id: &str, body: &str, now: &str) -> Result<Vec<PmActivity>, IpcError> {
    let body = pm_trimmed_comment(task_id, body)?;
    let c = pm_comment_mut(p, task_id, comment_id)?;
    if c.body != body {
        c.body = body;
        c.edited_at = Some(now.to_string());
    }
    Ok(Vec::new())
}

pub fn pm_delete_comment(p: &mut PmProject, task_id: &str, comment_id: &str) -> Result<Vec<PmActivity>, IpcError> {
    pm_comment_mut(p, task_id, comment_id)?;
    let i = pm_task_index(p, task_id)?;
    p.tasks[i].comments.retain(|c| c.id != comment_id);
    Ok(Vec::new())
}

// ───────────────────────── 뷰 ─────────────────────────

/// 뷰는 "보는 방식"이라 이력을 남기지 않는다. IPC 입력이므로 크기를 막는다 — 파일이 부풀면 모든 변경이 느려진다.
fn pm_validate_view(project_id: &str, v: &PmView) -> Result<String, IpcError> {
    pm_validate_id(&v.id)?;
    let name = v.name.trim();
    if !(1..=PM_NAME_MAX).contains(&name.chars().count()) {
        return Err(pm_bad_input(text_pm::view_name_length(project_id, &v.id)));
    }
    let c = &v.config;
    let ok = c.filter.rules.len() <= 50
        && c.filter.rules.iter().all(|r| r.value.len() <= 50 && r.value.iter().all(|s| s.chars().count() <= 200))
        && c.sort.len() <= 5
        && c.columns.len() <= 30;
    if !ok {
        return Err(pm_bad_input(text_pm::view_too_large(project_id, &v.id)));
    }
    Ok(name.to_string())
}

pub fn pm_save_view(p: &mut PmProject, view: &PmView) -> Result<Vec<PmActivity>, IpcError> {
    let name = pm_validate_view(&p.id, view)?;
    let next = PmView { name, ..view.clone() };
    match p.views.iter().position(|v| v.id == next.id) {
        Some(i) => p.views[i] = next,
        None => p.views.push(next),
    }
    Ok(Vec::new())
}

pub fn pm_delete_view(p: &mut PmProject, view_id: &str) -> Result<Vec<PmActivity>, IpcError> {
    let Some(i) = p.views.iter().position(|v| v.id == view_id) else {
        return Err(pm_not_found(text_pm::view_not_found(&p.id, view_id)));
    };
    if p.views.len() == 1 {
        return Err(pm_bad_input(text_pm::view_last(&p.id, view_id)));
    }
    p.views.remove(i);
    Ok(Vec::new())
}

pub fn pm_reorder_views(p: &mut PmProject, view_ids: &[String]) -> Result<Vec<PmActivity>, IpcError> {
    let unique: HashSet<&str> = view_ids.iter().map(String::as_str).collect();
    if view_ids.len() != p.views.len() || unique.len() != view_ids.len() || !p.views.iter().all(|v| unique.contains(v.id.as_str())) {
        return Err(pm_bad_input(text_pm::view_order_mismatch(&p.id)));
    }
    p.views.sort_by_key(|v| view_ids.iter().position(|id| *id == v.id));
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-03T00:00:00+00:00";

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn draft(id: &str, parent: Option<&str>) -> PmTaskDraft {
        PmTaskDraft {
            id: id.into(),
            title: format!("작업 {id}"),
            parent_id: parent.map(str::to_string),
            status_id: None,
            start_date: None,
            due_date: None,
        }
    }

    /// 새 프로젝트 + 작업들을 디스크에 만든다. 작업은 (id, 부모) 순서대로.
    fn setup(tasks: &[(&str, Option<&str>)]) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("pm");
        pm_create_project_at(&dir, "p1", "Alpha", None, NOW).unwrap();
        if !tasks.is_empty() {
            pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
                let mut acts = Vec::new();
                for (id, parent) in tasks {
                    acts.extend(pm_create_task(p, &draft(id, *parent), PmActor::User, now)?);
                }
                Ok(acts)
            })
            .unwrap();
        }
        (tmp, dir)
    }

    fn load(dir: &Path) -> PmProject {
        pm_load_project_at(&pm_project_path(dir, "p1").unwrap(), "p1").unwrap()
    }

    fn change(dir: &Path, task_ids: &[&str], changes: Vec<PmTaskChange>) -> Result<PmProject, IpcError> {
        pm_mutate_project_at(dir, "p1", utc(NOW), |p, now| pm_change_tasks(p, &ids(task_ids), &changes, PmActor::User, now))
            .map(|(p, _)| p)
    }

    fn task<'a>(p: &'a PmProject, id: &str) -> &'a PmTask {
        p.tasks.iter().find(|t| t.id == id).unwrap()
    }

    fn order(p: &PmProject) -> Vec<&str> {
        p.tasks.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn pm_id_validation_blocks_path_escape() {
        for bad in ["", "..", "a/b", "a\\b", "../x", "a.b", "가", &"x".repeat(65)] {
            assert!(pm_validate_id(bad).is_err(), "{bad:?}");
            assert!(pm_project_path(Path::new("pm"), bad).is_err(), "{bad:?}");
        }
        for ok in ["a", "A-b_9", &"x".repeat(64)] {
            assert!(pm_validate_id(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn pm_create_change_save_reload_round_trip() {
        let (_tmp, dir) = setup(&[("t1", None), ("t2", Some("t1"))]);
        let p = load(&dir);
        assert_eq!(p.key, "ALP");
        assert_eq!(p.statuses.len(), 3);
        assert_eq!(p.views[0].config.group_by, Some(PmFieldKey::Status));
        assert_eq!((task(&p, "t1").seq, task(&p, "t2").seq, p.next_seq), (1, 2, 3));
        assert_eq!(task(&p, "t2").status_id, "todo");
        let rev = p.rev;

        let changed = change(
            &dir,
            &["t1"],
            vec![
                PmTaskChange::Title("  새 제목  ".into()),
                PmTaskChange::Priority(Some(PmPriority::High)),
                PmTaskChange::DueDate(Some("2026-12-31".into())),
                PmTaskChange::EstimateMin(Some(90)),
                PmTaskChange::Checklist(vec![PmChecklistItem { id: "c1".into(), text: "하나".into(), done: false }]),
            ],
        )
        .unwrap();
        let back = load(&dir);
        assert_eq!(changed, back);
        assert_eq!(back.rev, rev + 1);
        let t = task(&back, "t1");
        assert_eq!(t.title, "새 제목");
        assert_eq!(t.priority, Some(PmPriority::High));
        assert_eq!(t.due_date.as_deref(), Some("2026-12-31"));

        let acts = pm_read_task_activity(&dir, "p1", "t1").unwrap();
        let fields: Vec<_> = acts.iter().map(|a| (a.kind, a.field.as_deref())).collect();
        assert_eq!(
            fields,
            vec![
                (PmActivityKind::Created, None),
                (PmActivityKind::Changed, Some("title")),
                (PmActivityKind::Changed, Some("priority")),
                (PmActivityKind::Changed, Some("dueDate")),
                (PmActivityKind::Changed, Some("estimateMin")),
                (PmActivityKind::Changed, Some("checklist")),
            ]
        );
        assert_eq!(acts[2].to.as_deref(), Some("high"));
        assert_eq!(acts[5].from, None);

        // 같은 값으로 다시 — 저장·이력 없음.
        let same = change(&dir, &["t1"], vec![PmTaskChange::Title("새 제목".into())]).unwrap();
        assert_eq!(same.rev, back.rev);
        assert_eq!(pm_read_task_activity(&dir, "p1", "t1").unwrap().len(), acts.len());

        // 직렬화 키가 TS 계약(camelCase · null)과 맞는다.
        let json = serde_json::to_string(&back).unwrap();
        for key in ["\"nextSeq\"", "\"statusId\"", "\"closedAt\":null", "\"groupBy\":\"status\"", "\"dueDate\""] {
            assert!(json.contains(key), "{key}");
        }
        let c: PmTaskChange = serde_json::from_str(r#"{"field":"startDate","value":null}"#).unwrap();
        assert!(matches!(c, PmTaskChange::StartDate(None)));
    }

    #[test]
    fn pm_closed_at_follows_done_kind() {
        let (_tmp, dir) = setup(&[("t1", None)]);
        let p = change(&dir, &["t1"], vec![PmTaskChange::Status("done".into())]).unwrap();
        let closed = task(&p, "t1").closed_at.clone();
        assert_eq!(closed.as_deref(), Some(NOW));
        let act = pm_read_task_activity(&dir, "p1", "t1").unwrap().pop().unwrap();
        assert_eq!((act.from.as_deref(), act.to.as_deref()), (Some(text_pm::status_todo_name()), Some(text_pm::status_done_name())));

        // done → done(다른 done 상태)은 처음 시각을 지킨다.
        pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
            let mut s = p.statuses.clone();
            s.push(PmStatus { id: "shipped".into(), name: "Shipped".into(), color: "#000".into(), kind: PmStatusKind::Done });
            pm_apply_project_changes(p, &[PmProjectChange::Statuses(PmStatusesChange { statuses: s, remap: HashMap::new() })], &HashSet::new(), PmActor::User, now)
        })
        .unwrap();
        let later = "2026-12-05T00:00:00+00:00";
        let (p, _) = pm_mutate_project_at(&dir, "p1", utc(later), |p, now| {
            pm_change_tasks(p, &ids(&["t1"]), &[PmTaskChange::Status("shipped".into())], PmActor::User, now)
        })
        .unwrap();
        assert_eq!(task(&p, "t1").closed_at, closed);

        let p = change(&dir, &["t1"], vec![PmTaskChange::Status("active".into())]).unwrap();
        assert_eq!(task(&p, "t1").closed_at, None);
    }

    #[test]
    fn pm_start_after_due_is_rejected() {
        let (_tmp, dir) = setup(&[("t1", None)]);
        change(&dir, &["t1"], vec![PmTaskChange::DueDate(Some("2026-12-10".into()))]).unwrap();
        let err = change(&dir, &["t1"], vec![PmTaskChange::StartDate(Some("2026-12-11".into()))]).unwrap_err();
        assert!(err.message.contains("t1"), "{}", err.message);
        assert!(change(&dir, &["t1"], vec![PmTaskChange::StartDate(Some("2026-02-30".into()))]).is_err());
        assert!(change(&dir, &["t1"], vec![PmTaskChange::StartDate(Some("2026-1-05".into()))]).is_err());
        assert_eq!(task(&load(&dir), "t1").start_date, None);
    }

    #[test]
    fn pm_start_after_due_message_names_key_not_internal_id() {
        let uuid = "0f8e2c1a9b7d4e6f8a1b2c3d4e5f6a7b";
        let (_tmp, dir) = setup(&[(uuid, None)]);
        change(&dir, &[uuid], vec![PmTaskChange::DueDate(Some("2026-12-10".into()))]).unwrap();
        let err = change(&dir, &[uuid], vec![PmTaskChange::StartDate(Some("2026-12-11".into()))]).unwrap_err();
        assert!(err.message.contains(&format!("ALP-1 작업 {uuid}")), "{}", err.message);
        assert!(!err.message.contains(&format!("p1/{uuid}")), "{}", err.message);

        let bad = PmTaskDraft {
            title: "새 작업".into(),
            start_date: Some("2026-12-11".into()),
            due_date: Some("2026-12-10".into()),
            ..draft("1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d", None)
        };
        let err = pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| pm_create_task(p, &bad, PmActor::User, now)).unwrap_err();
        assert!(err.message.contains("새 작업"), "{}", err.message);
        assert!(!err.message.contains("1a2b3c4d"), "{}", err.message);
    }

    #[test]
    fn pm_subtask_of_done_parent_starts_as_todo() {
        let (_tmp, dir) = setup(&[("done_parent", None), ("active_parent", None)]);
        change(&dir, &["done_parent"], vec![PmTaskChange::Status("done".into())]).unwrap();
        change(&dir, &["active_parent"], vec![PmTaskChange::Status("active".into())]).unwrap();
        let (p, _) = pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
            let mut acts = pm_create_task(p, &draft("s1", Some("done_parent")), PmActor::User, now)?;
            acts.extend(pm_create_task(p, &draft("s2", Some("active_parent")), PmActor::User, now)?);
            Ok(acts)
        })
        .unwrap();
        let s1 = task(&p, "s1");
        assert_eq!((s1.status_id.as_str(), s1.closed_at.as_deref()), ("todo", None));
        assert_eq!(task(&p, "s2").status_id, "active");
    }

    #[test]
    fn pm_create_task_with_dates_is_one_save() {
        let (_tmp, dir) = setup(&[]);
        let rev = load(&dir).rev;
        let create = |d: PmTaskDraft| pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| pm_create_task(p, &d, PmActor::User, now));
        let dated = |id: &str, s: Option<&str>, d: Option<&str>| PmTaskDraft {
            start_date: s.map(str::to_string),
            due_date: d.map(str::to_string),
            ..draft(id, None)
        };

        create(dated("t1", Some("2026-12-01"), Some("2026-12-10"))).unwrap();
        let p = load(&dir);
        assert_eq!(p.rev, rev + 1);
        let t = task(&p, "t1");
        assert_eq!((t.start_date.as_deref(), t.due_date.as_deref()), (Some("2026-12-01"), Some("2026-12-10")));
        let acts = pm_read_task_activity(&dir, "p1", "t1").unwrap();
        assert_eq!(acts.iter().map(|a| (a.kind, a.field.as_deref())).collect::<Vec<_>>(), vec![(PmActivityKind::Created, None)]);

        // 거절되면 작업이 생기지 않는다(번호도 소모되지 않는다).
        let before = std::fs::read(pm_project_path(&dir, "p1").unwrap()).unwrap();
        for bad in [dated("t2", None, Some("2026-1-05")), dated("t2", Some("2026-02-30"), None)] {
            let err = create(bad).unwrap_err();
            assert!(err.message.contains("2026-"), "{}", err.message);
        }
        let err = create(dated("t2", Some("2026-12-11"), Some("2026-12-10"))).unwrap_err();
        assert!(err.message.contains("t2"), "{}", err.message);
        assert_eq!(std::fs::read(pm_project_path(&dir, "p1").unwrap()).unwrap(), before);
        assert!(load(&dir).tasks.iter().all(|t| t.id != "t2"));

        // 날짜 키가 없는 기존 초안(JSON)도 그대로 받는다.
        let old: PmTaskDraft = serde_json::from_str(r#"{"id":"t3","title":"옛 초안","parentId":null,"statusId":null}"#).unwrap();
        create(old).unwrap();
        let t = task(&load(&dir), "t3").clone();
        assert_eq!((t.start_date, t.due_date, t.seq), (None, None, 2));
        let only_due: PmTaskDraft = serde_json::from_str(r#"{"id":"t4","title":"마감만","parentId":null,"statusId":null,"dueDate":"2026-12-24"}"#).unwrap();
        create(only_due).unwrap();
        assert_eq!(task(&load(&dir), "t4").due_date.as_deref(), Some("2026-12-24"));
    }

    #[test]
    fn pm_batch_change_with_unknown_id_changes_nothing() {
        let (_tmp, dir) = setup(&[("t1", None), ("t2", None)]);
        let before = std::fs::read(pm_project_path(&dir, "p1").unwrap()).unwrap();
        let err = change(&dir, &["t1", "nope", "t2"], vec![PmTaskChange::Status("done".into())]).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound);
        // 작업별 검사가 두 번째 작업에서 걸려도 첫 작업의 변경이 디스크에 남지 않는다.
        change(&dir, &["t2"], vec![PmTaskChange::DueDate(Some("2026-01-01".into()))]).unwrap();
        let mid = std::fs::read(pm_project_path(&dir, "p1").unwrap()).unwrap();
        assert!(change(&dir, &["t1", "t2"], vec![PmTaskChange::StartDate(Some("2026-06-01".into()))]).is_err());
        assert_eq!(std::fs::read(pm_project_path(&dir, "p1").unwrap()).unwrap(), mid);
        assert_ne!(before, mid);
    }

    #[test]
    fn pm_move_keeps_relative_order_and_null_means_end() {
        let (_tmp, dir) = setup(&[("a", None), ("b", None), ("c", None), ("d", None), ("e", None)]);
        let mv = |task_ids: &[&str], before: Option<&str>| {
            pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| pm_move_tasks(p, &ids(task_ids), before, &[], PmActor::User, now))
                .map(|(p, _)| p)
        };
        // 넘긴 순서(d, b)가 아니라 배열 안의 상대 순서(b, d)가 유지된다.
        assert_eq!(order(&mv(&["d", "b"], Some("a")).unwrap()), ["b", "d", "a", "c", "e"]);
        assert_eq!(order(&mv(&["b", "a"], None).unwrap()), ["d", "c", "e", "b", "a"]);
        assert!(mv(&["c"], Some("c")).is_err());
        assert!(mv(&["c"], Some("zz")).is_err());
        let p = pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
            pm_move_tasks(p, &ids(&["e"]), Some("d"), &[PmTaskChange::Status("active".into())], PmActor::User, now)
        })
        .unwrap()
        .0;
        assert_eq!(order(&p), ["e", "d", "c", "b", "a"]);
        assert_eq!(task(&p, "e").status_id, "active");
    }

    #[test]
    fn pm_delete_cascades_and_restore_takes_same_batch_only() {
        let (_tmp, dir) = setup(&[("a", None), ("b", Some("a")), ("c", Some("b")), ("d", Some("a"))]);
        let del = |id: &str, at: &str| {
            pm_mutate_project_at(&dir, "p1", utc(at), |p, now| pm_delete_tasks(p, &ids(&[id]), PmActor::User, now)).unwrap().0
        };
        let restore = |id: &str| pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| pm_restore_tasks(p, &ids(&[id]), PmActor::User, now));
        let t1 = "2026-12-01T00:00:00+00:00";
        let t2 = "2026-12-02T00:00:00+00:00";
        del("d", t1);
        let p = del("a", t2);
        assert_eq!(task(&p, "d").deleted_at.as_deref(), Some(t1));
        for id in ["a", "b", "c"] {
            assert_eq!(task(&p, id).deleted_at.as_deref(), Some(t2), "{id}");
        }
        // 부모가 휴지통에 남는 복원은 거절.
        assert!(restore("b").is_err());
        let p = restore("a").unwrap().0;
        for id in ["a", "b", "c"] {
            assert_eq!(task(&p, id).deleted_at, None, "{id}");
        }
        assert_eq!(task(&p, "d").deleted_at.as_deref(), Some(t1));
        // 휴지통 작업은 변경 대상이 될 수 없다.
        assert!(change(&dir, &["d"], vec![PmTaskChange::Title("x".into())]).is_err());
    }

    #[test]
    fn pm_status_removal_remaps_tasks() {
        let (_tmp, dir) = setup(&[("t1", None), ("t2", None)]);
        change(&dir, &["t1"], vec![PmTaskChange::Status("active".into())]).unwrap();
        pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| pm_delete_tasks(p, &ids(&["t2"]), PmActor::User, now)).unwrap();
        let set = |statuses: Vec<PmStatus>, remap: &[(&str, &str)]| {
            let remap = remap.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
                pm_apply_project_changes(p, &[PmProjectChange::Statuses(PmStatusesChange { statuses, remap })], &HashSet::new(), PmActor::User, now)
            })
        };
        let base = load(&dir).statuses;
        let st = |id: &str, kind| PmStatus { id: id.into(), name: id.into(), color: "#111".into(), kind };
        // "todo" 를 지우는데 휴지통의 t2 가 남아 있다 — remap 없으면 거절.
        let without_todo = vec![st("next", PmStatusKind::Todo), base[1].clone(), base[2].clone()];
        assert!(set(without_todo.clone(), &[]).is_err());
        assert!(set(without_todo.clone(), &[("todo", "gone")]).is_err());
        // done 종류가 빠진 세트·중복 id 는 거절.
        assert!(set(vec![base[0].clone(), base[1].clone()], &[]).is_err());
        assert!(set(vec![base[0].clone(), base[1].clone(), base[2].clone(), base[2].clone()], &[]).is_err());
        let p = set(without_todo, &[("todo", "next")]).unwrap().0;
        assert_eq!(task(&p, "t2").status_id, "next");
        assert_eq!(task(&p, "t1").status_id, "active");
        // active 를 done 으로 옮기면 closedAt 이 찍힌다.
        let st2 = vec![p.statuses[0].clone(), st("ship", PmStatusKind::Active), p.statuses[2].clone()];
        let p = set(st2, &[("active", "done")]).unwrap().0;
        assert_eq!(task(&p, "t1").closed_at.as_deref(), Some(NOW));
    }

    #[test]
    fn pm_depends_on_rejects_self_and_cycles() {
        let (_tmp, dir) = setup(&[("a", None), ("b", None), ("c", None)]);
        assert!(change(&dir, &["a"], vec![PmTaskChange::DependsOn(ids(&["a"]))]).is_err());
        assert!(change(&dir, &["a"], vec![PmTaskChange::DependsOn(ids(&["zz"]))]).is_err());
        change(&dir, &["a"], vec![PmTaskChange::DependsOn(ids(&["b"]))]).unwrap();
        change(&dir, &["b"], vec![PmTaskChange::DependsOn(ids(&["c"]))]).unwrap();
        let err = change(&dir, &["c"], vec![PmTaskChange::DependsOn(ids(&["a"]))]).unwrap_err();
        assert!(err.message.contains("p1"), "{}", err.message);
        assert!(task(&load(&dir), "c").depends_on.is_empty());
    }

    #[test]
    fn pm_delete_project_moves_files_to_trash() {
        let (_tmp, dir) = setup(&[("t1", None)]);
        pm_delete_project_at(&dir, "p1", "20261203T000000000Z").unwrap();
        assert!(!pm_project_path(&dir, "p1").unwrap().exists());
        assert!(!pm_activity_path(&dir, "p1").unwrap().exists());
        let trash = dir.join("trash");
        assert!(trash.join("p1-20261203T000000000Z.json").is_file());
        assert!(trash.join("p1-20261203T000000000Z.activity.jsonl").is_file());
        assert!(pm_list_projects_at(&dir).unwrap().is_empty());
        assert_eq!(pm_delete_project_at(&dir, "p1", "x").unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn pm_failed_save_leaves_existing_file() {
        let (_tmp, dir) = setup(&[("t1", None)]);
        let path = pm_project_path(&dir, "p1").unwrap();
        let before = std::fs::read(&path).unwrap();
        // tmp 자리에 폴더가 있으면 save_bytes_at 의 tmp 쓰기가 실패한다.
        std::fs::create_dir(path.with_extension("json.tmp")).unwrap();
        assert!(change(&dir, &["t1"], vec![PmTaskChange::Title("바뀜".into())]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn pm_newer_schema_is_read_only() {
        let (_tmp, dir) = setup(&[("t1", None)]);
        let path = pm_project_path(&dir, "p1").unwrap();
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        v["schema"] = 2.into();
        v["futureField"] = "keep".into();
        std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(load(&dir).schema, 2);
        assert!(change(&dir, &["t1"], vec![PmTaskChange::Title("x".into())]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn pm_trash_older_than_30_days_is_purged_on_save() {
        let (_tmp, dir) = setup(&[("old", None), ("kid", Some("old")), ("keep", None), ("x", None)]);
        change(&dir, &["keep"], vec![PmTaskChange::DependsOn(ids(&["old"]))]).unwrap();
        pm_mutate_project_at(&dir, "p1", utc("2026-10-01T00:00:00+00:00"), |p, now| {
            pm_delete_tasks(p, &ids(&["old"]), PmActor::User, now)
        })
        .unwrap();
        let p = change(&dir, &["x"], vec![PmTaskChange::Title("save".into())]).unwrap();
        assert_eq!(order(&p), ["keep", "x"]);
        assert!(task(&p, "keep").depends_on.is_empty());
    }

    #[test]
    fn pm_project_keys_are_unique() {
        let (_tmp, dir) = setup(&[]);
        assert_eq!(pm_create_project_at(&dir, "p2", "Alpine", None, NOW).unwrap().key, "ALP2");
        assert_eq!(pm_create_project_at(&dir, "p3", "  1차 작업", None, NOW).unwrap().key, "PM");
        assert_eq!(pm_create_project_at(&dir, "p4", "한글", None, NOW).unwrap().key, "PM2");
        assert_eq!(pm_create_project_at(&dir, "p2", "dup", None, NOW).unwrap_err().code, ErrorCode::AlreadyExists);
        assert!(pm_create_project_at(&dir, "p5", "   ", None, NOW).is_err());
        let copied = pm_create_project_at(&dir, "p6", "Copy", Some("p1"), NOW).unwrap();
        assert_eq!(copied.statuses, load(&dir).statuses);

        let set_key = |key: &str| {
            let others = pm_other_project_keys(&dir, "p1").unwrap();
            pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
                pm_apply_project_changes(p, &[PmProjectChange::Key(key.into())], &others, PmActor::User, now)
            })
        };
        assert_eq!(set_key("ALP2").unwrap_err().code, ErrorCode::AlreadyExists);
        assert!(set_key("nq").is_err());
        assert!(set_key("1AB").is_err());
        assert!(set_key("ABCDEFG").is_err());
        assert_eq!(set_key("NQ").unwrap().0.key, "NQ");

        let list: Vec<String> = pm_list_projects_at(&dir).unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(list, ["p1", "p2", "p3", "p4", "p6"]);
        pm_save_index(&dir, &ids(&["p6", "ghost", "p2"])).unwrap();
        let list: Vec<String> = pm_list_projects_at(&dir).unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(list, ["p6", "p2", "p1", "p3", "p4"]);
    }

    #[test]
    fn pm_broken_file_is_skipped_not_touched() {
        let (_tmp, dir) = setup(&[]);
        let broken = pm_projects_dir(&dir).join("bad.json");
        std::fs::write(&broken, b"{ not json").unwrap();
        assert_eq!(pm_list_projects_at(&dir).unwrap().len(), 1);
        assert_eq!(std::fs::read(&broken).unwrap(), b"{ not json");
    }

    #[test]
    fn pm_summary_counts_open_and_overdue() {
        let (_tmp, dir) = setup(&[("a", None), ("b", None), ("c", None)]);
        change(&dir, &["a", "b"], vec![PmTaskChange::DueDate(Some("2026-12-01".into()))]).unwrap();
        change(&dir, &["b"], vec![PmTaskChange::Status("done".into())]).unwrap();
        let s = pm_summary(&load(&dir), "2026-12-03");
        assert_eq!((s.open_count, s.overdue_count), (2, 1));
    }

    #[test]
    fn pm_comments_add_edit_delete() {
        let (_tmp, dir) = setup(&[("t1", None)]);
        let run = |f: &dyn Fn(&mut PmProject, &str) -> Result<Vec<PmActivity>, IpcError>| {
            pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| f(p, now)).map(|(p, _)| p)
        };
        run(&|p, now| pm_add_comment(p, "t1", "c1", "  안녕  ", PmActor::Agent, now)).unwrap();
        assert!(run(&|p, now| pm_add_comment(p, "t1", "c1", "x", PmActor::User, now)).is_err());
        assert!(run(&|p, now| pm_add_comment(p, "t1", "c2", "   ", PmActor::User, now)).is_err());
        let p = run(&|p, now| pm_edit_comment(p, "t1", "c1", "고침", now)).unwrap();
        let c = &task(&p, "t1").comments[0];
        assert_eq!((c.body.as_str(), c.actor, c.edited_at.as_deref()), ("고침", PmActor::Agent, Some(NOW)));
        let p = run(&|p, _| pm_delete_comment(p, "t1", "c1")).unwrap();
        assert!(task(&p, "t1").comments.is_empty());
        assert!(run(&|p, _| pm_delete_comment(p, "t1", "c1")).is_err());
        let acts = pm_read_task_activity(&dir, "p1", "t1").unwrap();
        assert_eq!(acts.last().map(|a| (a.kind, a.actor)), Some((PmActivityKind::Commented, PmActor::Agent)));
    }

    /// 설계 §11 — 작업 2,000개 프로젝트의 변경 1회(읽기+적용+저장) 시간. `--nocapture` 로 숫자를 본다.
    #[test]
    fn pm_save_time_with_2000_tasks() {
        let (_tmp, dir) = setup(&[]);
        pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
            for i in 0..2000 {
                let parent = (i % 5 != 0).then(|| format!("t{}", i - i % 5));
                let d = PmTaskDraft { title: format!("작업 제목 {i}"), ..draft(&format!("t{i}"), parent.as_deref()) };
                pm_create_task(p, &d, PmActor::User, now)?;
                p.tasks[i].description = "설명 ".repeat(60);
                p.tasks[i].due_date = Some("2026-12-31".into());
            }
            Ok(Vec::new())
        })
        .unwrap();
        let bytes = std::fs::metadata(pm_project_path(&dir, "p1").unwrap()).unwrap().len();
        let mut times = Vec::new();
        for n in 0..5 {
            let started = std::time::Instant::now();
            let status = if n % 2 == 0 { "active" } else { "todo" };
            change(&dir, &["t1000"], vec![PmTaskChange::Status(status.into())]).unwrap();
            times.push(started.elapsed());
        }
        println!("[pm] 작업 2000개 · 파일 {bytes} 바이트 · 변경 1회(읽기+적용+저장) {times:?}");
        assert!(times.iter().all(|t| t.as_secs_f64() < 2.0), "{times:?}");
    }
    fn view(id: &str, name: &str) -> PmView {
        PmView { id: id.into(), name: name.into(), ..Default::default() }
    }

    #[test]
    fn pm_view_save_adds_then_replaces_in_place() {
        let (_tmp, dir) = setup(&[]);
        let save = |v: PmView| pm_mutate_project_at(&dir, "p1", utc(NOW), |p, _| pm_save_view(p, &v)).unwrap().0;
        let p = save(view("v2", "  보드  "));
        assert_eq!((p.views.len(), p.views[1].id.as_str(), p.views[1].name.as_str()), (2, "v2", "보드"));
        let first = p.views[0].id.clone();
        let p = save(PmView { name: "첫째".into(), id: first.clone(), ..p.views[0].clone() });
        assert_eq!((p.views.len(), p.views[0].name.as_str(), p.views[1].id.as_str()), (2, "첫째", "v2"));
        assert_eq!(load(&dir), p);
    }

    #[test]
    fn pm_view_delete_rejects_last_and_unknown() {
        let (_tmp, dir) = setup(&[]);
        let first = load(&dir).views[0].id.clone();
        let del = |id: &str| pm_mutate_project_at(&dir, "p1", utc(NOW), |p, _| pm_delete_view(p, id)).map(|(p, _)| p);
        assert_eq!(del(&first).unwrap_err().code, ErrorCode::Io);
        assert_eq!(del("nope").unwrap_err().code, ErrorCode::NotFound);
        assert!(del("nope").unwrap_err().message.contains("p1"));
        pm_mutate_project_at(&dir, "p1", utc(NOW), |p, _| pm_save_view(p, &view("v2", "B"))).unwrap();
        let p = del(&first).unwrap();
        assert_eq!(p.views.len(), 1);
        assert_eq!(p.views[0].id, "v2");
    }

    #[test]
    fn pm_view_reorder_accepts_only_permutations() {
        let (_tmp, dir) = setup(&[]);
        let first = load(&dir).views[0].id.clone();
        pm_mutate_project_at(&dir, "p1", utc(NOW), |p, _| pm_save_view(p, &view("v2", "B"))).unwrap();
        pm_mutate_project_at(&dir, "p1", utc(NOW), |p, _| pm_save_view(p, &view("v3", "C"))).unwrap();
        let reorder = |order: &[&str]| pm_mutate_project_at(&dir, "p1", utc(NOW), |p, _| pm_reorder_views(p, &ids(order))).map(|(p, _)| p);
        let order = |p: &PmProject| p.views.iter().map(|v| v.id.clone()).collect::<Vec<_>>();
        let p = reorder(&["v3", &first, "v2"]).unwrap();
        assert_eq!(order(&p), ids(&["v3", &first, "v2"]));
        assert_eq!(load(&dir), p);
        for bad in [vec!["v3", "v2"], vec!["v3", &first, "nope"], vec!["v3", "v3", "v2"], vec!["v3", &first, "v2", "v2"]] {
            let err = reorder(&bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::Io, "{bad:?}");
            assert!(err.message.contains("p1"), "{bad:?}");
        }
        assert_eq!(order(&load(&dir)), ids(&["v3", &first, "v2"]));
    }

    #[test]
    fn pm_view_save_validates_input() {
        let (_tmp, dir) = setup(&[]);
        let mut p = load(&dir);
        let long = "x".repeat(201);
        let mut v = view("v2", "ok");
        assert!(pm_save_view(&mut p, &v).is_ok());
        for bad in [view("a/b", "x"), view("v3", "   "), view("v3", &"가".repeat(101))] {
            assert!(pm_save_view(&mut p, &bad).is_err());
        }
        v.config.filter.rules = vec![PmFilterRule { value: vec![long], ..Default::default() }];
        assert!(pm_save_view(&mut p, &v).unwrap_err().message.contains("v2"));
        v.config.filter.rules = vec![PmFilterRule::default(); 51];
        assert!(pm_save_view(&mut p, &v).is_err());
        v.config.filter.rules = vec![PmFilterRule { value: vec!["a".into(); 51], ..Default::default() }];
        assert!(pm_save_view(&mut p, &v).is_err());
        v.config.filter.rules.clear();
        v.config.sort = vec![PmViewSort::default(); 6];
        assert!(pm_save_view(&mut p, &v).is_err());
        v.config.sort.clear();
        v.config.columns = vec![PmViewColumn::default(); 31];
        assert!(pm_save_view(&mut p, &v).is_err());
        v.config.columns = vec![PmViewColumn::default(); 30];
        assert!(pm_save_view(&mut p, &v).is_ok());
    }

    #[test]
    fn pm_label_removal_strips_task_references() {
        let (_tmp, dir) = setup(&[("t1", None)]);
        let lab = |id: &str| PmLabel { id: id.into(), name: id.into(), color: "#111".into() };
        let apply = |c: PmProjectChange| {
            pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| pm_apply_project_changes(p, &[c], &HashSet::new(), PmActor::User, now)).unwrap().0
        };
        apply(PmProjectChange::Tags(vec![lab("a"), lab("b")]));
        apply(PmProjectChange::Members(vec![lab("m1"), lab("m2")]));
        change(&dir, &["t1"], vec![PmTaskChange::Tags(ids(&["a", "b"])), PmTaskChange::Assignees(ids(&["m1", "m2"]))]).unwrap();
        apply(PmProjectChange::Tags(vec![lab("b")]));
        let p = apply(PmProjectChange::Members(vec![lab("m2")]));
        assert_eq!((task(&p, "t1").tag_ids.clone(), task(&p, "t1").assignee_ids.clone()), (ids(&["b"]), ids(&["m2"])));
    }

    #[test]
    fn pm_status_kind_change_in_place_fixes_closed_at() {
        let (_tmp, dir) = setup(&[("t1", None), ("t2", None)]);
        change(&dir, &["t1"], vec![PmTaskChange::Status("done".into())]).unwrap();
        let set_kind = |id: &str, kind| {
            pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
                let mut s = p.statuses.clone();
                s.iter_mut().find(|x| x.id == id).unwrap().kind = kind;
                pm_apply_project_changes(p, &[PmProjectChange::Statuses(PmStatusesChange { statuses: s, remap: HashMap::new() })], &HashSet::new(), PmActor::User, now)
            })
        };
        // done 종류가 하나도 안 남으면 거절 — 새 done 을 먼저 만든 뒤 옛 done 을 active 로 바꾼다.
        assert!(set_kind("done", PmStatusKind::Active).is_err());
        pm_mutate_project_at(&dir, "p1", utc(NOW), |p, now| {
            let mut s = p.statuses.clone();
            s.push(PmStatus { id: "ship".into(), name: "Ship".into(), color: "#000".into(), kind: PmStatusKind::Done });
            pm_apply_project_changes(p, &[PmProjectChange::Statuses(PmStatusesChange { statuses: s, remap: HashMap::new() })], &HashSet::new(), PmActor::User, now)
        })
        .unwrap();
        let p = set_kind("done", PmStatusKind::Active).unwrap().0;
        assert_eq!(task(&p, "t1").closed_at, None);
    }
}
