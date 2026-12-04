//! MCP 작업 관리 도구 — 읽기 3개(`pm_list_projects`·`pm_list_tasks`·`pm_get_task`)와 쓰기 3개(`pm_create_task`·
//! `pm_update_task`·`pm_add_comment`). 설계: `DOCS/project-tasks-design.md` §8.1.
//!
//! 쓰기 토글은 여기서 보지 않는다 — `mcp.rs` 의 `dispatch` 가 정의의 `readOnlyHint` 로 가른다.
//! 검증도 새로 쓰지 않는다 — 화면이 쓰는 `pm_store` 순수 함수를 `PmActor::Agent` 로 부른다(이력 · 댓글에 agent 가 남는다).
//! 인자 해석과 읽기 · 쓰기는 pm 폴더 경로만 받는다(`…_at`) — 테스트가 임시 폴더의 실제 파일로 돈다.
//! 잠금 · 이벤트는 `commands::pm::pm_write_locked` 가 맡는다.

use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use tauri::AppHandle;

use crate::commands::pm_store::{
    pm_add_comment, pm_change_tasks, pm_create_task, pm_list_projects_at, pm_mutate_project_at, pm_summary,
    pm_validate_date, PmActivity, PmActor, PmChecklistItem, PmPriority, PmProject, PmStatusKind, PmTask, PmTaskChange,
    PmTaskDraft,
};
use crate::mcp::tool_def;

const LIST_DEFAULT: u64 = 100;
const LIST_MAX: u64 = 500;
const KINDS: [(&str, PmStatusKind); 3] =
    [("todo", PmStatusKind::Todo), ("active", PmStatusKind::Active), ("done", PmStatusKind::Done)];

pub(crate) fn mcp_pm_tool_defs() -> Vec<Value> {
    let project = json!({ "type": "string", "description": "Task-management project id, key (e.g. \"NQ\") or name (from pm_list_projects)." });
    let task = json!({ "type": "string", "description": "Task key like \"NQ-12\" (or the task id)." });
    let status = json!({ "type": "string", "description": "Status name or id from pm_list_projects, or a kind: todo, active, done." });
    let priority = |nullable: bool| {
        let (t, values) = if nullable {
            (json!(["string", "null"]), json!(["urgent", "high", "normal", "low", null]))
        } else {
            (json!("string"), json!(["urgent", "high", "normal", "low"]))
        };
        json!({ "type": t, "enum": values })
    };
    let date = |what: &str, nullable: bool| {
        let t = if nullable { json!(["string", "null"]) } else { json!("string") };
        let clear = if nullable { " null clears it." } else { "" };
        json!({ "type": t, "description": format!("{what}, YYYY-MM-DD.{clear}") })
    };
    vec![
        tool_def(
            "pm_list_projects",
            "List the user's task-management projects (Gitpervisor's Projects window — task-management projects, not git \
repositories): id, name, key (task keys are KEY-number), statuses (name and kind todo/active/done), open and overdue task counts.",
            json!({}),
            &[],
            true,
        ),
        tool_def(
            "pm_list_tasks",
            "List tasks of task-management projects (not git repositories), in the user's order. Trashed tasks are never \
listed; done tasks only with include_done. Each row: key, title, status, priority, startDate, dueDate, assignees, tags, \
parent (key) and subtasks (done/total). When the list is cut at `limit`, `truncated` and `total` say so.",
            json!({
                "project": project.clone(),
                "status": status.clone(),
                "due_before": { "type": "string", "description": "Only tasks due on or before this date, YYYY-MM-DD." },
                "overdue": { "type": "boolean", "description": "Only open tasks whose due date has passed." },
                "query": { "type": "string", "description": "Case-insensitive match on the title or the key (\"NQ-1\")." },
                "include_done": { "type": "boolean", "description": "Include tasks in done-kind statuses. Default false." },
                "limit": { "type": "integer", "description": "Default 100, max 500." },
            }),
            &[],
            true,
        ),
        tool_def(
            "pm_get_task",
            "One task of a task-management project (not a git repository): the list fields plus description, estimateMin, \
checklist, subtasks, comments (actor user/agent) and dependsOn.",
            json!({ "task": task.clone(), "project": project.clone() }),
            &["task"],
            true,
        ),
        tool_def(
            "pm_create_task",
            "Create a task (or a subtask with `parent`) in a task-management project (not a git repository). \
Returns the new task's key. It shows up at once in the user's open Projects window, marked as done by an agent.",
            json!({
                "project": project.clone(),
                "title": { "type": "string" },
                "parent": { "type": "string", "description": "Key of the parent task in the same project, for a subtask." },
                "status": status.clone(),
                "description": { "type": "string" },
                "priority": priority(false),
                "start_date": date("Start date", false),
                "due_date": date("Due date", false),
            }),
            &["project", "title"],
            false,
        ),
        tool_def(
            "pm_update_task",
            "Change a task of a task-management project (not a git repository). Pass only the fields to change; \
priority, dates and estimate_min take null to clear. `checklist` replaces the whole checklist.",
            json!({
                "task": task.clone(),
                "project": project.clone(),
                "title": { "type": "string" },
                "description": { "type": "string" },
                "status": status,
                "priority": priority(true),
                "start_date": date("Start date", true),
                "due_date": date("Due date", true),
                "estimate_min": { "type": ["integer", "null"], "description": "Estimate in minutes. null clears it." },
                "checklist": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": { "text": { "type": "string" }, "done": { "type": "boolean" } },
                        "required": ["text"],
                    },
                },
            }),
            &["task"],
            false,
        ),
        tool_def(
            "pm_add_comment",
            "Add a comment to a task of a task-management project (not a git repository). It is shown as written by an agent.",
            json!({ "task": task, "project": project, "body": { "type": "string" } }),
            &["task", "body"],
            false,
        ),
    ]
}

