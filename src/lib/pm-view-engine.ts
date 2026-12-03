// 프로젝트(작업 관리) 뷰 엔진 — 순수 함수(DOCS/project-tasks-design.md §6.2). React·tauri·i18n import 금지:
// `node --test`(tests/unit/pm-view-engine.test.ts)가 이 파일을 그대로 실행한다.
// 1단계는 목록 뷰 하나라 그룹은 상태, 정렬은 수동 순서(= tasks 배열 순서)로 고정이다. 필터·정렬·그룹 바꾸기는 2단계.

import type { PmActivity, PmComment, PmProject, PmStatus, PmTask } from "./pm-types";

export type PmRow =
  | { kind: "group"; key: string; status: PmStatus; count: number; collapsed: boolean }
  | {
      kind: "task";
      key: string;
      task: PmTask;
      /** 작업 자신의 상태(배지·원). 하위 작업은 그룹과 다를 수 있다. */
      status: PmStatus | undefined;
      depth: number;
      /** 이 행이 놓인 그룹 — 하위 작업은 최상위 조상의 그룹이다. */
      groupStatusId: string;
      childCount: number;
      childDoneCount: number;
      expanded: boolean;
    }
  | { kind: "quickAdd"; key: string; statusId: string };

export type PmTaskRow = Extract<PmRow, { kind: "task" }>;

export interface PmRowsOptions {
  /** 접힌 그룹(상태 id) */
  collapsedGroups: ReadonlySet<string>;
  /** 하위 작업을 펼친 작업 id */
  expandedTasks: ReadonlySet<string>;
  /** false 면 kind "done" 상태의 작업과 그 그룹을 숨긴다 */
  showDone: boolean;
}

/** 휴지통에 없는 하위 작업 수 · 그중 완료(kind "done") 수 — 부모 id 별. */
export function pmSubtaskCounts(project: PmProject): Map<string, { total: number; done: number }> {
  const doneIds = new Set(project.statuses.filter((s) => s.kind === "done").map((s) => s.id));
  const out = new Map<string, { total: number; done: number }>();
  for (const t of project.tasks) {
    if (t.parentId === null || t.deletedAt !== null) continue;
    const c = out.get(t.parentId) ?? { total: 0, done: 0 };
    c.total += 1;
    if (doneIds.has(t.statusId)) c.done += 1;
    out.set(t.parentId, c);
  }
  return out;
}

/**
 * 목록 뷰의 한 줄 배열 — 그룹 헤더 / 작업 행 / 빠른 추가 행. 행 높이가 같아 "보이는 행만 그리기"를 그대로 얹을 수 있다.
 *
 * 하위 작업은 **자기 상태와 무관하게 부모 아래에** 중첩된다(부모가 펼쳐졌을 때). 부모가 "진행 중"이고 하위 작업이
 * "완료"여도 완료 그룹에 따로 뜨지 않는다 — 두 곳에 그리면 같은 작업이 두 번 보이고, 어느 쪽을 끌어야 하는지
 * 헷갈린다. 그룹의 개수도 그 그룹의 최상위 작업만 센다. 하위 작업의 상태는 행의 배지로 보인다.
 *
 * 부모가 없거나 휴지통에 있는 하위 작업(고아)은 최상위로 올린다 — 어디에도 안 보이면 지울 수도 없다.
 * statuses 에 없는 상태의 최상위 작업은 그릴 그룹이 없어 빠진다(Rust 가 statusId 실재를 검증하므로 생기지 않는다).
 */
export function pmRowsLayout(project: PmProject, opts: PmRowsOptions): PmRow[] {
  const statusById = new Map(project.statuses.map((s) => [s.id, s]));
  const live = project.tasks.filter((t) => t.deletedAt === null);
  const liveIds = new Set(live.map((t) => t.id));
  const visible = (t: PmTask) => opts.showDone || statusById.get(t.statusId)?.kind !== "done";
  const counts = pmSubtaskCounts(project);

  const roots: PmTask[] = [];
  const children = new Map<string, PmTask[]>();
  for (const t of live) {
    if (t.parentId !== null && liveIds.has(t.parentId)) {
      const list = children.get(t.parentId) ?? [];
      list.push(t);
      children.set(t.parentId, list);
    } else {
      roots.push(t);
    }
  }

  const rows: PmRow[] = [];
  const pushTask = (t: PmTask, depth: number, groupStatusId: string) => {
    const c = counts.get(t.id);
    const expanded = opts.expandedTasks.has(t.id);
    rows.push({
      kind: "task",
      key: `t:${t.id}`,
      task: t,
      status: statusById.get(t.statusId),
      depth,
      groupStatusId,
      childCount: c?.total ?? 0,
      childDoneCount: c?.done ?? 0,
      expanded,
    });
    if (!expanded) return;
    for (const k of children.get(t.id) ?? []) if (visible(k)) pushTask(k, depth + 1, groupStatusId);
  };

  for (const s of project.statuses) {
    if (!opts.showDone && s.kind === "done") continue;
    const groupRoots = roots.filter((t) => t.statusId === s.id);
    const collapsed = opts.collapsedGroups.has(s.id);
    rows.push({ kind: "group", key: `g:${s.id}`, status: s, count: groupRoots.length, collapsed });
    if (collapsed) continue;
    for (const t of groupRoots) pushTask(t, 0, s.id);
    rows.push({ kind: "quickAdd", key: `q:${s.id}`, statusId: s.id });
  }
  return rows;
}

