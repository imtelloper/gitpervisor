import { Check, Flag } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import { pmIsOverdue, pmShortDate } from "../../lib/pm-dates";
import type { PmPriority, PmStatus } from "../../lib/pm-types";
import { PM_NONE_KEY, type PmDropPlan, type PmGroup, type PmGroupBy } from "../../lib/pm-view-engine";
import type { PmActions } from "../../queries";

// 프로젝트(작업 관리) 필드 부품 — 목록 행과 작업 상세가 같은 것을 쓴다(설계 §6.3). 2단계(보드 · 표)도 여기서 가져간다.

export type PmMenuAt = { x: number; y: number };

/** 클릭 자리에 뜨는 작은 메뉴. Esc 는 **캡처 단계에서** 먹는다 — 안 그러면 같은 Esc 가 작업 상세 · 모달까지 닫는다. */
export function PmMenu({
  at,
  onClose,
  children,
}: {
  at: PmMenuAt;
  onClose: () => void;
  children: React.ReactNode;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  // 아래쪽이 좁으면 위로 편다(메뉴 높이를 재지 않고 바닥을 클릭 자리에 붙인다).
  const flipUp = at.y > window.innerHeight - 280;
  return (
    <div
      className="fixed inset-0 z-[55]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        role="menu"
        className="fixed min-w-40 rounded-md border border-edge bg-panel py-1 text-[12px] shadow-xl"
        style={{
          left: Math.max(4, Math.min(at.x, window.innerWidth - 210)),
          ...(flipUp ? { bottom: window.innerHeight - at.y } : { top: at.y }),
        }}
      >
        {children}
      </div>
    </div>
  );
}

/** checked 가 있으면 여러 개 고르는 항목(체크 칸)으로 그린다 — 필터 팝오버. 그때는 눌러도 메뉴를 닫지 않는 게 호출자 몫이다. */
export function PmMenuItem({
  onClick,
  children,
  danger,
  active,
  checked,
  disabled,
  title,
}: {
  onClick: () => void;
  children: React.ReactNode;
  danger?: boolean;
  active?: boolean;
  checked?: boolean;
  disabled?: boolean;
  /** 비활성 이유 등 */
  title?: string;
}) {
  return (
    <button
      role={checked === undefined ? "menuitem" : "menuitemcheckbox"}
      aria-checked={checked}
      disabled={disabled}
      title={title}
      onClick={onClick}
      className={`flex w-full items-center gap-2 px-3 py-1.5 text-left ${
        disabled
          ? "cursor-default text-fg-dim/60"
          : `hover:bg-raised ${danger ? "text-danger" : active ? "text-accent" : "text-fg-muted hover:text-fg"}`
      }`}
    >
      {checked !== undefined && (
        <span
          className={`flex size-3.5 shrink-0 items-center justify-center rounded-sm border ${
            checked ? "border-accent bg-accent text-on-accent" : "border-edge"
          }`}
        >
          {checked && <Check size={10} strokeWidth={3} />}
        </span>
      )}
      {children}
    </button>
  );
}

export const menuAtElement = (el: Element): PmMenuAt => {
  const r = el.getBoundingClientRect();
  return { x: r.left, y: r.bottom + 4 };
};

/** 상태 원 — 색 테두리, 완료 종류면 채우고 체크. */
export function PmStatusDot({ status, size = 14 }: { status: PmStatus | undefined; size?: number }) {
  const color = status?.color ?? "currentColor";
  const done = status?.kind === "done";
  return (
    <span
      className="inline-flex shrink-0 items-center justify-center rounded-full border-2"
      style={{ width: size, height: size, borderColor: color, background: done ? color : "transparent" }}
    >
      {done && <Check size={size - 6} strokeWidth={3} className="text-panel" />}
    </span>
  );
}

export function PmStatusBadge({ status }: { status: PmStatus | undefined }) {
  if (!status) return null;
  return (
    <span
      className="inline-flex max-w-32 shrink-0 items-center truncate rounded px-1.5 py-0.5 text-[11px] font-medium"
      style={{ background: `color-mix(in srgb, ${status.color} 20%, transparent)`, color: status.color }}
    >
      {status.name}
    </span>
  );
}

export function PmStatusMenu({
  statuses,
  current,
  at,
  onPick,
  onClose,
}: {
  statuses: PmStatus[];
  current: string;
  at: PmMenuAt;
  onPick: (statusId: string) => void;
  onClose: () => void;
}) {
  return (
    <PmMenu at={at} onClose={onClose}>
      {statuses.map((s) => (
        <PmMenuItem
          key={s.id}
          active={s.id === current}
          onClick={() => {
            onClose();
            if (s.id !== current) onPick(s.id);
          }}
        >
          <PmStatusDot status={s} size={12} />
          <span className="truncate">{s.name}</span>
        </PmMenuItem>
      ))}
    </PmMenu>
  );
}

const PRIORITY_ORDER: PmPriority[] = ["urgent", "high", "normal", "low"];

export function pmPriorityClass(p: PmPriority | null): string {
  switch (p) {
    case "urgent":
      return "text-danger";
    case "high":
      return "text-warn";
    case "normal":
      return "text-accent";
    case "low":
      return "text-fg-muted";
    case null:
      return "text-fg-dim/50";
    default: {
      const never: never = p;
      return never;
    }
  }
}

/** 그룹(목록 헤더 · 보드 열 · 드래그 고스트)의 화면 이름 — 우선순위와 "없음"은 엔진이 이름을 모른다(PmGroup 주석). */
export function pmGroupDisplayName(msg: Messages, group: PmGroup, groupBy: PmGroupBy): string {
  if (group.priority) return msg.pm.fields.priorityNames[group.priority];
  if (group.key === PM_NONE_KEY && !group.status) return groupBy === "status" ? group.name : msg.pm.toolbar.noneGroup[groupBy];
  return group.name;
}

/** 그룹 머리 — 상태는 상태 원과 상태 색 이름, 우선순위는 깃발, 이름표는 색 점, "없음"은 빈 점. */
export function PmGroupTitle({ group, groupBy }: { group: PmGroup; groupBy: PmGroupBy }) {
  const msg = useMessages();
  const name = pmGroupDisplayName(msg, group, groupBy);
  let mark: React.ReactNode;
  if (group.status) mark = <PmStatusDot status={group.status} size={12} />;
  else if (group.priority) mark = <Flag size={13} className={pmPriorityClass(group.priority)} fill="currentColor" />;
  else if (group.color) mark = <span className="size-2.5 shrink-0 rounded-full" style={{ background: group.color }} />;
  else mark = <span className="size-2.5 shrink-0 rounded-full border border-fg-dim" />;
  return (
    <>
      {mark}
      <span
        className="min-w-0 truncate text-[12px] font-semibold uppercase tracking-wide"
        style={group.status ? { color: group.status.color } : undefined}
      >
        {name}
      </span>
    </>
  );
}

/** 우선순위 깃발 버튼 + 메뉴. withLabel 이면 이름도 쓴다(상세). */
export function PmPriorityPicker({
  value,
  onChange,
  withLabel,
}: {
  value: PmPriority | null;
  onChange: (p: PmPriority | null) => void;
  withLabel?: boolean;
}) {
  const msg = useMessages();
  const [at, setAt] = useState<PmMenuAt | null>(null);
  const label = value ? msg.pm.fields.priorityNames[value] : msg.pm.fields.noPriority;
  return (
    <>
      <button
        onClick={(e) => {
          e.stopPropagation();
          setAt(menuAtElement(e.currentTarget));
        }}
        title={`${msg.pm.fields.priority}: ${label}`}
        aria-label={`${msg.pm.fields.priority}: ${label}`}
        className={`flex shrink-0 items-center gap-1 rounded px-1 py-0.5 hover:bg-raised ${pmPriorityClass(value)}`}
      >
        <Flag size={13} fill={value ? "currentColor" : "none"} />
        {withLabel && <span className="text-[12px] text-fg">{label}</span>}
      </button>
      {at && (
        <PmMenu at={at} onClose={() => setAt(null)}>
          {[...PRIORITY_ORDER, null].map((p) => (
            <PmMenuItem
              key={p ?? "none"}
              active={p === value}
              onClick={() => {
                setAt(null);
                if (p !== value) onChange(p);
              }}
            >
              <Flag size={13} className={pmPriorityClass(p)} fill={p ? "currentColor" : "none"} />
              {p ? msg.pm.fields.priorityNames[p] : msg.pm.fields.noPriority}
            </PmMenuItem>
          ))}
        </PmMenu>
      )}
    </>
  );
}

/**
 * 날짜 칸 — 평소엔 짧은 날짜("12/11"), 누르면 `<input type="date">`. 포커스를 떠나거나 Enter 면 저장, Esc 면 취소, 비우면 null.
 * 입력을 늘 띄우지 않는 이유: 행마다 네이티브 날짜 입력은 "연도-월-일" 전체를 그려 목록이 비좁고, 짧은 표시는 못 한다.
 */
export function PmDateField({
  value,
  today,
  onChange,
  label,
  warnOverdue,
  className,
  placeholder,
}: {
  value: string | null;
  today: string;
  onChange: (v: string | null) => void;
  label: string;
  /** 비었을 때 보일 글자 — 생략하면 "날짜". 한 줄에 날짜 칸이 둘이면(시작 · 마감) 어느 칸인지 보이게 준다. */
  placeholder?: string;
  /** 지난 날짜를 위험 색으로(마감일) */
  warnOverdue?: boolean;
  className?: string;
}) {
  const msg = useMessages();
  const [editing, setEditing] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const cancelled = useRef(false);
  const typed = useRef(false);
  useEffect(() => {
    if (!editing) return;
    cancelled.current = false;
    typed.current = false;
    const el = inputRef.current;
    el?.focus();
    try {
      el?.showPicker();
    } catch {
      // showPicker 를 못 쓰는 엔진(일부 WebKitGTK)·사용자 제스처 밖 호출 — 입력칸에 직접 쳐서 고칠 수 있으니 그대로 둔다.
    }
  }, [editing]);

  if (editing) {
    return (
      <input
        ref={inputRef}
        type="date"
        aria-label={label}
        defaultValue={value ?? ""}
        onClick={(e) => e.stopPropagation()}
        // 입력마다가 아니라 포커스를 떠날 때 저장한다 — 연도를 한 자리씩 치면 "0002-12-03" 같은 중간값도 유효한 날짜라
        // input 이벤트마다 저장하면 이력에 그 값들이 줄줄이 남는다. Enter 도 blur 를 거친다.
        onBlur={(e) => {
          setEditing(false);
          if (cancelled.current) return;
          const v = e.currentTarget.value || null;
          if (v !== value) onChange(v);
        }}
        // 달력에서 고른 날짜는 그 자리에서 저장한다 — blur 만 기다리면 고른 뒤에도 입력칸이 남아 "저장됐나"가 안 보인다.
        // 손으로 치는 중(typed)의 change 는 위 이유로 넘긴다.
        onChange={(e) => {
          if (!typed.current) e.currentTarget.blur();
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape" || e.key === "Enter") {
            e.preventDefault();
            e.stopPropagation();
            cancelled.current = e.key === "Escape";
            e.currentTarget.blur();
          } else {
            typed.current = true;
          }
        }}
        className={`rounded border border-edge bg-raised px-1 text-[12px] text-fg ${className ?? ""}`}
      />
    );
  }
  const overdue = warnOverdue && pmIsOverdue(value, today);
  return (
    <button
      onClick={(e) => {
        e.stopPropagation();
        setEditing(true);
      }}
      title={overdue ? `${label} — ${msg.pm.fields.overdue}` : label}
      aria-label={value ? `${label}: ${value}` : label}
      className={`shrink-0 rounded px-1 py-0.5 text-left text-[12px] hover:bg-raised ${
        overdue ? "text-danger" : value ? "text-fg-muted" : "text-fg-dim/60"
      } ${className ?? ""}`}
    >
      {value ? pmShortDate(value, today) : (placeholder ?? msg.pm.fields.noDate)}
    </button>
  );
}

