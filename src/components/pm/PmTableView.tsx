import { Check, CornerDownRight, Flag, Minus, Trash2, X } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc } from "../../lib/ipc";
import { pmShortDateTime, pmTodayLocal } from "../../lib/pm-dates";
import {
  pmCommonLabelIds,
  pmLabelBatches,
  pmParseEstimate,
  pmTableClampWidth,
  pmTableColumnWidth,
  pmTableCsv,
  pmTableEditable,
  pmTableIsOptionalColumn,
  pmTableMove,
  pmTableNextSort,
  pmTableRange,
  pmTableRows,
  pmTableSetColumnWidth,
  pmTableSortField,
  pmTableVisibleColumns,
  type PmTableCell,
  type PmTableColumn,
  type PmTableKey,
  type PmTableOptionalColumn,
  type PmTableViewColumns,
} from "../../lib/pm-table";
import type { PmProject, PmTask, PmTaskChange, PmView } from "../../lib/pm-types";
import { PM_PRIORITIES, pmTaskIsDone } from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { useUi } from "../../stores/ui";
import {
  menuAtElement,
  PmDateField,
  PmMenu,
  PmMenuItem,
  pmPointerDrag,
  PmPriorityPicker,
  pmPriorityClass,
  PmStatusBadge,
  PmStatusMenu,
  type PmMenuAt,
} from "./pm-fields";
import { PmAssigneeChips, PmLabelPicker, PmTagChips, type PmLabelKind } from "./pm-label-fields";
import { PmQuickAddField } from "./PmQuickAdd";
import { PmInlineTitle } from "./PmTaskRow";

/** 기본 열 폭(px). 제목만 남는 폭을 다 가진다 — 좁으면 표가 가로로 스크롤된다(제목 최소 TITLE_MIN_PX). */
const PM_TABLE_WIDTH: Record<Exclude<PmTableColumn, "title">, number> = {
  select: 32,
  index: 44,
  key: 76,
  status: 112,
  priority: 96,
  assignees: 104,
  tags: 140,
  startDate: 88,
  dueDate: 88,
  estimate: 80,
  updatedAt: 100,
};
const TITLE_MIN_PX = 240;
// ☐ · # · 번호 · 제목은 늘 맨 앞 넷이라 보이는 열에서도 제목 자리가 같다.
const TITLE_COL = 3;

/** 그릴 폭 — 끄는 중이면 미리보기, 아니면 저장된 폭, 없으면 기본 폭. 제목은 undefined(남는 폭). */
function pmTableColPx(
  col: PmTableColumn,
  columns: PmTableViewColumns,
  preview: { col: PmTableOptionalColumn; width: number } | null,
): number | undefined {
  if (col === "title") return undefined;
  if (!pmTableIsOptionalColumn(col)) return PM_TABLE_WIDTH[col];
  if (preview?.col === col) return preview.width;
  return pmTableColumnWidth(columns, col) ?? PM_TABLE_WIDTH[col];
}

type PmTablePopup =
  | { kind: "status"; at: PmMenuAt; taskIds: string[] }
  | { kind: "priority"; at: PmMenuAt; taskIds: string[] }
  | { kind: "labels"; at: PmMenuAt; taskIds: string[]; labelKind: PmLabelKind };

const pmLabelField = (kind: PmLabelKind) => (kind === "tags" ? "tags" : "assignees");

function pmTableKeyOf(key: string, shift: boolean): PmTableKey | null {
  switch (key) {
    case "ArrowUp":
    case "ArrowDown":
    case "ArrowLeft":
    case "ArrowRight":
    case "Home":
    case "End":
      return key;
    case "Tab":
      return shift ? "Shift+Tab" : "Tab";
    default:
      return null;
  }
}