pub(crate) fn call_mcp_pm_tool(app: &AppHandle, name: &str, args: &Value) -> Result<String, String> {
    match name {
        "pm_list_projects" | "pm_list_tasks" | "pm_get_task" => {
            let dir = crate::commands::pm::pm_dir(app).map_err(|e| e.to_string())?;
            mcp_pm_read_at(&dir, name, args, &mcp_pm_today())
        }
        _ => crate::commands::pm::pm_write_locked(app, "mcp", |dir| mcp_pm_write_at(dir, name, args, Utc::now())),
    }
}

fn mcp_pm_today() -> String {
    chrono::Local::now().date_naive().format("%Y-%m-%d").to_string()
}

// ───────────────────────── 인자 해석(순수) ─────────────────────────

fn mcp_pm_str<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// 키 없음 = None(안 건드림), null = Some(None)(지움), 값 = Some(Some(v)) — `pm_update_task` 가 이 구분에 기댄다.
fn mcp_pm_nullable<'a>(args: &'a Value, k: &str) -> Option<Option<&'a Value>> {
    args.get(k).map(|v| (!v.is_null()).then_some(v))
}

fn mcp_pm_task_key(p: &PmProject, t: &PmTask) -> String {
    format!("{}-{}", p.key, t.seq)
}

/// "nq-12" → ("NQ", 12). 키 부분은 대소문자를 가리지 않는다.
fn mcp_pm_parse_task_key(s: &str) -> Option<(String, u64)> {
    let (key, seq) = s.trim().rsplit_once('-')?;
    let seq = seq.parse::<u64>().ok()?;
    (!key.is_empty()).then(|| (key.to_ascii_uppercase(), seq))
}

/// id → 키(대소문자 무시) → 이름(대소문자 무시) 순. 이름은 겹칠 수 있다 — 겹치면 키로 다시 부르라고 한다.
fn mcp_pm_find_project<'a>(projects: &'a [PmProject], q: &str) -> Result<&'a PmProject, String> {
    let q = q.trim();
    if let Some(p) = projects.iter().find(|p| p.id == q || p.key.eq_ignore_ascii_case(q)) {
        return Ok(p);
    }
    let lower = q.to_lowercase();
    let hits: Vec<&PmProject> = projects.iter().filter(|p| p.name.to_lowercase() == lower).collect();
    match hits.as_slice() {
        [p] => Ok(p),
        [] => Err(format!("no task-management project matches `{q}` — call pm_list_projects")),
        many => Err(format!(
            "`{q}` names several task-management projects ({}) — pass the key instead",
            many.iter().map(|p| p.key.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// `project` 인자가 있으면 그 프로젝트 하나, 없으면 전부.
fn mcp_pm_scope<'a>(projects: &'a [PmProject], project: Option<&str>) -> Result<Vec<&'a PmProject>, String> {
    match project {
        Some(q) => Ok(vec![mcp_pm_find_project(projects, q)?]),
        None => Ok(projects.iter().collect()),
    }
}

/// 작업 키("NQ-12") 또는 작업 id. 휴지통 작업은 거절한다 — 목록에 안 나오는 작업을 에이전트가 고치거나 댓글을 달지 않게.
fn mcp_pm_find_task<'a>(
    projects: &'a [PmProject],
    task: &str,
    project: Option<&str>,
) -> Result<(&'a PmProject, &'a PmTask), String> {
    let task = task.trim();
    let parsed = mcp_pm_parse_task_key(task);
    let mut hits = Vec::new();
    for p in mcp_pm_scope(projects, project)? {
        let by_key = |t: &PmTask| parsed.as_ref().is_some_and(|(k, n)| p.key == *k && t.seq == *n);
        hits.extend(p.tasks.iter().filter(|t| t.id == task || by_key(t)).map(|t| (p, t)));
    }
    let (p, t) = match hits.as_slice() {
        [hit] => *hit,
        [] => return Err(format!("no task `{task}` — call pm_list_tasks")),
        many => {
            return Err(format!(
                "`{task}` matches tasks in several projects ({}) — pass `project` to pick one",
                many.iter().map(|(p, _)| p.name.as_str()).collect::<Vec<_>>().join(", ")
            ))
        }
    };
    if t.deleted_at.is_some() {
        return Err(format!("task `{}` is in the trash — the user can restore it in Gitpervisor", mcp_pm_task_key(p, t)));
    }
    Ok((p, t))
}

/// 상태 인자 → 이 프로젝트의 상태 id 들. id · 이름(대소문자 무시)이 먼저, 그다음 종류(todo/active/done — 그 종류 전부).
fn mcp_pm_status_ids(p: &PmProject, q: &str) -> Vec<String> {
    let q = q.trim();
    let lower = q.to_lowercase();
    if let Some(s) = p.statuses.iter().find(|s| s.id == q || s.name.to_lowercase() == lower) {
        return vec![s.id.clone()];
    }
    match KINDS.iter().find(|(k, _)| *k == lower) {
        Some((_, kind)) => p.statuses.iter().filter(|s| s.kind == *kind).map(|s| s.id.clone()).collect(),
        None => Vec::new(),
    }
}

fn mcp_pm_status_names<'a>(projects: impl Iterator<Item = &'a PmProject>) -> String {
    let mut names: Vec<&str> = Vec::new();
    for s in projects.flat_map(|p| p.statuses.iter()) {
        if !names.contains(&s.name.as_str()) {
            names.push(&s.name);
        }
    }
    format!("{} (or a kind: todo, active, done)", names.join(", "))
}

