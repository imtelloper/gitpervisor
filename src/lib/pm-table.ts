// 프로젝트(작업 관리) 표 뷰 — 순수 함수(DOCS/project-tasks-design.md §4.3). React·tauri·i18n import 금지:
// `node --test`(tests/unit/pm-table.test.ts)가 이 파일을 그대로 실행한다(값 import 는 `.ts` 확장자까지).

import { pmFilterTasks, pmSortTasks } from "./pm-view-engine.ts";
import type { PmFieldKey, PmPriority, PmProject, PmTask, PmView, PmViewConfig, PmViewKind } from "./pm-types";

/** 열 순서(고정) — ☐ · # · 번호 · 제목 · 상태 · 우선순위 · 담당자 · 태그 · 시작일 · 마감일 · 예상 시간 · 고친 날. */
export const PM_TABLE_COLUMNS = [
  "select",
  "index",
  "key",
  "title",
  "status",
  "priority",
  "assignees",
  "tags",
  "startDate",
  "dueDate",
  "estimate",
  "updatedAt",
] as const;
export type PmTableColumn = (typeof PM_TABLE_COLUMNS)[number];

/** CSV 에 나가는 열 — 체크박스 · 행 번호는 화면 도구라 뺀다. */
export const PM_TABLE_CSV_COLUMNS = PM_TABLE_COLUMNS.filter(
  (c): c is Exclude<PmTableColumn, "select" | "index"> => c !== "select" && c !== "index",
);
export type PmTableCsvColumn = (typeof PM_TABLE_CSV_COLUMNS)[number];

// ───────────────────────── 열 선택 · 열 폭 ─────────────────────────

/** [열] 메뉴로 켜고 끄며 폭을 끌어 바꾸는 열 — 이름이 곧 config.columns 의 field. ☐ · # · 번호 · 제목은 늘 보이고 폭도 고정이다. */
export const PM_TABLE_OPTIONAL_COLUMNS = [
  "status",
  "priority",
  "assignees",
  "tags",
  "startDate",
  "dueDate",
  "estimate",
  "updatedAt",
] as const satisfies readonly PmFieldKey[];
export type PmTableOptionalColumn = (typeof PM_TABLE_OPTIONAL_COLUMNS)[number];
export type PmTableViewColumns = PmViewConfig["columns"];

export const PM_TABLE_COL_MIN_PX = 48;
export const PM_TABLE_COL_MAX_PX = 600;

export function pmTableIsOptionalColumn(col: string): col is PmTableOptionalColumn {
  return (PM_TABLE_OPTIONAL_COLUMNS as readonly string[]).includes(col);
}

export function pmTableClampWidth(px: number): number {
  return Math.round(Math.min(Math.max(px, PM_TABLE_COL_MIN_PX), PM_TABLE_COL_MAX_PX));
}

/** 보이는 열(고정 순서). columns 가 비었으면 전부 — 열을 한 번도 안 고른 뷰는 예전 그대로다. */
export function pmTableVisibleColumns(columns: PmTableViewColumns): PmTableColumn[] {
  if (columns.length === 0) return [...PM_TABLE_COLUMNS];
  return PM_TABLE_COLUMNS.filter((c) => !pmTableIsOptionalColumn(c) || columns.some((x) => x.field === c));
}

/**
 * 뷰 종류 바꾸기. 표로 바꿀 때는 columns 를 비운다(= 전부 보임) — columns 를 읽는 건 표뿐이라, 다른 종류에서 넘어온 값
 * (Rust 기본 목록 뷰의 [마감일 · 우선순위 · 상태])이 그대로 "보이는 열"로 읽혀 사용자가 끈 적 없는 열이 사라진다.
 */
export function pmViewWithKind(view: PmView, kind: PmViewKind): PmView {
  if (kind !== "table" || view.kind === "table") return { ...view, kind };
  return { ...view, kind, config: { ...view.config, columns: [] } };
}

