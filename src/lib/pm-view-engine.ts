// 프로젝트(작업 관리) 뷰 엔진 — 순수 함수(DOCS/project-tasks-design.md §6.2). React·tauri·i18n import 금지:
// `node --test`(tests/unit/pm-view-engine.test.ts)가 이 파일을 그대로 실행한다(그래서 값 import 는 `.ts` 확장자까지 쓴다).
// 파이프라인: pmFilterTasks → pmSortTasks → pmTopTasks → pmGroupTasks → pmRowsLayout(목록) | pmBoardColumns(보드).

import { pmResolveDateToken } from "./pm-dates.ts";
import type {
  PmActivity,
  PmComment,
  PmFieldKey,
  PmFilterRule,
  PmLabel,
  PmPriority,
  PmProject,
  PmStatus,
  PmTask,
  PmTaskChange,
  PmViewConfig,
} from "./pm-types";

/** 그룹 · 필터에서 "값 없음"(우선순위 없음 · 담당자 없음 · 태그 없음)의 키. */
export const PM_NONE_KEY = "none";
export const PM_PRIORITIES: readonly PmPriority[] = ["urgent", "high", "normal", "low"];

export type PmGroupBy = "status" | "priority" | "assignees" | "tags";

/** 엔진이 묶을 수 있는 필드만 — 날짜 · 제목 같은 나머지는 그룹 없음으로 본다. */
export function pmGroupByOf(field: PmFieldKey | null): PmGroupBy | null {
  switch (field) {
    case "status":
    case "priority":
    case "assignees":
    case "tags":
      return field;
    default:
      return null;
  }
}

/** 보드는 그룹 없이 그릴 수 없다 — 지원하지 않는 기준이면 상태로. */
export function pmBoardGroupBy(config: PmViewConfig): PmGroupBy {
  return pmGroupByOf(config.groupBy) ?? "status";
}

/** 새 뷰의 설정 — Rust `PmViewConfig` 와 필드가 같다(빠진 필드는 Rust 가 기본값으로 채우지만 TS 타입이 어긋난다). */
export function pmDefaultViewConfig(): PmViewConfig {
  return {
    filter: { op: "and", rules: [] },
    sort: [],
    groupBy: "status",
    subtasks: "nested",
    showDone: true,
    columns: [],
    calendarMode: "month",
    ganttScale: "week",
  };
}

/** 새 뷰 이름 — 겹치면 "보드 2", "보드 3" … */
export function pmNextViewName(base: string, taken: readonly string[]): string {
  if (!taken.includes(base)) return base;
  for (let n = 2; ; n++) if (!taken.includes(`${base} ${n}`)) return `${base} ${n}`;
}

// ───────────────────────── 필터 ─────────────────────────

/** 규칙 하나가 작업에 맞는가. null = 이 (field, cmp) 조합은 지원하지 않는다 — 호출자는 그 규칙을 없는 것으로 친다. */
function pmRuleMatches(task: PmTask, rule: PmFilterRule, today: string): boolean | null {
  const listIs = (have: string[]) => have.some((v) => rule.value.includes(v));
  switch (rule.field) {
    case "status":
    case "priority": {
      const v = rule.field === "status" ? task.statusId : (task.priority ?? PM_NONE_KEY);
      if (rule.cmp === "is") return rule.value.includes(v);
      if (rule.cmp === "isNot") return !rule.value.includes(v);
      return null;
    }
    case "assignees":
    case "tags": {
      const ids = rule.field === "tags" ? task.tagIds : task.assigneeIds;
      if (rule.cmp === "is") return listIs(ids);
      if (rule.cmp === "isNot") return !listIs(ids);
      if (rule.cmp === "empty") return ids.length === 0;
      if (rule.cmp === "notEmpty") return ids.length > 0;
      return null;
    }
    case "dueDate":
    case "startDate": {
      const d = rule.field === "dueDate" ? task.dueDate : task.startDate;
      if (rule.cmp === "empty") return d === null;
      if (rule.cmp === "notEmpty") return d !== null;
      if (rule.cmp !== "before" && rule.cmp !== "after" && rule.cmp !== "is") return null;
      const v = pmResolveDateToken(rule.value[0] ?? "", today);
      if (v === null || d === null) return false;
      return rule.cmp === "before" ? d < v : rule.cmp === "after" ? d > v : d === v;
    }
    case "title":
      return rule.cmp === "contains" ? task.title.toLowerCase().includes((rule.value[0] ?? "").toLowerCase()) : null;
    default:
      return null;
  }
}

