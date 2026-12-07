import { ChevronDown, ChevronRight } from "lucide-react";
import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";

import { useMessages, useUiLanguage } from "../../i18n/ui-language";
import { pmDateDragChanges } from "../../lib/pm-date-drag";
import { pmAddDays, pmDiffDays, pmShortDate, pmTodayLocal, pmWeekday } from "../../lib/pm-dates";
import {
  PM_GANTT_DAY_PX,
  pmGanttLinks,
  pmGanttRange,
  pmGanttRows,
  pmGanttTaskSpan,
  pmGanttTicks,
  type PmGanttRow,
  type PmGanttScale,
  type PmGanttSpan,
  type PmGanttTick,
} from "../../lib/pm-gantt-layout";
import type { PmProject, PmStatus, PmTask, PmView } from "../../lib/pm-types";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { pmPointerDrag, PmStatusDot, type PmMenuAt } from "./pm-fields";
import { PmQuickAddField } from "./PmQuickAdd";
import { PmTaskContextMenu } from "./PmTaskRow";

const ROW_PX = 32;
const TREE_PX = 320;
const TICK_ROW_PX = 20;
/** 막대 양끝의 길이 조절 손잡이 폭 */
const EDGE_PX = 6;
const INDENT_PX = 16;
/** 의존성 화살표가 막대에서 꺾이기 전에 나가는 거리 */
const LINK_GAP_PX = 8;
const PM_GANTT_SCALES: PmGanttScale[] = ["day", "week", "month"];

type PmGanttDragPart = Parameters<typeof pmDateDragChanges>[1];
type PmGanttPreview = { taskId: string; part: PmGanttDragPart; delta: number };

function pmPreviewSpan(task: PmTask, part: PmGanttDragPart, delta: number): PmGanttSpan | null {
  let startDate = task.startDate;
  let dueDate = task.dueDate;
  for (const c of pmDateDragChanges(task, part, delta)) {
    if (c.field === "startDate") startDate = c.value;
    else if (c.field === "dueDate") dueDate = c.value;
  }
  return pmGanttTaskSpan({ startDate, dueDate });
}

/** 선행 막대 끝(x1) → 후행 막대 시작(x2) 직각 꺾은선. 뒤로 가야 하면 후행 줄 경계(yTurn)로 돌아 들어간다. */
function pmLinkPath(x1: number, y1: number, x2: number, y2: number, yTurn: number): string {
  if (x2 - x1 >= LINK_GAP_PX * 2) return `M${x1} ${y1} H${x1 + LINK_GAP_PX} V${y2} H${x2}`;
  return `M${x1} ${y1} H${x1 + LINK_GAP_PX} V${yTurn} H${x2 - LINK_GAP_PX} V${y2} H${x2}`;
}

const pmUtcDate = (ymd: string) =>
  new Date(Date.UTC(Number(ymd.slice(0, 4)), Number(ymd.slice(5, 7)) - 1, Number(ymd.slice(8, 10))));

/**
 * 간트 뷰 — 왼쪽 작업 트리 + 오른쪽 타임라인(설계 §4.3). 배치는 순수 함수 `pm-gantt-layout.ts`, 막대 끌기의 날짜 계산은
 * 캘린더와 같은 `pmDateDragChanges`. 두 열을 스크롤 컨테이너 하나에 두어(트리는 sticky left) 세로 스크롤이 저절로 맞는다.
 * 줄이 수백 개여도 막대는 절대 위치 div, 화살표는 path 하나씩이라 통째로 그린다(느린 게 재어지면 보이는 줄만).
 */