/** 툴바 [내보내기] — 지금 보이는 줄을 CSV 로. 저장 대화상자 + 쓰기는 ERD 내보내기와 같은 커맨드(새 IPC 없음). */
export async function pmExportTableCsv(project: PmProject, view: PmView, search: string, msg: Messages): Promise<void> {
  const today = pmTodayLocal();
  const csv = pmTableCsv(
    pmTableRows(project, view.config, search, today),
    project,
    { headers: msg.pm.table.columns, priorityNames: msg.pm.fields.priorityNames },
    pmTableVisibleColumns(view.config.columns),
  );
  try {
    const path = await ipc.pmExportCsv(`${project.key}-${today}.csv`, csv);
    if (path) useUi.getState().pushToast("success", msg.pm.table.exported(path));
  } catch (e) {
    useUi.getState().pushToast("error", msg.pm.table.exportFailed(errorMessage(e)));
  }
}

/**
 * 표 뷰(설계 §4.3) — 그룹 없음, 하위 작업도 독립 줄, 셀 하나가 활성(방향키 · Tab 이동, Enter · F2 = 그 셀의 편집기).
 * 목록(PmRowsView)과 렌더러를 나누고 셀 부품(pm-fields · pm-label-fields)만 같이 쓴다 — 목록은 그룹 헤더 · 드래그 · 중첩에 맞춰져 있다.
 * 키보드 포커스는 <table> 하나가 갖고(aria-activedescendant) 셀 안 버튼은 마우스용이다.
 */