/// 쓰기용 — 상태 하나로 정해져야 한다(종류면 그 종류의 첫 상태).
fn mcp_pm_status_id(p: &PmProject, q: &str) -> Result<String, String> {
    mcp_pm_status_ids(p, q).into_iter().next().ok_or_else(|| {
        format!("no status `{}` in project {} — use one of: {}", q.trim(), p.key, mcp_pm_status_names(std::iter::once(p)))
    })
}

fn mcp_pm_priority(v: &Value) -> Result<PmPriority, String> {
    serde_json::from_value(v.clone())
        .map_err(|_| format!("`priority` must be urgent, high, normal or low (null clears it in pm_update_task) — got {v}"))
}

fn mcp_pm_date_arg(k: &str, v: &Value) -> Result<String, String> {
    let d = v.as_str().ok_or_else(|| format!("`{k}` must be a YYYY-MM-DD string (or null to clear it)"))?;
    pm_validate_date(d).map_err(|e| e.to_string())?;
    Ok(d.to_string())
}

/// `[{text, done}]` → 체크리스트. 같은 자리의 기존 항목 id 를 물려받는다 — 같은 목록을 다시 보내도 변경(이력)이 생기지 않게.
fn mcp_pm_checklist(v: &Value, current: &[PmChecklistItem]) -> Result<Vec<PmChecklistItem>, String> {
    let items = v.as_array().ok_or("`checklist` must be an array of {text, done}")?;
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let text = item.get("text").and_then(Value::as_str).ok_or_else(|| format!("`checklist[{i}].text` must be a string"))?;
            let id = current.get(i).map_or_else(|| uuid::Uuid::new_v4().simple().to_string(), |c| c.id.clone());
            let done = item.get("done").and_then(Value::as_bool).unwrap_or(false);
            Ok(PmChecklistItem { id, text: text.to_string(), done })
        })
        .collect()
}

// ───────────────────────── 결과 모양 ─────────────────────────

/// null · 빈 문자열 · 빈 배열은 넣지 않는다 — 에이전트 컨텍스트를 아낀다.
fn mcp_pm_put(m: &mut Map<String, Value>, k: &str, v: Value) {
    let empty = v.is_null() || v.as_str().is_some_and(str::is_empty) || v.as_array().is_some_and(Vec::is_empty);
    if !empty {
        m.insert(k.to_string(), v);
    }
}

fn mcp_pm_is_done(p: &PmProject, t: &PmTask) -> bool {
    p.statuses.iter().any(|s| s.id == t.status_id && s.kind == PmStatusKind::Done)
}

fn mcp_pm_status_name(p: &PmProject, t: &PmTask) -> String {
    p.statuses.iter().find(|s| s.id == t.status_id).map_or_else(|| t.status_id.clone(), |s| s.name.clone())
}

fn mcp_pm_children<'a>(p: &'a PmProject, t: &PmTask) -> Vec<&'a PmTask> {
    p.tasks.iter().filter(|c| c.parent_id.as_deref() == Some(t.id.as_str()) && c.deleted_at.is_none()).collect()
}

fn mcp_pm_key_of(p: &PmProject, task_id: &str) -> Option<String> {
    p.tasks.iter().find(|t| t.id == task_id).map(|t| mcp_pm_task_key(p, t))
}

