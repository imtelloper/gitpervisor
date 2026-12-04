import { ArrowLeft, ArrowRight, CalendarDays, ChartGantt, FolderKanban, Kanban, List, Pencil, Plus, SearchX, Table2, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage } from "../../lib/ipc";
import { pmTodayLocal } from "../../lib/pm-dates";
import { pmViewWithKind } from "../../lib/pm-table";
import type { PmProject, PmView, PmViewKind } from "../../lib/pm-types";
import { pmDefaultViewConfig, pmFilterTasks, pmNextViewName, pmSortTasks } from "../../lib/pm-view-engine";
import { usePmActions, usePmProject, usePmProjects } from "../../queries";
import { usePm } from "../../stores/pm";
import { useUi } from "../../stores/ui";
import { EmptyState } from "../common/EmptyState";
import { PmMenu, PmMenuItem, type PmMenuAt } from "./pm-fields";
import { PmAllTasksView } from "./PmAllTasksView";
import { PmBoardView } from "./PmBoardView";
import { PmCalendarView } from "./PmCalendarView";
import { PmGanttView } from "./PmGanttView";
import { PmRowsView } from "./PmRowsView";
import { PmSidebar } from "./PmSidebar";
import { PmTableView } from "./PmTableView";
import { PmTaskDetail } from "./PmTaskDetail";
import { PmInlineTitle } from "./PmTaskRow";
import { PmToolbar } from "./PmToolbar";
import { PmTrash } from "./PmTrash";

/**
 * 프로젝트(작업 관리) 화면 전체 — 모달(PmModal)과 별도 창(DocWindow 의 PmWindow)이 **같은 이 컴포넌트**를 그린다.
 *
 * Esc 는 여기 한 곳에서 안쪽부터 닫는다: 인라인 편집 · 메뉴는 자기 Esc 를 먼저 먹고(전파를 끊는다) → 작업 상세 → 휴지통 보기 →
 * `onEscapeEmpty`(모달이면 모달 닫기, 창이면 없음). 리스너를 층마다 따로 걸면 한 번의 Esc 에 여러 층이 같이 닫힌다.
 */
export function PmWorkspace({ onEscapeEmpty }: { onEscapeEmpty?: () => void }) {
  const msg = useMessages();
  const { data: projects, error, isLoading } = usePmProjects();
  const storedId = usePm((s) => s.projectId);
  const setCreatingProject = usePm((s) => s.setCreatingProject);
  const allTasksOpen = usePm((s) => s.allTasksOpen);
  const projectId = projects?.some((p) => p.id === storedId) ? storedId : (projects?.[0]?.id ?? null);

  const escRef = useRef(onEscapeEmpty);
  escRef.current = onEscapeEmpty;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const ui = useUi.getState();
      if (ui.confirm || ui.prompt) return; // 그 대화상자의 Esc 다
      const pm = usePm.getState();
      if (pm.openTaskId !== null) {
        pm.openTask(null);
        return;
      }
      if (pm.trashOpen) {
        pm.setTrashOpen(false);
        return;
      }
      escRef.current?.();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  let main: React.ReactNode;
  if (error) main = <EmptyState icon={FolderKanban} title={msg.pm.loadFailed(errorMessage(error))} />;
  else if (isLoading || !projects) main = <PmCenterText text={msg.pm.loading} />;
  else if (allTasksOpen) main = <PmAllTasksView projects={projects} />;
  else if (projectId === null)
    main = (
      <EmptyState
        icon={FolderKanban}
        title={msg.pm.empty.noProjectTitle}
        desc={msg.pm.empty.noProjectDesc}
        action={
          <button
            onClick={() => setCreatingProject(true)}
            className="flex items-center gap-1 rounded bg-accent px-3 py-1.5 text-[12px] font-medium text-on-accent hover:bg-accent-hover"
          >
            <Plus size={13} /> {msg.pm.empty.create}
          </button>
        }
      />
    );
  else main = <PmProjectPane projectId={projectId} />;

  return (
    <div data-gpv="pm-workspace" className="flex h-full min-h-0 w-full bg-base">
      <PmSidebar projects={projects ?? []} selectedId={allTasksOpen ? null : projectId} />
      <div className="relative flex min-w-0 flex-1 flex-col">{main}</div>
    </div>
  );
}