export function PmGanttView({ project, tasks, view }: { project: PmProject; tasks: PmTask[]; view: PmView }) {
  const msg = useMessages();
  const g = msg.pm.gantt;
  const locale = useUiLanguage((s) => s.locale);
  const actions = usePmActions();
  const expanded = usePm((s) => s.expandedTasks);
  const openTask = usePm((s) => s.openTask);
  const scale = view.config.ganttScale;
  const dayPx = PM_GANTT_DAY_PX[scale];
  const today = pmTodayLocal();
  const rows = useMemo(() => pmGanttRows(project, tasks, new Set(Object.keys(expanded))), [project, tasks, expanded]);
  const range = useMemo(() => pmGanttRange(rows, today, scale), [rows, today, scale]);
  const ticks = useMemo(() => pmGanttTicks(range, scale), [range, scale]);
  const links = useMemo(
    () => pmGanttLinks(rows, new Set(project.statuses.filter((s) => s.kind === "done").map((s) => s.id))),
    [rows, project.statuses],
  );
  const statusById = useMemo(() => new Map(project.statuses.map((s) => [s.id, s])), [project.statuses]);
  const [preview, setPreview] = useState<PmGanttPreview | null>(null);
  const [ctx, setCtx] = useState<{ at: PmMenuAt; task: PmTask } | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const markerId = useId().replace(/[^a-zA-Z0-9-]/g, "");

  const totalDays = pmDiffDays(range.start, range.end) + 1;
  const width = totalDays * dayPx;
  const xOf = (ymd: string) => pmDiffDays(range.start, ymd) * dayPx;
  const todayX = xOf(today) + dayPx / 2;

  const formats = useMemo(() => {
    const f = (o: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(locale, { ...o, timeZone: "UTC" });
    return {
      top: scale === "month" ? f({ year: "numeric" }) : f({ year: "numeric", month: "long" }),
      bottom: scale === "day" ? f({ day: "numeric" }) : scale === "week" ? f({ month: "numeric", day: "numeric" }) : f({ month: "short" }),
    };
  }, [locale, scale]);

  const weekendOffsets = useMemo(() => {
    if (scale === "month") return [];
    const out: number[] = [];
    const w0 = pmWeekday(range.start);
    for (let i = 0; i < totalDays; i++) {
      const w = (w0 + i) % 7;
      if (w === 0 || w === 6) out.push(i);
    }
    return out;
  }, [range.start, scale, totalDays]);

  const scrollToToday = () => {
    const el = scrollRef.current;
    if (el) el.scrollLeft = Math.max(0, todayX - (el.clientWidth - TREE_PX) / 2);
  };
  // 처음 열 때 · 눈금을 바꿀 때만 오늘을 화면에 — 범위 앞 여유 때문에 오늘이 오른쪽 밖에 있을 수 있다.
  // 데이터가 바뀔 때마다 맞추면 막대를 끌어 놓을 때마다 화면이 오늘로 끌려간다.
  useLayoutEffect(() => scrollToToday(), [scale]);

  const spans = rows.map((r) =>
    preview?.taskId === r.task.id
      ? pmPreviewSpan(r.task, preview.part, preview.delta)
      : r.start !== null && r.end !== null
        ? { start: r.start, end: r.end }
        : null,
  );

  const startBarDrag = (e: React.PointerEvent, task: PmTask, part: PmGanttDragPart) => {
    const sx = e.clientX;
    let delta = 0;
    pmPointerDrag(e, {
      onStart: () => setPreview({ taskId: task.id, part, delta: 0 }),
      onMove: (ev) => {
        delta = Math.round((ev.clientX - sx) / dayPx);
        setPreview((cur) => (cur && cur.delta === delta ? cur : { taskId: task.id, part, delta }));
      },
      onEnd: () => {
        setPreview(null);
        const changes = pmDateDragChanges(task, part, delta);
        if (changes.length > 0) void actions.changeTasks(project.id, [task.id], changes);
      },
      onCancel: () => setPreview(null),
    });
  };
  const openMenu = (e: React.MouseEvent, task: PmTask) => {
    e.preventDefault();
    setCtx({ at: { x: e.clientX, y: e.clientY }, task });
  };
  const scheduleOn = (e: React.MouseEvent<HTMLElement>, task: PmTask) => {
    const r = e.currentTarget.getBoundingClientRect();
    const ymd = pmAddDays(range.start, Math.floor((e.clientX - r.left) / dayPx));
    void actions.changeTasks(project.id, [task.id], [
      { field: "startDate", value: ymd },
      { field: "dueDate", value: ymd },
    ]);
  };

  const bodyHeight = (rows.length + 1) * ROW_PX;
  return (
    <div data-gpv="pm-gantt" className="flex h-full flex-col">
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-edge px-3">
        <button
          onClick={scrollToToday}
          title={g.todayTitle}
          className="rounded border border-edge px-2 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
        >
          {g.today}
        </button>
        <div role="group" aria-label={g.scaleTitle} className="flex items-center rounded border border-edge p-0.5">
          {PM_GANTT_SCALES.map((s) => (
            <button
              key={s}
              data-gpv="pm-gantt-scale"
              data-pm-gantt-scale={s}
              aria-pressed={s === scale}
              onClick={() => {
                if (s !== scale) void actions.saveView(project.id, { ...view, config: { ...view.config, ganttScale: s } });
              }}
              className={`rounded px-2 py-0.5 text-[12px] ${
                s === scale ? "bg-selection font-semibold text-accent" : "text-fg-dim hover:bg-raised hover:text-fg"
              }`}
            >
              {g.scales[s]}
            </button>
          ))}
        </div>
      </div>

      <div ref={scrollRef} className="min-h-0 flex-1 overflow-auto">
        <div className="relative flex min-h-full flex-col" style={{ width: TREE_PX + width }}>
          <div className="sticky top-0 z-[3] flex shrink-0 border-b border-edge bg-base" style={{ height: TICK_ROW_PX * 2 }}>
            <div
              className="sticky left-0 z-[1] flex shrink-0 items-end border-r border-edge bg-base px-3 pb-1 text-[11px] font-semibold uppercase tracking-wide text-fg-dim"
              style={{ width: TREE_PX }}
            >
              {g.taskColumn}
            </div>
            <div className="relative shrink-0" style={{ width }}>
              {ticks.top.map((t) => (
                <PmGanttTickCell key={`t:${t.ymd}`} tick={t} dayPx={dayPx} top={0} label={formats.top.format(pmUtcDate(t.ymd))} />
              ))}
              {ticks.bottom.map((t) => (
                <PmGanttTickCell
                  key={`b:${t.ymd}`}
                  tick={t}
                  dayPx={dayPx}
                  top={TICK_ROW_PX}
                  label={formats.bottom.format(pmUtcDate(t.ymd))}
                />
              ))}
            </div>
          </div>

          <div className="flex flex-1">
            <div className="sticky left-0 z-[2] shrink-0 border-r border-edge bg-base" style={{ width: TREE_PX }}>
              {rows.map((r) => (
                <PmGanttTreeRow
                  key={r.task.id}
                  project={project}
                  row={r}
                  status={statusById.get(r.task.statusId)}
                  onMenu={(e) => openMenu(e, r.task)}
                />
              ))}
              <div className="flex h-8 items-center border-b border-edge/50 px-3">
                <PmQuickAddField project={project} groupBy={null} groupKey={null} first />
              </div>
            </div>

            <div className="relative shrink-0" style={{ width, minHeight: bodyHeight }}>
              {weekendOffsets.map((i) => (
                <div key={i} className="pointer-events-none absolute inset-y-0 bg-raised/40" style={{ left: i * dayPx, width: dayPx }} />
              ))}
              {rows.map((r, i) => (
                <div
                  key={r.task.id}
                  title={r.start === null ? g.setDateHint : undefined}
                  onClick={r.start === null ? (e) => scheduleOn(e, r.task) : undefined}
                  onContextMenu={(e) => openMenu(e, r.task)}
                  className={`absolute inset-x-0 border-b border-edge/50 ${r.start === null ? "cursor-pointer hover:bg-raised/40" : ""}`}
                  style={{ top: i * ROW_PX, height: ROW_PX }}
                />
              ))}
              <div
                data-gpv="pm-gantt-today"
                className="pointer-events-none absolute inset-y-0 z-[1] w-px bg-accent"
                style={{ left: todayX }}
              />

              {rows.map((r, i) => {
                const span = spans[i];
                if (!span) return null;
                const days = pmDiffDays(span.start, span.end) + 1;
                const left = xOf(span.start);
                const w = days * dayPx;
                const title = (r.summary ? g.summaryTitle : g.barTitle)(
                  pmShortDate(span.start, today),
                  pmShortDate(span.end, today),
                  days,
                );
                const common = {
                  "data-gpv": "pm-gantt-bar",
                  "data-pm-task-id": r.task.id,
                  title,
                  onClick: () => openTask(r.task.id),
                  onContextMenu: (e: React.MouseEvent) => openMenu(e, r.task),
                };
                if (r.summary)
                  return (
                    <div
                      key={r.task.id}
                      {...common}
                      data-pm-summary="1"
                      className="absolute z-[1] cursor-pointer bg-fg-muted"
                      // 양끝이 아래로 꺾인 얇은 막대 — 끌 수 있는 보통 막대와 한눈에 갈린다.
                      style={{
                        left,
                        width: w,
                        top: i * ROW_PX + 11,
                        height: 10,
                        clipPath: "polygon(0 0, 100% 0, 100% 100%, calc(100% - 5px) 50%, 5px 50%, 0 100%)",
                      }}
                    />
                  );
                const status = statusById.get(r.task.statusId);
                return (
                  <div
                    key={r.task.id}
                    {...common}
                    onPointerDown={(e) => startBarDrag(e, r.task, "move")}
                    className={`absolute z-[1] cursor-grab rounded ${status?.kind === "done" ? "opacity-50" : ""} ${
                      preview?.taskId === r.task.id ? "ring-2 ring-accent" : ""
                    }`}
                    style={{ left, width: w, top: i * ROW_PX + 7, height: 18, background: status?.color ?? "var(--color-fg-dim)" }}
                  >
                    {/* 짧은 막대는 손잡이를 빼 가운데(이동)가 남게 한다 — 길이는 상세의 날짜 칸으로 고친다. */}
                    {w >= EDGE_PX * 3 && (
                      <>
                        <span
                          onPointerDown={(e) => {
                            e.stopPropagation();
                            startBarDrag(e, r.task, "start");
                          }}
                          className="absolute inset-y-0 left-0 cursor-ew-resize"
                          style={{ width: EDGE_PX }}
                        />
                        <span
                          onPointerDown={(e) => {
                            e.stopPropagation();
                            startBarDrag(e, r.task, "end");
                          }}
                          className="absolute inset-y-0 right-0 cursor-ew-resize"
                          style={{ width: EDGE_PX }}
                        />
                      </>
                    )}
                  </div>
                );
              })}

              <svg
                className="pointer-events-none absolute left-0 top-0 z-[1] overflow-visible"
                width={width}
                height={rows.length * ROW_PX}
              >
                <defs>
                  {(["ok", "bad"] as const).map((k) => (
                    <marker
                      key={k}
                      id={`${markerId}-${k}`}
                      viewBox="0 0 6 6"
                      refX="6"
                      refY="3"
                      markerWidth="6"
                      markerHeight="6"
                      orient="auto"
                    >
                      <path d="M0,0 L6,3 L0,6 z" fill={k === "bad" ? "var(--color-danger)" : "var(--color-fg-dim)"} />
                    </marker>
                  ))}
                </defs>
                {links.map((l) => {
                  const a = spans[l.fromRow];
                  const b = spans[l.toRow];
                  if (!a || !b) return null;
                  // 끄는 중인 막대에 걸린 화살표는 미리 그린 날짜로 다시 판정한다.
                  const moving = preview !== null && (preview.taskId === l.fromId || preview.taskId === l.toId);
                  const violated = moving ? !l.fromDone && b.start <= a.end : l.violated;
                  const yTurn = l.toRow > l.fromRow ? l.toRow * ROW_PX : (l.toRow + 1) * ROW_PX;
                  return (
                    <path
                      key={`${l.fromId}>${l.toId}`}
                      data-gpv="pm-gantt-link"
                      data-pm-from={l.fromId}
                      data-pm-to={l.toId}
                      data-pm-violated={violated ? "1" : undefined}
                      d={pmLinkPath(
                        xOf(a.end) + dayPx,
                        l.fromRow * ROW_PX + ROW_PX / 2,
                        xOf(b.start),
                        l.toRow * ROW_PX + ROW_PX / 2,
                        yTurn,
                      )}
                      fill="none"
                      stroke={violated ? "var(--color-danger)" : "var(--color-fg-dim)"}
                      strokeWidth={1.5}
                      markerEnd={`url(#${markerId}-${violated ? "bad" : "ok"})`}
                    />
                  );
                })}
              </svg>
            </div>
          </div>
        </div>
      </div>
      {ctx && <PmTaskContextMenu project={project} task={ctx.task} at={ctx.at} onClose={() => setCtx(null)} />}
    </div>
  );
}

function PmGanttTickCell({ tick, dayPx, top, label }: { tick: PmGanttTick; dayPx: number; top: number; label: string }) {
  return (
    <div
      className="absolute truncate border-l border-edge/60 px-1 text-[11px] text-fg-dim"
      style={{ left: tick.offsetDays * dayPx, width: tick.spanDays * dayPx, top, height: TICK_ROW_PX, lineHeight: `${TICK_ROW_PX}px` }}
    >
      {label}
    </div>
  );
}

function PmGanttTreeRow({
  project,
  row,
  status,
  onMenu,
}: {
  project: PmProject;
  row: PmGanttRow;
  status: PmStatus | undefined;
  onMenu: (e: React.MouseEvent) => void;
}) {
  const msg = useMessages();
  const openTask = usePm((s) => s.openTask);
  const isOpen = usePm((s) => s.openTaskId === row.task.id);
  const setTaskExpanded = usePm((s) => s.setTaskExpanded);
  const { task } = row;
  return (
    <div
      data-gpv="pm-gantt-row"
      data-pm-task-id={task.id}
      onContextMenu={onMenu}
      className={`flex h-8 items-center gap-1.5 border-b border-edge/50 pr-3 ${isOpen ? "bg-selection" : "hover:bg-raised/60"}`}
      style={{ paddingLeft: 8 + row.depth * INDENT_PX }}
    >
      {row.hasChildren ? (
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
      <span className="w-14 shrink-0 truncate font-mono text-[11px] text-fg-dim">
        {project.key}-{task.seq}
      </span>
      <button onClick={() => openTask(task.id)} className="min-w-0 flex-1 truncate text-left text-[13px] text-fg hover:underline">
        {task.title}
      </button>
      <span title={status?.name} className="flex shrink-0">
        <PmStatusDot status={status} size={12} />
      </span>
    </div>
  );
}
