import { ChevronDown, ChevronRight } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { pmTodayLocal } from "../../lib/pm-dates";
import type { PmProject, PmView } from "../../lib/pm-types";
import {
  pmDropPlan,
  pmGroupByOf,
  pmRowDropTarget,
  pmRowsLayout,
  type PmDropTarget,
  type PmGroup,
  type PmGroupBy,
  type PmTaskRow,
} from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { DragGhost, type DragGhostHandle } from "../common/DragGhost";
import { pmGroupDisplayName, PmGroupTitle, pmPointerDrag, pmRunDropPlan, type PmMenuAt } from "./pm-fields";
import { PmQuickAddField } from "./PmQuickAdd";
import { PmStatusManageMenu } from "./PmStatusManage";
import { PmTaskRowView, type PmRowDropLine } from "./PmTaskRow";

/**
 * 목록 뷰 — 그룹 · 행 · 빠른 추가(설계 §4.3). 줄 배열은 순수 함수 `pmRowsLayout` 이 만든다.
 * 행이 수천 개가 되면 DB 결과 표처럼 보이는 행만 그린다(설계 §6.2) — 지금은 통째로 그린다(재어 보고 붙인다).
 */
export function PmRowsView({ project, view }: { project: PmProject; view: PmView }) {
  const msg = useMessages();
  const collapsed = usePm((s) => s.collapsedGroups);
  const expanded = usePm((s) => s.expandedTasks);
  const search = usePm((s) => s.search);
  const quickAddFirst = usePm((s) => s.quickAddFirst);
  const actions = usePmActions();
  const config = view.config;
  const today = pmTodayLocal();
  const rows = useMemo(
    () =>
      pmRowsLayout(project, config, {
        collapsedGroups: new Set(Object.keys(collapsed)),
        expandedTasks: new Set(Object.keys(expanded)),
        search,
        today,
      }),
    [project, config, collapsed, expanded, search, today],
  );
  const groupBy = pmGroupByOf(config.groupBy);
  const sorted = config.sort.length > 0;
  const ghostRef = useRef<DragGhostHandle>(null);
  const [drop, setDrop] = useState<{ index: number; line: PmRowDropLine } | null>(null);
  const [draggingKey, setDraggingKey] = useState<string | null>(null);
  const [statusMenu, setStatusMenu] = useState<{ at: PmMenuAt; statusId: string } | null>(null);

  // 툴바 [+ 작업]: 첫 그룹이 접혀 있으면 펼쳐야 그 빠른 추가가 그려져 요청을 받는다.
  useEffect(() => {
    if (!quickAddFirst) return;
    const head = rows[0];
    if (head?.kind === "group" && head.collapsed) usePm.getState().toggleGroup(head.group.key);
  }, [quickAddFirst, rows]);

  const startDrag = (e: React.PointerEvent, row: PmTaskRow) => {
    let target: PmDropTarget | null = null;
    const label = `${project.key}-${row.task.seq} ${row.task.title}`;
    const groupName = (key: string | null) => {
      if (key === null || groupBy === null) return "";
      for (const r of rows) if (r.kind === "group" && r.group.key === key) return pmGroupDisplayName(msg, r.group, groupBy);
      return "";
    };
    const clear = () => {
      ghostRef.current?.update(null);
      setDrop(null);
      setDraggingKey(null);
    };
    pmPointerDrag(e, {
      onStart: () => setDraggingKey(row.key),
      onMove: (ev) => {
        const el = document.elementFromPoint(ev.clientX, ev.clientY)?.closest<HTMLElement>("[data-pm-row-index]");
        target = null;
        let hint: { index: number; line: PmRowDropLine } | null = null;
        if (el) {
          const index = Number(el.dataset.pmRowIndex);
          const r = el.getBoundingClientRect();
          const lower = ev.clientY > r.top + r.height / 2;
          target = pmRowDropTarget(rows, project.tasks, row, index, lower);
          if (target && sorted) {
            // 정렬 중에는 자리가 뜻이 없다 — 다른 그룹이면 그 그룹 헤더만 표시한다.
            const key = target.groupKey;
            const head = key === row.groupKey ? -1 : rows.findIndex((x) => x.kind === "group" && x.group.key === key);
            hint = head >= 0 ? { index: head, line: "inside" } : null;
          } else if (target) {
            hint = { index, line: rows[index]?.kind === "task" ? (lower ? "below" : "above") : "inside" };
          }
        }
        setDrop((cur) => (cur?.index === hint?.index && cur?.line === hint?.line ? cur : hint));
        ghostRef.current?.update({ x: ev.clientX, y: ev.clientY, label, dest: target ? groupName(target.groupKey) : null });
      },
      onEnd: () => {
        clear();
        if (!target) return;
        pmRunDropPlan(actions, project.id, row.task.id, pmDropPlan(project, groupBy, sorted, row.task, row.groupKey, target));
      },
      onCancel: clear,
    });
  };

  const firstQuickAdd = rows.findIndex((r) => r.kind === "quickAdd");
  const menuStatus = statusMenu ? project.statuses.find((s) => s.id === statusMenu.statusId) : undefined;
  return (
    <div data-gpv="pm-rows" className="h-full overflow-y-auto pb-6">
      {rows.map((r, i) => {
        const line = drop?.index === i ? drop.line : null;
        switch (r.kind) {
          case "group":
            return (
              <PmGroupHeader
                key={r.key}
                index={i}
                group={r.group}
                groupBy={groupBy ?? "status"}
                count={r.count}
                collapsed={r.collapsed}
                dropInside={line !== null}
                onStatusMenu={r.group.status ? (at) => setStatusMenu({ at, statusId: r.group.key }) : undefined}
              />
            );
          case "task":
            return (
              <PmTaskRowView
                key={r.key}
                index={i}
                row={r}
                project={project}
                today={today}
                dropLine={line}
                dragging={draggingKey === r.key}
                onPointerDown={(e) => startDrag(e, r)}
              />
            );
          case "quickAdd":
            return (
              <div
                key={r.key}
                data-gpv="pm-quick-add"
                data-pm-row-index={i}
                className={`flex h-8 items-center border-b border-edge/50 pl-9 pr-3 ${line !== null ? "ring-1 ring-inset ring-accent" : ""}`}
              >
                <PmQuickAddField project={project} groupBy={groupBy} groupKey={r.groupKey} first={i === firstQuickAdd} />
              </div>
            );
          default: {
            const never: never = r;
            return never;
          }
        }
      })}
      <DragGhost ref={ghostRef} />
      {statusMenu && menuStatus && (
        <PmStatusManageMenu project={project} status={menuStatus} at={statusMenu.at} onClose={() => setStatusMenu(null)} />
      )}
    </div>
  );
}

