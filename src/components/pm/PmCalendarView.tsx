import { ChevronLeft, ChevronRight, PanelRight } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { useMessages, useUiLanguage } from "../../i18n/ui-language";
import {
  pmCalendarRange,
  pmCalendarSideLists,
  pmCalendarTasksOn,
  pmCalendarWeeks,
  type PmCalendarBar,
  type PmCalendarWeek,
} from "../../lib/pm-calendar-layout";
import { pmDateDragChanges } from "../../lib/pm-date-drag";
import { pmAddDays, pmDiffDays, pmMonthShift, pmShortDate, pmTodayLocal, pmWeekday, pmYmdToUtcMs } from "../../lib/pm-dates";
import type { PmProject, PmTask, PmTaskChange, PmView } from "../../lib/pm-types";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { DragGhost, type DragGhostHandle } from "../common/DragGhost";
import { PmMenu, PmMenuItem, pmPointerDrag, PmStatusDot, type PmMenuAt } from "./pm-fields";
import { PmTaskContextMenu } from "./PmTaskRow";

/** 막대 한 줄 높이(간격 포함) · 칸 머리(날짜 숫자) · "+N" 줄 · 양끝 길이 조절 손잡이 폭 */
const PM_CAL_LANE_H = 22;
const PM_CAL_DATE_H = 24;
const PM_CAL_MORE_H = 18;
const PM_CAL_EDGE_PX = 6;

type PmCalDragPart = "move" | "start" | "end";
type PmCalDrag = { taskId: string; part: PmCalDragPart; delta: number };

function pmWithDateChanges(task: PmTask, changes: PmTaskChange[]): PmTask {
  let { startDate, dueDate } = task;
  for (const c of changes) {
    if (c.field === "startDate") startDate = c.value;
    else if (c.field === "dueDate") dueDate = c.value;
  }
  return { ...task, startDate, dueDate };
}

/** 포인터 아래 날짜 — 주 줄의 폭을 7로 나눠 센다(막대가 칸을 덮고 있어도, 칸 사이 테두리 위여도 같은 답). */
function pmCalendarDayAt(x: number, y: number): string | null {
  const row = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-pm-week-start]");
  const ws = row?.dataset.pmWeekStart;
  if (!row || !ws) return null;
  const r = row.getBoundingClientRect();
  const col = Math.min(6, Math.max(0, Math.floor(((x - r.left) / r.width) * 7)));
  return pmAddDays(ws, col);
}

/**
 * 캘린더 뷰(설계 §4.3, 3단계) — 월/주 격자에 시작~마감 막대, 오른쪽에 일정 없음 · 기한 지남.
 * tasks 는 필터 · 검색 · 완료 표시가 이미 적용된 작업이다(하위 작업도 독립 항목 — 캘린더에는 계층이 없다).
 * 보고 있는 달(anchor)은 저장하지 않는다 — 열 때마다 오늘에서 시작한다.
 */