/**
 * 포인터 드래그를 놓은 직후의 click 하나를 삼킨다 — 안 그러면 놓은 자리의 행 · 버튼이 눌린 것으로 처리된다.
 * click 은 pointerup 바로 뒤 같은 작업 안에서 오므로 0ms 뒤에 거둔다: 창 밖에서 놓아 click 이 안 오면
 * 리스너가 남아 다음 진짜 클릭을 먹는다.
 */
export function pmSwallowNextClick(): void {
  const swallow = (e: MouseEvent) => {
    e.stopPropagation();
    e.preventDefault();
  };
  window.addEventListener("click", swallow, { capture: true, once: true });
  window.setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
}

/** 드래그 중에는 글자 선택이 따라 늘어나지 않게 — useDragSize 와 같은 처리. */
export function pmSetDragSelecting(dragging: boolean): void {
  document.body.style.userSelect = dragging ? "none" : "";
  // 누른 순간(임계 거리 전)에 이미 잡힌 선택 시작점을 버린다 — 안 버리면 놓은 뒤 카드가 옮겨 그려지면서
  // 시작점~놓은 자리 사이의 글자가 통째로 선택된 채 남는다(보드에서 열을 건너 끌 때 실제로 그랬다).
  if (dragging) window.getSelection()?.removeAllRanges();
}