/** 저장된 폭(최소 · 최대로 자름). null = 기본 폭. 저장 값은 MCP · 손 편집에서도 오므로 그릴 때 한 번 더 자른다. */
export function pmTableColumnWidth(columns: PmTableViewColumns, col: PmTableOptionalColumn): number | null {
  const w = columns.find((x) => x.field === col)?.width ?? null;
  return w === null ? null : pmTableClampWidth(w);
}

/** 빈 배열(= 전부 보임)을 명시 목록으로 펼친다 — 그대로 두면 하나를 끄거나 폭을 정할 자리가 없다. */
function pmTableExplicitColumns(columns: PmTableViewColumns): PmTableViewColumns {
  return columns.length > 0 ? columns : PM_TABLE_OPTIONAL_COLUMNS.map((field) => ({ field, width: null }));
}

export function pmTableToggleColumn(columns: PmTableViewColumns, field: PmTableOptionalColumn): PmTableViewColumns {
  const base = pmTableExplicitColumns(columns);
  if (!base.some((x) => x.field === field)) return [...base, { field, width: null }];
  const next = base.filter((x) => x.field !== field);
  // 다 끄면 빈 배열 = "전부 보임"으로 읽힌다 — 늘 보이는 제목을 자리 표시로 남긴다(Rust 는 어떤 필드든 받는다).
  return next.length > 0 ? next : [{ field: "title", width: null }];
}

/** 폭 정하기 — 최소 · 최대로 자르고, null = 기본 폭. 안 보이는 열이면 그대로. */
export function pmTableSetColumnWidth(
  columns: PmTableViewColumns,
  field: PmTableOptionalColumn,
  width: number | null,
): PmTableViewColumns {
  const w = width === null ? null : pmTableClampWidth(width);
  return pmTableExplicitColumns(columns).map((x) => (x.field === field ? { ...x, width: w } : x));
}

/** Enter · F2 로 편집기가 열리는 열. 나머지(☐ · # · 번호 · 고친 날)는 셀 이동이 지나가기만 한다. */
export function pmTableEditable(col: PmTableColumn): boolean {
  switch (col) {
    case "title":
    case "status":
    case "priority":
    case "assignees":
    case "tags":
    case "startDate":
    case "dueDate":
    case "estimate":
      return true;
    case "select":
    case "index":
    case "key":
    case "updatedAt":
      return false;
    default: {
      const never: never = col;
      return never;
    }
  }
}

/** 열 머리를 눌러 정렬하는 필드. null = 정렬하지 않는 열(☐ · #). */
export function pmTableSortField(col: PmTableColumn): PmFieldKey | null {
  switch (col) {
    case "select":
    case "index":
      return null;
    case "key":
      return "seq";
    case "title":
    case "status":
    case "priority":
    case "assignees":
    case "tags":
    case "startDate":
    case "dueDate":
    case "estimate":
    case "updatedAt":
      return col;
    default: {
      const never: never = col;
      return never;
    }
  }
}

/** 열 머리 클릭 한 번 — 다른 필드면 그 필드 오름차순, 같은 필드면 오름 → 내림 → 수동 순서(빈 배열). */
export function pmTableNextSort(sort: PmViewConfig["sort"], field: PmFieldKey): PmViewConfig["sort"] {
  const cur = sort[0];
  if (cur?.field !== field) return [{ field, dir: "asc" }];
  return cur.dir === "asc" ? [{ field, dir: "desc" }] : [];
}

/** 표의 줄 — 그룹 설정은 무시하고 하위 작업도 독립 줄(flat), 필터 → 정렬은 다른 뷰와 같은 엔진. */
export function pmTableRows(project: PmProject, config: PmViewConfig, search: string, today: string): PmTask[] {
  return pmSortTasks(project, pmFilterTasks(project, { ...config, subtasks: "flat" }, search, today), config.sort);
}

// ───────────────────────── 셀 이동 ─────────────────────────