fn mcp_pm_task_row(p: &PmProject, t: &PmTask) -> Map<String, Value> {
    let names = |labels: &[crate::commands::pm_store::PmLabel], ids: &[String]| -> Vec<String> {
        ids.iter().map(|id| labels.iter().find(|l| &l.id == id).map_or_else(|| id.clone(), |l| l.name.clone())).collect()
    };
    let mut m = Map::new();
    m.insert("key".into(), json!(mcp_pm_task_key(p, t)));
    m.insert("title".into(), json!(t.title));
    m.insert("status".into(), json!(mcp_pm_status_name(p, t)));
    mcp_pm_put(&mut m, "priority", json!(t.priority.map(PmPriority::key)));
    mcp_pm_put(&mut m, "startDate", json!(t.start_date));
    mcp_pm_put(&mut m, "dueDate", json!(t.due_date));
    mcp_pm_put(&mut m, "assignees", json!(names(&p.members, &t.assignee_ids)));
    mcp_pm_put(&mut m, "tags", json!(names(&p.tags, &t.tag_ids)));
    mcp_pm_put(&mut m, "parent", json!(t.parent_id.as_deref().and_then(|id| mcp_pm_key_of(p, id))));
    let children = mcp_pm_children(p, t);
    if !children.is_empty() {
        let done = children.iter().filter(|c| mcp_pm_is_done(p, c)).count();
        m.insert("subtasks".into(), json!(format!("{done}/{}", children.len())));
    }
    m
}

fn mcp_pm_task_detail(p: &PmProject, t: &PmTask) -> Value {
    let mut m = mcp_pm_task_row(p, t);
    mcp_pm_put(&mut m, "estimateMin", json!(t.estimate_min));
    mcp_pm_put(&mut m, "description", json!(t.description));
    let checklist: Vec<Value> = t.checklist.iter().map(|c| json!({ "text": c.text, "done": c.done })).collect();
    mcp_pm_put(&mut m, "checklist", json!(checklist));
    let subtasks: Vec<Value> = mcp_pm_children(p, t)
        .iter()
        .map(|c| json!({ "key": mcp_pm_task_key(p, c), "title": c.title, "status": mcp_pm_status_name(p, c) }))
        .collect();
    mcp_pm_put(&mut m, "subtasks", json!(subtasks));
    let comments: Vec<Value> =
        t.comments.iter().map(|c| json!({ "actor": c.actor, "createdAt": c.created_at, "body": c.body })).collect();
    mcp_pm_put(&mut m, "comments", json!(comments));
    let deps: Vec<String> = t.depends_on.iter().filter_map(|id| mcp_pm_key_of(p, id)).collect();
    mcp_pm_put(&mut m, "dependsOn", json!(deps));
    Value::Object(m)
}

// ───────────────────────── 읽기 ─────────────────────────

