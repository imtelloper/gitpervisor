// 프로젝트(작업 관리) 낙관적 적용 — 변경 커맨드가 돌아오기 전에 화면을 먼저 그리는 순수 함수(설계 §7.1).
// 진실은 Rust(`pm_store.rs`)의 응답이고, 응답이 오면 캐시를 통째로 갈아 끼운다 — 여기는 "그 사이 보일 모습"만 맞춘다.
// 원본을 절대 고치지 않는다(실패하면 이전 사본으로 되돌리므로). React·tauri·i18n import 금지(`node --test` 가 실행한다).

import type { PmProject, PmTask, PmTaskChange, PmTaskDraft, PmView } from "./pm-types";

function statusKindOf(project: PmProject, statusId: string) {
  return project.statuses.find((s) => s.id === statusId)?.kind;
}

function applyOneTaskChange(project: PmProject, t: PmTask, c: PmTaskChange, now: string): PmTask {
  switch (c.field) {
    case "title":
      return { ...t, title: c.value };
    case "description":
      return { ...t, description: c.value };
    case "status": {
      const wasDone = statusKindOf(project, t.statusId) === "done";
      const isDone = statusKindOf(project, c.value) === "done";
      return { ...t, statusId: c.value, closedAt: isDone ? (wasDone ? t.closedAt : now) : null };
    }
    case "priority":
      return { ...t, priority: c.value };
    case "assignees":
      return { ...t, assigneeIds: c.value };
    case "tags":
      return { ...t, tagIds: c.value };
    case "startDate":
      return { ...t, startDate: c.value };
    case "dueDate":
      return { ...t, dueDate: c.value };
    case "estimateMin":
      return { ...t, estimateMin: c.value };
    case "checklist":
      return { ...t, checklist: c.value };
    case "dependsOn":
      return { ...t, dependsOn: c.value };
    default: {
      const never: never = c;
      return never;
    }
  }
}

function mapTasks(project: PmProject, ids: ReadonlySet<string>, fn: (t: PmTask) => PmTask): PmProject {
  return { ...project, tasks: project.tasks.map((t) => (ids.has(t.id) ? fn(t) : t)) };
}

export function pmApplyTaskChanges(
  project: PmProject,
  taskIds: string[],
  changes: PmTaskChange[],
  now: string,
): PmProject {
  if (changes.length === 0) return project;
  return mapTasks(project, new Set(taskIds), (t) =>
    changes.reduce((acc, c) => applyOneTaskChange(project, acc, c, now), { ...t, updatedAt: now }),
  );
}

/** 배열 순서 = 수동 순서. 옮기는 작업들(원래 상대 순서 유지)을 beforeId 앞에, null 이거나 못 찾으면 맨 끝에. */
export function pmApplyMoveTasks(
  project: PmProject,
  taskIds: string[],
  beforeId: string | null,
  changes: PmTaskChange[],
  now: string,
): PmProject {
  const ids = new Set(taskIds);
  const moving = project.tasks.filter((t) => ids.has(t.id));
  const rest = project.tasks.filter((t) => !ids.has(t.id));
  const found = beforeId === null ? -1 : rest.findIndex((t) => t.id === beforeId);
  const at = found < 0 ? rest.length : found;
  const tasks = [...rest.slice(0, at), ...moving, ...rest.slice(at)];
  return pmApplyTaskChanges({ ...project, tasks }, taskIds, changes, now);
}

/** 새 작업은 배열 맨 끝 — 그래서 그룹(상태)·형제들 사이에서도 맨 아래에 보인다(빠른 추가 자리와 같다). */
export function pmApplyCreateTask(project: PmProject, draft: PmTaskDraft, now: string): PmProject {
  const parent = draft.parentId ? project.tasks.find((t) => t.id === draft.parentId) : undefined;
  // PmTaskDraft 주석의 규칙: null = 하위 작업이면 부모 상태(부모가 완료면 첫 "todo"), 아니면 첫 "todo" 상태.
  const parentStatusId = parent && statusKindOf(project, parent.statusId) !== "done" ? parent.statusId : undefined;
  const statusId =
    draft.statusId ??
    parentStatusId ??
    project.statuses.find((s) => s.kind === "todo")?.id ??
    project.statuses[0]?.id ??
    "";
  const task: PmTask = {
    id: draft.id,
    seq: project.nextSeq,
    parentId: draft.parentId,
    title: draft.title,
    description: "",
    statusId,
    priority: null,
    assigneeIds: [],
    tagIds: [],
    startDate: draft.startDate ?? null,
    dueDate: draft.dueDate ?? null,
    estimateMin: null,
    checklist: [],
    comments: [],
    dependsOn: [],
    createdAt: now,
    updatedAt: now,
    closedAt: statusKindOf(project, statusId) === "done" ? now : null,
    deletedAt: null,
  };
  return { ...project, nextSeq: project.nextSeq + 1, tasks: [...project.tasks, task] };
}

