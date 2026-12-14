import { Check, Flag, ListChecks, Search, SearchX } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage } from "../../lib/ipc";
import { pmIsOverdue, pmShortDate, pmTodayLocal } from "../../lib/pm-dates";
import type { PmProjectSummary } from "../../lib/pm-types";
import { pmAllTasksGroups, type PmAllTaskItem, type PmAllTasksGroupBy } from "../../lib/pm-view-engine";
import { usePmAllProjects } from "../../queries";
import { usePm } from "../../stores/pm";
import { EmptyState } from "../common/EmptyState";
import { pmPriorityClass, PmStatusBadge } from "./pm-fields";
import { PmAssigneeChips, PmTagChips } from "./pm-label-fields";

const PM_ALL_TASKS_GROUP_BYS: PmAllTasksGroupBy[] = ["project", "due"];

/**
 * 사이드바 "모든 작업"(설계 §4.2) — 프로젝트를 가로질러 작업을 읽고 찾아가는 고정 화면. 뷰 탭 · 툴바 · 편집이 없고
 * 설정도 저장하지 않는다(검색 · 묶기 · 완료 포함은 usePm 의 창 상태). 줄을 누르면 그 프로젝트로 가서 상세를 연다.
 * 데이터는 프로젝트마다 usePmProject 와 같은 쿼리라 프로젝트 화면과 캐시를 나눈다.
 */
export function PmAllTasksView({ projects }: { projects: PmProjectSummary[] }) {
  const msg = useMessages();
  const a = msg.pm.allTasks;
  const search = usePm((s) => s.allTasksSearch);
  const setSearch = usePm((s) => s.setAllTasksSearch);
  const groupBy = usePm((s) => s.allTasksGroupBy);
  const setGroupBy = usePm((s) => s.setAllTasksGroupBy);
  const includeDone = usePm((s) => s.allTasksIncludeDone);
  const setIncludeDone = usePm((s) => s.setAllTasksIncludeDone);
  const results = usePmAllProjects(projects.map((p) => p.id));
  const loaded = results.flatMap((r) => r.data ?? []);
  const failed = results.find((r) => r.error)?.error;
  const loading = results.some((r) => r.isLoading);
  const today = pmTodayLocal();
  const groups = pmAllTasksGroups(loaded, { search, groupBy, includeDone }, today);

  let body: React.ReactNode;
  if (loading && loaded.length === 0) body = <div className="flex h-full items-center justify-center text-xs text-fg-dim">{msg.pm.loading}</div>;
  else if (groups.length === 0)
    body = <EmptyState icon={search.trim() ? SearchX : ListChecks} title={search.trim() ? msg.pm.toolbar.noMatch : a.empty} />;
  else
    body = (
      <div className="h-full overflow-y-auto pb-6">
        {groups.map((g) => (
          <section key={g.key}>
            <div className="sticky top-0 z-[1] flex h-9 items-center gap-2 border-b border-edge bg-base px-4">
              {g.kind === "project" ? (
                <>
                  <span className="size-2.5 shrink-0 rounded-full" style={{ background: g.project.color }} />
                  <span className="min-w-0 truncate text-[12px] font-semibold text-fg">{g.project.name}</span>
                </>
              ) : (
                <span
                  className={`text-[12px] font-semibold uppercase tracking-wide ${g.key === "overdue" ? "text-danger" : "text-fg"}`}
                >
                  {a.dueGroups[g.key]}
                </span>
              )}
              <span className="text-[12px] text-fg-dim">{g.items.length}</span>
            </div>
            {g.items.map((it) => (
              <PmAllTaskRow key={`${it.project.id}:${it.task.id}`} item={it} today={today} />
            ))}
          </section>
        ))}
      </div>
    );

  return (
    <div data-gpv="pm-all-tasks" className="flex h-full min-h-0 flex-col">
      <div className="flex h-10 shrink-0 items-center gap-3 border-b border-edge px-4">
        <ListChecks size={15} className="shrink-0 text-fg-muted" />
        <span className="shrink-0 text-[14px] font-semibold text-fg">{a.item}</span>
        <div className="flex-1" />
        <div role="radiogroup" aria-label={a.item} className="flex shrink-0 rounded border border-edge p-0.5">
          {PM_ALL_TASKS_GROUP_BYS.map((g) => (
            <button
              key={g}
              role="radio"
              aria-checked={g === groupBy}
              onClick={() => setGroupBy(g)}
              className={`rounded px-2 py-0.5 text-[12px] ${
                g === groupBy ? "bg-selection font-semibold text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
              }`}
            >
              {a.groupBy[g]}
            </button>
          ))}
        </div>
        <button
          onClick={() => setIncludeDone(!includeDone)}
          aria-pressed={includeDone}
          title={a.includeDoneTitle}
          className="flex shrink-0 items-center gap-1 rounded px-2 py-1 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
        >
          <span
            className={`flex size-3.5 items-center justify-center rounded-sm border ${
              includeDone ? "border-accent bg-accent text-on-accent" : "border-edge"
            }`}
          >
            {includeDone && <Check size={10} strokeWidth={3} />}
          </span>
          {a.includeDone}
        </button>
        <label className="flex h-6 w-52 shrink-0 items-center gap-1.5 rounded border border-edge bg-raised px-2 focus-within:border-accent">
          <Search size={12} className="shrink-0 text-fg-dim" />
          <input
            value={search}
            placeholder={msg.pm.toolbar.searchPlaceholder}
            aria-label={msg.pm.toolbar.searchPlaceholder}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              // 글자가 있으면 Esc = 지우기(모달까지 닫지 않게 먹는다) — 툴바 검색과 같다.
              if (e.key === "Escape" && search) {
                e.preventDefault();
                e.stopPropagation();
                setSearch("");
              }
            }}
            className="min-w-0 flex-1 bg-transparent text-[12px] text-fg outline-none placeholder:text-fg-dim"
          />
        </label>
      </div>
      {failed !== undefined && failed !== null && (
        <div className="shrink-0 border-b border-edge px-4 py-1.5 text-[12px] text-danger">
          {msg.pm.loadFailed(errorMessage(failed))}
        </div>
      )}
      <div className="min-h-0 flex-1">{body}</div>
    </div>
  );
}