export function PmCalendarView({ project, tasks, view }: { project: PmProject; tasks: PmTask[]; view: PmView }) {
  const msg = useMessages();
  const c = msg.pm.calendar;
  const locale = useUiLanguage((s) => s.locale);
  const actions = usePmActions();
  const openTask = usePm((s) => s.openTask);
  const sideCollapsed = usePm((s) => s.calendarSideCollapsed);
  const toggleSide = usePm((s) => s.toggleCalendarSide);
  const quickAddRequested = usePm((s) => s.quickAddFirst);
  const today = pmTodayLocal();
  const mode = view.config.calendarMode;
  const [anchor, setAnchor] = useState(today);
  const [drag, setDrag] = useState<PmCalDrag | null>(null);
  const [dropDay, setDropDay] = useState<string | null>(null);
  const [creatingOn, setCreatingOn] = useState<string | null>(null);
  const [more, setMore] = useState<{ at: PmMenuAt; day: string } | null>(null);
  const [ctx, setCtx] = useState<{ at: PmMenuAt; task: PmTask } | null>(null);
  const ghostRef = useRef<DragGhostHandle>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const [gridH, setGridH] = useState(0);

  useLayoutEffect(() => {
    const el = gridRef.current;
    if (!el) return;
    setGridH(el.clientHeight);
    const ro = new ResizeObserver(() => setGridH(el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // 툴바 [+ 작업] — 캘린더에서는 오늘 칸의 입력을 연다.
  useEffect(() => {
    if (!quickAddRequested) return;
    usePm.getState().setQuickAddFirst(false);
    setAnchor(today);
    setCreatingOn(today);
  }, [quickAddRequested, today]);

  const weekStarts = useMemo(() => pmCalendarRange(anchor, mode), [anchor, mode]);
  // 월 모드는 줄 높이를 균등 분할하고 그 높이에 들어가는 만큼만 막대를 그린다. 주 모드는 다 그리고 세로로 스크롤한다.
  const maxLanes =
    mode === "week"
      ? Number.POSITIVE_INFINITY
      : Math.max(0, Math.floor((gridH / weekStarts.length - PM_CAL_DATE_H - PM_CAL_MORE_H) / PM_CAL_LANE_H));
  const laidTasks = useMemo(
    () =>
      drag
        ? tasks.map((t) => (t.id === drag.taskId ? pmWithDateChanges(t, pmDateDragChanges(t, drag.part, drag.delta)) : t))
        : tasks,
    [tasks, drag],
  );
  const weeks = useMemo(() => pmCalendarWeeks(laidTasks, weekStarts, maxLanes), [laidTasks, weekStarts, maxLanes]);
  const side = useMemo(() => pmCalendarSideLists(tasks, project, today), [tasks, project, today]);

  const monthTitle = new Intl.DateTimeFormat(locale, { year: "numeric", month: "long", timeZone: "UTC" }).format(
    pmYmdToUtcMs(anchor),
  );
  const weekdayFmt = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });
  const dayFmt = new Intl.DateTimeFormat(locale, { month: "long", day: "numeric", weekday: "short", timeZone: "UTC" });
  const step = (dir: -1 | 1) => setAnchor(mode === "month" ? pmMonthShift(anchor, dir) : pmAddDays(anchor, dir * 7));
  const setMode = (m: PmView["config"]["calendarMode"]) => {
    if (m !== mode) void actions.saveView(project.id, { ...view, config: { ...view.config, calendarMode: m } });
  };

  const startBarDrag = (e: React.PointerEvent<HTMLElement>, bar: PmCalendarBar) => {
    const r = e.currentTarget.getBoundingClientRect();
    // 주를 넘어 잘린 쪽 끝은 진짜 끝이 아니다 — 거기서는 길이를 조절하지 않고 통째로 옮긴다.
    const part: PmCalDragPart =
      !bar.continuesLeft && e.clientX - r.left <= PM_CAL_EDGE_PX
        ? "start"
        : !bar.continuesRight && r.right - e.clientX <= PM_CAL_EDGE_PX
          ? "end"
          : "move";
    const grabbed = pmCalendarDayAt(e.clientX, e.clientY);
    if (grabbed === null) return;
    const task = bar.task;
    let delta = 0;
    pmPointerDrag(e, {
      onStart: () => setDrag({ taskId: task.id, part, delta: 0 }),
      onMove: (ev) => {
        const day = pmCalendarDayAt(ev.clientX, ev.clientY);
        if (day === null) return; // 격자 밖 — 마지막 자리를 유지한다
        const next = pmDiffDays(grabbed, day);
        if (next === delta) return;
        delta = next;
        setDrag({ taskId: task.id, part, delta });
      },
      onEnd: () => {
        setDrag(null);
        const changes = pmDateDragChanges(task, part, delta);
        if (changes.length > 0) void actions.changeTasks(project.id, [task.id], changes);
      },
      onCancel: () => setDrag(null),
    });
  };

  const startSideDrag = (e: React.PointerEvent, task: PmTask) => {
    let day: string | null = null;
    const label = `${project.key}-${task.seq} ${task.title}`;
    const clear = () => {
      ghostRef.current?.update(null);
      setDropDay(null);
    };
    pmPointerDrag(e, {
      onStart: () => {},
      onMove: (ev) => {
        day = pmCalendarDayAt(ev.clientX, ev.clientY);
        setDropDay(day);
        ghostRef.current?.update({ x: ev.clientX, y: ev.clientY, label, dest: day ? pmShortDate(day, today) : null });
      },
      onEnd: () => {
        clear();
        if (day === null || day === task.dueDate) return;
        const changes: PmTaskChange[] = [{ field: "dueDate", value: day }];
        // 시작일이 새 마감보다 뒤면 깨진 구간이 된다 — 시작을 마감에 맞춘다.
        if (task.startDate !== null && task.startDate > day) changes.push({ field: "startDate", value: day });
        void actions.changeTasks(project.id, [task.id], changes);
      },
      onCancel: clear,
    });
  };

  const create = (day: string, title: string) =>
    actions.createTask(project.id, { id: crypto.randomUUID(), title, parentId: null, statusId: null, dueDate: day });

  const navButton = "rounded p-1 text-fg-muted hover:bg-raised hover:text-fg";
  return (
    <div data-gpv="pm-calendar" className="flex h-full min-h-0">
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="flex h-10 shrink-0 items-center gap-1 px-3">
          <button
            data-gpv="pm-calendar-today"
            onClick={() => setAnchor(today)}
            className="rounded border border-edge px-2 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            {c.today}
          </button>
          <button data-gpv="pm-calendar-prev" onClick={() => step(-1)} title={c.prev} aria-label={c.prev} className={navButton}>
            <ChevronLeft size={15} />
          </button>
          <button data-gpv="pm-calendar-next" onClick={() => step(1)} title={c.next} aria-label={c.next} className={navButton}>
            <ChevronRight size={15} />
          </button>
          <span className="ml-1 text-[14px] font-semibold text-fg">{monthTitle}</span>
          <div className="flex-1" />
          <div className="flex rounded border border-edge p-0.5">
            {(["month", "week"] as const).map((m) => (
              <button
                key={m}
                data-gpv="pm-calendar-mode"
                data-pm-mode={m}
                aria-pressed={m === mode}
                onClick={() => setMode(m)}
                className={`rounded px-2 py-0.5 text-[12px] ${
                  m === mode ? "bg-selection font-semibold text-accent" : "text-fg-dim hover:text-fg"
                }`}
              >
                {c.modes[m]}
              </button>
            ))}
          </div>
          <button
            onClick={toggleSide}
            aria-pressed={!sideCollapsed}
            title={c.sideToggle}
            aria-label={c.sideToggle}
            className={`${navButton} ${sideCollapsed ? "" : "text-accent"}`}
          >
            <PanelRight size={15} />
          </button>
        </div>
        <div className="grid shrink-0 grid-cols-7 border-y border-edge">
          {weeks[0]?.days.map((d) => (
            <div key={d} className={`px-1.5 py-1 text-[11px] ${pmWeekday(d) % 6 === 0 ? "text-fg-dim" : "text-fg-muted"}`}>
              {weekdayFmt.format(pmYmdToUtcMs(d))}
            </div>
          ))}
        </div>
        <div ref={gridRef} className={`flex min-h-0 flex-1 flex-col ${mode === "week" ? "overflow-y-auto" : "overflow-hidden"}`}>
          {weeks.map((w, i) => (
            <PmCalendarWeekRow
              key={weekStarts[i]}
              project={project}
              week={w}
              weekStart={weekStarts[i]}
              month={mode === "month" ? anchor.slice(0, 7) : null}
              today={today}
              dropDay={dropDay}
              draggingId={drag?.taskId ?? null}
              creatingOn={creatingOn}
              onDayClick={setCreatingOn}
              onCreateDone={(day, title) => {
                setCreatingOn(null);
                if (title !== null) void create(day, title);
              }}
              onMore={(at, day) => setMore({ at, day })}
              onBarPointerDown={startBarDrag}
              onBarMenu={(at, task) => setCtx({ at, task })}
            />
          ))}
        </div>
      </div>
      {!sideCollapsed && (
        <aside data-gpv="pm-calendar-side" className="w-60 shrink-0 overflow-y-auto border-l border-edge">
          {([
            ["unscheduled", side.unscheduled],
            ["overdue", side.overdue],
          ] as const).map(([key, list]) => (
            <section key={key} data-pm-side={key} className="pb-2">
              <div className="flex items-center gap-1.5 px-3 pb-1 pt-3 text-[11px] font-semibold uppercase tracking-wide text-fg-dim">
                <span className={key === "overdue" && list.length > 0 ? "text-danger" : ""}>{c[key]}</span>
                <span>{list.length}</span>
              </div>
              {list.length === 0 && <div className="px-3 py-1 text-[12px] text-fg-dim/70">{c.sideEmpty}</div>}
              {list.map((t) => (
                <div
                  key={t.id}
                  data-gpv="pm-calendar-side-item"
                  data-pm-task-id={t.id}
                  role="button"
                  tabIndex={0}
                  title={c.sideItemHint}
                  onPointerDown={(e) => startSideDrag(e, t)}
                  onClick={() => openTask(t.id)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && e.target === e.currentTarget) {
                      e.preventDefault();
                      openTask(t.id);
                    }
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setCtx({ at: { x: e.clientX, y: e.clientY }, task: t });
                  }}
                  className="mx-1.5 flex cursor-grab items-center gap-1.5 rounded px-1.5 py-1 text-[12px] outline-none hover:bg-raised focus-visible:ring-1 focus-visible:ring-accent"
                >
                  <PmStatusDot status={project.statuses.find((s) => s.id === t.statusId)} size={11} />
                  <span className="shrink-0 font-mono text-[11px] text-fg-dim">
                    {project.key}-{t.seq}
                  </span>
                  <span title={t.title} className="min-w-0 flex-1 truncate text-fg">{t.title}</span>
                  {key === "overdue" && t.dueDate && (
                    <span className="shrink-0 text-[11px] text-danger">{pmShortDate(t.dueDate, today)}</span>
                  )}
                </div>
              ))}
            </section>
          ))}
        </aside>
      )}
      <DragGhost ref={ghostRef} />
      {more && (
        <PmMenu at={more.at} onClose={() => setMore(null)}>
          <div className="px-3 pb-1 pt-0.5 text-[11px] font-semibold text-fg-dim">{dayFmt.format(pmYmdToUtcMs(more.day))}</div>
          <div className="max-h-[50vh] w-64 overflow-y-auto">
            {pmCalendarTasksOn(laidTasks, more.day).map((t) => (
              <PmMenuItem
                key={t.id}
                onClick={() => {
                  setMore(null);
                  openTask(t.id);
                }}
              >
                <PmStatusDot status={project.statuses.find((s) => s.id === t.statusId)} size={11} />
                <span className="shrink-0 font-mono text-[11px] text-fg-dim">
                  {project.key}-{t.seq}
                </span>
                <span title={t.title} className="min-w-0 truncate">{t.title}</span>
              </PmMenuItem>
            ))}
          </div>
        </PmMenu>
      )}
      {ctx && <PmTaskContextMenu project={project} task={ctx.task} at={ctx.at} onClose={() => setCtx(null)} />}
    </div>
  );
}

