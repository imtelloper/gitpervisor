// 프로젝트(작업 관리) 간트 배치 — 순수 함수(DOCS/project-tasks-design.md §4.3 · §6.2). React·tauri·i18n import 금지:
// `node --test`(tests/unit/pm-gantt-layout.test.ts)가 이 파일을 그대로 실행한다(그래서 값 import 는 `.ts` 확장자까지 쓴다).
// 날짜는 "YYYY-MM-DD" 문자열 그대로 다루고 범위의 end 는 그날을 포함한다.

import { pmAddDays, pmDiffDays, pmWeekday } from "./pm-dates.ts";
import type { PmProject, PmTask, PmViewConfig } from "./pm-types";

export type PmGanttScale = PmViewConfig["ganttScale"];

/** 하루 폭(px) */
export const PM_GANTT_DAY_PX: Record<PmGanttScale, number> = { day: 28, week: 10, month: 3 };

export interface PmGanttSpan {
  start: string;
  end: string;
}

export interface PmGanttRow {
  task: PmTask;
  depth: number;
  /** 화면에 펼칠 하위 작업이 있다(필터를 통과한 자식) */
  hasChildren: boolean;
  expanded: boolean;
  start: string | null;
  end: string | null;
  /** 자손 기간을 합친 요약 막대 — 끌 수 없다 */
  summary: boolean;
}

/** 작업 자기 날짜의 구간. 한쪽만 있으면 그날 하루, 시작 > 마감(깨진 데이터)이면 마감일 하루. 둘 다 없으면 null. */
export function pmGanttTaskSpan(task: Pick<PmTask, "startDate" | "dueDate">): PmGanttSpan | null {
  const start = task.startDate ?? task.dueDate;
  const end = task.dueDate ?? task.startDate;
  if (start === null || end === null) return null;
  return start > end ? { start: end, end } : { start, end };
}

function pmMergeSpan(a: PmGanttSpan | null, b: PmGanttSpan | null): PmGanttSpan | null {
  if (a === null) return b;
  if (b === null) return a;
  return { start: a.start < b.start ? a.start : b.start, end: a.end > b.end ? a.end : b.end };
}

/**
 * 간트 줄 — 트리 순서(형제끼리는 `tasks` 순서). `tasks` 는 필터 · 정렬이 끝난 작업이고, 부모가 거기 없으면 그 작업은 최상위로 올린다.
 * 요약 구간은 **프로젝트의 살아 있는 자손 전부**로 잡는다 — 검색어 · 완료 숨김에 따라 부모의 일정이 달라 보이면 안 된다.
 * 접힌 부모의 자손도 같은 이유로 요약에 들어간다.
 */
export function pmGanttRows(project: PmProject, tasks: PmTask[], expanded: ReadonlySet<string>): PmGanttRow[] {
  const live = project.tasks.filter((t) => t.deletedAt === null);
  const liveIds = new Set(live.map((t) => t.id));
  const allChildren = new Map<string, PmTask[]>();
  for (const t of live) {
    if (t.parentId === null || !liveIds.has(t.parentId)) continue;
    const list = allChildren.get(t.parentId) ?? [];
    list.push(t);
    allChildren.set(t.parentId, list);
  }
  const descSpan = new Map<string, PmGanttSpan | null>();
  const descendantsSpan = (id: string): PmGanttSpan | null => {
    if (descSpan.has(id)) return descSpan.get(id) ?? null;
    descSpan.set(id, null); // 부모 사슬이 꼬인 파일에서도 끝나게 — 방문 중 표시
    let span: PmGanttSpan | null = null;
    for (const c of allChildren.get(id) ?? []) span = pmMergeSpan(span, pmMergeSpan(pmGanttTaskSpan(c), descendantsSpan(c.id)));
    descSpan.set(id, span);
    return span;
  };

  const shownIds = new Set(tasks.map((t) => t.id));
  const roots: PmTask[] = [];
  const children = new Map<string, PmTask[]>();
  for (const t of tasks) {
    if (t.parentId !== null && shownIds.has(t.parentId)) {
      const list = children.get(t.parentId) ?? [];
      list.push(t);
      children.set(t.parentId, list);
    } else {
      roots.push(t);
    }
  }

  const rows: PmGanttRow[] = [];
  const push = (t: PmTask, depth: number) => {
    const kids = children.get(t.id) ?? [];
    const isOpen = kids.length > 0 && expanded.has(t.id);
    const desc = descendantsSpan(t.id);
    const span = desc === null ? pmGanttTaskSpan(t) : pmMergeSpan(pmGanttTaskSpan(t), desc);
    rows.push({
      task: t,
      depth,
      hasChildren: kids.length > 0,
      expanded: isOpen,
      start: span?.start ?? null,
      end: span?.end ?? null,
      summary: desc !== null,
    });
    if (isOpen) for (const k of kids) push(k, depth + 1);
  };
  for (const r of roots) push(r, 0);
  return rows;
}