function PmCenterText({ text }: { text: string }) {
  return <div className="flex h-full items-center justify-center text-xs text-fg-dim">{text}</div>;
}

function PmProjectPane({ projectId }: { projectId: string }) {
  const msg = useMessages();
  const { data: project, error } = usePmProject(projectId);
  if (error) return <EmptyState icon={FolderKanban} title={msg.pm.loadFailed(errorMessage(error))} />;
  if (!project) return <PmCenterText text={msg.pm.loading} />;
  return <PmProjectBody project={project} />;
}

/** 뷰가 하나도 없는 파일(Rust 가 막지만 손으로 고친 파일)도 그린다 — 저장할 곳이 없으니 툴바는 숨긴다. */
const PM_FALLBACK_VIEW: PmView = { id: "", name: "", kind: "list", config: pmDefaultViewConfig() };

function PmProjectBody({ project }: { project: PmProject }) {
  const msg = useMessages();
  const actions = usePmActions();
  const trashOpen = usePm((s) => s.trashOpen);
  const setTrashOpen = usePm((s) => s.setTrashOpen);
  const openTaskId = usePm((s) => s.openTaskId);
  const viewId = usePm((s) => s.viewByProject[project.id]);
  const search = usePm((s) => s.search);
  const setSearch = usePm((s) => s.setSearch);
  const stored = project.views.find((v) => v.id === viewId) ?? project.views[0];
  const view = stored ?? PM_FALLBACK_VIEW;
  const board = view.kind === "board";
  const openTask = openTaskId === null ? undefined : project.tasks.find((t) => t.id === openTaskId);
  const filtering = view.config.filter.rules.length > 0 || search.trim() !== "";
  // 표는 하위 작업을 늘 독립 줄로 거른다 — 뷰의 하위 작업 설정(숨김 · 중첩)으로 세면 보일 줄이 있는데 "없음"이 뜬다.
  const matchConfig = view.kind === "table" ? { ...view.config, subtasks: "flat" as const } : view.config;
  const noMatch = filtering && pmFilterTasks(project, matchConfig, search, pmTodayLocal()).length === 0;

  let body: React.ReactNode;
  if (trashOpen) body = <PmTrash project={project} />;
  else if (noMatch)
    body = (
      <EmptyState
        icon={SearchX}
        title={msg.pm.toolbar.noMatch}
        action={
          <button
            onClick={() => {
              setSearch("");
              if (stored && stored.config.filter.rules.length > 0)
                void actions.saveView(project.id, { ...stored, config: { ...stored.config, filter: { op: "and", rules: [] } } });
            }}
            className="rounded border border-edge px-3 py-1.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            {msg.pm.toolbar.clearFilter}
          </button>
        }
      />
    );
  else if (board) body = <PmBoardView project={project} view={view} />;
  else if (view.kind === "calendar")
    // 캘린더에는 계층이 없다 — 하위 작업도 독립 항목으로 넘긴다.
    body = (
      <PmCalendarView
        project={project}
        tasks={pmFilterTasks(project, { ...view.config, subtasks: "flat" }, search, pmTodayLocal())}
        view={view}
      />
    );
  else if (view.kind === "gantt")
    // 간트는 늘 트리로 그린다(하위 작업 버튼을 숨긴다) — 하위 작업을 포함해 넘기고, 형제 순서는 정렬 설정을 따른다.
    body = (
      <PmGanttView
        project={project}
        tasks={pmSortTasks(project, pmFilterTasks(project, { ...view.config, subtasks: "nested" }, search, pmTodayLocal()), view.config.sort)}
        view={view}
      />
    );
  else if (view.kind === "table")
    // key: 다른 뷰 · 프로젝트로 가면 활성 셀 · 고른 줄을 버린다.
    body = <PmTableView key={`${project.id}:${view.id}`} project={project} view={view} />;
  else body = <PmRowsView project={project} view={view} />;

  return (
    <>
      <div className="flex h-10 shrink-0 items-center gap-3 border-b border-edge px-4">
        <span className="size-2.5 shrink-0 rounded-full" style={{ background: project.color }} />
        <span data-gpv="pm-project-title" className="min-w-0 shrink-0 truncate text-[14px] font-semibold text-fg">{project.name}</span>
        <PmViewTabs project={project} selectedId={trashOpen ? null : (stored?.id ?? null)} />
        <div className="flex-1" />
        <button
          data-gpv="pm-trash-button"
          onClick={() => setTrashOpen(!trashOpen)}
          title={msg.pm.header.trashTitle}
          className={`flex shrink-0 items-center gap-1 rounded px-2 py-1 text-[12px] ${
            trashOpen ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
          }`}
        >
          <Trash2 size={13} /> {msg.pm.header.trash}
        </button>
      </div>
      {!trashOpen && stored && <PmToolbar project={project} view={stored} board={board} addDisabled={noMatch} />}
      <div className="min-h-0 flex-1">{body}</div>
      {/* 본문 열(사이드바 제외) 전체를 덮는다 — 기준은 PmWorkspace 의 relative 열. key: 다른 작업을 열면 다시 마운트해
          앞 작업의 설명 디바운스를 flush 하고(언마운트) 편집기 실행 취소 기록도 가른다. */}
      {openTaskId !== null && <PmTaskDetail key={openTaskId} project={project} task={openTask} />}
    </>
  );
}

