import { ArrowDownUp, Check, ChevronsDownUp, ChevronsUpDown, Columns3, Download, Filter, Layers, ListTree, Plus, Search } from "lucide-react";
import { useState } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import {
  PM_TABLE_COLUMNS,
  PM_TABLE_OPTIONAL_COLUMNS,
  pmTableToggleColumn,
  pmTableVisibleColumns,
} from "../../lib/pm-table";
import type { PmFieldKey, PmProject, PmView, PmViewConfig } from "../../lib/pm-types";
import {
  PM_NONE_KEY,
  PM_PRIORITIES,
  pmBoardGroupBy,
  pmFilterFormFromRules,
  pmFilterRulesFromForm,
  pmGroupByOf,
  pmSubtaskCounts,
  type PmDueFilter,
  type PmFilterForm,
  type PmGroupBy,
} from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { menuAtElement, PmMenu, PmMenuItem, PmStatusDot, type PmMenuAt } from "./pm-fields";
import { pmExportTableCsv } from "./PmTableView";

const PM_GROUP_OPTIONS: PmGroupBy[] = ["status", "priority", "assignees", "tags"];
const PM_SUBTASK_MODES: PmViewConfig["subtasks"][] = ["hidden", "nested", "flat"];
const PM_SORT_FIELDS = ["status", "priority", "dueDate", "startDate", "title", "seq", "createdAt", "updatedAt"] as const;
const PM_DUE_OPTIONS: PmDueFilter[] = ["any", "overdue", "dueToday", "week", "none"];

/** 정렬 키 이름 — 툴바 메뉴에 없는 키(MCP 가 넣은 담당자 · 예상 시간 정렬)도 버튼에는 이름이 보여야 한다. */
function pmSortFieldName(msg: Messages, field: PmFieldKey): string {
  switch (field) {
    case "status":
    case "priority":
    case "dueDate":
    case "startDate":
    case "title":
    case "seq":
    case "createdAt":
    case "updatedAt":
      return msg.pm.toolbar.sortFields[field];
    case "assignees":
    case "tags":
      return msg.pm.toolbar.groupNames[field];
    case "estimate":
      return msg.pm.fields.estimate;
    default: {
      const never: never = field;
      return never;
    }
  }
}

type PmToolbarMenu = "group" | "subtasks" | "sort" | "filter" | "columns";

/**
 * 뷰 탭 아래 한 줄 — 그룹 · 하위 작업 · 정렬 · 필터 · 완료 표시 · 검색 · [+ 작업](설계 §4.2).
 * 바꾸는 즉시 뷰를 저장한다(전부 이산적인 선택이라 디바운스가 필요 없다). 검색어만 창마다의 임시 상태다.
 */