// ───────────────────────── 범위 · 눈금 ─────────────────────────

const PM_GANTT_PAD_DAYS: Record<PmGanttScale, number> = { day: 7, week: 14, month: 30 };
const PM_GANTT_MIN_DAYS: Record<PmGanttScale, number> = { day: 30, week: 84, month: 180 };

type PmGanttUnit = "day" | "week" | "month" | "year";

function pmUnitFloor(ymd: string, unit: PmGanttUnit): string {
  switch (unit) {
    case "day":
      return ymd;
    case "week":
      return pmAddDays(ymd, -pmWeekday(ymd));
    case "month":
      return `${ymd.slice(0, 7)}-01`;
    case "year":
      return `${ymd.slice(0, 4)}-01-01`;
    default: {
      const never: never = unit;
      return never;
    }
  }
}

function pmUnitNext(ymd: string, unit: PmGanttUnit): string {
  switch (unit) {
    case "day":
      return pmAddDays(ymd, 1);
    case "week":
      return pmAddDays(ymd, 7);
    case "month": {
      const y = Number(ymd.slice(0, 4));
      const m = Number(ymd.slice(5, 7));
      return m === 12 ? `${String(y + 1).padStart(4, "0")}-01-01` : `${ymd.slice(0, 4)}-${String(m + 1).padStart(2, "0")}-01`;
    }
    case "year":
      return `${String(Number(ymd.slice(0, 4)) + 1).padStart(4, "0")}-01-01`;
    default: {
      const never: never = unit;
      return never;
    }
  }
}

/** 아랫줄 눈금 단위 = 범위를 맞추는 단위 */
const PM_GANTT_BOTTOM_UNIT: Record<PmGanttScale, PmGanttUnit> = { day: "day", week: "week", month: "month" };
const PM_GANTT_TOP_UNIT: Record<PmGanttScale, PmGanttUnit> = { day: "month", week: "month", month: "year" };

/**
 * 타임라인 범위 — 막대 전부와 오늘을 덮고 앞뒤 여유를 둔 뒤 최소 폭을 채운다. 시작은 눈금 단위의 첫날(주 = 일요일, 월 = 1일)로
 * 내리고, 끝은 그 단위의 마지막 날로 올린다 — 눈금 칸이 잘리지 않는다.
 */
export function pmGanttRange(rows: PmGanttRow[], today: string, scale: PmGanttScale): PmGanttSpan {
  let lo = today;
  let hi = today;
  for (const r of rows) {
    if (r.start !== null && r.start < lo) lo = r.start;
    if (r.end !== null && r.end > hi) hi = r.end;
  }
  const pad = PM_GANTT_PAD_DAYS[scale];
  const unit = PM_GANTT_BOTTOM_UNIT[scale];
  const start = pmUnitFloor(pmAddDays(lo, -pad), unit);
  let end = pmAddDays(hi, pad);
  const minEnd = pmAddDays(start, PM_GANTT_MIN_DAYS[scale] - 1);
  if (end < minEnd) end = minEnd;
  end = pmAddDays(pmUnitNext(pmUnitFloor(end, unit), unit), -1);
  return { start, end };
}

export interface PmGanttTick {
  /** 칸의 첫날(라벨은 화면이 Intl 로 만든다). 범위에 잘린 첫 칸도 그 단위의 첫날이다. */
  ymd: string;
  /** 범위 시작에서 이 칸이 보이기 시작하는 일수 */
  offsetDays: number;
  /** 범위 안에서 보이는 일수 */
  spanDays: number;
}

