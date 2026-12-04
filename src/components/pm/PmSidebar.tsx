import { ListChecks, PanelLeftClose, PanelLeftOpen, Plus } from "lucide-react";
import { useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { PmProjectSummary } from "../../lib/pm-types";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { useUi } from "../../stores/ui";
import { PmMenu, PmMenuItem, pmSetDragSelecting, pmSwallowNextClick, type PmMenuAt } from "./pm-fields";

/** 프로젝트 · 상태 색 고르기 — 데이터 값이라 hex 다(테마 토큰이 아니다: 파일에 저장되고 다른 테마에서도 같은 색이어야 한다). */
export const PM_PROJECT_COLORS = ["#3574f0", "#57965c", "#d6ae58", "#db5c5c", "#a571e6", "#3fb9c6", "#e07b39", "#868a91"];
const PM_KEY_PATTERN = /^[A-Z0-9]{1,6}$/;

/** 드래그로 보지 않는 손떨림 — 이보다 덜 움직이면 클릭이다. */
const DRAG_THRESHOLD_PX = 4;

export function PmSidebar({ projects, selectedId }: { projects: PmProjectSummary[]; selectedId: string | null }) {
  const msg = useMessages();
  const collapsed = usePm((s) => s.sidebarCollapsed);
  const toggleSidebar = usePm((s) => s.toggleSidebar);
  const selectProject = usePm((s) => s.selectProject);
  const creating = usePm((s) => s.creatingProject);
  const setCreating = usePm((s) => s.setCreatingProject);
  const allTasksOpen = usePm((s) => s.allTasksOpen);
  const setAllTasksOpen = usePm((s) => s.setAllTasksOpen);
  const actions = usePmActions();
  const [menu, setMenu] = useState<{ at: PmMenuAt; project: PmProjectSummary } | null>(null);
  /** 드래그 중 끼워 넣을 자리(0..projects.length) */
  const [dropIndex, setDropIndex] = useState<number | null>(null);
  const draggingId = useRef<string | null>(null);

  if (collapsed) {
    return (
      <div className="flex w-8 shrink-0 flex-col items-center border-r border-edge bg-panel pt-2">
        <button
          data-gpv="pm-sidebar-expand"
          onClick={toggleSidebar}
          title={msg.pm.sidebar.expand}
          aria-label={msg.pm.sidebar.expand}
          className="rounded p-1 text-fg-muted hover:bg-raised hover:text-fg"
        >
          <PanelLeftOpen size={14} />
        </button>
      </div>
    );
  }

  const startDrag = (e: React.PointerEvent, id: string) => {
    if (e.button !== 0) return;
    const sx = e.clientX;
    const sy = e.clientY;
    let active = false;
    let index: number | null = null;
    const onMove = (ev: PointerEvent) => {
      if (!active) {
        if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < DRAG_THRESHOLD_PX) return;
        active = true;
        draggingId.current = id;
        pmSetDragSelecting(true);
      }
      const el = document.elementFromPoint(ev.clientX, ev.clientY)?.closest<HTMLElement>("[data-pm-project-index]");
      if (!el) return;
      const r = el.getBoundingClientRect();
      index = Number(el.dataset.pmProjectIndex) + (ev.clientY > r.top + r.height / 2 ? 1 : 0);
      setDropIndex(index);
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      draggingId.current = null;
      setDropIndex(null);
      if (!active) return;
      pmSetDragSelecting(false);
      pmSwallowNextClick(); // 놓은 자리의 click 이 그 프로젝트를 고르지 않게
      if (index === null) return;
      const ids = projects.map((p) => p.id);
      const from = ids.indexOf(id);
      const rest = ids.filter((x) => x !== id);
      const at = index > from ? index - 1 : index;
      rest.splice(at, 0, id);
      if (rest.some((x, i) => x !== ids[i])) void actions.reorderProjects(rest);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  const ui = useUi.getState;
  const rename = (p: PmProjectSummary) =>
    ui().askPrompt({
      title: msg.pm.sidebar.renameTitle,
      defaultValue: p.name,
      confirmLabel: msg.pm.sidebar.renameConfirm,
      validate: (v) => (v.trim() ? null : msg.pm.sidebar.nameEmpty),
      onConfirm: (v) => void actions.updateProject(p.id, [{ field: "name", value: v.trim() }]),
    });
  const changeKey = (p: PmProjectSummary) =>
    ui().askPrompt({
      title: msg.pm.sidebar.keyTitle,
      label: msg.pm.sidebar.keyLabel,
      defaultValue: p.key,
      confirmLabel: msg.pm.sidebar.renameConfirm,
      validate: (v) => (PM_KEY_PATTERN.test(v.trim().toUpperCase()) ? null : msg.pm.sidebar.keyInvalid),
      onConfirm: (v) => void actions.updateProject(p.id, [{ field: "key", value: v.trim().toUpperCase() }]),
    });
  const remove = (p: PmProjectSummary) =>
    ui().askConfirm({
      title: msg.pm.sidebar.deleteTitle,
      message: msg.pm.sidebar.deleteMessage(p.name),
      confirmLabel: msg.pm.sidebar.deleteConfirm,
      danger: true,
      onConfirm: () => void actions.deleteProject(p.id),
    });

  return (
    <div data-gpv="pm-sidebar" className="flex w-56 shrink-0 flex-col border-r border-edge bg-panel">
      <div className="flex h-10 shrink-0 items-center gap-1 px-3">
        <span className="flex-1 text-[11px] font-semibold uppercase tracking-wide text-fg-dim">
          {msg.pm.sidebar.heading}
        </span>
        <button
          onClick={toggleSidebar}
          title={msg.pm.sidebar.collapse}
          aria-label={msg.pm.sidebar.collapse}
          className="rounded p-1 text-fg-muted hover:bg-raised hover:text-fg"
        >
          <PanelLeftClose size={14} />
        </button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-1.5">
        <button
          data-gpv="pm-all-tasks-item"
          onClick={() => setAllTasksOpen(true)}
          title={msg.pm.allTasks.itemTitle}
          aria-pressed={allTasksOpen}
          className={`flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-[13px] ${
            allTasksOpen ? "bg-selection text-fg" : "text-fg-muted hover:bg-raised hover:text-fg"
          }`}
        >
          <ListChecks size={13} className="shrink-0" />
          <span className="min-w-0 flex-1 truncate">{msg.pm.allTasks.item}</span>
        </button>
        <div className="mx-2 my-1 border-t border-edge" />
        {projects.map((p, i) => (
          <div key={p.id} className="relative" data-pm-project-index={i}>
            {dropIndex === i && <PmDropLine top />}
            {dropIndex === projects.length && i === projects.length - 1 && <PmDropLine />}
            <button
              data-gpv="pm-project-item"
              data-pm-project-id={p.id}
              onPointerDown={(e) => startDrag(e, p.id)}
              onClick={() => selectProject(p.id)}
              onContextMenu={(e) => {
                e.preventDefault();
                setMenu({ at: { x: e.clientX, y: e.clientY }, project: p });
              }}
              className={`flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-[13px] ${
                p.id === selectedId ? "bg-selection text-fg" : "text-fg-muted hover:bg-raised hover:text-fg"
              } ${draggingId.current === p.id ? "opacity-50" : ""}`}
            >
              <span className="size-2.5 shrink-0 rounded-full" style={{ background: p.color }} />
              <span className="min-w-0 flex-1 truncate">{p.name}</span>
              {p.openCount > 0 && (
                <span title={msg.pm.sidebar.openCountTitle(p.openCount)} className="shrink-0 text-[11px] text-fg-dim">
                  {p.openCount}
                </span>
              )}
            </button>
          </div>
        ))}
        {creating ? (
          <PmNewProjectInput onDone={() => setCreating(false)} />
        ) : (
          <button
            data-gpv="pm-new-project"
            onClick={() => setCreating(true)}
            className="mt-1 flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-[13px] text-fg-dim hover:bg-raised hover:text-fg"
          >
            <Plus size={13} /> {msg.pm.sidebar.newProject}
          </button>
        )}
      </div>

      {menu && (
        <PmMenu at={menu.at} onClose={() => setMenu(null)}>
          <PmMenuItem onClick={() => (setMenu(null), rename(menu.project))}>{msg.pm.sidebar.rename}</PmMenuItem>
          <PmMenuItem onClick={() => (setMenu(null), changeKey(menu.project))}>{msg.pm.sidebar.changeKey}</PmMenuItem>
          <div className="flex items-center gap-1.5 px-3 py-1.5">
            <span className="mr-1 text-fg-dim">{msg.pm.sidebar.changeColor}</span>
            {PM_PROJECT_COLORS.map((c) => (
              <button
                key={c}
                onClick={() => {
                  setMenu(null);
                  void actions.updateProject(menu.project.id, [{ field: "color", value: c }]);
                }}
                title={msg.pm.sidebar.colorTitle(c)}
                aria-label={msg.pm.sidebar.colorTitle(c)}
                className={`size-3.5 rounded-full ${c === menu.project.color ? "ring-2 ring-fg" : "hover:ring-2 hover:ring-edge"}`}
                style={{ background: c }}
              />
            ))}
          </div>
          <div className="my-1 border-t border-edge" />
          <PmMenuItem danger onClick={() => (setMenu(null), remove(menu.project))}>
            {msg.pm.sidebar.delete}
          </PmMenuItem>
        </PmMenu>
      )}
    </div>
  );
}

function PmDropLine({ top }: { top?: boolean }) {
  return <div className={`pointer-events-none absolute inset-x-1 h-0.5 bg-accent ${top ? "-top-px" : "-bottom-px"}`} />;
}

function PmNewProjectInput({ onDone }: { onDone: () => void }) {
  const msg = useMessages();
  const actions = usePmActions();
  const selectProject = usePm((s) => s.selectProject);
  const [busy, setBusy] = useState(false);
  return (
    <input
      autoFocus
      readOnly={busy}
      placeholder={msg.pm.sidebar.newProjectPlaceholder}
      aria-label={msg.pm.sidebar.newProject}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onDone();
        } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
          const name = e.currentTarget.value.trim();
          if (!name) return;
          setBusy(true);
          void actions.createProject(name).then((p) => {
            setBusy(false);
            if (!p) return; // 실패 — 토스트가 떴고 입력은 남겨 다시 시도하게 한다
            selectProject(p.id);
            onDone();
          });
        }
      }}
      onBlur={(e) => {
        if (!busy && !e.currentTarget.value.trim()) onDone();
      }}
      className="mt-1 w-full rounded border border-accent bg-raised px-2 py-1 text-[13px] text-fg outline-none"
    />
  );
}