/** 드래그로 보지 않는 손떨림 — 이보다 덜 움직이면 클릭이다. */
const PM_DRAG_THRESHOLD_PX = 4;

/**
 * 포인터 드래그 한 번 — 목록 행과 보드 카드가 같이 쓴다. 임계 거리를 넘은 뒤에야 onStart, 놓으면 onEnd(실제로 끌었을 때만).
 * 입력칸에서 시작한 누름은 글자 선택이라 드래그로 보지 않는다.
 * 놓는 순간(pointerup)을 못 받으면 — 끄는 중 Alt+Tab · 다른 창이 앞에 뜸 · 포인터 취소 — 버튼 없이 움직여도 끌기가 이어지고
 * 다음 클릭에 엉뚱한 자리로 저장된다. 그래서 그런 기미(buttons 0 · pointercancel · 창 blur)가 보이면 저장 없이 onCancel 로 끝낸다.
 */
export function pmPointerDrag(
  e: React.PointerEvent,
  h: { onStart: () => void; onMove: (ev: PointerEvent) => void; onEnd: () => void; onCancel?: () => void },
): void {
  if (e.button !== 0) return;
  if (e.target instanceof HTMLElement && e.target.closest("input, textarea")) return;
  const sx = e.clientX;
  const sy = e.clientY;
  const pointerId = e.pointerId;
  let active = false;
  const stop = () => {
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onPointerCancel);
    window.removeEventListener("blur", cancel);
  };
  const cancel = () => {
    stop();
    if (!active) return;
    pmSetDragSelecting(false);
    h.onCancel?.();
  };
  const onPointerCancel = (ev: PointerEvent) => {
    if (ev.pointerId === pointerId) cancel();
  };
  const onMove = (ev: PointerEvent) => {
    // 다른 포인터(터치 중 마우스 호버 등)의 buttons 0 으로 끌기를 끊지 않게 — 누른 그 포인터만 본다.
    if (ev.pointerId !== pointerId) return;
    // 마우스 왼쪽 · 펜 접촉 · 터치 접촉 중이면 buttons 의 1 비트가 서 있다. 0 이면 이미 떼졌는데 pointerup 을 놓친 것이다.
    if (ev.buttons === 0) {
      cancel();
      return;
    }
    if (!active) {
      if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < PM_DRAG_THRESHOLD_PX) return;
      active = true;
      pmSetDragSelecting(true);
      h.onStart();
    }
    h.onMove(ev);
  };
  const onUp = () => {
    stop();
    if (!active) return;
    pmSetDragSelecting(false);
    pmSwallowNextClick();
    h.onEnd();
  };
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onPointerCancel);
  window.addEventListener("blur", cancel);
}

/** 놓은 뒤의 계획(pmDropPlan)을 커맨드로 — 목록 · 보드가 같이 쓴다. */
export function pmRunDropPlan(actions: PmActions, projectId: string, taskId: string, plan: PmDropPlan): void {
  switch (plan.kind) {
    case "none":
      return;
    case "change":
      void actions.changeTasks(projectId, [taskId], plan.changes);
      return;
    case "move":
      void actions.moveTasks(projectId, [taskId], plan.beforeId, plan.changes);
      return;
    default: {
      const never: never = plan;
      return never;
    }
  }
}