export interface PmTableCell {
  row: number;
  col: number;
}

export type PmTableKey = "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" | "Tab" | "Shift+Tab" | "Home" | "End";

/**
 * 활성 셀 이동. 방향키 · Home · End 는 표 가장자리에서 멈추고, Tab · Shift+Tab 은 줄 끝에서 다음(앞) 줄로 넘어간다.
 * null = 표 밖으로 나간다(첫 셀의 Shift+Tab · 마지막 셀의 Tab · 빈 표) — 호출자는 키를 막지 않아 포커스가 표를 떠나게 한다.
 */
export function pmTableMove(pos: PmTableCell, key: PmTableKey, rowCount: number, colCount: number): PmTableCell | null {
  if (rowCount <= 0 || colCount <= 0) return null;
  const row = Math.min(Math.max(pos.row, 0), rowCount - 1);
  const col = Math.min(Math.max(pos.col, 0), colCount - 1);
  switch (key) {
    case "ArrowUp":
      return { row: Math.max(row - 1, 0), col };
    case "ArrowDown":
      return { row: Math.min(row + 1, rowCount - 1), col };
    case "ArrowLeft":
      return { row, col: Math.max(col - 1, 0) };
    case "ArrowRight":
      return { row, col: Math.min(col + 1, colCount - 1) };
    case "Home":
      return { row, col: 0 };
    case "End":
      return { row, col: colCount - 1 };
    case "Tab":
      if (col < colCount - 1) return { row, col: col + 1 };
      return row < rowCount - 1 ? { row: row + 1, col: 0 } : null;
    case "Shift+Tab":
      if (col > 0) return { row, col: col - 1 };
      return row > 0 ? { row: row - 1, col: colCount - 1 } : null;
    default: {
      const never: never = key;
      return never;
    }
  }
}

/** Shift+클릭 범위 — 앞서 누른 줄(anchor)부터 이번 줄까지의 id(화면 순서). anchor 가 없으면 이번 줄 하나. */
export function pmTableRange(ids: readonly string[], anchorId: string | null, id: string): string[] {
  const a = anchorId === null ? -1 : ids.indexOf(anchorId);
  const b = ids.indexOf(id);
  if (b < 0) return [];
  if (a < 0) return [id];
  return ids.slice(Math.min(a, b), Math.max(a, b) + 1);
}

/** 예상 시간 입력 — 빈 칸 = 지우기(null), 숫자는 0 이상 정수 분. 숫자가 아니면 undefined(아무것도 바꾸지 않는다). */
export function pmParseEstimate(raw: string): number | null | undefined {
  const s = raw.trim();
  if (s === "") return null;
  const n = Number(s);
  return Number.isFinite(n) ? Math.max(0, Math.round(n)) : undefined;
}

// ───────────────────────── 일괄 변경 ─────────────────────────

/** 고른 작업들이 모두 가진 이름표 id — 일괄 고르기 메뉴의 체크 표시(순서는 첫 작업의 순서). */
export function pmCommonLabelIds(tasks: readonly PmTask[], field: "assignees" | "tags"): string[] {
  const first = tasks[0];
  if (!first) return [];
  const of = (t: PmTask) => (field === "tags" ? t.tagIds : t.assigneeIds);
  return of(first).filter((id) => tasks.every((t) => of(t).includes(id)));
}

/**
 * 담당자 · 태그 일괄 변경 — "고른 값으로 바꾸기"가 아니라 작업마다 add 를 더하고 remove 를 뺀다. 변경 계약은 값 전체를
 * 보내므로(`{ field: "tags", value: string[] }`) 결과가 같은 작업끼리 묶어 묶음마다 한 번 보낸다. 바뀔 게 없는 작업은 빠진다.
 * 기존 순서는 지키고 더한 것은 뒤에 붙인다.
 */