function PmAllTaskRow({ item, today }: { item: PmAllTaskItem; today: string }) {
  const msg = useMessages();
  const { project, task, status } = item;
  const overdue = status?.kind !== "done" && pmIsOverdue(task.dueDate, today);
  const go = () => {
    // selectProject 가 "모든 작업"을 닫고(다른 프로젝트면 상세도 비운다) — 그 뒤에 연다.
    const pm = usePm.getState();
    pm.selectProject(project.id);
    pm.openTask(task.id);
  };
  return (
    <button
      data-gpv="pm-all-task-row"
      data-pm-task-id={task.id}
      onClick={go}
      title={msg.pm.allTasks.rowHint}
      className="flex h-8 w-full items-center gap-2 border-b border-edge/50 px-4 text-left hover:bg-raised/60"
    >
      <span className="size-2 shrink-0 rounded-full" style={{ background: project.color }} />
      <span className="w-16 shrink-0 truncate font-mono text-[11px] text-fg-dim">
        {project.key}-{task.seq}
      </span>
      <span title={task.title} className="min-w-0 truncate text-[13px] text-fg">{task.title}</span>
      <PmTagChips project={project} ids={task.tagIds} max={3} />
      <div className="min-w-2 flex-1" />
      <PmAssigneeChips project={project} ids={task.assigneeIds} max={3} />
      <span
        title={overdue ? `${msg.pm.fields.dueDate} — ${msg.pm.fields.overdue}` : msg.pm.fields.dueDate}
        className={`w-20 shrink-0 text-[12px] ${overdue ? "text-danger" : "text-fg-muted"}`}
      >
        {task.dueDate ? pmShortDate(task.dueDate, today) : ""}
      </span>
      <span title={task.priority ? msg.pm.fields.priorityNames[task.priority] : msg.pm.fields.noPriority}>
        <Flag size={13} className={pmPriorityClass(task.priority)} fill={task.priority ? "currentColor" : "none"} />
      </span>
      <span className="flex w-24 shrink-0 justify-end">
        <PmStatusBadge status={status} />
      </span>
    </button>
  );
}