/** 부모가 살아 있는 작업은 그 부모의 자식, 나머지(최상위 · 부모가 휴지통이나 없는 고아)는 뿌리. */
function pmTaskTree(live: PmTask[]): { roots: PmTask[]; children: Map<string, PmTask[]> } {
  const liveIds = new Set(live.map((t) => t.id));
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
  return { roots, children };
}

/**
 * 뷰에 보일 작업(tasks 배열 순서). 휴지통 제외 · `showDone=false` 면 kind "done" 상태의 작업을 뺀다. 규칙(`config.filter`,
 * and/or)과 검색어(제목 · `KEY-seq`, 대소문자 무시)는 둘 다 맞아야 한다. 지원하지 않는 규칙은 무시한다(`pmRuleMatches` 가 null).
 * 툴바의 "기한 지남" 규칙은 완료 작업에 맞지 않는다.
 *
 * 하위 작업 모드: `nested` 는 자기가 맞거나 자손 중 하나라도 보이면 보인다(부모는 맥락으로 남는다 — 완료 숨김이어도
 * 완료된 부모 아래 미완료 하위 작업이 있으면 그 부모가 남는다. 배지 · 열린 작업 수에 세어지는 작업이 사라지면 안 된다),
 * `flat` 은 모든 작업을 각자 판정, `hidden` 은 최상위만.
 */
export function pmFilterTasks(project: PmProject, config: PmViewConfig, search: string, today: string): PmTask[] {
  const kindOf = new Map(project.statuses.map((s) => [s.id, s.kind]));
  const q = search.trim().toLowerCase();
  const rules = config.filter.rules;
  const isDone = (t: PmTask) => kindOf.get(t.statusId) === "done";
  const matches = (t: PmTask) => {
    if (q && !t.title.toLowerCase().includes(q) && !`${project.key}-${t.seq}`.toLowerCase().includes(q)) return false;
    const results: boolean[] = [];
    for (const r of rules) {
      // "기한 지남"은 끝내지 못한 일이라는 뜻 — 날짜 규칙은 날짜만 보므로 완료 작업을 여기서 뺀다.
      const m = pmDueFilterOf(r) === "overdue" && isDone(t) ? false : pmRuleMatches(t, r, today);
      if (m !== null) results.push(m);
    }
    if (results.length === 0) return true;
    return config.filter.op === "or" ? results.some(Boolean) : results.every(Boolean);
  };
  const doneOk = (t: PmTask) => config.showDone || !isDone(t);
  const live = project.tasks.filter((t) => t.deletedAt === null);
  if (config.subtasks === "flat") return live.filter((t) => doneOk(t) && matches(t));
  const { roots, children } = pmTaskTree(live);
  if (config.subtasks === "hidden") return roots.filter((t) => doneOk(t) && matches(t));
  const keep = new Set<string>();
  const visit = (t: PmTask): boolean => {
    let anyChild = false;
    for (const c of children.get(t.id) ?? []) if (visit(c)) anyChild = true;
    if (!anyChild && (!doneOk(t) || !matches(t))) return false;
    keep.add(t.id);
    return true;
  };
  for (const r of roots) visit(r);
  return live.filter((t) => keep.has(t.id));
}

// ───────────────────────── 정렬 ─────────────────────────

type PmSortValue = string | number | null;

function pmFirstLabelName(labels: PmLabel[], ids: string[]): string | null {
  for (const id of ids) {
    const l = labels.find((x) => x.id === id);
    if (l) return l.name;
  }
  return null;
}

function pmSortValueOf(project: PmProject, statusRank: Map<string, number>, t: PmTask, field: PmFieldKey): PmSortValue {
  switch (field) {
    case "title":
      return t.title;
    case "status":
      return statusRank.get(t.statusId) ?? null;
    case "priority":
      return t.priority === null ? null : PM_PRIORITIES.indexOf(t.priority);
    case "assignees":
      return pmFirstLabelName(project.members, t.assigneeIds);
    case "tags":
      return pmFirstLabelName(project.tags, t.tagIds);
    case "startDate":
      return t.startDate;
    case "dueDate":
      return t.dueDate;
    case "estimate":
      return t.estimateMin;
    case "seq":
      return t.seq;
    case "createdAt":
      return t.createdAt;
    case "updatedAt":
      return t.updatedAt;
    default: {
      const never: never = field;
      return never;
    }
  }
}

/** 사람이 읽는 글(제목 · 이름표 이름)만 언어 규칙으로, 날짜 · ISO 시각은 글자 그대로 비교한다. */
function pmCompareValues(field: PmFieldKey, a: string | number, b: string | number): number {
  if (typeof a === "number" && typeof b === "number") return a - b;
  const x = String(a);
  const y = String(b);
  if (field === "title" || field === "assignees" || field === "tags") return x.localeCompare(y);
  return x < y ? -1 : x > y ? 1 : 0;
}