export function pmLabelBatches(
  tasks: readonly PmTask[],
  field: "assignees" | "tags",
  add: readonly string[],
  remove: readonly string[],
): { taskIds: string[]; value: string[] }[] {
  const out = new Map<string, { taskIds: string[]; value: string[] }>();
  for (const t of tasks) {
    const cur = field === "tags" ? t.tagIds : t.assigneeIds;
    const next = cur.filter((id) => !remove.includes(id));
    for (const id of add) if (!next.includes(id)) next.push(id);
    if (next.length === cur.length && next.every((id, i) => id === cur[i])) continue;
    const key = JSON.stringify(next);
    const batch = out.get(key) ?? { taskIds: [], value: next };
    batch.taskIds.push(t.id);
    out.set(key, batch);
  }
  return [...out.values()];
}

// ───────────────────────── CSV ─────────────────────────

/** CSV 의 화면 언어 부분 — 이 파일은 i18n 을 모르므로 화면이 넘긴다. */
export interface PmTableCsvLabels {
  headers: Record<PmTableCsvColumn, string>;
  priorityNames: Record<PmPriority, string>;
}

/**
 * 한 칸 — 스프레드시트가 수식으로 읽는 첫 글자(= + - @, 탭 · CR)면 앞에 ' 를 붙여 글자로 묶는다(CSV 수식 주입).
 * 그다음 RFC 4180: 쉼표 · 따옴표 · 줄바꿈이 있으면 따옴표로 감싸고 안의 따옴표는 두 번.
 */
export function pmCsvCell(value: string): string {
  const safe = /^[=+\-@\t\r]/.test(value) ? `'${value}` : value;
  // \x22 = 따옴표 — 정규식 안의 맨 따옴표를 e2e 66 의 한글 스캐너가 문자열 시작으로 읽어 뒤 주석을 UI 문구로 잡는다.
  return /[\x22,\r\n]/.test(safe) ? `"${safe.split('"').join('""')}"` : safe;
}

function pmLabelNames(labels: PmProject["tags"], ids: string[]): string {
  return ids.flatMap((id) => labels.find((l) => l.id === id)?.name ?? []).join(", ");
}

function pmCsvValue(project: PmProject, labels: PmTableCsvLabels, t: PmTask, col: PmTableCsvColumn): string {
  switch (col) {
    case "key":
      return `${project.key}-${t.seq}`;
    case "title":
      return t.title;
    case "status":
      return project.statuses.find((s) => s.id === t.statusId)?.name ?? "";
    case "priority":
      return t.priority === null ? "" : labels.priorityNames[t.priority];
    case "assignees":
      return pmLabelNames(project.members, t.assigneeIds);
    case "tags":
      return pmLabelNames(project.tags, t.tagIds);
    case "startDate":
      return t.startDate ?? "";
    case "dueDate":
      return t.dueDate ?? "";
    case "estimate":
      return t.estimateMin === null ? "" : String(t.estimateMin);
    case "updatedAt":
      return t.updatedAt;
    default: {
      const never: never = col;
      return never;
    }
  }
}

/**
 * 표 → CSV 글자. 열은 지금 보이는 것만(visible, 고정 순서). 첫 줄 머리, 줄바꿈 CRLF,
 * 맨 앞 UTF-8 BOM(Excel 이 BOM 없는 UTF-8 을 시스템 코드페이지로 읽어 한글이 깨진다).
 */
export function pmTableCsv(
  rows: readonly PmTask[],
  project: PmProject,
  labels: PmTableCsvLabels,
  visible: readonly PmTableColumn[],
): string {
  const cols = PM_TABLE_CSV_COLUMNS.filter((c) => visible.includes(c));
  const lines = [
    cols.map((c) => pmCsvCell(labels.headers[c])).join(","),
    ...rows.map((t) => cols.map((c) => pmCsvCell(pmCsvValue(project, labels, t, c))).join(",")),
  ];
  return `﻿${lines.join("\r\n")}\r\n`;
}