export function PmToolbar({ project, view, board, addDisabled }: { project: PmProject; view: PmView; board: boolean; addDisabled: boolean }) {
  const msg = useMessages();
  const t = msg.pm.toolbar;
  const actions = usePmActions();
  const search = usePm((s) => s.search);
  const setSearch = usePm((s) => s.setSearch);
  const setQuickAddFirst = usePm((s) => s.setQuickAddFirst);
  const expandedTasks = usePm((s) => s.expandedTasks);
  const setTasksExpanded = usePm((s) => s.setTasksExpanded);
  const [menu, setMenu] = useState<{ kind: PmToolbarMenu; at: PmMenuAt } | null>(null);
  const config = view.config;
  // 캘린더는 그룹 · 하위 작업 · 정렬을 안 쓴다(날짜가 자리를 정하고, 하위 작업도 독립 항목이다).
  const calendar = view.kind === "calendar";
  // 간트는 늘 트리라 그룹 · 하위 작업이 뜻이 없다. 정렬은 형제 순서로 쓴다.
  const gantt = view.kind === "gantt";
  // 표는 그룹 없이 하위 작업도 독립 줄로 그린다 — 그룹 · 하위 작업이 뜻이 없다. 정렬은 열 머리와 같은 값.
  const table = view.kind === "table";
  const update =(patch: Partial<PmViewConfig>) =>
    void actions.saveView(project.id, { ...view, config: { ...config, ...patch } });
  const open = (kind: PmToolbarMenu) => (e: React.MouseEvent<HTMLElement>) =>
    setMenu({ kind, at: menuAtElement(e.currentTarget) });
  const close = () => setMenu(null);

  const groupBy = board ? pmBoardGroupBy(config) : pmGroupByOf(config.groupBy);
  const groupName = groupBy === null ? t.groupNames.none : t.groupNames[groupBy];
  const sortKey = config.sort[0];
  const rules = config.filter.rules;
  const form = pmFilterFormFromRules(rules);
  const setForm = (next: PmFilterForm) =>
    update({ filter: { op: "and", rules: pmFilterRulesFromForm(next, rules) } });
  const toggleIn = (field: "status" | "priority" | "assignees" | "tags", value: string) => {
    const cur = form[field];
    setForm({ ...form, [field]: cur.includes(value) ? cur.filter((v) => v !== value) : [...cur, value] });
  };
  const tableColumns = pmTableVisibleColumns(config.columns);
  // [전체 펼치기 · 접기] — 하위 작업을 접었다 펴는 뷰(목록의 중첩 · 간트)에서만. 대상은 이 프로젝트의 하위 작업 있는 작업 전부다.
  const treeView = gantt || (view.kind === "list" && config.subtasks === "nested");
  const parentIds = treeView ? [...pmSubtaskCounts(project).keys()] : [];
  const allExpanded = parentIds.every((id) => id in expandedTasks);

  return (
    <div data-gpv="pm-toolbar" className="flex h-9 shrink-0 items-center gap-1 border-b border-edge px-3">
      {!calendar && !gantt && !table && (
        <>
          <PmToolbarButton data-gpv="pm-group-button" onClick={open("group")} changed={groupBy !== "status"}>
            <Layers size={13} /> {groupBy !== "status" ? t.groupValue(groupName) : t.group}
          </PmToolbarButton>
          <PmToolbarButton onClick={open("subtasks")} changed={config.subtasks !== "nested"}>
            <ListTree size={13} />
            {config.subtasks !== "nested" ? t.subtasksValue(t.subtaskModes[config.subtasks]) : t.subtasks}
          </PmToolbarButton>
        </>
      )}
      {!calendar && (
        <PmToolbarButton data-gpv="pm-sort-button" onClick={open("sort")} changed={sortKey !== undefined} title={t.sortHint}>
          <ArrowDownUp size={13} />
          {sortKey ? t.sortValue(pmSortFieldName(msg, sortKey.field), sortKey.dir === "desc") : t.sort}
        </PmToolbarButton>
      )}
      <PmToolbarButton data-gpv="pm-filter-button" onClick={open("filter")} changed={rules.length > 0}>
        <Filter size={13} /> {rules.length > 0 ? t.filterCount(rules.length) : t.filter}
      </PmToolbarButton>
      <PmToolbarButton
        onClick={() => update({ showDone: !config.showDone })}
        changed={false}
        pressed={config.showDone}
        title={t.showDoneTitle}
      >
        <span
          className={`flex size-3.5 items-center justify-center rounded-sm border ${
            config.showDone ? "border-accent bg-accent text-on-accent" : "border-edge"
          }`}
        >
          {config.showDone && <Check size={10} strokeWidth={3} />}
        </span>
        {t.showDone}
      </PmToolbarButton>
      {parentIds.length > 0 && (
        <PmToolbarButton
          data-gpv="pm-expand-all"
          onClick={() => setTasksExpanded(parentIds, !allExpanded)}
          changed={false}
          title={allExpanded ? t.collapseAllTitle : t.expandAllTitle}
        >
          {allExpanded ? <ChevronsDownUp size={13} /> : <ChevronsUpDown size={13} />}
          {allExpanded ? t.collapseAll : t.expandAll}
        </PmToolbarButton>
      )}
      <div className="flex-1" />
      <label className="flex h-6 w-52 items-center gap-1.5 rounded border border-edge bg-raised px-2 focus-within:border-accent">
        <Search size={12} className="shrink-0 text-fg-dim" />
        <input
          data-gpv="pm-search"
          value={search}
          placeholder={t.searchPlaceholder}
          aria-label={t.searchPlaceholder}
          onChange={(e) => setSearch(e.target.value)}
          onKeyDown={(e) => {
            // 글자가 있으면 Esc = 지우기(모달까지 닫지 않게 먹는다). 비어 있으면 평소처럼 바깥 층으로 보낸다.
            if (e.key === "Escape" && search) {
              e.preventDefault();
              e.stopPropagation();
              setSearch("");
            }
          }}
          className="min-w-0 flex-1 bg-transparent text-[12px] text-fg outline-none placeholder:text-fg-dim"
        />
      </label>
      {table && (
        <PmToolbarButton
          data-gpv="pm-table-columns"
          onClick={open("columns")}
          changed={tableColumns.length < PM_TABLE_COLUMNS.length}
          title={msg.pm.table.columnsMenuTitle}
        >
          <Columns3 size={13} /> {msg.pm.table.columnsMenu}
        </PmToolbarButton>
      )}
      {table && (
        <PmToolbarButton
          data-gpv="pm-table-export"
          onClick={() => void pmExportTableCsv(project, view, search, msg)}
          changed={false}
          title={msg.pm.table.exportTitle}
        >
          <Download size={13} /> {msg.pm.table.export}
        </PmToolbarButton>
      )}
      <button
        onClick={() => setQuickAddFirst(true)}
        disabled={addDisabled}
        title={
          calendar
            ? msg.pm.calendar.addTaskTitle
            : gantt
              ? msg.pm.gantt.addTaskTitle
              : table
                ? msg.pm.table.addTaskTitle
                : t.addTaskTitle
        }
        className="flex items-center gap-1 rounded bg-accent px-2 py-1 text-[12px] font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
      >
        <Plus size={13} /> {t.addTask}
      </button>

      {menu?.kind === "group" && (
        <PmMenu at={menu.at} onClose={close}>
          {[...PM_GROUP_OPTIONS, ...(board ? [] : [null])].map((g) => (
            <PmMenuItem
              key={g ?? PM_NONE_KEY}
              active={g === groupBy}
              onClick={() => {
                close();
                if (g !== groupBy) update({ groupBy: g });
              }}
            >
              {g === null ? t.groupNames.none : t.groupNames[g]}
            </PmMenuItem>
          ))}
        </PmMenu>
      )}
      {menu?.kind === "subtasks" && (
        <PmMenu at={menu.at} onClose={close}>
          {PM_SUBTASK_MODES.map((m) => (
            <PmMenuItem
              key={m}
              active={m === config.subtasks}
              onClick={() => {
                close();
                if (m !== config.subtasks) update({ subtasks: m });
              }}
            >
              {t.subtaskModes[m]}
            </PmMenuItem>
          ))}
        </PmMenu>
      )}
      {menu?.kind === "sort" && (
        <PmMenu at={menu.at} onClose={close}>
          <PmMenuItem
            active={sortKey === undefined}
            onClick={() => {
              close();
              if (sortKey !== undefined) update({ sort: [] });
            }}
          >
            {t.sortManual}
          </PmMenuItem>
          <div className="my-1 border-t border-edge" />
          {PM_SORT_FIELDS.map((f) => {
            const on = sortKey?.field === f;
            return (
              <PmMenuItem
                key={f}
                active={on}
                onClick={() => {
                  close();
                  update({ sort: [{ field: f, dir: on && sortKey?.dir === "asc" ? "desc" : "asc" }] });
                }}
              >
                <span className="flex-1">{t.sortFields[f]}</span>
                {on && <span className="text-[11px]">{sortKey?.dir === "desc" ? "↓" : "↑"}</span>}
              </PmMenuItem>
            );
          })}
        </PmMenu>
      )}
      {menu?.kind === "filter" && (
        <PmMenu at={menu.at} onClose={close}>
          <div className="max-h-[70vh] w-60 overflow-y-auto">
            <PmFilterSection title={t.filterSections.status}>
              {project.statuses.map((s) => (
                <PmMenuItem key={s.id} checked={form.status.includes(s.id)} onClick={() => toggleIn("status", s.id)}>
                  <PmStatusDot status={s} size={12} />
                  <span className="truncate">{s.name}</span>
                </PmMenuItem>
              ))}
            </PmFilterSection>
            <PmFilterSection title={t.filterSections.priority}>
              {[
                ...PM_PRIORITIES.map((p) => ({ key: p, name: msg.pm.fields.priorityNames[p] })),
                { key: PM_NONE_KEY, name: msg.pm.fields.noPriority },
              ].map((p) => (
                <PmMenuItem key={p.key} checked={form.priority.includes(p.key)} onClick={() => toggleIn("priority", p.key)}>
                  {p.name}
                </PmMenuItem>
              ))}
            </PmFilterSection>
            {(["assignees", "tags"] as const).map((field) => {
              const labels = field === "tags" ? project.tags : project.members;
              return (
                <PmFilterSection key={field} title={t.filterSections[field]}>
                  {labels.length === 0 && <div className="px-3 py-1 text-fg-dim">{t.noLabels}</div>}
                  {labels.map((l) => (
                    <PmMenuItem key={l.id} checked={form[field].includes(l.id)} onClick={() => toggleIn(field, l.id)}>
                      <span className="size-2.5 shrink-0 rounded-full" style={{ background: l.color }} />
                      <span className="truncate">{l.name}</span>
                    </PmMenuItem>
                  ))}
                </PmFilterSection>
              );
            })}
            <PmFilterSection title={t.filterSections.due}>
              {PM_DUE_OPTIONS.map((d) => (
                <PmMenuItem
                  key={d}
                  active={form.due === d}
                  onClick={() => {
                    if (d !== form.due) setForm({ ...form, due: d });
                  }}
                >
                  {t.dueOptions[d]}
                </PmMenuItem>
              ))}
            </PmFilterSection>
          </div>
          <div className="my-1 border-t border-edge" />
          <PmMenuItem
            disabled={rules.length === 0}
            onClick={() => {
              close();
              update({ filter: { op: "and", rules: [] } });
            }}
          >
            {t.filterClear}
          </PmMenuItem>
        </PmMenu>
      )}
      {menu?.kind === "columns" && (
        <PmMenu at={menu.at} onClose={close}>
          {/* PmMenuItem 은 data 속성을 안 받아 감싼다 — e2e 가 [data-pm-field] button 으로 찾는다. */}
          {PM_TABLE_OPTIONAL_COLUMNS.map((f) => (
            <div key={f} data-pm-field={f}>
              <PmMenuItem
                checked={tableColumns.includes(f)}
                onClick={() => update({ columns: pmTableToggleColumn(config.columns, f) })}
              >
                {msg.pm.table.columns[f]}
              </PmMenuItem>
            </div>
          ))}
          <div className="my-1 border-t border-edge" />
          <div data-gpv="pm-table-columns-reset">
            <PmMenuItem
              disabled={config.columns.every((c) => c.width === null)}
              onClick={() => {
                close();
                update({ columns: config.columns.map((c) => ({ ...c, width: null })) });
              }}
            >
              {msg.pm.table.resetColumnWidths}
            </PmMenuItem>
          </div>
        </PmMenu>
      )}
    </div>
  );
}

function PmToolbarButton({
  onClick,
  changed,
  pressed,
  title,
  children,
  "data-gpv": dataGpv,
}: {
  onClick: (e: React.MouseEvent<HTMLElement>) => void;
  /** 기본값이 아닌 설정 — 강조색 */
  changed: boolean;
  pressed?: boolean;
  title?: string;
  children: React.ReactNode;
  "data-gpv"?: string;
}) {
  return (
    <button
      data-gpv={dataGpv}
      onClick={onClick}
      title={title}
      aria-pressed={pressed}
      className={`flex items-center gap-1 rounded px-2 py-1 text-[12px] hover:bg-raised ${
        changed ? "text-accent" : "text-fg-muted hover:text-fg"
      }`}
    >
      {children}
    </button>
  );
}

function PmFilterSection({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="pb-1">
      <div className="px-3 pb-0.5 pt-2 text-[11px] font-semibold uppercase tracking-wide text-fg-dim">{title}</div>
      {children}
    </div>
  );
}