/**
 * 여러 키 안정 정렬 — `sort` 가 비면 그대로(수동 순서 = tasks 배열 순서). 값 없는 것은 방향과 무관하게 맨 뒤.
 * 상태는 프로젝트의 상태 순서, 우선순위는 긴급 → 낮음(오름차순 기준), 담당자 · 태그는 첫 이름표 이름.
 * 하위 작업을 부모 아래에 펼 때는 이 순서에서 형제끼리의 순서만 쓰인다 — 따로 형제 정렬을 할 필요가 없다.
 */
export function pmSortTasks(project: PmProject, tasks: PmTask[], sort: PmViewConfig["sort"]): PmTask[] {
  if (sort.length === 0) return tasks;
  const statusRank = new Map(project.statuses.map((s, i) => [s.id, i]));
  const keyed = tasks.map((t) => ({ t, vals: sort.map((s) => pmSortValueOf(project, statusRank, t, s.field)) }));
  keyed.sort((a, b) => {
    for (let i = 0; i < sort.length; i++) {
      const x = a.vals[i];
      const y = b.vals[i];
      if (x === null || y === null) {
        if (x === y) continue;
        return x === null ? 1 : -1;
      }
      const c = pmCompareValues(sort[i].field, x, y);
      if (c !== 0) return sort[i].dir === "desc" ? -c : c;
    }
    return 0;
  });
  return keyed.map((k) => k.t);
}

// ───────────────────────── 그룹 ─────────────────────────

export interface PmGroup {
  /** 상태 id · 우선순위 이름 · 이름표 id, 값 없음은 PM_NONE_KEY. 접힘 상태(usePm.collapsedGroups)의 키도 이것. */
  key: string;
  /** 상태 · 이름표 이름. 우선순위와 "없음"은 빈 글자다 — 화면 언어 이름은 화면이 붙인다(이 파일은 i18n 을 모른다). */
  name: string;
  /** 상태 · 이름표 색. 우선순위와 "없음"은 빈 글자(화면이 테마 색을 쓴다). */
  color: string;
  status?: PmStatus;
  priority?: PmPriority;
}

export interface PmTaskGroup {
  group: PmGroup;
  /** 이 그룹에 놓이는 맨 위 작업들(pmTopTasks) */
  tasks: PmTask[];
}

/** 그룹에 직접 놓일 작업 — flat 은 전부, 그 밖에는 보이는 집합 안에서 부모가 안 보이는 것(최상위 · 고아). */
export function pmTopTasks(visible: PmTask[], subtasks: PmViewConfig["subtasks"]): PmTask[] {
  if (subtasks === "flat") return visible;
  const ids = new Set(visible.map((t) => t.id));
  return visible.filter((t) => t.parentId === null || !ids.has(t.parentId));
}

const NONE_GROUP: PmGroup = { key: PM_NONE_KEY, name: "", color: "" };

function pmGroupsOf(project: PmProject, groupBy: PmGroupBy): PmGroup[] {
  const labelGroups = (labels: PmLabel[]): PmGroup[] => [
    ...labels.map((l) => ({ key: l.id, name: l.name, color: l.color })),
    NONE_GROUP,
  ];
  switch (groupBy) {
    case "status":
      return project.statuses.map((s) => ({ key: s.id, name: s.name, color: s.color, status: s }));
    case "priority":
      return [...PM_PRIORITIES.map((p) => ({ key: p, name: "", color: "", priority: p })), NONE_GROUP];
    case "assignees":
      return labelGroups(project.members);
    case "tags":
      return labelGroups(project.tags);
    default: {
      const never: never = groupBy;
      return never;
    }
  }
}

/** 작업이 들어갈 그룹 키들 — 담당자 · 태그는 가진 값마다 하나(없는 이름표 id 는 건너뛴다, 남는 게 없으면 "없음"). */
function pmGroupKeysOf(project: PmProject, groupBy: PmGroupBy, t: PmTask): string[] {
  switch (groupBy) {
    case "status":
      return [t.statusId];
    case "priority":
      return [t.priority ?? PM_NONE_KEY];
    case "assignees":
    case "tags": {
      const labels = groupBy === "tags" ? project.tags : project.members;
      const ids = groupBy === "tags" ? t.tagIds : t.assigneeIds;
      const keys = [...new Set(ids)].filter((id) => labels.some((l) => l.id === id));
      return keys.length > 0 ? keys : [PM_NONE_KEY];
    }
    default: {
      const never: never = groupBy;
      return never;
    }
  }
}