function PmGroupHeader({
  index,
  group,
  groupBy,
  count,
  collapsed,
  dropInside,
  onStatusMenu,
}: {
  index: number;
  group: PmGroup;
  groupBy: PmGroupBy;
  count: number;
  collapsed: boolean;
  dropInside: boolean;
  /** 상태 그룹이면 우클릭 = 상태 관리 메뉴 */
  onStatusMenu?: (at: PmMenuAt) => void;
}) {
  const msg = useMessages();
  const toggleGroup = usePm((s) => s.toggleGroup);
  const name = pmGroupDisplayName(msg, group, groupBy);
  return (
    <div
      data-gpv="pm-group-header"
      data-pm-row-index={index}
      data-pm-group-key={group.key}
      onContextMenu={
        onStatusMenu
          ? (e) => {
              e.preventDefault();
              onStatusMenu({ x: e.clientX, y: e.clientY });
            }
          : undefined
      }
      className={`sticky top-0 z-[1] flex h-9 items-center gap-2 border-b border-edge bg-base px-3 ${
        dropInside ? "ring-1 ring-inset ring-accent" : ""
      }`}
    >
      <button
        onClick={() => toggleGroup(group.key)}
        title={msg.pm.rows.groupToggle(name)}
        aria-label={msg.pm.rows.groupToggle(name)}
        aria-expanded={!collapsed}
        className="flex min-w-0 items-center gap-2 rounded px-1 py-0.5 text-fg hover:bg-raised"
      >
        {collapsed ? <ChevronRight size={14} className="text-fg-dim" /> : <ChevronDown size={14} className="text-fg-dim" />}
        <PmGroupTitle group={group} groupBy={groupBy} />
      </button>
      <span className="text-[12px] text-fg-dim">{count}</span>
    </div>
  );
}
