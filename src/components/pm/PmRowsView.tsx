import { ChevronDown, ChevronRight, Plus } from "lucide-react";
import { useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { pmTodayLocal } from "../../lib/pm-dates";
import type { PmProject, PmStatus } from "../../lib/pm-types";
import { pmNextTaskId, pmRowDropTarget, pmRowsLayout, type PmTaskRow } from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { DragGhost, type DragGhostHandle } from "../common/DragGhost";
import { PmStatusDot, pmSetDragSelecting, pmSwallowNextClick } from "./pm-fields";
import { PmTaskRowView, type PmRowDropLine } from "./PmTaskRow";

const DRAG_THRESHOLD_PX = 4;

/**
 * 목록 뷰 — 상태 그룹 · 행 · 빠른 추가(설계 §4.3). 줄 배열은 순수 함수 `pmRowsLayout` 이 만든다.
 * 행이 수천 개가 되면 DB 결과 표처럼 보이는 행만 그린다(설계 §6.2) — 1단계는 통째로 그린다(재어 보고 붙인다).
 */
export function PmRowsView({ project, showDone }: { project: PmProject; showDone: boolean }) {
  const collapsed = usePm((s) => s.collapsedGroups);
  const expanded = usePm((s) => s.expandedTasks);
  const actions = usePmActions();
  const rows = useMemo(
    () =>
      pmRowsLayout(project, {
        collapsedGroups: new Set(Object.keys(collapsed)),
        expandedTasks: new Set(Object.keys(expanded)),
        showDone,
      }),
    [project, collapsed, expanded, showDone],
  );
  const today = pmTodayLocal();
  const ghostRef = useRef<DragGhostHandle>(null);
  const [drop, setDrop] = useState<{ index: number; line: PmRowDropLine } | null>(null);
  const [draggingId, setDraggingId] = useState<string | null>(null);

  const startDrag = (e: React.PointerEvent, row: PmTaskRow) => {
    if (e.button !== 0) return;
    if (e.target instanceof HTMLElement && e.target.closest("input, textarea")) return;
    const sx = e.clientX;
    const sy = e.clientY;
    let active = false;
    let target: ReturnType<typeof pmRowDropTarget> = null;
    const statusName = (id: string) => project.statuses.find((s) => s.id === id)?.name ?? "";
    const label = `${project.key}-${row.task.seq} ${row.task.title}`;
    const onMove = (ev: PointerEvent) => {
      if (!active) {
        if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < DRAG_THRESHOLD_PX) return;
        active = true;
        setDraggingId(row.task.id);
        pmSetDragSelecting(true);
      }
      const el = document.elementFromPoint(ev.clientX, ev.clientY)?.closest<HTMLElement>("[data-pm-row-index]");
      target = null;
      let hint: { index: number; line: PmRowDropLine } | null = null;
      if (el) {
        const index = Number(el.dataset.pmRowIndex);
        const r = el.getBoundingClientRect();
        const lower = ev.clientY > r.top + r.height / 2;
        target = pmRowDropTarget(rows, project.tasks, row, index, lower);
        if (target) hint = { index, line: rows[index]?.kind === "task" ? (lower ? "below" : "above") : "inside" };
      }
      setDrop((cur) => (cur?.index === hint?.index && cur?.line === hint?.line ? cur : hint));
      ghostRef.current?.update({
        x: ev.clientX,
        y: ev.clientY,
        label,
        dest: target ? statusName(target.statusId) : null,
      });
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      if (!active) return;
      pmSetDragSelecting(false);
      pmSwallowNextClick();
      ghostRef.current?.update(null);
      setDrop(null);
      setDraggingId(null);
      if (!target) return;
      const statusChanged = target.statusId !== row.task.statusId;
      const sameSpot = target.beforeId === pmNextTaskId(project.tasks, row.task.id, new Set([row.task.id]));
      if (sameSpot && !statusChanged) return;
      void actions.moveTasks(
        project.id,
        [row.task.id],
        target.beforeId,
        statusChanged ? [{ field: "status", value: target.statusId }] : [],
      );
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  return (
    <div data-gpv="pm-rows" className="h-full overflow-y-auto pb-6">
      {rows.map((r, i) => {
        const line = drop?.index === i ? drop.line : null;
        switch (r.kind) {
          case "group":
            return <PmGroupHeader key={r.key} index={i} status={r.status} count={r.count} collapsed={r.collapsed} dropInside={line !== null} />;
          case "task":
            return (
              <PmTaskRowView
                key={r.key}
                index={i}
                row={r}
                project={project}
                today={today}
                dropLine={line}
                dragging={draggingId === r.task.id}
                onPointerDown={(e) => startDrag(e, r)}
              />
            );
          case "quickAdd":
            return <PmQuickAdd key={r.key} index={i} projectId={project.id} statusId={r.statusId} dropInside={line !== null} />;
          default: {
            const never: never = r;
            return never;
          }
        }
      })}
      <DragGhost ref={ghostRef} />
    </div>
  );
}

function PmGroupHeader({
  index,
  status,
  count,
  collapsed,
  dropInside,
}: {
  index: number;
  status: PmStatus;
  count: number;
  collapsed: boolean;
  dropInside: boolean;
}) {
  const msg = useMessages();
  const toggleGroup = usePm((s) => s.toggleGroup);
  return (
    <div
      data-gpv="pm-group-header"
      data-pm-row-index={index}
      className={`sticky top-0 z-[1] flex h-9 items-center gap-2 border-b border-edge bg-base px-3 ${
        dropInside ? "ring-1 ring-inset ring-accent" : ""
      }`}
    >
      <button
        onClick={() => toggleGroup(status.id)}
        title={msg.pm.rows.groupToggle(status.name)}
        aria-label={msg.pm.rows.groupToggle(status.name)}
        aria-expanded={!collapsed}
        className="flex items-center gap-2 rounded px-1 py-0.5 hover:bg-raised"
      >
        {collapsed ? <ChevronRight size={14} className="text-fg-dim" /> : <ChevronDown size={14} className="text-fg-dim" />}
        <PmStatusDot status={status} size={12} />
        <span className="text-[12px] font-semibold uppercase tracking-wide" style={{ color: status.color }}>
          {status.name}
        </span>
      </button>
      <span className="text-[12px] text-fg-dim">{count}</span>
    </div>
  );
}

/** 그룹 맨 아래 빠른 추가 — Enter 로 추가하고 입력에 포커스를 남긴다(연달아 치기), Esc 로 취소. */
function PmQuickAdd({
  index,
  projectId,
  statusId,
  dropInside,
}: {
  index: number;
  projectId: string;
  statusId: string;
  dropInside: boolean;
}) {
  const msg = useMessages();
  const actions = usePmActions();
  const [open, setOpen] = useState(false);
  return (
    <div
      data-gpv="pm-quick-add"
      data-pm-row-index={index}
      className={`flex h-8 items-center border-b border-edge/50 pl-9 pr-3 ${dropInside ? "ring-1 ring-inset ring-accent" : ""}`}
    >
      {open ? (
        <input
          autoFocus
          placeholder={msg.pm.rows.quickAddPlaceholder}
          aria-label={msg.pm.rows.quickAdd}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              setOpen(false);
            } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
              const title = e.currentTarget.value.trim();
              if (!title) return;
              e.currentTarget.value = "";
              void actions.createTask(projectId, { id: crypto.randomUUID(), title, parentId: null, statusId });
            }
          }}
          onBlur={(e) => {
            if (!e.currentTarget.value.trim()) setOpen(false);
          }}
          className="h-6 min-w-0 flex-1 rounded border border-accent bg-raised px-2 text-[13px] text-fg outline-none"
        />
      ) : (
        <button
          onClick={() => setOpen(true)}
          className="flex h-full flex-1 items-center gap-1.5 rounded px-1 text-left text-[12px] text-fg-dim hover:bg-raised hover:text-fg"
        >
          <Plus size={13} /> {msg.pm.rows.quickAdd}
        </button>
      )}
    </div>
  );
}