/**
 * 그룹마다 맨 위 작업(순서는 들어온 순서). 빈 그룹도 낸다 — 상태 · 우선순위 · 이름표 전부 + "없음".
 * `showDone=false` 면 kind "done" 상태 그룹은 비어 있을 때 내지 않는다 — 미완료 하위 작업의 맥락으로 남은 완료 부모가
 * 있으면 그 그룹은 나온다(`pmFilterTasks`). 그룹에 없는 상태의 작업은 빠진다(Rust 가 statusId 실재를 검증한다).
 */
export function pmGroupTasks(project: PmProject, groupBy: PmGroupBy, showDone: boolean, tops: PmTask[]): PmTaskGroup[] {
  const out = pmGroupsOf(project, groupBy).map((group) => ({ group, tasks: [] as PmTask[] }));
  const byKey = new Map(out.map((g) => [g.group.key, g]));
  for (const t of tops) for (const k of pmGroupKeysOf(project, groupBy, t)) byKey.get(k)?.tasks.push(t);
  return showDone ? out : out.filter((g) => g.group.status?.kind !== "done" || g.tasks.length > 0);
}

/**
 * 작업을 그룹 fromKey 에서 toKey 로 옮긴다는 뜻을 작업 변경으로. 같은 그룹이거나 바뀔 게 없으면 빈 배열.
 * 담당자 · 태그는 from 값을 빼고 to 값을 넣는다 — "없음"에서 오면 빼기만 없고, "없음"으로 가면 넣기만 없다.
 */
export function pmGroupChange(
  project: PmProject,
  groupBy: PmGroupBy,
  task: PmTask,
  fromKey: string,
  toKey: string,
): PmTaskChange[] {
  if (fromKey === toKey) return [];
  switch (groupBy) {
    case "status":
      return toKey !== task.statusId && project.statuses.some((s) => s.id === toKey)
        ? [{ field: "status", value: toKey }]
        : [];
    case "priority": {
      const next = toKey === PM_NONE_KEY ? null : PM_PRIORITIES.find((p) => p === toKey);
      return next === undefined || next === task.priority ? [] : [{ field: "priority", value: next }];
    }
    case "assignees":
    case "tags": {
      const cur = groupBy === "tags" ? task.tagIds : task.assigneeIds;
      const next = cur.filter((id) => id !== fromKey);
      if (toKey !== PM_NONE_KEY && !next.includes(toKey)) next.push(toKey);
      if (next.length === cur.length && next.every((id, i) => id === cur[i])) return [];
      return groupBy === "tags" ? [{ field: "tags", value: next }] : [{ field: "assignees", value: next }];
    }
    default: {
      const never: never = groupBy;
      return never;
    }
  }
}

// ───────────────────────── 목록 ─────────────────────────

export type PmRow =
  | { kind: "group"; key: string; group: PmGroup; count: number; collapsed: boolean }
  | {
      kind: "task";
      key: string;
      task: PmTask;
      /** 작업 자신의 상태(배지·원). 하위 작업은 그룹과 다를 수 있다. */
      status: PmStatus | undefined;
      depth: number;
      /** 이 행이 놓인 그룹(하위 작업은 맨 위 조상의 그룹). 그룹 없음이면 null. */
      groupKey: string | null;
      childCount: number;
      childDoneCount: number;
      /** 펼칠 하위 작업이 있다(nested 이고 필터를 통과한 자식이 있을 때만) */
      expandable: boolean;
      expanded: boolean;
    }
  | { kind: "quickAdd"; key: string; groupKey: string | null };

export type PmTaskRow = Extract<PmRow, { kind: "task" }>;