const PM_VIEW_KINDS: readonly PmViewKind[] = ["list", "board", "calendar", "gantt", "table"];

function PmViewKindIcon({ kind, size }: { kind: PmViewKind; size: number }) {
  switch (kind) {
    case "list":
      return <List size={size} />;
    case "board":
      return <Kanban size={size} />;
    case "calendar":
      return <CalendarDays size={size} />;
    case "gantt":
      return <ChartGantt size={size} />;
    case "table":
      return <Table2 size={size} />;
    default: {
      const never: never = kind;
      return never;
    }
  }
}

/** 뷰 탭 — 클릭 = 고르기, 더블클릭 = 이름 바꾸기, 우클릭 = 메뉴(이름 · 종류 · 좌우 이동 · 삭제), 끝의 [＋] = 새 뷰. 탭 순서 드래그는 없다(메뉴로 옮긴다). */
function PmViewTabs({ project, selectedId }: { project: PmProject; selectedId: string | null }) {
  const msg = useMessages();
  const actions = usePmActions();
  const selectView = usePm((s) => s.selectView);
  const setTrashOpen = usePm((s) => s.setTrashOpen);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ at: PmMenuAt; view: PmView } | null>(null);
  const [addAt, setAddAt] = useState<PmMenuAt | null>(null);
  const pick = (id: string) => {
    selectView(project.id, id);
    setTrashOpen(false);
  };
  const addView = (kind: PmViewKind) => {
    const view: PmView = {
      id: crypto.randomUUID(),
      name: pmNextViewName(msg.pm.views.kindNames[kind], project.views.map((v) => v.name)),
      kind,
      config: pmDefaultViewConfig(),
    };
    void actions.saveView(project.id, view);
    pick(view.id);
  };
  const removeView = (v: PmView) =>
    useUi.getState().askConfirm({
      title: msg.pm.views.deleteTitle,
      message: msg.pm.views.deleteMessage(v.name),
      confirmLabel: msg.pm.views.deleteConfirm,
      danger: true,
      onConfirm: () => void actions.deleteView(project.id, v.id),
    });
  const menuIndex = menu ? project.views.findIndex((v) => v.id === menu.view.id) : -1;
  const moveView = (step: -1 | 1) => {
    const ids = project.views.map((v) => v.id);
    [ids[menuIndex], ids[menuIndex + step]] = [ids[menuIndex + step], ids[menuIndex]];
    setMenu(null);
    void actions.reorderViews(project.id, ids);
  };

  return (
    <div className="flex min-w-0 items-center gap-0.5 overflow-x-auto">
      {project.views.map((v) =>
        v.id === renamingId ? (
          // PmInlineTitle 은 남의 파일이라 속성을 받지 않는다 — contents 래퍼에 달고 테스트는 안쪽 input 을 찾는다.
          <span key={v.id} data-gpv="pm-view-rename-input" className="contents">
            <PmInlineTitle
              initial={v.name}
              className="h-6 w-28 shrink-0 rounded border border-accent bg-raised px-1.5 text-[12px] text-fg outline-none"
              onDone={(next) => {
                setRenamingId(null);
                if (next !== null && next !== v.name) void actions.saveView(project.id, { ...v, name: next });
              }}
            />
          </span>
        ) : (
          <button
            key={v.id}
            data-gpv="pm-view-tab"
            data-pm-view-id={v.id}
            onClick={() => pick(v.id)}
            onDoubleClick={() => setRenamingId(v.id)}
            onContextMenu={(e) => {
              e.preventDefault();
              setMenu({ at: { x: e.clientX, y: e.clientY }, view: v });
            }}
            title={msg.pm.views.tabHint}
            className={`flex shrink-0 items-center gap-1 rounded px-2 py-0.5 text-[12px] ${
              v.id === selectedId ? "bg-selection font-semibold text-accent" : "text-fg-dim hover:bg-raised hover:text-fg"
            }`}
          >
            <PmViewKindIcon kind={v.kind} size={12} />
            {v.name}
          </button>
        ),
      )}
      <button
        data-gpv="pm-view-add"
        onClick={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          setAddAt({ x: r.left, y: r.bottom + 4 });
        }}
        title={msg.pm.views.add}
        aria-label={msg.pm.views.add}
        className="shrink-0 rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
      >
        <Plus size={13} />
      </button>

      {addAt && (
        <PmMenu at={addAt} onClose={() => setAddAt(null)}>
          {PM_VIEW_KINDS.map((k) => (
            <PmMenuItem
              key={k}
              onClick={() => {
                setAddAt(null);
                addView(k);
              }}
            >
              <PmViewKindIcon kind={k} size={13} /> {msg.pm.views.kindNames[k]}
            </PmMenuItem>
          ))}
        </PmMenu>
      )}
      {menu && (
        <PmMenu at={menu.at} onClose={() => setMenu(null)}>
          <PmMenuItem onClick={() => (setMenu(null), setRenamingId(menu.view.id))}>
            <Pencil size={13} /> {msg.pm.views.rename}
          </PmMenuItem>
          {PM_VIEW_KINDS.filter((k) => k !== menu.view.kind).map((k) => (
            <PmMenuItem
              key={k}
              onClick={() => (setMenu(null), void actions.saveView(project.id, pmViewWithKind(menu.view, k)))}
            >
              <PmViewKindIcon kind={k} size={13} /> {msg.pm.views.changeKind(msg.pm.views.kindNames[k])}
            </PmMenuItem>
          ))}
          <div className="my-1 border-t border-edge" />
          {/* PmMenuItem 은 data 속성을 안 받아 감싼다 — e2e 가 [data-gpv] button 으로 찾는다. */}
          <div data-gpv="pm-view-move-left">
            <PmMenuItem disabled={menuIndex <= 0} onClick={() => moveView(-1)}>
              <ArrowLeft size={13} /> {msg.pm.views.moveLeft}
            </PmMenuItem>
          </div>
          <div data-gpv="pm-view-move-right">
            <PmMenuItem disabled={menuIndex < 0 || menuIndex >= project.views.length - 1} onClick={() => moveView(1)}>
              <ArrowRight size={13} /> {msg.pm.views.moveRight}
            </PmMenuItem>
          </div>
          <div className="my-1 border-t border-edge" />
          <PmMenuItem
            danger
            disabled={project.views.length <= 1}
            title={project.views.length <= 1 ? msg.pm.views.lastViewLocked : undefined}
            onClick={() => (setMenu(null), removeView(menu.view))}
          >
            <Trash2 size={13} /> {msg.pm.views.delete}
          </PmMenuItem>
        </PmMenu>
      )}
    </div>
  );
}