/** 배열에서 id 바로 뒤의 작업(exclude 제외) — "X 뒤에 놓기"를 "그 다음 작업 앞에 놓기"로 바꾼다. 없으면 null(맨 끝). */
export function pmNextTaskId(tasks: PmTask[], id: string, exclude: ReadonlySet<string>): string | null {
  const i = tasks.findIndex((t) => t.id === id);
  if (i < 0) return null;
  for (let j = i + 1; j < tasks.length; j++) if (!exclude.has(tasks[j].id)) return tasks[j].id;
  return null;
}

export interface PmDropTarget {
  beforeId: string | null;
  /** 놓인 그룹의 상태 — 끈 작업의 상태와 다르면 상태 변경을 함께 보낸다 */
  statusId: string;
}

/**
 * 목록 행 드래그의 놓을 자리. null = 거기는 못 놓는다.
 * 하위 작업은 같은 부모의 형제 사이에서만 순서를 바꾼다 — 계약에 부모를 바꾸는 변경(PmTaskChange)이 없어서,
 * 다른 곳에 놓아도 부모 아래로 되돌아가 "놓은 자리와 보이는 자리"가 달라진다. 상태도 바꾸지 않는다.
 * 최상위 작업을 펼친 하위 작업 위에 놓으면 그 블록의 최상위 작업 "뒤"로 본다.
 */
export function pmRowDropTarget(
  rows: PmRow[],
  tasks: PmTask[],
  dragged: PmTaskRow,
  overIndex: number,
  lowerHalf: boolean,
): PmDropTarget | null {
  const over = rows[overIndex];
  if (!over) return null;
  const moving = new Set([dragged.task.id]);
  const isSub = dragged.depth > 0;
  if (over.kind === "group") {
    if (isSub) return null;
    const first = rows.slice(overIndex + 1).find((r) => r.kind !== "task" || r.depth === 0);
    // 그룹 맨 위로. 맨 위가 끄는 작업 자신이면 제자리(자기 다음 작업 앞).
    const beforeId =
      first?.kind !== "task"
        ? null
        : first.task.id === dragged.task.id
          ? pmNextTaskId(tasks, dragged.task.id, moving)
          : first.task.id;
    return { beforeId, statusId: over.status.id };
  }
  if (over.kind === "quickAdd") return isSub ? null : { beforeId: null, statusId: over.statusId };
  if (isSub) {
    if (over.task.parentId !== dragged.task.parentId || over.task.id === dragged.task.id) return null;
    const beforeId = lowerHalf ? pmNextTaskId(tasks, over.task.id, moving) : over.task.id;
    return { beforeId, statusId: dragged.task.statusId };
  }
  let target = over;
  let lower = lowerHalf;
  if (target.depth > 0) {
    for (let i = overIndex - 1; i >= 0; i--) {
      const r = rows[i];
      if (r.kind === "task" && r.depth === 0) {
        target = r;
        lower = true;
        break;
      }
    }
    if (target.depth > 0) return null;
  }
  if (target.task.id === dragged.task.id) return null;
  const beforeId = lower ? pmNextTaskId(tasks, target.task.id, moving) : target.task.id;
  return { beforeId, statusId: target.groupStatusId };
}

/**
 * 휴지통 목록 — 지운 묶음의 맨 위 작업만. 부모가 같은 deletedAt 으로 함께 지워진 하위 작업은 숨긴다
 * (복원하면 부모와 함께 돌아온다). 최근에 지운 것이 위.
 */
export function pmTrashRoots(project: PmProject): PmTask[] {
  const byId = new Map(project.tasks.map((t) => [t.id, t]));
  return project.tasks
    .filter((t) => {
      if (t.deletedAt === null) return false;
      const parent = t.parentId === null ? undefined : byId.get(t.parentId);
      return !(parent && parent.deletedAt === t.deletedAt);
    })
    .sort((a, b) => Date.parse(b.deletedAt ?? "") - Date.parse(a.deletedAt ?? ""));
}

/** 함께 지워진 하위 작업 수(휴지통 줄의 "하위 작업 N개 포함"). */
export function pmTrashBundleSize(project: PmProject, rootId: string): number {
  const root = project.tasks.find((t) => t.id === rootId);
  if (!root || root.deletedAt === null) return 0;
  const ids = new Set([rootId]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const t of project.tasks)
      if (t.parentId !== null && ids.has(t.parentId) && !ids.has(t.id) && t.deletedAt === root.deletedAt) {
        ids.add(t.id);
        grew = true;
      }
  }
  return ids.size - 1;
}

export type PmFeedItem =
  | { kind: "comment"; key: string; at: string; comment: PmComment }
  | { kind: "activity"; key: string; at: string; activity: PmActivity };

/**
 * 작업 상세 오른쪽 — 댓글과 변경 이력을 시간순(오래된 것 위)으로 섞는다. 이력의 "commented" 줄은 뺀다 —
 * 댓글 자체가 같은 자리에 보이므로 두 번 적힌다.
 */
export function pmTaskFeed(task: PmTask, activity: PmActivity[]): PmFeedItem[] {
  const items: PmFeedItem[] = [
    ...task.comments.map((c): PmFeedItem => ({ kind: "comment", key: `c:${c.id}`, at: c.createdAt, comment: c })),
    ...activity
      .filter((a) => a.taskId === task.id && a.kind !== "commented")
      .map((a, i): PmFeedItem => ({ kind: "activity", key: `a:${i}:${a.at}`, at: a.at, activity: a })),
  ];
  const time = (s: string) => {
    const v = Date.parse(s);
    return Number.isNaN(v) ? 0 : v;
  };
  // 같은 시각이면 이력이 먼저 — 만든 줄이 그 순간의 댓글보다 앞에 온다. sort 는 안정 정렬이라 나머지는 원래 순서.
  return items.sort((a, b) => time(a.at) - time(b.at) || (a.kind === b.kind ? 0 : a.kind === "activity" ? -1 : 1));
}
