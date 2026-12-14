import { ChevronDown, ChevronRight, ListTree, Plus, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { PmProject, PmTask } from "../../lib/pm-types";
import type { PmTaskRow } from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { useUi } from "../../stores/ui";
import {
  menuAtElement,
  PmDateField,
  PmMenu,
  PmMenuItem,
  PmPriorityPicker,
  PmStatusBadge,
  PmStatusDot,
  PmStatusMenu,
  type PmMenuAt,
} from "./pm-fields";
import { PmAssigneeChips, PmTagChips } from "./pm-label-fields";

export type PmRowDropLine = "above" | "below" | "inside";

/** 제목 한 번 클릭 = 상세, 두 번 = 제목 고치기. 첫 클릭을 이만큼 미뤄 두 번째가 오는지 본다 —
 *  바로 열면 상세 패널이 행을 덮어 두 번째 클릭이 패널에 떨어진다. */
const DOUBLE_CLICK_WAIT_MS = 220;

/** 하위 작업 한 단계 들여쓰기 */
const INDENT_PX = 20;

export function PmTaskRowView({
  index,
  row,
  project,
  today,
  dropLine,
  dragging,
  onPointerDown,
}: {
  index: number;
  row: PmTaskRow;
  project: PmProject;
  today: string;
  dropLine: PmRowDropLine | null;
  dragging: boolean;
  onPointerDown: (e: React.PointerEvent) => void;
}) {
  const msg = useMessages();
  const actions = usePmActions();
  const openTask = usePm((s) => s.openTask);
  const isOpen = usePm((s) => s.openTaskId === row.task.id);
  const setTaskExpanded = usePm((s) => s.setTaskExpanded);
  const [editing, setEditing] = useState(false);
  const [statusAt, setStatusAt] = useState<PmMenuAt | null>(null);
  const [ctxAt, setCtxAt] = useState<PmMenuAt | null>(null);
  const clickTimer = useRef<number | null>(null);
  useEffect(() => () => window.clearTimeout(clickTimer.current ?? undefined), []);
  const { task } = row;
  const change = (c: Parameters<typeof actions.changeTasks>[2][number]) =>
    void actions.changeTasks(project.id, [task.id], [c]);

  return (
    <div
      data-gpv="pm-task-row"
      data-pm-row-index={index}
      data-pm-task-id={task.id}
      tabIndex={0}
      onPointerDown={onPointerDown}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "F2") {
          e.preventDefault();
          setEditing(true);
        } else if (e.key === "Enter") {
          e.preventDefault();
          openTask(task.id);
        }
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        setCtxAt({ x: e.clientX, y: e.clientY });
      }}
      className={`group relative flex h-8 items-center gap-1.5 border-b border-edge/50 pr-3 outline-none focus-visible:bg-raised ${
        isOpen ? "bg-selection" : "hover:bg-raised/60"
      } ${dragging ? "opacity-40" : ""}`}
      style={{ paddingLeft: 12 + row.depth * INDENT_PX }}
    >
      {dropLine === "above" && <div className="pointer-events-none absolute inset-x-0 -top-px h-0.5 bg-accent" />}
      {dropLine === "below" && <div className="pointer-events-none absolute inset-x-0 -bottom-px h-0.5 bg-accent" />}

      {row.expandable ? (
        <button
          onClick={() => setTaskExpanded(task.id, !row.expanded)}
          title={row.expanded ? msg.pm.rows.collapse : msg.pm.rows.expand}
          aria-label={row.expanded ? msg.pm.rows.collapse : msg.pm.rows.expand}
          aria-expanded={row.expanded}
          className="shrink-0 rounded text-fg-dim hover:bg-raised hover:text-fg"
        >
          {row.expanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
        </button>
      ) : (
        <span className="w-3.5 shrink-0" />
      )}
      <button
        onClick={(e) => setStatusAt(menuAtElement(e.currentTarget))}
        title={`${msg.pm.rows.changeStatus}: ${row.status?.name ?? ""}`}
        aria-label={`${msg.pm.rows.changeStatus}: ${row.status?.name ?? ""}`}
        className="flex shrink-0 items-center rounded p-0.5 hover:bg-raised"
      >
        <PmStatusDot status={row.status} />
      </button>
      <span className="w-14 shrink-0 truncate font-mono text-[11px] text-fg-dim">
        {project.key}-{task.seq}
      </span>

      {editing ? (
        <PmInlineTitle
          initial={task.title}
          onDone={(next) => {
            setEditing(false);
            if (next !== null && next !== task.title) change({ field: "title", value: next });
          }}
        />
      ) : (
        <button
          onClick={() => {
            window.clearTimeout(clickTimer.current ?? undefined);
            clickTimer.current = window.setTimeout(() => openTask(task.id), DOUBLE_CLICK_WAIT_MS);
          }}
          onDoubleClick={() => {
            window.clearTimeout(clickTimer.current ?? undefined);
            setEditing(true);
          }}
          title={`${task.title}\n\n${msg.pm.rows.titleHint}`}
          className="min-w-0 truncate text-left text-[13px] text-fg hover:underline"
        >
          {task.title}
        </button>
      )}
      {row.childCount > 0 && (
        <span
          title={msg.pm.rows.subtaskCount(row.childDoneCount, row.childCount)}
          className="flex shrink-0 items-center gap-0.5 text-[11px] text-fg-dim"
        >
          <ListTree size={12} />
          {row.childDoneCount}/{row.childCount}
        </span>
      )}
      <PmTagChips project={project} ids={task.tagIds} max={3} />
      <div className="min-w-2 flex-1" />
      <PmAssigneeChips project={project} ids={task.assigneeIds} max={3} />

      <PmDateField
        value={task.startDate}
        today={today}
        label={msg.pm.fields.startDate}
        placeholder={msg.pm.fields.startDate}
        onChange={(v) => change({ field: "startDate", value: v })}
        className="w-16"
      />
      <PmDateField
        value={task.dueDate}
        today={today}
        label={msg.pm.fields.dueDate}
        warnOverdue={row.status?.kind !== "done"}
        onChange={(v) => change({ field: "dueDate", value: v })}
        className="w-20"
      />
      <PmPriorityPicker value={task.priority} onChange={(p) => change({ field: "priority", value: p })} />
      <span className="flex w-24 shrink-0 justify-end">
        <PmStatusBadge status={row.status} />
      </span>

      {statusAt && (
        <PmStatusMenu
          statuses={project.statuses}
          current={task.statusId}
          at={statusAt}
          onClose={() => setStatusAt(null)}
          onPick={(id) => change({ field: "status", value: id })}
        />
      )}
      {ctxAt && <PmTaskContextMenu project={project} task={task} at={ctxAt} onClose={() => setCtxAt(null)} />}
    </div>
  );
}