export function PmTableView({ project, view }: { project: PmProject; view: PmView }) {
  const msg = useMessages();
  const t = msg.pm.table;
  const actions = usePmActions();
  const search = usePm((s) => s.search);
  const openTask = usePm((s) => s.openTask);
  const today = pmTodayLocal();
  const config = view.config;
  const rows = useMemo(() => pmTableRows(project, config, search, today), [project, config, search, today]);
  const rowIds = useMemo(() => rows.map((r) => r.id), [rows]);
  const byId = useMemo(() => new Map(project.tasks.map((x) => [x.id, x])), [project.tasks]);
  const baseId = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const gridRef = useRef<HTMLTableElement>(null);
  const quickRef = useRef<HTMLDivElement>(null);
  // 칸은 번호가 아니라 열 이름으로 기억한다 — 열을 켜고 끄면 같은 번호가 다른 열을 가리킨다.
  const [active, setActive] = useState<{ row: number; field: PmTableColumn }>({ row: 0, field: "title" });
  const [editingTitle, setEditingTitle] = useState<string | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const anchor = useRef<string | null>(null);
  const [popup, setPopup] = useState<PmTablePopup | null>(null);
  const closePopup = () => setPopup(null);
  const visible = useMemo(() => pmTableVisibleColumns(config.columns), [config.columns]);
  // 열 폭 끌기의 미리보기 — 놓을 때 한 번만 저장한다(끄는 동안 매번 저장하면 파일 쓰기가 줄을 선다).
  const [resizePreview, setResizePreview] = useState<{ col: PmTableOptionalColumn; width: number } | null>(null);
  const colPx = (col: PmTableColumn) => pmTableColPx(col, config.columns, resizePreview);
  const tableMinPx = visible.reduce((sum, col) => sum + (colPx(col) ?? TITLE_MIN_PX), 0);

  const startResize = (col: PmTableOptionalColumn) => (e: React.PointerEvent<HTMLDivElement>) => {
    const sx = e.clientX;
    const start = colPx(col) ?? PM_TABLE_WIDTH[col];
    let last = start;
    pmPointerDrag(e, {
      onStart: () => setResizePreview({ col, width: start }),
      onMove: (ev) => {
        last = pmTableClampWidth(start + ev.clientX - sx);
        setResizePreview({ col, width: last });
      },
      onEnd: () => {
        setResizePreview(null);
        if (last === start) return;
        void actions.saveView(project.id, { ...view, config: { ...config, columns: pmTableSetColumnWidth(config.columns, col, last) } });
      },
      onCancel: () => setResizePreview(null),
    });
  };

  // 활성 열을 숨기면 늘 보이는 제목으로 간다.
  const activeCol = visible.indexOf(active.field);
  const act = rows.length === 0 ? null : { row: Math.min(active.row, rows.length - 1), col: activeCol >= 0 ? activeCol : TITLE_COL };
  const cellId = (row: number, col: number) => `${baseId}-c${row}-${col}`;
  const selectedTasks = rows.filter((r) => selected.has(r.id));
  const allSelected = rows.length > 0 && selectedTasks.length === rows.length;
  const tasksOf = (ids: string[]) => ids.flatMap((id) => byId.get(id) ?? []);
  const change = (ids: string[], c: PmTaskChange) => void actions.changeTasks(project.id, ids, [c]);

  const applyLabels = async (ids: string[], kind: PmLabelKind, next: string[]) => {
    const field = pmLabelField(kind);
    const tasks = tasksOf(ids);
    const cur = pmCommonLabelIds(tasks, field);
    const add = next.filter((id) => !cur.includes(id));
    const remove = cur.filter((id) => !next.includes(id));
    // 묶음마다 한 번 — 차례로 보내야 앞 응답이 뒤 낙관적 사본을 덮지 않는다.
    for (const b of pmLabelBatches(tasks, field, add, remove)) {
      const c: PmTaskChange = field === "tags" ? { field: "tags", value: b.value } : { field: "assignees", value: b.value };
      await actions.changeTasks(project.id, b.taskIds, [c]);
    }
  };

  const toggleRow = (id: string, shift: boolean) => {
    const range = shift ? pmTableRange(rowIds, anchor.current, id) : [];
    setSelected((cur) => {
      const next = new Set(cur);
      if (range.length > 0) for (const x of range) next.add(x);
      else if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
    anchor.current = id;
  };

  /** Enter · F2 · Space — 제목은 인라인 입력, 고르기 칸은 체크, 그 밖은 셀 안 버튼(편집기 · 상세 열기)을 누른다. */
  const activate = (cell: PmTableCell, key: string): boolean => {
    const task = rows[cell.row];
    const col = visible[cell.col];
    if (!task || !col) return false;
    if (col === "select") {
      if (key !== " " && key !== "Enter") return false;
      toggleRow(task.id, false);
      return true;
    }
    if (key === " ") return false;
    if (col === "title") {
      setEditingTitle(task.id);
      return true;
    }
    if (!pmTableEditable(col) && col !== "key") return false;
    document.getElementById(cellId(cell.row, cell.col))?.querySelector("button")?.click();
    return true;
  };

  /** 키 하나 — 처리했으면 true(호출자가 기본 동작을 막는다). onGrid = 포커스가 표 자체(셀 안 버튼이 아니다). */
  const handleKey = (key: string, shift: boolean, onGrid: boolean): boolean => {
    if (act === null) return false;
    const move = pmTableKeyOf(key, shift);
    if (move) {
      const next = pmTableMove(act, move, rows.length, visible.length);
      if (next === null) {
        // 마지막 셀의 Tab: 표 바로 뒤가 아니라 표 안의 첫 버튼으로 가 버린다(DOM 순서) — 빠른 추가로 보낸다.
        if (move !== "Tab") return false;
        quickRef.current?.querySelector<HTMLElement>("button, input")?.focus();
        return true;
      }
      setActive({ row: next.row, field: visible[next.col] ?? "title" });
      gridRef.current?.focus({ preventScroll: true });
      return true;
    }
    if (!onGrid || (key !== "Enter" && key !== "F2" && key !== " ")) return false;
    return activate(act, key);
  };
  const handleKeyRef = useRef(handleKey);
  handleKeyRef.current = handleKey;

  // 메뉴 항목 · 날짜 입력이 닫히며 사라지면 포커스가 body 로 떨어진다(사라진 요소는 blur 를 믿을 수 없다).
  // 마지막 포커스가 이 표 영역이었으면 body 에 온 키를 표가 받는다 — 편집 뒤 마우스 없이 계속 움직이게.
  useEffect(() => {
    let lastInside = false;
    const onFocusIn = (e: FocusEvent) => {
      lastInside = e.target instanceof Node && rootRef.current?.contains(e.target) === true;
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || !lastInside || document.activeElement !== document.body) return;
      if (e.ctrlKey || e.altKey || e.metaKey || e.isComposing) return;
      const ui = useUi.getState();
      if (ui.confirm || ui.prompt || usePm.getState().openTaskId !== null) return;
      if (document.querySelector('[role="menu"]')) return;
      if (handleKeyRef.current(e.key, e.shiftKey, true)) e.preventDefault();
    };
    window.addEventListener("focusin", onFocusIn);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("focusin", onFocusIn);
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  const activeCellId = act ? cellId(act.row, act.col) : undefined;
  useEffect(() => {
    if (activeCellId) document.getElementById(activeCellId)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [activeCellId]);

  const removeSelected = () => {
    const ids = selectedTasks.map((x) => x.id);
    useUi.getState().askConfirm({
      title: t.bulkDeleteTitle,
      message: t.bulkDeleteMessage(ids.length),
      confirmLabel: t.bulkDeleteConfirm,
      danger: true,
      onConfirm: () => {
        const pm = usePm.getState();
        if (pm.openTaskId !== null && ids.includes(pm.openTaskId)) pm.openTask(null);
        setSelected(new Set());
        void actions.deleteTasks(project.id, ids);
      },
    });
  };

  const renderCell = (task: PmTask, col: PmTableColumn, row: number): React.ReactNode => {
    const key = `${project.key}-${task.seq}`;
    switch (col) {
      case "select":
        return (
          <PmTableCheck
            checked={selected.has(task.id)}
            label={t.selectRow(key)}
            onClick={(shift) => toggleRow(task.id, shift)}
          />
        );
      case "index":
        return <span className="block text-right text-[11px] text-fg-dim">{row + 1}</span>;
      case "key":
        return (
          <button
            tabIndex={-1}
            onClick={() => openTask(task.id)}
            title={t.openHint}
            className="truncate font-mono text-[11px] text-fg-dim hover:text-accent hover:underline"
          >
            {key}
          </button>
        );
      case "title": {
        if (editingTitle === task.id)
          return (
            <PmInlineTitle
              initial={task.title}
              className="h-6 w-full rounded border border-accent bg-raised px-1.5 text-[13px] text-fg outline-none"
              onDone={(next) => {
                setEditingTitle(null);
                if (next !== null && next !== task.title) change([task.id], { field: "title", value: next });
              }}
            />
          );
        const parent = task.parentId === null ? undefined : byId.get(task.parentId);
        return (
          <span className="flex min-w-0 items-center gap-1">
            {parent && (
              <span title={t.subtaskOf(`${project.key}-${parent.seq}`)} className="shrink-0 text-fg-dim">
                <CornerDownRight size={12} />
              </span>
            )}
            <span title={task.title} className="truncate text-[13px] text-fg">{task.title}</span>
          </span>
        );
      }
      case "status": {
        const status = project.statuses.find((s) => s.id === task.statusId);
        return (
          <button
            tabIndex={-1}
            onClick={(e) => setPopup({ kind: "status", at: menuAtElement(e.currentTarget), taskIds: [task.id] })}
            aria-label={`${msg.pm.rows.changeStatus}: ${status?.name ?? ""}`}
            className="flex w-full min-w-0 items-center rounded py-0.5 hover:bg-raised"
          >
            {status ? <PmStatusBadge status={status} /> : <PmTableEmpty />}
          </button>
        );
      }
      case "priority":
        return <PmPriorityPicker value={task.priority} withLabel onChange={(p) => change([task.id], { field: "priority", value: p })} />;
      case "assignees":
      case "tags": {
        const labelKind: PmLabelKind = col === "tags" ? "tags" : "members";
        const ids = col === "tags" ? task.tagIds : task.assigneeIds;
        return (
          <button
            tabIndex={-1}
            onClick={(e) => setPopup({ kind: "labels", at: menuAtElement(e.currentTarget), taskIds: [task.id], labelKind })}
            aria-label={col === "tags" ? msg.pm.labels.tags : msg.pm.labels.assignee}
            className="flex w-full min-w-0 items-center overflow-hidden rounded py-0.5 hover:bg-raised"
          >
            {ids.length === 0 ? (
              <PmTableEmpty />
            ) : col === "tags" ? (
              <PmTagChips project={project} ids={ids} max={2} />
            ) : (
              <PmAssigneeChips project={project} ids={ids} max={3} />
            )}
          </button>
        );
      }
      case "startDate":
      case "dueDate":
        return (
          <PmDateField
            value={col === "dueDate" ? task.dueDate : task.startDate}
            today={today}
            label={msg.pm.fields[col]}
            warnOverdue={col === "dueDate" && !pmTaskIsDone(project, task)}
            onChange={(v) => change([task.id], col === "dueDate" ? { field: "dueDate", value: v } : { field: "startDate", value: v })}
            className="w-full"
          />
        );
      case "estimate":
        return <PmTableEstimate value={task.estimateMin} onChange={(v) => change([task.id], { field: "estimateMin", value: v })} />;
      case "updatedAt":
        return <span className="block truncate text-[11px] text-fg-dim">{pmShortDateTime(task.updatedAt)}</span>;
      default: {
        const never: never = col;
        return never;
      }
    }
  };

  const sort = config.sort[0];
  const popupTasks = popup ? tasksOf(popup.taskIds) : [];
  const commonStatus = popupTasks.every((x) => x.statusId === popupTasks[0]?.statusId) ? (popupTasks[0]?.statusId ?? "") : "";
  const commonPriority = popupTasks.every((x) => x.priority === popupTasks[0]?.priority) ? popupTasks[0]?.priority : undefined;
  const commonDue = selectedTasks.every((x) => x.dueDate === selectedTasks[0]?.dueDate) ? (selectedTasks[0]?.dueDate ?? null) : null;
  const bulkIds = selectedTasks.map((x) => x.id);
  const openBulk = (make: (at: PmMenuAt) => PmTablePopup) => (e: React.MouseEvent<HTMLElement>) =>
    setPopup(make(menuAtElement(e.currentTarget)));

  return (
    <div ref={rootRef} className="flex h-full min-h-0 flex-col">
      {selectedTasks.length > 0 && (
        <div data-gpv="pm-table-bulk" className="flex h-9 shrink-0 items-center gap-1 border-b border-edge bg-panel px-3 text-[12px]">
          <span className="mr-2 font-semibold text-fg">{t.selectedCount(selectedTasks.length)}</span>
          <PmBulkButton data-gpv="pm-table-bulk-status" onClick={openBulk((at) => ({ kind: "status", at, taskIds: bulkIds }))}>
            {msg.pm.fields.status}
          </PmBulkButton>
          <PmBulkButton onClick={openBulk((at) => ({ kind: "priority", at, taskIds: bulkIds }))}>
            <Flag size={13} /> {msg.pm.fields.priority}
          </PmBulkButton>
          <span className="flex items-center gap-1 px-2 text-fg-muted">
            {msg.pm.fields.dueDate}
            <PmDateField
              value={commonDue}
              today={today}
              label={msg.pm.fields.dueDate}
              warnOverdue={selectedTasks.some((x) => !pmTaskIsDone(project, x))}
              onChange={(v) => change(bulkIds, { field: "dueDate", value: v })}
            />
          </span>
          <PmBulkButton
            title={t.bulkLabelsHint}
            onClick={openBulk((at) => ({ kind: "labels", at, taskIds: bulkIds, labelKind: "members" }))}
          >
            {msg.pm.labels.assignee}
          </PmBulkButton>
          <PmBulkButton
            title={t.bulkLabelsHint}
            onClick={openBulk((at) => ({ kind: "labels", at, taskIds: bulkIds, labelKind: "tags" }))}
          >
            {msg.pm.labels.tags}
          </PmBulkButton>
          <PmBulkButton danger onClick={removeSelected}>
            <Trash2 size={13} /> {t.bulkDelete}
          </PmBulkButton>
          <div className="flex-1" />
          <PmBulkButton onClick={() => setSelected(new Set())}>
            <X size={13} /> {t.clearSelection}
          </PmBulkButton>
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-auto pb-6">
        <table
          ref={gridRef}
          data-gpv="pm-table"
          role="grid"
          tabIndex={0}
          aria-label={view.name}
          aria-description={t.gridHint}
          aria-activedescendant={activeCellId}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.ctrlKey || e.altKey || e.metaKey) return;
            const target = e.target;
            if (target instanceof HTMLElement && target !== e.currentTarget && target.closest('[role="menu"], input, textarea'))
              return;
            if (handleKey(e.key, e.shiftKey, target === e.currentTarget)) e.preventDefault();
          }}
          className="w-full table-fixed border-separate border-spacing-0 text-[12px] outline-none"
          style={{ minWidth: tableMinPx }}
        >
          <colgroup>
            {visible.map((col) => {
              const px = colPx(col);
              return <col key={col} style={px === undefined ? undefined : { width: px }} />;
            })}
          </colgroup>
          <thead>
            <tr>
              {visible.map((col) => {
                const field = pmTableSortField(col);
                const dir = field !== null && sort?.field === field ? sort.dir : null;
                return (
                  <th
                    key={col}
                    scope="col"
                    data-pm-field={col}
                    aria-sort={dir === "asc" ? "ascending" : dir === "desc" ? "descending" : undefined}
                    className="sticky top-0 z-[1] h-8 border-r border-b border-edge bg-base px-1.5 text-left text-[11px] font-semibold text-fg-dim"
                  >
                    {col === "select" ? (
                      <PmTableCheck
                        checked={allSelected}
                        partial={!allSelected && selectedTasks.length > 0}
                        label={t.selectAll}
                        onClick={() => setSelected(allSelected ? new Set() : new Set(rowIds))}
                      />
                    ) : field === null ? (
                      <span className="block text-right">{t.columns[col]}</span>
                    ) : (
                      <button
                        tabIndex={-1}
                        onClick={() => void actions.saveView(project.id, { ...view, config: { ...config, sort: pmTableNextSort(config.sort, field) } })}
                        title={t.sortHint}
                        className={`flex w-full min-w-0 items-center gap-1 text-left hover:text-fg ${dir ? "text-accent" : ""}`}
                      >
                        <span className="truncate">{t.columns[col]}</span>
                        {dir && <span>{dir === "desc" ? "↓" : "↑"}</span>}
                      </button>
                    )}
                    {/* 정렬 버튼의 형제라 그냥 눌러도 정렬되지 않고, 끈 뒤의 click 은 pmPointerDrag 가 삼킨다. 폭 초기화는 [열] 메뉴. */}
                    {pmTableIsOptionalColumn(col) && (
                      <div
                        data-gpv="pm-table-col-resize"
                        data-pm-field={col}
                        aria-hidden
                        title={t.resizeHint}
                        onPointerDown={startResize(col)}
                        className="absolute top-0 right-0 h-full w-1.5 cursor-col-resize hover:bg-accent/50"
                      />
                    )}
                  </th>
                );
              })}
            </tr>
          </thead>
          <tbody>
            {rows.map((task, r) => {
              const sel = selected.has(task.id);
              return (
                <tr
                  key={task.id}
                  data-gpv="pm-table-row"
                  data-pm-task-id={task.id}
                  aria-selected={sel}
                  className={sel ? "bg-selection" : "hover:bg-raised/60"}
                >
                  {visible.map((col, c) => (
                    <td
                      key={col}
                      id={cellId(r, c)}
                      role="gridcell"
                      data-gpv="pm-table-cell"
                      data-pm-field={col}
                      onMouseDown={() => setActive({ row: r, field: col })}
                      onDoubleClick={col === "title" ? () => setEditingTitle(task.id) : undefined}
                      className={`h-8 scroll-mt-8 overflow-hidden border-r border-b border-edge/50 px-1.5 ${
                        act?.row === r && act.col === c ? "ring-1 ring-accent ring-inset" : ""
                      }`}
                    >
                      {renderCell(task, col, r)}
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
        <div
          ref={quickRef}
          className="flex h-8 items-center border-b border-edge/50 px-3"
          style={{ minWidth: tableMinPx }}
        >
          <PmQuickAddField project={project} groupBy={null} groupKey={null} first />
        </div>
      </div>

      {popup?.kind === "status" && (
        <PmStatusMenu
          statuses={project.statuses}
          current={commonStatus}
          at={popup.at}
          onClose={closePopup}
          onPick={(id) => change(popup.taskIds, { field: "status", value: id })}
        />
      )}
      {popup?.kind === "priority" && (
        <PmMenu at={popup.at} onClose={closePopup}>
          {[...PM_PRIORITIES, null].map((p) => (
            <PmMenuItem
              key={p ?? "none"}
              active={p === commonPriority}
              onClick={() => {
                closePopup();
                change(popup.taskIds, { field: "priority", value: p });
              }}
            >
              <Flag size={13} className={pmPriorityClass(p)} fill={p ? "currentColor" : "none"} />
              {p ? msg.pm.fields.priorityNames[p] : msg.pm.fields.noPriority}
            </PmMenuItem>
          ))}
        </PmMenu>
      )}
      {popup?.kind === "labels" && (
        <PmLabelPicker
          kind={popup.labelKind}
          project={project}
          value={pmCommonLabelIds(popupTasks, pmLabelField(popup.labelKind))}
          onChange={(next) => void applyLabels(popup.taskIds, popup.labelKind, next)}
          at={popup.at}
          onClose={closePopup}
        />
      )}
    </div>
  );
}

function PmTableEmpty() {
  return <Minus size={12} className="text-fg-dim/50" />;
}

/** 체크 칸 — 목록 · 필터 메뉴의 체크 모양과 같다. partial = 일부만 고름(머리 칸). */
function PmTableCheck({
  checked,
  partial,
  label,
  onClick,
}: {
  checked: boolean;
  partial?: boolean;
  label: string;
  onClick: (shift: boolean) => void;
}) {
  return (
    <button
      tabIndex={-1}
      role="checkbox"
      aria-checked={partial ? "mixed" : checked}
      aria-label={label}
      title={label}
      onClick={(e) => onClick(e.shiftKey)}
      className="flex w-full items-center justify-center"
    >
      <span
        className={`flex size-3.5 items-center justify-center rounded-sm border ${
          checked || partial ? "border-accent bg-accent text-on-accent" : "border-edge"
        }`}
      >
        {checked ? <Check size={10} strokeWidth={3} /> : partial ? <Minus size={10} strokeWidth={3} /> : null}
      </span>
    </button>
  );
}

function PmBulkButton({
  onClick,
  danger,
  title,
  children,
  "data-gpv": dataGpv,
}: {
  onClick: (e: React.MouseEvent<HTMLElement>) => void;
  danger?: boolean;
  title?: string;
  children: React.ReactNode;
  "data-gpv"?: string;
}) {
  return (
    <button
      data-gpv={dataGpv}
      onClick={onClick}
      title={title}
      className={`flex items-center gap-1 rounded px-2 py-1 hover:bg-raised ${
        danger ? "text-danger" : "text-fg-muted hover:text-fg"
      }`}
    >
      {children}
    </button>
  );
}

/** 예상 시간 칸 — 평소엔 "90분", 누르면 숫자 입력. Enter · 포커스 이탈 = 저장, Esc = 취소(전파를 끊어 모달이 닫히지 않게). */
function PmTableEstimate({ value, onChange }: { value: number | null; onChange: (v: number | null) => void }) {
  const msg = useMessages();
  const [editing, setEditing] = useState(false);
  const cancelled = useRef(false);
  if (editing)
    return (
      <input
        autoFocus
        type="number"
        min={0}
        step={15}
        defaultValue={value ?? ""}
        aria-label={msg.pm.fields.estimate}
        onFocus={(e) => {
          cancelled.current = false;
          e.currentTarget.select();
        }}
        onKeyDown={(e) => {
          if (e.key !== "Escape" && e.key !== "Enter") return;
          e.preventDefault();
          e.stopPropagation();
          cancelled.current = e.key === "Escape";
          e.currentTarget.blur();
        }}
        onBlur={(e) => {
          setEditing(false);
          if (cancelled.current) return;
          const v = pmParseEstimate(e.currentTarget.value);
          if (v !== undefined && v !== value) onChange(v);
        }}
        className="h-6 w-full rounded border border-accent bg-raised px-1 text-right text-[12px] text-fg outline-none"
      />
    );
  return (
    <button
      tabIndex={-1}
      onClick={() => setEditing(true)}
      aria-label={value === null ? msg.pm.fields.estimate : `${msg.pm.fields.estimate}: ${value}${msg.pm.fields.estimateUnit}`}
      className="flex w-full justify-end rounded px-1 py-0.5 text-[12px] text-fg-muted hover:bg-raised"
    >
      {value === null ? <PmTableEmpty /> : `${value}${msg.pm.fields.estimateUnit}`}
    </button>
  );
}