function PmCalendarWeekRow({
  project,
  week,
  weekStart,
  month,
  today,
  dropDay,
  draggingId,
  creatingOn,
  onDayClick,
  onCreateDone,
  onMore,
  onBarPointerDown,
  onBarMenu,
}: {
  project: PmProject;
  week: PmCalendarWeek;
  weekStart: string;
  /** 월 모드면 그 달 "YYYY-MM" — 다른 달 칸을 흐리게. 주 모드는 null. */
  month: string | null;
  today: string;
  dropDay: string | null;
  draggingId: string | null;
  creatingOn: string | null;
  onDayClick: (day: string) => void;
  onCreateDone: (day: string, title: string | null) => void;
  onMore: (at: PmMenuAt, day: string) => void;
  onBarPointerDown: (e: React.PointerEvent<HTMLElement>, bar: PmCalendarBar) => void;
  onBarMenu: (at: PmMenuAt, task: PmTask) => void;
}) {
  const msg = useMessages();
  const c = msg.pm.calendar;
  const lanes = week.bars.reduce((n, b) => Math.max(n, b.lane + 1), 0);
  const style: React.CSSProperties =
    month === null
      ? { minHeight: "100%", height: PM_CAL_DATE_H + lanes * PM_CAL_LANE_H + 36 }
      : { flex: "1 1 0", minHeight: 0 };
  return (
    <div data-pm-week-start={weekStart} className="relative grid shrink-0 grid-cols-7 border-b border-edge" style={style}>
      {week.days.map((day, col) => {
        const other = month !== null && day.slice(0, 7) !== month;
        const isToday = day === today;
        return (
          <div
            key={day}
            data-gpv="pm-calendar-day"
            data-pm-date={day}
            title={c.dayHint}
            onClick={() => onDayClick(day)}
            className={`relative cursor-pointer border-r border-edge/60 last:border-r-0 hover:bg-raised/40 ${
              other ? "bg-panel/60" : ""
            } ${dropDay === day ? "ring-1 ring-inset ring-accent" : ""}`}
          >
            <div className="flex items-center px-1.5" style={{ height: PM_CAL_DATE_H }}>
              <span
                className={`text-[11px] ${
                  isToday
                    ? "rounded-full bg-accent px-1.5 font-semibold text-on-accent"
                    : other || pmWeekday(day) % 6 === 0
                      ? "text-fg-dim/60"
                      : "text-fg-muted"
                }`}
              >
                {Number(day.slice(8))}
              </span>
            </div>
            {week.hidden[col] > 0 && (
              <button
                onClick={(e) => {
                  e.stopPropagation();
                  onMore({ x: e.clientX, y: e.clientY }, day);
                }}
                title={c.moreTitle(week.hidden[col])}
                className="absolute bottom-0 left-1 rounded px-1 text-[11px] font-medium text-fg-muted hover:bg-raised hover:text-fg"
                style={{ height: PM_CAL_MORE_H }}
              >
                {c.more(week.hidden[col])}
              </button>
            )}
            {creatingOn === day && <PmCalendarAddInput onDone={(title) => onCreateDone(day, title)} />}
          </div>
        );
      })}
      <div className="pointer-events-none absolute inset-0">
        {week.bars.map((bar) => (
          <PmCalendarBarView
            key={bar.task.id}
            project={project}
            bar={bar}
            dragging={draggingId === bar.task.id}
            onPointerDown={(e) => onBarPointerDown(e, bar)}
            onMenu={(at) => onBarMenu(at, bar.task)}
          />
        ))}
      </div>
    </div>
  );
}