/** ids 와 그 아래 모든 하위 작업(keep 를 통과하는 것만). */
function withDescendants(project: PmProject, ids: string[], keep: (t: PmTask) => boolean): Set<string> {
  const out = new Set(ids);
  let grew = true;
  while (grew) {
    grew = false;
    for (const t of project.tasks) {
      if (t.parentId !== null && out.has(t.parentId) && !out.has(t.id) && keep(t)) {
        out.add(t.id);
        grew = true;
      }
    }
  }
  return out;
}

/** 휴지통으로 — 하위 작업도 같은 시각으로 함께(설계 §5). 이미 지운 하위 작업의 시각은 그대로 둔다. */
export function pmApplyDeleteTasks(project: PmProject, taskIds: string[], now: string): PmProject {
  const ids = withDescendants(project, taskIds, (t) => t.deletedAt === null);
  return mapTasks(project, ids, (t) => (t.deletedAt === null ? { ...t, deletedAt: now } : t));
}

/** 복원 — 같은 deletedAt 으로 함께 지워진 하위 작업도 함께. */
export function pmApplyRestoreTasks(project: PmProject, taskIds: string[]): PmProject {
  let next = project;
  for (const id of taskIds) {
    const root = next.tasks.find((t) => t.id === id);
    if (!root || root.deletedAt === null) continue;
    const stamp = root.deletedAt;
    const ids = withDescendants(next, [id], (t) => t.deletedAt === stamp);
    next = mapTasks(next, ids, (t) => ({ ...t, deletedAt: null }));
  }
  return next;
}

export function pmApplyAddComment(
  project: PmProject,
  taskId: string,
  commentId: string,
  body: string,
  now: string,
): PmProject {
  return mapTasks(project, new Set([taskId]), (t) => ({
    ...t,
    comments: [...t.comments, { id: commentId, body, actor: "user", createdAt: now, editedAt: null }],
  }));
}

export function pmApplyEditComment(
  project: PmProject,
  taskId: string,
  commentId: string,
  body: string,
  now: string,
): PmProject {
  return mapTasks(project, new Set([taskId]), (t) => ({
    ...t,
    comments: t.comments.map((c) => (c.id === commentId ? { ...c, body, editedAt: now } : c)),
  }));
}

export function pmApplyDeleteComment(project: PmProject, taskId: string, commentId: string): PmProject {
  return mapTasks(project, new Set([taskId]), (t) => ({
    ...t,
    comments: t.comments.filter((c) => c.id !== commentId),
  }));
}

/** 뷰 저장 — 같은 id 가 있으면 그 자리에서 바꾸고(탭 순서 유지), 없으면 맨 끝 탭으로. */
export function pmApplySaveView(project: PmProject, view: PmView): PmProject {
  const exists = project.views.some((v) => v.id === view.id);
  return {
    ...project,
    views: exists ? project.views.map((v) => (v.id === view.id ? view : v)) : [...project.views, view],
  };
}

/** 마지막 뷰는 그대로 둔다 — Rust 도 거절한다(그때 낙관적 사본과 응답이 어긋나지 않게). */
export function pmApplyDeleteView(project: PmProject, viewId: string): PmProject {
  if (project.views.length <= 1) return project;
  return { ...project, views: project.views.filter((v) => v.id !== viewId) };
}

/** 지금 뷰 id 들의 순열일 때만 그 순서로 — 아니면 그대로(Rust 가 거절하는 입력과 같다). */
export function pmApplyReorderViews(project: PmProject, viewIds: string[]): PmProject {
  const unique = new Set(viewIds);
  const ok = viewIds.length === project.views.length && unique.size === viewIds.length && project.views.every((v) => unique.has(v.id));
  if (!ok) return project;
  return { ...project, views: viewIds.flatMap((id) => project.views.filter((v) => v.id === id)) };
}