/** 작업 우클릭 메뉴 — 목록 행과 보드 카드가 같은 것을 쓴다. */
export function PmTaskContextMenu({
  project,
  task,
  at,
  onClose,
}: {
  project: PmProject;
  task: PmTask;
  at: PmMenuAt;
  onClose: () => void;
}) {
  const msg = useMessages();
  const actions = usePmActions();
  const addSubtask = () =>
    useUi.getState().askPrompt({
      title: msg.pm.rows.addSubtaskTitle,
      label: msg.pm.rows.addSubtaskLabel(`${project.key}-${task.seq} ${task.title}`),
      confirmLabel: msg.pm.rows.addConfirm,
      validate: (v) => (v.trim() ? null : msg.pm.rows.titleEmpty),
      onConfirm: (v) => {
        usePm.getState().setTaskExpanded(task.id, true);
        void actions.createTask(project.id, { id: crypto.randomUUID(), title: v.trim(), parentId: task.id, statusId: null });
      },
    });
  return (
    <PmMenu at={at} onClose={onClose}>
      <PmMenuItem
        onClick={() => {
          onClose();
          addSubtask();
        }}
      >
        <Plus size={13} /> {msg.pm.rows.addSubtask}
      </PmMenuItem>
      <PmMenuItem
        danger
        onClick={() => {
          onClose();
          // 확인 창 없이 — 휴지통에서 되돌릴 수 있다.
          const pm = usePm.getState();
          if (pm.openTaskId === task.id) pm.openTask(null);
          void actions.deleteTasks(project.id, [task.id]);
        }}
      >
        <Trash2 size={13} /> {msg.pm.rows.delete}
      </PmMenuItem>
    </PmMenu>
  );
}

/** 인라인 제목 고치기 — Enter · 포커스 이탈 = 저장, Esc = 취소(전파를 끊어 상세 · 모달까지 닫히지 않게). 빈 제목은 취소. */
export function PmInlineTitle({
  initial,
  onDone,
  className,
}: {
  initial: string;
  onDone: (next: string | null) => void;
  className?: string;
}) {
  const done = useRef(false);
  const finish = (v: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(v === null || !v.trim() ? null : v.trim());
  };
  return (
    <input
      autoFocus
      defaultValue={initial}
      onFocus={(e) => e.currentTarget.select()}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          finish(null);
        } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
          e.preventDefault();
          finish(e.currentTarget.value);
        }
      }}
      onBlur={(e) => finish(e.currentTarget.value)}
      className={
        className ?? "h-6 min-w-0 flex-1 rounded border border-accent bg-raised px-1.5 text-[13px] text-fg outline-none"
      }
    />
  );
}