export interface PmRowsOptions {
  /** 접힌 그룹(그룹 key) */
  collapsedGroups: ReadonlySet<string>;
  /** 하위 작업을 펼친 작업 id */
  expandedTasks: ReadonlySet<string>;
  /** 창마다의 검색어 — 뷰에 저장하지 않는다 */
  search: string;
  /** "YYYY-MM-DD" — 상대 날짜 필터의 기준 */
  today: string;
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
 * nested 에서 하위 작업은 **자기 값과 무관하게 부모 아래에** 중첩된다(부모가 펼쳐졌을 때). 부모가 "진행 중"이고 하위 작업이
 * "완료"여도 완료 그룹에 따로 뜨지 않는다 — 두 곳에 그리면 같은 작업이 두 번 보이고, 어느 쪽을 끌어야 하는지
 * 헷갈린다. 그룹의 개수도 그 그룹의 맨 위 작업만 센다. 하위 작업의 상태는 행의 배지로 보인다.
 * 담당자 · 태그로 묶으면 값이 여럿인 작업은 그 그룹마다 한 번씩 나온다 — 행 key 에 그룹 key 를 넣어 가른다.
 * 그룹 없음이면 헤더 없이 행들과 맨 아래 빠른 추가 하나.
 */
export function pmRowsLayout(project: PmProject, config: PmViewConfig, opts: PmRowsOptions): PmRow[] {
  const statusById = new Map(project.statuses.map((s) => [s.id, s]));
  const visible = pmSortTasks(project, pmFilterTasks(project, config, opts.search, opts.today), config.sort);
  const tops = pmTopTasks(visible, config.subtasks);
  const counts = pmSubtaskCounts(project);
  const children = new Map<string, PmTask[]>();
  if (config.subtasks === "nested") {
    const topIds = new Set(tops.map((t) => t.id));
    for (const t of visible) {
      if (topIds.has(t.id) || t.parentId === null) continue;
      const list = children.get(t.parentId) ?? [];
      list.push(t);
      children.set(t.parentId, list);
    }
  }

  const rows: PmRow[] = [];
  const pushTask = (t: PmTask, depth: number, groupKey: string | null) => {
    const c = counts.get(t.id);
    const kids = children.get(t.id) ?? [];
    const expanded = kids.length > 0 && opts.expandedTasks.has(t.id);
    rows.push({
      kind: "task",
      key: groupKey === null ? `t:${t.id}` : `t:${groupKey}:${t.id}`,
      task: t,
      status: statusById.get(t.statusId),
      depth,
      groupKey,
      childCount: c?.total ?? 0,
      childDoneCount: c?.done ?? 0,
      expandable: kids.length > 0,
      expanded,
    });
    if (expanded) for (const k of kids) pushTask(k, depth + 1, groupKey);
  };

  const groupBy = pmGroupByOf(config.groupBy);
  if (groupBy === null) {
    for (const t of tops) pushTask(t, 0, null);
    rows.push({ kind: "quickAdd", key: "q", groupKey: null });
    return rows;
  }
  for (const { group, tasks } of pmGroupTasks(project, groupBy, config.showDone, tops)) {
    const collapsed = opts.collapsedGroups.has(group.key);
    rows.push({ kind: "group", key: `g:${group.key}`, group, count: tasks.length, collapsed });
    if (collapsed) continue;
    for (const t of tasks) pushTask(t, 0, group.key);
    rows.push({ kind: "quickAdd", key: `q:${group.key}`, groupKey: group.key });
  }
  return rows;
}

// ───────────────────────── 보드 ─────────────────────────

export interface PmBoardCard {
  /** `그룹key:작업id` — 담당자 · 태그로 묶으면 같은 작업이 여러 열에 나온다 */
  key: string;
  task: PmTask;
  childCount: number;
  childDoneCount: number;
}

export interface PmBoardColumn {
  group: PmGroup;
  cards: PmBoardCard[];
}

/** 보드 — 열 = 그룹(그룹 기준이 없으면 상태), 카드 = 맨 위 작업. flat 이면 하위 작업도 따로 카드가 된다. */
export function pmBoardColumns(project: PmProject, config: PmViewConfig, search: string, today: string): PmBoardColumn[] {
  const visible = pmSortTasks(project, pmFilterTasks(project, config, search, today), config.sort);
  const counts = pmSubtaskCounts(project);
  const groups = pmGroupTasks(project, pmBoardGroupBy(config), config.showDone, pmTopTasks(visible, config.subtasks));
  return groups.map(({ group, tasks }) => ({
    group,
    cards: tasks.map((t) => {
      const c = counts.get(t.id);
      return { key: `${group.key}:${t.id}`, task: t, childCount: c?.total ?? 0, childDoneCount: c?.done ?? 0 };
    }),
  }));
}

// ───────────────────────── 놓을 자리 ─────────────────────────

/** 배열에서 id 바로 뒤의 작업(exclude 제외) — "X 뒤에 놓기"를 "그 다음 작업 앞에 놓기"로 바꾼다. 없으면 null(맨 끝). */
export function pmNextTaskId(tasks: PmTask[], id: string, exclude: ReadonlySet<string>): string | null {
  const i = tasks.findIndex((t) => t.id === id);
  if (i < 0) return null;
  for (let j = i + 1; j < tasks.length; j++) if (!exclude.has(tasks[j].id)) return tasks[j].id;
  return null;
}

export interface PmDropTarget {
  /** 놓인 그룹 — 끈 작업의 그룹과 다르면 그룹 값 변경(pmGroupChange)을 함께 보낸다. 그룹 없음이면 null. */
  groupKey: string | null;
  /** 수동 순서에서 이 작업 앞에. null = 맨 끝. 정렬이 켜져 있으면 쓰지 않는다(pmDropPlan). */
  beforeId: string | null;
}

/**
 * 목록 행 드래그의 놓을 자리. null = 거기는 못 놓는다.
 * 하위 작업(depth > 0)은 같은 부모의 형제 사이에서만 순서를 바꾼다 — 계약에 부모를 바꾸는 변경(PmTaskChange)이 없어서,
 * 다른 곳에 놓아도 부모 아래로 되돌아가 "놓은 자리와 보이는 자리"가 달라진다. 그룹도 바꾸지 않는다.
 * 맨 위 작업을 펼친 하위 작업 위에 놓으면 그 블록의 맨 위 작업 "뒤"로 본다.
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
    return { beforeId, groupKey: over.group.key };
  }
  if (over.kind === "quickAdd") return isSub ? null : { beforeId: null, groupKey: over.groupKey };
  if (isSub) {
    if (over.task.parentId !== dragged.task.parentId || over.task.id === dragged.task.id) return null;
    const beforeId = lowerHalf ? pmNextTaskId(tasks, over.task.id, moving) : over.task.id;
    return { beforeId, groupKey: dragged.groupKey };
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
  return { beforeId, groupKey: target.groupKey };
}

/**
 * 보드 카드 드래그의 놓을 자리 — 열 columnKey 의 카드 overTaskId 위(lowerHalf 면 그 뒤), overTaskId 가 null 이면 열 맨 끝.
 * 자기 카드 위는 "그 열의 제자리"다(같은 작업이 다른 열에도 있으면 그 열로 옮기는 뜻이 된다).
 */
export function pmBoardDropTarget(
  columns: PmBoardColumn[],
  tasks: PmTask[],
  draggedId: string,
  columnKey: string,
  overTaskId: string | null,
  lowerHalf: boolean,
): PmDropTarget | null {
  const col = columns.find((c) => c.group.key === columnKey);
  if (!col) return null;
  const moving = new Set([draggedId]);
  if (overTaskId === draggedId) return { groupKey: columnKey, beforeId: pmNextTaskId(tasks, draggedId, moving) };
  if (overTaskId === null) {
    const rest = col.cards.filter((c) => c.task.id !== draggedId);
    const last = rest[rest.length - 1];
    return { groupKey: columnKey, beforeId: last ? pmNextTaskId(tasks, last.task.id, moving) : null };
  }
  return { groupKey: columnKey, beforeId: lowerHalf ? pmNextTaskId(tasks, overTaskId, moving) : overTaskId };
}

export type PmDropPlan =
  | { kind: "none" }
  | { kind: "change"; changes: PmTaskChange[] }
  | { kind: "move"; beforeId: string | null; changes: PmTaskChange[] };

/**
 * 놓았을 때 할 일 — 목록과 보드가 같이 쓴다. 정렬이 켜져 있으면 순서는 정렬이 정하므로 그룹 값만 바꾸고(`changeTasks`),
 * 그룹도 같으면 아무것도 안 한다. 수동 순서면 자리 + 그룹 값 변경을 한 번에(`moveTasks`), 제자리 · 같은 그룹이면 안 한다.
 */
export function pmDropPlan(
  project: PmProject,
  groupBy: PmGroupBy | null,
  sorted: boolean,
  task: PmTask,
  fromKey: string | null,
  target: PmDropTarget,
): PmDropPlan {
  const changes =
    groupBy === null || fromKey === null || target.groupKey === null
      ? []
      : pmGroupChange(project, groupBy, task, fromKey, target.groupKey);
  if (sorted) return changes.length > 0 ? { kind: "change", changes } : { kind: "none" };
  const sameSpot = target.beforeId === pmNextTaskId(project.tasks, task.id, new Set([task.id]));
  if (sameSpot && changes.length === 0) return { kind: "none" };
  return { kind: "move", beforeId: target.beforeId, changes };
}

// ───────────────────────── 툴바 필터 ↔ 규칙 ─────────────────────────

export type PmDueFilter = "any" | "overdue" | "dueToday" | "week" | "none";

/** 툴바 필터 팝오버가 다루는 모양 — 필드당 `is` 규칙 하나 + 마감 한 가지. */
export interface PmFilterForm {
  status: string[];
  priority: string[];
  assignees: string[];
  tags: string[];
  due: PmDueFilter;
}

const PM_FORM_LIST_FIELDS = ["status", "priority", "assignees", "tags"] as const;

/** 마감 선택지 — 오늘 기준 상대 토큰이라 저장된 뷰가 날마다 맞게 돈다. "오늘까지"는 기한 지난 것도 포함한다. */
const PM_DUE_RULES: Record<Exclude<PmDueFilter, "any">, PmFilterRule> = {
  overdue: { field: "dueDate", cmp: "before", value: ["today"] },
  dueToday: { field: "dueDate", cmp: "before", value: ["today+1"] },
  week: { field: "dueDate", cmp: "before", value: ["today+8"] },
  none: { field: "dueDate", cmp: "empty", value: [] },
};

function pmDueFilterOf(rule: PmFilterRule): Exclude<PmDueFilter, "any"> | null {
  for (const k of Object.keys(PM_DUE_RULES) as Exclude<PmDueFilter, "any">[]) {
    const d = PM_DUE_RULES[k];
    if (d.field === rule.field && d.cmp === rule.cmp && d.value.join() === rule.value.join()) return k;
  }
  return null;
}

function pmFormListField(rule: PmFilterRule): (typeof PM_FORM_LIST_FIELDS)[number] | null {
  if (rule.cmp !== "is") return null;
  return PM_FORM_LIST_FIELDS.find((f) => f === rule.field) ?? null;
}

export function pmFilterFormFromRules(rules: PmFilterRule[]): PmFilterForm {
  const form: PmFilterForm = { status: [], priority: [], assignees: [], tags: [], due: "any" };
  for (const r of rules) {
    const f = pmFormListField(r);
    if (f) form[f] = [...new Set([...form[f], ...r.value])];
    else form.due = pmDueFilterOf(r) ?? form.due;
  }
  return form;
}

/**
 * 폼 → 규칙. 폼이 그릴 수 없는 규칙(MCP 가 넣은 "제목에 … 포함" 같은 것)은 prev 에서 그대로 남긴다 — 툴바에서 한 칸을
 * 바꿨다고 보이지 않는 조건이 사라지면 안 된다. 폼이 다루는 규칙은 필드당 하나로 다시 쓴다.
 */
export function pmFilterRulesFromForm(form: PmFilterForm, prev: PmFilterRule[]): PmFilterRule[] {
  const out = prev.filter((r) => pmFormListField(r) === null && pmDueFilterOf(r) === null);
  for (const f of PM_FORM_LIST_FIELDS) if (form[f].length > 0) out.push({ field: f, cmp: "is", value: [...form[f]] });
  if (form.due !== "any") out.push({ ...PM_DUE_RULES[form.due], value: [...PM_DUE_RULES[form.due].value] });
  return out;
}

// ───────────────────────── 상태 관리 ─────────────────────────

export function pmTaskIsDone(project: Pick<PmProject, "statuses">, task: Pick<PmTask, "statusId">): boolean {
  return project.statuses.find((s) => s.id === task.statusId)?.kind === "done";
}

/** Rust 가 상태 세트에 요구하는 것 — 할 일 · 진행 중 · 완료 종류가 하나 이상씩(`pm_apply_statuses`). */
export function pmStatusesCoverKinds(statuses: PmStatus[]): boolean {
  return (["todo", "active", "done"] as const).every((k) => statuses.some((s) => s.kind === k));
}

/** id 상태를 왼쪽(-1) · 오른쪽(+1)으로 한 칸. 끝이면 그대로 돌려준다. */
export function pmStatusMoved(statuses: PmStatus[], id: string, delta: -1 | 1): PmStatus[] {
  const i = statuses.findIndex((s) => s.id === id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= statuses.length) return statuses;
  const next = [...statuses];
  [next[i], next[j]] = [next[j], next[i]];
  return next;
}

/**
 * 상태 삭제 계획 — 그 상태의 작업은 같은 종류의 남은 첫 상태로, 없으면 남은 첫 상태로 옮긴다(remap 은 휴지통 작업에도 걸린다).
 * null = 지울 수 없다(마지막 상태이거나, 지우면 Rust 가 요구하는 종류가 빈다). count 는 휴지통 밖 작업 수(확인창 문구용).
 */
export function pmStatusDeletePlan(
  project: PmProject,
  statusId: string,
): { statuses: PmStatus[]; remap: Record<string, string>; target: PmStatus; count: number } | null {
  const gone = project.statuses.find((s) => s.id === statusId);
  const statuses = project.statuses.filter((s) => s.id !== statusId);
  if (!gone || statuses.length === 0 || !pmStatusesCoverKinds(statuses)) return null;
  const target = statuses.find((s) => s.kind === gone.kind) ?? statuses[0];
  const count = project.tasks.filter((t) => t.statusId === statusId && t.deletedAt === null).length;
  return { statuses, remap: { [statusId]: target.id }, target, count };
}

/** 팔레트에서 아직 안 쓴 첫 색 — 다 썼으면 돌아가며. */
export function pmUnusedColor(palette: readonly string[], used: readonly string[]): string {
  const taken = new Set(used.map((c) => c.toLowerCase()));
  return palette.find((c) => !taken.has(c.toLowerCase())) ?? palette[used.length % palette.length];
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

// ───────────────────────── 모든 작업 ─────────────────────────

export type PmAllTasksGroupBy = "project" | "due";
/** 마감별 묶음 — 기한 지남(오늘 전) · 오늘 · 7일 안(내일~7일 뒤) · 이후 · 날짜 없음 · 완료(날짜 무관). */
export type PmAllTasksDueKey = "overdue" | "today" | "week" | "later" | "none" | "done";
const PM_ALL_TASKS_DUE_KEYS: readonly PmAllTasksDueKey[] = ["overdue", "today", "week", "later", "none", "done"];

export interface PmAllTaskItem {
  project: PmProject;
  task: PmTask;
  status: PmStatus | undefined;
}

export type PmAllTasksGroup =
  | { kind: "project"; key: string; project: PmProject; items: PmAllTaskItem[] }
  | { kind: "due"; key: PmAllTasksDueKey; items: PmAllTaskItem[] };

export interface PmAllTasksOptions {
  search: string;
  groupBy: PmAllTasksGroupBy;
  /** false 면 kind "done" 상태의 작업을 뺀다 — "열린 작업" 화면 */
  includeDone: boolean;
}

function pmDueKeyOf(item: PmAllTaskItem, today: string, weekEnd: string): PmAllTasksDueKey {
  if (item.status?.kind === "done") return "done";
  const due = item.task.dueDate;
  if (due === null) return "none";
  if (due < today) return "overdue";
  if (due === today) return "today";
  return due <= weekEnd ? "week" : "later";
}

/**
 * 프로젝트를 가로지르는 "모든 작업" — 휴지통 제외, 하위 작업도 독립 줄, 검색은 프로젝트 뷰와 같은 엔진(`pmFilterTasks`).
 * 줄 순서는 마감 빠른 순(없으면 뒤) → 프로젝트 순서(projects 배열) → 프로젝트 안 수동 순서.
 * 묶음은 비어 있으면 내지 않는다(찾아가는 화면이라 빈 머리는 잡음이다). 마감별 묶음에서 완료 작업은 날짜와 무관하게
 * 맨 끝 "완료" 묶음에 든다 — 지난 날짜의 완료 작업이 빨간 "기한 지남"에 들면 끝낸 일이 밀린 일처럼 보인다.
 */
export function pmAllTasksGroups(projects: PmProject[], opts: PmAllTasksOptions, today: string): PmAllTasksGroup[] {
  const config: PmViewConfig = { ...pmDefaultViewConfig(), subtasks: "flat", showDone: opts.includeDone };
  const perProject = projects.map((project) => {
    const statusById = new Map(project.statuses.map((s) => [s.id, s]));
    return pmFilterTasks(project, config, opts.search, today).map(
      (task): PmAllTaskItem => ({ project, task, status: statusById.get(task.statusId) }),
    );
  });
  const byDue = (a: PmAllTaskItem, b: PmAllTaskItem) => {
    const x = a.task.dueDate;
    const y = b.task.dueDate;
    if (x === y) return 0;
    if (x === null || y === null) return x === null ? 1 : -1;
    return x < y ? -1 : 1;
  };
  if (opts.groupBy === "project") {
    return projects.flatMap((project, i): PmAllTasksGroup[] => {
      const items = [...perProject[i]].sort(byDue);
      return items.length > 0 ? [{ kind: "project", key: project.id, project, items }] : [];
    });
  }
  // 프로젝트 순서로 이어 붙인 뒤 안정 정렬 — 같은 마감이면 프로젝트 순서 · 수동 순서가 그대로 남는다.
  const all = perProject.flat().sort(byDue);
  const weekEnd = pmResolveDateToken("today+7", today) ?? today;
  return PM_ALL_TASKS_DUE_KEYS.flatMap((key): PmAllTasksGroup[] => {
    const items = all.filter((it) => pmDueKeyOf(it, today, weekEnd) === key);
    return items.length > 0 ? [{ kind: "due", key, items }] : [];
  });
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