function pmGanttUnitTicks(range: PmGanttSpan, unit: PmGanttUnit): PmGanttTick[] {
  const out: PmGanttTick[] = [];
  for (let cur = pmUnitFloor(range.start, unit); cur <= range.end; cur = pmUnitNext(cur, unit)) {
    const s = cur < range.start ? range.start : cur;
    const last = pmAddDays(pmUnitNext(cur, unit), -1);
    const e = last > range.end ? range.end : last;
    out.push({ ymd: cur, offsetDays: pmDiffDays(range.start, s), spanDays: pmDiffDays(s, e) + 1 });
  }
  return out;
}

/** 눈금 머리 두 줄 — 윗줄은 월(일 · 주 눈금) 또는 연(월 눈금), 아랫줄은 일 · 주 시작일 · 월. */
export function pmGanttTicks(range: PmGanttSpan, scale: PmGanttScale): { top: PmGanttTick[]; bottom: PmGanttTick[] } {
  return {
    top: pmGanttUnitTicks(range, PM_GANTT_TOP_UNIT[scale]),
    bottom: pmGanttUnitTicks(range, PM_GANTT_BOTTOM_UNIT[scale]),
  };
}

// ───────────────────────── 의존성 ─────────────────────────

export interface PmGanttLink {
  fromId: string;
  toId: string;
  fromRow: number;
  toRow: number;
  /** 선행 작업이 kind "done" 상태 — 이미 끝났으니 날짜가 겹쳐도 위반이 아니다 */
  fromDone: boolean;
  /** 선행이 완료가 아니고, 후행의 시작이 선행의 끝보다 이르거나 같다(둘 다 날짜가 있을 때만) */
  violated: boolean;
}

/** 화면에 둘 다 보이는 줄 사이의 의존성 — `task.dependsOn` 의 선행 작업(from) → 이 작업(to). */
export function pmGanttLinks(rows: PmGanttRow[], doneStatusIds: ReadonlySet<string>): PmGanttLink[] {
  const rowOf = new Map(rows.map((r, i) => [r.task.id, i]));
  const out: PmGanttLink[] = [];
  rows.forEach((to, toRow) => {
    for (const fromId of to.task.dependsOn) {
      const fromRow = rowOf.get(fromId);
      if (fromRow === undefined || fromRow === toRow) continue;
      const from = rows[fromRow];
      const fromDone = doneStatusIds.has(from.task.statusId);
      const violated = !fromDone && from.end !== null && to.start !== null && to.start <= from.end;
      out.push({ fromId, toId: to.task.id, fromRow, toRow, fromDone, violated });
    }
  });
  return out;
}

/** taskId 가 candidateId 를 선행으로 가지면 순환이 되는가 — candidate 가 직접 · 간접으로 taskId 를 선행으로 가질 때(자기 자신 포함). */
export function pmDependencyWouldCycle(tasks: PmTask[], taskId: string, candidateId: string): boolean {
  const deps = new Map(tasks.map((t) => [t.id, t.dependsOn]));
  const seen = new Set<string>();
  const stack = [candidateId];
  while (stack.length > 0) {
    const id = stack.pop() ?? "";
    if (id === taskId) return true;
    if (seen.has(id)) continue;
    seen.add(id);
    stack.push(...(deps.get(id) ?? []));
  }
  return false;
}

/** 선행 작업으로 고를 수 있는 작업 — 자기 · 자기 자손 · 이미 고른 것 · 휴지통 · 고르면 순환이 되는 것을 뺀다(tasks 순서). */
export function pmDependencyCandidates(tasks: PmTask[], taskId: string): PmTask[] {
  const self = tasks.find((t) => t.id === taskId);
  if (!self) return [];
  const family = new Set([taskId]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const t of tasks)
      if (t.parentId !== null && family.has(t.parentId) && !family.has(t.id)) {
        family.add(t.id);
        grew = true;
      }
  }
  const chosen = new Set(self.dependsOn);
  return tasks.filter(
    (t) => t.deletedAt === null && !family.has(t.id) && !chosen.has(t.id) && !pmDependencyWouldCycle(tasks, taskId, t.id),
  );
}