function PmCalendarBarView({
  project,
  bar,
  dragging,
  onPointerDown,
  onMenu,
}: {
  project: PmProject;
  bar: PmCalendarBar;
  dragging: boolean;
  onPointerDown: (e: React.PointerEvent<HTMLElement>) => void;
  onMenu: (at: PmMenuAt) => void;
}) {
  const openTask = usePm((s) => s.openTask);
  const { task } = bar;
  const status = project.statuses.find((s) => s.id === task.statusId);
  const done = status?.kind === "done";
  const color = status?.color ?? "var(--color-fg-dim)";
  const span = bar.endCol - bar.startCol + 1;
  const edge = "absolute inset-y-0 w-1.5 cursor-ew-resize";
  return (
    <div
      data-gpv="pm-calendar-bar"
      data-pm-task-id={task.id}
      role="button"
      tabIndex={0}
      title={`${project.key}-${task.seq} ${task.title}`}
      onPointerDown={onPointerDown}
      onClick={(e) => {
        e.stopPropagation();
        openTask(task.id);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target === e.currentTarget) {
          e.preventDefault();
          openTask(task.id);
        }
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        onMenu({ x: e.clientX, y: e.clientY });
      }}
      className={`pointer-events-auto absolute flex cursor-pointer items-center truncate px-1.5 text-[11px] text-fg outline-none focus-visible:ring-1 focus-visible:ring-accent ${
        bar.continuesLeft ? "" : "rounded-l"
      } ${bar.continuesRight ? "" : "rounded-r"} ${done ? "line-through opacity-50" : ""} ${dragging ? "ring-1 ring-accent" : ""}`}
      style={{
        left: `calc(${bar.startCol} * 100% / 7 + 2px)`,
        width: `calc(${span} * 100% / 7 - 4px)`,
        top: PM_CAL_DATE_H + bar.lane * PM_CAL_LANE_H,
        height: PM_CAL_LANE_H - 3,
        background: `color-mix(in srgb, ${color} 28%, transparent)`,
        borderLeft: bar.continuesLeft ? undefined : `3px solid ${color}`,
      }}
    >
      {!bar.continuesLeft && <span className={`${edge} left-0`} />}
      <span title={task.title} className="min-w-0 truncate">{task.title}</span>
      {!bar.continuesRight && <span className={`${edge} right-0`} />}
    </div>
  );
}

/** 빈 칸 클릭의 인라인 입력 — Enter 로 만들고 닫는다, Esc 는 입력만 닫는다(모달까지 가지 않게 먹는다). */
function PmCalendarAddInput({ onDone }: { onDone: (title: string | null) => void }) {
  const msg = useMessages();
  return (
    <input
      autoFocus
      placeholder={msg.pm.calendar.addPlaceholder}
      aria-label={msg.pm.calendar.addPlaceholder}
      onClick={(e) => e.stopPropagation()}
      onPointerDown={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onDone(null);
        } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
          e.preventDefault();
          const title = e.currentTarget.value.trim();
          if (title) onDone(title);
        }
      }}
      onBlur={(e) => {
        if (!e.currentTarget.value.trim()) onDone(null);
      }}
      className="absolute inset-x-1 bottom-1 z-10 h-6 min-w-0 rounded border border-accent bg-raised px-1.5 text-[12px] text-fg outline-none"
    />
  );
}
