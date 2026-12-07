import { CheckSquare, Flag, ListTree, MoreHorizontal, Plus } from "lucide-react";
import { useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { pmIsOverdue, pmShortDate, pmTodayLocal } from "../../lib/pm-dates";
import type { PmProject, PmTask, PmView } from "../../lib/pm-types";
import {
  pmBoardColumns,
  pmBoardDropTarget,
  pmBoardGroupBy,
  pmDropPlan,
  pmTaskIsDone,
  pmUnusedColor,
  type PmBoardCard,
  type PmBoardColumn,
  type PmDropTarget,
  type PmGroupBy,
} from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { DragGhost, type DragGhostHandle } from "../common/DragGhost";
import {
  menuAtElement,
  pmGroupDisplayName,
  PmGroupTitle,
  pmPointerDrag,
  pmPriorityClass,
  pmRunDropPlan,
  type PmMenuAt,
} from "./pm-fields";
import { PmAssigneeChips, PmTagChips } from "./pm-label-fields";
import { PmQuickAddField } from "./PmQuickAdd";
import { PM_PROJECT_COLORS } from "./PmSidebar";
import { PmStatusManageMenu } from "./PmStatusManage";
import { PmTaskContextMenu } from "./PmTaskRow";

/** 놓을 자리 표시 — taskId 카드의 위/아래, null 이면 열 맨 끝. line=false 면 정렬 중이라 열 테두리만. */
type PmBoardHint = { columnKey: string; taskId: string | null; lower: boolean; line: boolean };

/**
 * 보드 뷰 — 열 = 그룹(기본 상태), 카드 = 작업(설계 §4.3). 카드를 다른 열로 끌면 그룹 값이 바뀌고, 같은 열 안에서는
 * 수동 순서가 바뀐다(정렬이 켜져 있으면 순서는 정렬이 정한다 — pmDropPlan). 그룹 기준이 상태면 상태를 여기서 관리한다.
 */
export function PmBoardView({ project, view }: { project: PmProject; view: PmView }) {
  const msg = useMessages();
  const search = usePm((s) => s.search);
  const actions = usePmActions();
  const config = view.config;
  const today = pmTodayLocal();
  const columns = useMemo(() => pmBoardColumns(project, config, search, today), [project, config, search, today]);
  const groupBy = pmBoardGroupBy(config);
  const sorted = config.sort.length > 0;
  const ghostRef = useRef<DragGhostHandle>(null);
  const [hint, setHint] = useState<PmBoardHint | null>(null);
  const [draggingKey, setDraggingKey] = useState<string | null>(null);
  const [ctx, setCtx] = useState<{ at: PmMenuAt; task: PmTask } | null>(null);
  const [statusMenu, setStatusMenu] = useState<{ at: PmMenuAt; statusId: string } | null>(null);

  const startDrag = (e: React.PointerEvent, card: PmBoardCard, fromKey: string) => {
    let target: PmDropTarget | null = null;
    const label = `${project.key}-${card.task.seq} ${card.task.title}`;
    const clear = () => {
      ghostRef.current?.update(null);
      setHint(null);
      setDraggingKey(null);
    };
    pmPointerDrag(e, {
      onStart: () => setDraggingKey(card.key),
      onMove: (ev) => {
        const hit = document.elementFromPoint(ev.clientX, ev.clientY);
        const colEl = hit?.closest<HTMLElement>("[data-gpv='pm-board-column']");
        const columnKey = colEl?.dataset.pmGroupKey;
        target = null;
        let next: PmBoardHint | null = null;
        if (columnKey !== undefined) {
          const cardEl = hit?.closest<HTMLElement>("[data-pm-card-task-id]");
          const overId = cardEl?.dataset.pmCardTaskId ?? null;
          const r = cardEl?.getBoundingClientRect();
          const lower = r ? ev.clientY > r.top + r.height / 2 : false;
          target = pmBoardDropTarget(columns, project.tasks, card.task.id, columnKey, overId, lower);
          if (target) next = { columnKey, taskId: overId, lower, line: !sorted };
        }
        setHint((cur) =>
          cur?.columnKey === next?.columnKey && cur?.taskId === next?.taskId && cur?.lower === next?.lower ? cur : next,
        );
        const col = target ? columns.find((c) => c.group.key === target?.groupKey) : undefined;
        ghostRef.current?.update({
          x: ev.clientX,
          y: ev.clientY,
          label,
          dest: col ? pmGroupDisplayName(msg, col.group, groupBy) : null,
        });
      },
      onEnd: () => {
        clear();
        if (!target) return;
        pmRunDropPlan(actions, project.id, card.task.id, pmDropPlan(project, groupBy, sorted, card.task, fromKey, target));
      },
      onCancel: clear,
    });
  };

  const menuStatus = statusMenu ? project.statuses.find((s) => s.id === statusMenu.statusId) : undefined;
  return (
    <div data-gpv="pm-board" className="flex h-full gap-3 overflow-x-auto p-3">
      {columns.map((col, i) => (
        <PmBoardColumnView
          key={col.group.key}
          project={project}
          column={col}
          groupBy={groupBy}
          first={i === 0}
          today={today}
          hint={hint?.columnKey === col.group.key ? hint : null}
          draggingKey={draggingKey}
          onCardPointerDown={(e, card) => startDrag(e, card, col.group.key)}
          onCardMenu={(at, task) => setCtx({ at, task })}
          onStatusMenu={col.group.status ? (at) => setStatusMenu({ at, statusId: col.group.key }) : undefined}
        />
      ))}
      {groupBy === "status" && <PmAddStatusColumn project={project} />}
      <DragGhost ref={ghostRef} />
      {ctx && <PmTaskContextMenu project={project} task={ctx.task} at={ctx.at} onClose={() => setCtx(null)} />}
      {statusMenu && menuStatus && (
        <PmStatusManageMenu project={project} status={menuStatus} at={statusMenu.at} onClose={() => setStatusMenu(null)} />
      )}
    </div>
  );
}

function PmBoardColumnView({
  project,
  column,
  groupBy,
  first,
  today,
  hint,
  draggingKey,
  onCardPointerDown,
  onCardMenu,
  onStatusMenu,
}: {
  project: PmProject;
  column: PmBoardColumn;
  groupBy: PmGroupBy;
  first: boolean;
  today: string;
  hint: PmBoardHint | null;
  draggingKey: string | null;
  onCardPointerDown: (e: React.PointerEvent, card: PmBoardCard) => void;
  onCardMenu: (at: PmMenuAt, task: PmTask) => void;
  /** 상태 열이면 머리 우클릭 · ⋯ = 상태 관리 메뉴 */
  onStatusMenu?: (at: PmMenuAt) => void;
}) {
  const msg = useMessages();
  const { group, cards } = column;
  const name = pmGroupDisplayName(msg, group, groupBy);
  const lineAt = (taskId: string, lower: boolean) =>
    hint?.line === true && hint.taskId === taskId && hint.lower === lower;
  return (
    <div
      data-gpv="pm-board-column"
      data-pm-group-key={group.key}
      className={`flex h-full w-[280px] shrink-0 flex-col rounded-md border bg-panel ${hint ? "border-accent" : "border-edge"}`}
    >
      <div
        onContextMenu={
          onStatusMenu
            ? (e) => {
                e.preventDefault();
                onStatusMenu({ x: e.clientX, y: e.clientY });
              }
            : undefined
        }
        className="flex h-9 shrink-0 items-center gap-2 px-3 text-fg"
      >
        <PmGroupTitle group={group} groupBy={groupBy} />
        <span className="text-[12px] text-fg-dim">{cards.length}</span>
        <div className="flex-1" />
        {onStatusMenu && (
          <button
            onClick={(e) => onStatusMenu(menuAtElement(e.currentTarget))}
            title={msg.pm.board.columnMenu(name)}
            aria-label={msg.pm.board.columnMenu(name)}
            className="rounded p-0.5 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <MoreHorizontal size={14} />
          </button>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-1">
        {cards.map((card) => (
          <PmBoardCardView
            key={card.key}
            project={project}
            card={card}
            today={today}
            dragging={draggingKey === card.key}
            lineAbove={lineAt(card.task.id, false)}
            lineBelow={lineAt(card.task.id, true)}
            onPointerDown={(e) => onCardPointerDown(e, card)}
            onContextMenu={(at) => onCardMenu(at, card.task)}
          />
        ))}
        {hint?.line === true && hint.taskId === null && <div className="h-0.5 rounded bg-accent" />}
      </div>
      <div className="flex h-9 shrink-0 items-center border-t border-edge/50 px-2">
        <PmQuickAddField project={project} groupBy={groupBy} groupKey={group.key} first={first} />
      </div>
    </div>
  );
}

function PmBoardCardView({
  project,
  card,
  today,
  dragging,
  lineAbove,
  lineBelow,
  onPointerDown,
  onContextMenu,
}: {
  project: PmProject;
  card: PmBoardCard;
  today: string;
  dragging: boolean;
  lineAbove: boolean;
  lineBelow: boolean;
  onPointerDown: (e: React.PointerEvent) => void;
  onContextMenu: (at: PmMenuAt) => void;
}) {
  const msg = useMessages();
  const openTask = usePm((s) => s.openTask);
  const { task } = card;
  const isOpen = usePm((s) => s.openTaskId === task.id);
  const checkDone = task.checklist.filter((c) => c.done).length;
  const overdue = !pmTaskIsDone(project, task) && pmIsOverdue(task.dueDate, today);
  return (
    <div
      data-gpv="pm-board-card"
      data-pm-card-task-id={task.id}
      data-pm-task-id={task.id}
      role="button"
      tabIndex={0}
      onPointerDown={onPointerDown}
      onClick={() => openTask(task.id)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target === e.currentTarget) {
          e.preventDefault();
          openTask(task.id);
        }
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        onContextMenu({ x: e.clientX, y: e.clientY });
      }}
      className={`relative mb-2 cursor-pointer rounded-md border bg-base p-2.5 outline-none focus-visible:ring-1 focus-visible:ring-accent ${
        isOpen ? "border-accent" : "border-edge hover:border-fg-dim/50"
      } ${dragging ? "opacity-40" : ""}`}
    >
      {lineAbove && <div className="pointer-events-none absolute inset-x-0 -top-[5px] h-0.5 rounded bg-accent" />}
      {lineBelow && <div className="pointer-events-none absolute inset-x-0 -bottom-[5px] h-0.5 rounded bg-accent" />}
      <div className="flex items-center gap-1.5">
        <span className="font-mono text-[11px] text-fg-dim">
          {project.key}-{task.seq}
        </span>
        <div className="flex-1" />
        {task.priority && (
          <span title={`${msg.pm.fields.priority}: ${msg.pm.fields.priorityNames[task.priority]}`}>
            <Flag size={13} className={pmPriorityClass(task.priority)} fill="currentColor" />
          </span>
        )}
      </div>
      <div className="mt-1 line-clamp-3 break-words text-[13px] text-fg">{task.title}</div>
      {task.tagIds.length > 0 && (
        <div className="mt-1.5">
          <PmTagChips project={project} ids={task.tagIds} max={3} />
        </div>
      )}
      <div className="mt-1.5 flex items-center gap-2 text-[11px] text-fg-dim">
        {task.dueDate && (
          <span
            title={overdue ? `${msg.pm.fields.dueDate} — ${msg.pm.fields.overdue}` : msg.pm.fields.dueDate}
            className={overdue ? "text-danger" : ""}
          >
            {pmShortDate(task.dueDate, today)}
          </span>
        )}
        {card.childCount > 0 && (
          <span title={msg.pm.rows.subtaskCount(card.childDoneCount, card.childCount)} className="flex items-center gap-0.5">
            <ListTree size={12} />
            {card.childDoneCount}/{card.childCount}
          </span>
        )}
        {task.checklist.length > 0 && (
          <span title={msg.pm.board.checklistCount(checkDone, task.checklist.length)} className="flex items-center gap-0.5">
            <CheckSquare size={12} />
            {checkDone}/{task.checklist.length}
          </span>
        )}
        <div className="flex-1" />
        <PmAssigneeChips project={project} ids={task.assigneeIds} max={3} />
      </div>
    </div>
  );
}

/** 맨 끝 "+ 상태 추가" 열 — 새 상태는 진행 중 종류, 색은 아직 안 쓴 것. */
function PmAddStatusColumn({ project }: { project: PmProject }) {
  const msg = useMessages();
  const actions = usePmActions();
  const [open, setOpen] = useState(false);
  return (
    <div data-gpv="pm-status-add" className="w-[280px] shrink-0">
      {open ? (
        <input
          autoFocus
          placeholder={msg.pm.board.addStatusPlaceholder}
          aria-label={msg.pm.board.addStatus}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              setOpen(false);
            } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
              const name = e.currentTarget.value.trim();
              if (!name) return;
              const status = {
                id: crypto.randomUUID(),
                name,
                color: pmUnusedColor(PM_PROJECT_COLORS, project.statuses.map((s) => s.color)),
                kind: "active" as const,
              };
              void actions
                .updateProject(project.id, [
                  { field: "statuses", value: { statuses: [...project.statuses, status], remap: {} } },
                ])
                .then((ok) => {
                  if (ok) setOpen(false); // 실패 — 토스트가 떴고 입력은 남겨 다시 시도하게 한다
                });
            }
          }}
          onBlur={(e) => {
            if (!e.currentTarget.value.trim()) setOpen(false);
          }}
          className="h-9 w-full rounded-md border border-accent bg-raised px-2 text-[13px] text-fg outline-none"
        />
      ) : (
        <button
          onClick={() => setOpen(true)}
          className="flex h-9 w-full items-center gap-1.5 rounded-md border border-dashed border-edge px-3 text-[12px] text-fg-dim hover:bg-raised hover:text-fg"
        >
          <Plus size={13} /> {msg.pm.board.addStatus}
        </button>
      )}
    </div>
  );
}