fn mcp_pm_read_at(dir: &Path, name: &str, args: &Value, today: &str) -> Result<String, String> {
    let projects = pm_list_projects_at(dir).map_err(|e| e.to_string())?;
    match name {
        "pm_list_projects" => {
            if projects.is_empty() {
                return Ok("no task-management projects yet — the user creates them in Gitpervisor's Projects window".into());
            }
            let list: Vec<Value> = projects
                .iter()
                .map(|p| {
                    let s = pm_summary(p, today);
                    let statuses: Vec<Value> = p.statuses.iter().map(|st| json!({ "name": st.name, "kind": st.kind })).collect();
                    json!({ "id": p.id, "name": p.name, "key": p.key, "statuses": statuses, "open": s.open_count, "overdue": s.overdue_count })
                })
                .collect();
            Ok(Value::Array(list).to_string())
        }
        "pm_list_tasks" => mcp_pm_list_tasks(&projects, args, today),
        "pm_get_task" => {
            let task = mcp_pm_str(args, "task").ok_or("`task` is required")?;
            let (p, t) = mcp_pm_find_task(&projects, task, mcp_pm_str(args, "project"))?;
            Ok(mcp_pm_task_detail(p, t).to_string())
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

fn mcp_pm_list_tasks(projects: &[PmProject], args: &Value, today: &str) -> Result<String, String> {
    let scope = mcp_pm_scope(projects, mcp_pm_str(args, "project"))?;
    let status = mcp_pm_str(args, "status");
    let due_before = mcp_pm_str(args, "due_before");
    if let Some(d) = due_before {
        pm_validate_date(d).map_err(|e| e.to_string())?;
    }
    let overdue = args.get("overdue").and_then(Value::as_bool).unwrap_or(false);
    let include_done = args.get("include_done").and_then(Value::as_bool).unwrap_or(false);
    let query = mcp_pm_str(args, "query").map(str::to_lowercase);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(LIST_DEFAULT).clamp(1, LIST_MAX) as usize;

    let mut status_known = status.is_none();
    let mut rows = Vec::new();
    for p in &scope {
        let wanted = status.map(|q| mcp_pm_status_ids(p, q));
        status_known |= wanted.as_ref().is_some_and(|w| !w.is_empty());
        for t in p.tasks.iter().filter(|t| t.deleted_at.is_none()) {
            let done = mcp_pm_is_done(p, t);
            // 상태를 done 쪽으로 콕 집어 물었으면 include_done 없이도 보여 준다.
            let keep = match &wanted {
                Some(w) => w.contains(&t.status_id),
                None => include_done || !done,
            } && due_before.map_or(true, |d| t.due_date.as_deref().is_some_and(|due| due <= d))
                && (!overdue || (!done && t.due_date.as_deref().is_some_and(|due| due < today)))
                && query.as_deref().map_or(true, |q| {
                    t.title.to_lowercase().contains(q) || mcp_pm_task_key(p, t).to_lowercase().contains(q)
                });
            if keep {
                rows.push((*p, t));
            }
        }
    }
    if !status_known {
        return Err(format!(
            "no status `{}` — use one of: {}",
            status.unwrap_or_default(),
            mcp_pm_status_names(scope.iter().copied())
        ));
    }
    let total = rows.len();
    let tasks: Vec<Value> = rows.iter().take(limit).map(|(p, t)| Value::Object(mcp_pm_task_row(p, t))).collect();
    let mut out = json!({ "tasks": tasks });
    if total > limit {
        out["truncated"] = json!(true);
        out["total"] = json!(total);
    }
    Ok(out.to_string())
}

// ───────────────────────── 쓰기 ─────────────────────────

/// 잠금 안에서 불린다(`pm_write_locked`). 반환 = (저장 뒤 프로젝트, 저장했는가, 에이전트에게 줄 결과).
fn mcp_pm_write_at(dir: &Path, name: &str, args: &Value, now: DateTime<Utc>) -> Result<(PmProject, bool, String), String> {
    let projects = pm_list_projects_at(dir).map_err(|e| e.to_string())?;
    match name {
        "pm_create_task" => {
            let project = mcp_pm_str(args, "project").ok_or("`project` is required")?;
            let title = args.get("title").and_then(Value::as_str).ok_or("`title` is required")?;
            let p = mcp_pm_find_project(&projects, project)?;
            let parent_id = match mcp_pm_str(args, "parent") {
                Some(parent) => Some(mcp_pm_find_task(&projects, parent, Some(&p.id))?.1.id.clone()),
                None => None,
            };
            let status_id = mcp_pm_str(args, "status").map(|s| mcp_pm_status_id(p, s)).transpose()?;
            let mut changes = Vec::new();
            if let Some(d) = args.get("description").and_then(Value::as_str).filter(|d| !d.is_empty()) {
                changes.push(PmTaskChange::Description(d.to_string()));
            }
            if let Some(Some(v)) = mcp_pm_nullable(args, "priority") {
                changes.push(PmTaskChange::Priority(Some(mcp_pm_priority(v)?)));
            }
            if let Some(Some(v)) = mcp_pm_nullable(args, "start_date") {
                changes.push(PmTaskChange::StartDate(Some(mcp_pm_date_arg("start_date", v)?)));
            }
            if let Some(Some(v)) = mcp_pm_nullable(args, "due_date") {
                changes.push(PmTaskChange::DueDate(Some(mcp_pm_date_arg("due_date", v)?)));
            }
            let draft = PmTaskDraft {
                id: uuid::Uuid::new_v4().simple().to_string(),
                title: title.to_string(),
                parent_id,
                status_id,
                start_date: None,
                due_date: None,
            };
            let task_id = draft.id.clone();
            // 생성과 속성을 한 저장으로 — rev 1 증가, 이벤트 1회. 속성 검증이 실패하면 생성도 남지 않는다.
            let (saved, changed) = pm_mutate_project_at(dir, &p.id, now, |p, now| {
                let mut acts = pm_create_task(p, &draft, PmActor::Agent, now)?;
                if !changes.is_empty() {
                    acts.extend(pm_change_tasks(p, &[task_id.clone()], &changes, PmActor::Agent, now)?);
                }
                Ok(acts)
            })
            .map_err(|e| e.to_string())?;
            let key = mcp_pm_key_of(&saved, &task_id).unwrap_or_default();
            Ok((saved, changed, json!({ "key": key }).to_string()))
        }
        "pm_update_task" => {
            let task = mcp_pm_str(args, "task").ok_or("`task` is required")?;
            let (p, t) = mcp_pm_find_task(&projects, task, mcp_pm_str(args, "project"))?;
            let changes = mcp_pm_update_changes(p, t, args)?;
            if changes.is_empty() {
                return Err("nothing to change — pass at least one of title, description, status, priority, start_date, \
due_date, estimate_min, checklist"
                    .into());
            }
            let (key, task_id) = (mcp_pm_task_key(p, t), t.id.clone());
            let mut fields: Vec<String> = Vec::new();
            let (saved, changed) = pm_mutate_project_at(dir, &p.id, now, |p, now| {
                let acts: Vec<PmActivity> = pm_change_tasks(p, &[task_id.clone()], &changes, PmActor::Agent, now)?;
                fields = acts.iter().filter_map(|a| a.field.clone()).collect();
                Ok(acts)
            })
            .map_err(|e| e.to_string())?;
            let out = if changed {
                json!({ "key": key, "changed": fields })
            } else {
                json!({ "key": key, "unchanged": true })
            };
            Ok((saved, changed, out.to_string()))
        }
        "pm_add_comment" => {
            let task = mcp_pm_str(args, "task").ok_or("`task` is required")?;
            let body = args.get("body").and_then(Value::as_str).ok_or("`body` is required")?;
            let (p, t) = mcp_pm_find_task(&projects, task, mcp_pm_str(args, "project"))?;
            let (key, task_id) = (mcp_pm_task_key(p, t), t.id.clone());
            let comment_id = uuid::Uuid::new_v4().simple().to_string();
            let (saved, changed) = pm_mutate_project_at(dir, &p.id, now, |p, now| {
                pm_add_comment(p, &task_id, &comment_id, body, PmActor::Agent, now)
            })
            .map_err(|e| e.to_string())?;
            Ok((saved, changed, json!({ "key": key, "comment_id": comment_id }).to_string()))
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

fn mcp_pm_update_changes(p: &PmProject, t: &PmTask, args: &Value) -> Result<Vec<PmTaskChange>, String> {
    let mut changes = Vec::new();
    if let Some(v) = args.get("title") {
        changes.push(PmTaskChange::Title(v.as_str().ok_or("`title` must be a string")?.to_string()));
    }
    if let Some(v) = args.get("description") {
        changes.push(PmTaskChange::Description(v.as_str().ok_or("`description` must be a string")?.to_string()));
    }
    if let Some(v) = args.get("status") {
        let q = v.as_str().ok_or("`status` must be a string")?;
        changes.push(PmTaskChange::Status(mcp_pm_status_id(p, q)?));
    }
    if let Some(v) = mcp_pm_nullable(args, "priority") {
        changes.push(PmTaskChange::Priority(v.map(mcp_pm_priority).transpose()?));
    }
    if let Some(v) = mcp_pm_nullable(args, "start_date") {
        changes.push(PmTaskChange::StartDate(v.map(|v| mcp_pm_date_arg("start_date", v)).transpose()?));
    }
    if let Some(v) = mcp_pm_nullable(args, "due_date") {
        changes.push(PmTaskChange::DueDate(v.map(|v| mcp_pm_date_arg("due_date", v)).transpose()?));
    }
    if let Some(v) = mcp_pm_nullable(args, "estimate_min") {
        let m = v.map(|v| v.as_i64().ok_or("`estimate_min` must be an integer (minutes) or null")).transpose()?;
        changes.push(PmTaskChange::EstimateMin(m));
    }
    if let Some(v) = args.get("checklist") {
        changes.push(PmTaskChange::Checklist(mcp_pm_checklist(v, &t.checklist)?));
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::pm_store::{pm_create_project_at, pm_load_project_at, pm_project_path};

    const NOW: &str = "2026-12-03T00:00:00+00:00";
    const TODAY: &str = "2026-12-03";

    fn utc() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(NOW).unwrap().with_timezone(&Utc)
    }

    /// 프로젝트 둘(키 ALP · BET)을 임시 pm 폴더에 만든다.
    fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("pm");
        pm_create_project_at(&dir, "p1", "Alpha", None, NOW).unwrap();
        pm_create_project_at(&dir, "p2", "Beta", None, NOW).unwrap();
        (tmp, dir)
    }

    fn write(dir: &Path, name: &str, args: Value) -> Result<Value, String> {
        mcp_pm_write_at(dir, name, &args, utc()).map(|(_, _, out)| serde_json::from_str(&out).unwrap())
    }

    fn read(dir: &Path, name: &str, args: Value) -> Result<Value, String> {
        mcp_pm_read_at(dir, name, &args, TODAY).map(|out| serde_json::from_str(&out).unwrap())
    }

    fn load(dir: &Path, id: &str) -> PmProject {
        pm_load_project_at(&pm_project_path(dir, id).unwrap(), id).unwrap()
    }

    fn activity(dir: &Path, id: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(dir.join("projects").join(format!("{id}.activity.jsonl"))).unwrap_or_default();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn mcp_pm_read_tools_are_read_only_and_write_tools_are_not() {
        let defs = mcp_pm_tool_defs();
        let hint = |name: &str| defs.iter().find(|d| d["name"] == name).unwrap()["annotations"]["readOnlyHint"].clone();
        for r in ["pm_list_projects", "pm_list_tasks", "pm_get_task"] {
            assert_eq!(hint(r), json!(true), "{r}");
        }
        for w in ["pm_create_task", "pm_update_task", "pm_add_comment"] {
            assert_eq!(hint(w), json!(false), "{w}");
        }
        assert_eq!(defs.len(), 6);
        // 등록 저장소를 다루는 list_projects 와 헷갈리지 않게 — 설명마다 저장소가 아니라고 적는다.
        for d in &defs {
            let text = d["description"].as_str().unwrap();
            assert!(text.contains("task-management") && text.contains("git repositor"), "{text}");
        }
    }

    #[test]
    fn mcp_pm_create_update_comment_change_disk_as_agent() {
        let (_tmp, dir) = setup();
        let rev0 = load(&dir, "p1").rev;
        let out = write(
            &dir,
            "pm_create_task",
            json!({ "project": "alpha", "title": "Write docs", "priority": "high", "due_date": "2026-12-10",
                    "start_date": "2026-12-01", "description": "first" }),
        )
        .unwrap();
        assert_eq!(out["key"], "ALP-1");
        let p = load(&dir, "p1");
        assert_eq!(p.rev, rev0 + 1, "생성과 속성이 한 번의 저장이어야 한다");
        let t = &p.tasks[0];
        assert_eq!((t.title.as_str(), t.priority, t.due_date.as_deref()), ("Write docs", Some(PmPriority::High), Some("2026-12-10")));
        assert_eq!(t.description, "first");

        // 하위 작업 — 부모 키로.
        assert_eq!(write(&dir, "pm_create_task", json!({ "project": "ALP", "title": "Sub", "parent": "alp-1" })).unwrap()["key"], "ALP-2");
        assert_eq!(load(&dir, "p1").tasks[1].parent_id.as_deref(), Some(t.id.as_str()));

        // null 로 날짜 · 우선순위를 지우고, 키 없는 필드는 그대로 둔다.
        let out = write(
            &dir,
            "pm_update_task",
            json!({ "task": "ALP-1", "due_date": null, "priority": null, "status": "done", "estimate_min": 90,
                    "checklist": [{ "text": "a", "done": true }, { "text": "b" }] }),
        )
        .unwrap();
        assert!(out["changed"].as_array().unwrap().contains(&json!("dueDate")));
        let t = load(&dir, "p1").tasks[0].clone();
        assert_eq!((t.due_date, t.priority, t.estimate_min), (None, None, Some(90)));
        assert_eq!(t.start_date.as_deref(), Some("2026-12-01"));
        assert_eq!(t.status_id, "done");
        assert!(t.closed_at.is_some());
        assert_eq!(t.checklist.iter().map(|c| (c.text.as_str(), c.done)).collect::<Vec<_>>(), [("a", true), ("b", false)]);
        // 같은 체크리스트를 다시 보내면 변경이 없다(항목 id 를 물려받는다).
        let again = write(&dir, "pm_update_task", json!({ "task": "ALP-1", "checklist": [{ "text": "a", "done": true }, { "text": "b" }] }));
        assert_eq!(again.unwrap()["unchanged"], true);
        assert!(write(&dir, "pm_update_task", json!({ "task": "ALP-1" })).unwrap_err().contains("nothing to change"));

        write(&dir, "pm_add_comment", json!({ "task": "ALP-1", "body": "done by agent" })).unwrap();
        let t = load(&dir, "p1").tasks[0].clone();
        assert_eq!(t.comments.len(), 1);
        assert_eq!((t.comments[0].body.as_str(), t.comments[0].actor), ("done by agent", PmActor::Agent));

        let acts = activity(&dir, "p1");
        assert!(acts.len() >= 5, "{acts:?}");
        assert!(acts.iter().all(|a| a["actor"] == "agent"), "{acts:?}");
        assert!(acts.iter().any(|a| a["kind"] == "commented"));
        assert!(acts.iter().any(|a| a["field"] == "dueDate" && a["to"].is_null()));

        let got = read(&dir, "pm_get_task", json!({ "task": "alp-1" })).unwrap();
        assert_eq!(got["comments"][0]["actor"], "agent");
        assert_eq!(got["subtasks"][0]["key"], "ALP-2");
        assert!(got.get("dueDate").is_none() && got.get("priority").is_none());
    }

    #[test]
    fn mcp_pm_resolves_keys_ids_and_project_names() {
        let (_tmp, dir) = setup();
        write(&dir, "pm_create_task", json!({ "project": "Beta", "title": "B1" })).unwrap();
        let projects = pm_list_projects_at(&dir).unwrap();
        assert_eq!(mcp_pm_parse_task_key("bet-1"), Some(("BET".into(), 1)));
        assert_eq!(mcp_pm_parse_task_key("BET"), None);
        assert_eq!(mcp_pm_find_project(&projects, "BETA").unwrap().id, "p2");
        assert_eq!(mcp_pm_find_project(&projects, "bet").unwrap().id, "p2");
        assert_eq!(mcp_pm_find_project(&projects, "p1").unwrap().key, "ALP");
        assert!(mcp_pm_find_project(&projects, "gamma").unwrap_err().contains("pm_list_projects"));
        let (_, t) = mcp_pm_find_task(&projects, "BET-1", None).unwrap();
        assert_eq!(mcp_pm_find_task(&projects, &t.id, None).unwrap().1.seq, 1);
        assert!(mcp_pm_find_task(&projects, "BET-1", Some("Alpha")).is_err());

        // 같은 키가 두 프로젝트에 있으면(손으로 고친 파일 등) project 로 좁히라고 한다.
        let mut p1 = load(&dir, "p1");
        p1.key = "BET".into();
        crate::commands::pm_store::pm_save_project_at(&dir, &p1).unwrap();
        write(&dir, "pm_create_task", json!({ "project": "p1", "title": "A1" })).unwrap();
        let projects = pm_list_projects_at(&dir).unwrap();
        assert!(mcp_pm_find_task(&projects, "BET-1", None).unwrap_err().contains("`project`"));
        assert_eq!(mcp_pm_find_task(&projects, "BET-1", Some("p1")).unwrap().1.title, "A1");
    }

    #[test]
    fn mcp_pm_refuses_unknown_status_missing_task_and_trashed_task() {
        let (_tmp, dir) = setup();
        write(&dir, "pm_create_task", json!({ "project": "ALP", "title": "T" })).unwrap();
        let rev = load(&dir, "p1").rev;
        let err = write(&dir, "pm_update_task", json!({ "task": "ALP-1", "status": "nope" })).unwrap_err();
        assert!(err.contains(crate::i18n::text_pm::status_done_name()) && err.contains("todo"), "{err}");
        let err = write(&dir, "pm_create_task", json!({ "project": "ALP", "title": "X", "status": "nope" })).unwrap_err();
        assert!(err.contains("no status"), "{err}");
        assert!(write(&dir, "pm_update_task", json!({ "task": "ALP-9", "title": "x" })).unwrap_err().contains("no task"));
        assert!(write(&dir, "pm_create_task", json!({ "project": "ALP", "title": "X", "priority": "meh" })).is_err());
        assert!(write(&dir, "pm_update_task", json!({ "task": "ALP-1", "due_date": "2026-1-5" })).is_err());
        assert_eq!(load(&dir, "p1").rev, rev, "거절된 쓰기는 디스크를 바꾸지 않는다");

        pm_mutate_project_at(&dir, "p1", utc(), |p, now| {
            let ids = vec![p.tasks[0].id.clone()];
            crate::commands::pm_store::pm_delete_tasks(p, &ids, PmActor::User, now)
        })
        .unwrap();
        for (name, args) in [
            ("pm_update_task", json!({ "task": "ALP-1", "title": "x" })),
            ("pm_add_comment", json!({ "task": "ALP-1", "body": "x" })),
            ("pm_create_task", json!({ "project": "ALP", "title": "x", "parent": "ALP-1" })),
        ] {
            assert!(write(&dir, name, args).unwrap_err().contains("trash"), "{name}");
        }
        assert!(read(&dir, "pm_get_task", json!({ "task": "ALP-1" })).unwrap_err().contains("trash"));
        assert!(read(&dir, "pm_list_tasks", json!({})).unwrap()["tasks"].as_array().unwrap().is_empty());
    }

    #[test]
    fn mcp_pm_list_filters_and_truncates() {
        let (_tmp, dir) = setup();
        for (title, due, status) in [("late", "2026-12-01", "todo"), ("soon", "2026-12-05", "active"), ("closed", "2026-11-01", "done")] {
            write(&dir, "pm_create_task", json!({ "project": "ALP", "title": title, "due_date": due, "status": status })).unwrap();
        }
        for i in 0..5 {
            write(&dir, "pm_create_task", json!({ "project": "BET", "title": format!("b{i}") })).unwrap();
        }
        let titles = |args: Value| -> Vec<String> {
            read(&dir, "pm_list_tasks", args).unwrap()["tasks"].as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap().to_string()).collect()
        };
        assert_eq!(titles(json!({ "project": "alpha" })), ["late", "soon"]);
        assert_eq!(titles(json!({ "project": "alpha", "include_done": true })).len(), 3);
        assert_eq!(titles(json!({ "status": "done" })), ["closed"]);
        assert_eq!(titles(json!({ "status": "active" })), ["soon"]);
        assert_eq!(titles(json!({ "overdue": true })), ["late"]);
        assert_eq!(titles(json!({ "due_before": "2026-12-05" })), ["late", "soon"]);
        assert_eq!(titles(json!({ "query": "alp-2" })), ["soon"]);
        assert_eq!(titles(json!({ "query": "B3" })), ["b3"]);
        assert!(read(&dir, "pm_list_tasks", json!({ "status": "nope" })).unwrap_err().contains("todo"));
        assert!(read(&dir, "pm_list_tasks", json!({ "due_before": "soon" })).is_err());

        let cut = read(&dir, "pm_list_tasks", json!({ "limit": 3 })).unwrap();
        assert_eq!(cut["tasks"].as_array().unwrap().len(), 3);
        assert_eq!((cut["truncated"].clone(), cut["total"].clone()), (json!(true), json!(7)));
        let full = read(&dir, "pm_list_tasks", json!({})).unwrap();
        assert!(full.get("truncated").is_none() && full.get("total").is_none());

        let projects = read(&dir, "pm_list_projects", json!({})).unwrap();
        assert_eq!(projects[0]["key"], "ALP");
        assert_eq!((projects[0]["open"].clone(), projects[0]["overdue"].clone()), (json!(2), json!(1)));
        assert_eq!(projects[0]["statuses"][2]["kind"], "done");
    }
}
