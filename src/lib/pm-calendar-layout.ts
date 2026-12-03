// 프로젝트(작업 관리) 캘린더 배치 — 순수 함수(DOCS/project-tasks-design.md §6.2 pmCalendarWeeks). React·tauri·i18n import 금지:
// `node --test`(tests/unit/pm-calendar-layout.test.ts)가 이 파일을 그대로 실행한다.
// 주는 일요일에 시작한다. 날짜는 "YYYY-MM-DD" 문자열끼리 비교한다(pm-dates.ts 머리 주석).

import { pmAddDays, pmDiffDays, pmIsOverdue, pmMonthShift, pmWeekday } from "./pm-dates.ts";
import type { PmProject, PmTask } from "./pm-types";

export interface PmCalendarBar {
  task: PmTask;
  /** 0(일)~6(토) — 이 주 안에서 잘린 칸 */
  startCol: number;
  endCol: number;
  lane: number;
  /** 지난주에서 이어진다(이 주의 왼쪽 끝이 진짜 시작이 아니다) */
  continuesLeft: boolean;
  continuesRight: boolean;
}

export interface PmCalendarWeek {
  /** 일~토 7일 */
  days: string[];
  bars: PmCalendarBar[];
  /** 칸마다 줄이 모자라 못 그린 막대 수 — "+N" */
  hidden: number[];
}

/** 막대의 구간 — 한쪽 날짜만 있으면 그 하루. 시작 > 마감인 깨진 데이터는 마감일 하루. 날짜가 없으면 null. */
export function pmCalendarSpan(task: Pick<PmTask, "startDate" | "dueDate">): { from: string; to: string } | null {
  const from = task.startDate ?? task.dueDate;
  const to = task.dueDate ?? task.startDate;
  if (from === null || to === null) return null;
  return from > to ? { from: to, to } : { from, to };
}

/** 보일 주들의 첫날(일요일). 월 = 그 달 1일이 든 주 ~ 말일이 든 주(4~6주), 주 = anchor 가 든 한 주. */
export function pmCalendarRange(anchorYmd: string, mode: "month" | "week"): string[] {
  const weekOf = (ymd: string) => pmAddDays(ymd, -pmWeekday(ymd));
  if (mode === "week") return [weekOf(anchorYmd)];
  const first = `${anchorYmd.slice(0, 8)}01`;
  const last = pmAddDays(pmMonthShift(first, 1), -1);
  const weeks: string[] = [];
  for (let w = weekOf(first); w <= last; w = pmAddDays(w, 7)) weeks.push(w);
  return weeks;
}

/**
 * 주마다 막대 배치. 정렬: 시작이 이른 순 → 긴 순 → 수동 순서(tasks 배열 순서). 그 순서로 가장 위의 빈 줄에 놓는다(탐욕).
 * `lane >= maxLanes` 인 막대는 bars 에서 빠지고 덮는 날마다 hidden 이 1씩 오른다. 날짜가 없는 작업은 안 나온다.
 */
export function pmCalendarWeeks(tasks: PmTask[], weekStarts: string[], maxLanes: number): PmCalendarWeek[] {
  const order = new Map(tasks.map((t, i) => [t.id, i]));
  const spans: { task: PmTask; from: string; to: string }[] = [];
  for (const task of tasks) {
    const s = pmCalendarSpan(task);
    if (s) spans.push({ task, ...s });
  }
  spans.sort(
    (a, b) =>
      (a.from < b.from ? -1 : a.from > b.from ? 1 : 0) ||
      pmDiffDays(b.from, b.to) - pmDiffDays(a.from, a.to) ||
      (order.get(a.task.id) ?? 0) - (order.get(b.task.id) ?? 0),
  );
  return weekStarts.map((ws) => {
    const we = pmAddDays(ws, 6);
    const days = Array.from({ length: 7 }, (_, i) => pmAddDays(ws, i));
    const bars: PmCalendarBar[] = [];
    const hidden = [0, 0, 0, 0, 0, 0, 0];
    /** 줄마다 마지막으로 차지한 칸 */
    const laneEnds: number[] = [];
    for (const s of spans) {
      if (s.to < ws || s.from > we) continue;
      const startCol = s.from < ws ? 0 : pmDiffDays(ws, s.from);
      const endCol = s.to > we ? 6 : pmDiffDays(ws, s.to);
      let lane = laneEnds.findIndex((end) => end < startCol);
      if (lane === -1) lane = laneEnds.length;
      laneEnds[lane] = endCol;
      if (lane >= maxLanes) {
        for (let c = startCol; c <= endCol; c++) hidden[c] += 1;
        continue;
      }
      bars.push({ task: s.task, startCol, endCol, lane, continuesLeft: s.from < ws, continuesRight: s.to > we });
    }
    return { days, bars, hidden };
  });
}

/** 그 날을 덮는 작업 — "+N" 팝오버. 순서는 tasks 그대로. */
export function pmCalendarTasksOn(tasks: PmTask[], ymd: string): PmTask[] {
  return tasks.filter((t) => {
    const s = pmCalendarSpan(t);
    return s !== null && s.from <= ymd && ymd <= s.to;
  });
}

/** 옆 패널 — 일정 없음(시작 · 마감 둘 다 없음) · 기한 지남(마감이 오늘 전, 마감 이른 순). 둘 다 완료 작업은 뺀다. */
export function pmCalendarSideLists(
  tasks: PmTask[],
  project: Pick<PmProject, "statuses">,
  today: string,
): { unscheduled: PmTask[]; overdue: PmTask[] } {
  const done = new Set(project.statuses.filter((s) => s.kind === "done").map((s) => s.id));
  const open = tasks.filter((t) => !done.has(t.statusId));
  return {
    unscheduled: open.filter((t) => t.startDate === null && t.dueDate === null),
    overdue: open
      .filter((t) => pmIsOverdue(t.dueDate, today))
      .sort((a, b) => ((a.dueDate ?? "") < (b.dueDate ?? "") ? -1 : (a.dueDate ?? "") > (b.dueDate ?? "") ? 1 : 0)),
  };
}
