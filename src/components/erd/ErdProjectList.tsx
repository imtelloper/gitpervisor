import {
  Clock,
  Copy,
  EllipsisVertical,
  ExternalLink,
  GitBranchPlus,
  GitCompare,
  Loader2,
  Plus,
  Settings,
  Table2,
  Trash2,
  Workflow,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { ErdProjectSummary } from "../../lib/erd-types";
import { openErdWindow } from "../../lib/floating";
import { errorMessage, ipc } from "../../lib/ipc";
import { useErd } from "../../stores/erd";
import { useUi } from "../../stores/ui";
import { MenuItem } from "../workspace/TerminalPane";
import { ErdCompareModal } from "./ErdCompareModal";
import { ErdNewVersionModal } from "./ErdNewVersionModal";

interface Group {
  key: string;
  name: string;
  order: number;
  projects: ErdProjectSummary[];
}

const NONE_KEY = "__none__";

function formatDate(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? "-" : date.toLocaleDateString();
}

/** 버전 내림차순 (semver 류 숫자 비교, 폴백 문자열) */
function compareVersionDesc(a: string | null, b: string | null): number {
  const pa = (a ?? "").split(".");
  const pb = (b ?? "").split(".");
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const x = parseInt(pa[i] ?? "0", 10);
    const y = parseInt(pb[i] ?? "0", 10);
    if (Number.isNaN(x) || Number.isNaN(y)) break;
    if (x !== y) return y - x;
  }
  return (b ?? "").localeCompare(a ?? "");
}

function buildGroups(projects: ErdProjectSummary[], uncategorized: string): Group[] {
  const map = new Map<string, Group>();
  for (const p of projects) {
    // 제품군이 지정돼 있고 이름까지 조회된 경우만 실제 그룹. 삭제된 제품군(이름 null)은 미분류로 묶는다.
    const plId = p.productLineName ? p.productLineId : null;
    const key = plId ?? NONE_KEY;
    const name = plId ? (p.productLineName ?? uncategorized) : uncategorized;
    const order = plId ? (p.productLineSortOrder ?? 9999) : 9999;
    let g = map.get(key);
    if (!g) {
      g = { key, name, order, projects: [] };
      map.set(key, g);
    }
    g.projects.push(p);
  }
  const groups = Array.from(map.values());
  // 제품군 정렬 순서(드래그) → 같으면 이름순. 미분류는 항상 맨 뒤.
  groups.sort((a, b) => {
    if (a.key === NONE_KEY) return 1;
    if (b.key === NONE_KEY) return -1;
    return a.order - b.order || a.name.localeCompare(b.name);
  });
  for (const g of groups) {
    g.projects.sort((a, b) => {
      const n = a.name.localeCompare(b.name);
      return n !== 0 ? n : compareVersionDesc(a.version, b.version);
    });
  }
  return groups;
}

/** ERD 카드 그리드 — nexus ErdProjectList. 카드 메뉴(⋮·우클릭): 설정·새 버전·버전 비교·복제·새 창으로 열기·삭제. */
export function ErdProjectList({
  projects,
  loading,
  totalCount,
  onEdit,
  onChanged,
  onCreate,
}: {
  projects: ErdProjectSummary[];
  loading: boolean;
  /** 검색 필터 적용 전 전체 수 */
  totalCount: number;
  onEdit: (project: ErdProjectSummary) => void;
  onChanged: () => void;
  onCreate: () => void;
}) {
  const msg = useMessages();
  const t = msg.erd.list;
  const openRoute = useErd((s) => s.openRoute);
  const [newVersionTarget, setNewVersionTarget] = useState<ErdProjectSummary | null>(null);
  const [compareBase, setCompareBase] = useState<ErdProjectSummary | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; project: ErdProjectSummary } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!menu) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent ? e.key === "Escape" : !menuRef.current?.contains(e.target as Node)) setMenu(null);
    };
    window.addEventListener("pointerdown", close, true);
    window.addEventListener("keydown", close, true);
    return () => {
      window.removeEventListener("pointerdown", close, true);
      window.removeEventListener("keydown", close, true);
    };
  }, [menu]);

  const openProject = (id: string) => openRoute({ kind: "editor", projectId: id });

  const handleDuplicate = async (project: ErdProjectSummary) => {
    try {
      await ipc.erdProjectDuplicate(project.id);
      onChanged();
    } catch (e) {
      useUi.getState().pushToast("error", t.duplicateFailed(errorMessage(e)));
    }
  };

  const handleDelete = (project: ErdProjectSummary) => {
    useUi.getState().askConfirm({
      title: t.deleteTitle,
      message: t.deleteMessage(project.name),
      confirmLabel: t.deleteConfirm,
      danger: true,
      onConfirm: () => {
        ipc
          .erdProjectDelete(project.id)
          .then(onChanged)
          .catch((e) => useUi.getState().pushToast("error", t.deleteFailed(errorMessage(e))));
      },
    });
  };

  if (loading) {
    return (
      <div role="status" className="flex items-center justify-center gap-2 py-20 text-[13px] text-fg-dim">
        <Loader2 size={16} className="animate-spin" />
        {t.loading}
      </div>
    );
  }

  if (totalCount === 0) {
    return (
      <div className="flex flex-col items-center gap-3 py-20 text-center">
        <Workflow size={48} className="text-fg-dim" />
        <h2 className="text-lg font-semibold">{t.emptyTitle}</h2>
        <p className="max-w-md text-[13px] text-fg-dim">{t.emptyDesc}</p>
        <button
          onClick={onCreate}
          className="inline-flex items-center gap-1.5 rounded bg-accent px-3 py-1.5 text-[13px] font-semibold text-on-accent hover:bg-accent-hover"
        >
          <Plus size={15} />
          {msg.erd.toolbar.create}
        </button>
      </div>
    );
  }

  if (projects.length === 0) {
    return <p className="py-20 text-center text-[13px] text-fg-dim">{t.noResults}</p>;
  }

  const renderCard = (project: ErdProjectSummary) => (
    <div
      key={project.id}
      role="button"
      tabIndex={0}
      aria-label={t.openAria(project.name)}
      onClick={() => openProject(project.id)}
      onContextMenu={(e) => {
        e.preventDefault();
        setMenu({ x: e.clientX, y: e.clientY, project });
      }}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          openProject(project.id);
        }
      }}
      className="group flex cursor-pointer flex-col overflow-hidden rounded-md border border-edge bg-panel transition hover:-translate-y-0.5 hover:border-accent hover:shadow-lg focus-visible:border-accent focus-visible:outline-none"
    >
      {project.thumbnail && (
        <div className="flex h-[76px] items-center justify-center overflow-hidden border-b border-edge bg-raised">
          <img src={project.thumbnail} alt="" className="h-full w-full object-cover" />
        </div>
      )}
      <div className="flex flex-1 flex-col gap-2 px-4 py-3">
        <div className="flex items-start justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            <h3 className="truncate text-[14px] font-semibold">{project.name}</h3>
            {project.version && (
              <span className="shrink-0 rounded bg-accent/15 px-1.5 py-0.5 text-[10px] font-semibold text-accent">
                {project.version}
              </span>
            )}
          </div>
          <button
            aria-label={t.menuAria(project.name)}
            onClick={(e) => {
              e.stopPropagation();
              const r = e.currentTarget.getBoundingClientRect();
              setMenu({ x: r.right - 200, y: r.bottom + 4, project });
            }}
            className="shrink-0 rounded p-1 text-fg-dim opacity-0 hover:bg-raised hover:text-fg focus-visible:opacity-100 group-hover:opacity-100"
          >
            <EllipsisVertical size={16} />
          </button>
        </div>
        <p className="truncate text-[12px] text-fg-dim">{project.description || t.noDescription}</p>
        <div className="mt-auto flex items-center gap-4 border-t border-edge pt-2 text-[11px] text-fg-dim">
          <span className="inline-flex items-center gap-1">
            <Table2 size={13} />
            {t.tableCount(project.tableCount)}
          </span>
          <span className="inline-flex items-center gap-1">
            <Clock size={13} />
            {t.updatedAt(formatDate(project.updatedAt))}
          </span>
        </div>
      </div>
    </div>
  );

  const groups = buildGroups(projects, msg.erd.common.uncategorized);
  const grouped = groups.some((g) => g.key !== NONE_KEY);
  const grid = "grid grid-cols-[repeat(auto-fill,minmax(232px,1fr))] items-start gap-3";
  const run = (fn: (p: ErdProjectSummary) => void) => () => {
    if (!menu) return;
    const p = menu.project;
    setMenu(null);
    fn(p);
  };

  return (
    <>
      {grouped ? (
        groups.map((g) => (
          <section key={g.key} className="mb-6">
            <div className="mb-2 flex items-center gap-2">
              <h2 className="text-[14px] font-semibold">{g.name}</h2>
              <span className="rounded bg-raised px-1.5 text-[11px] text-fg-dim">{g.projects.length}</span>
            </div>
            <div className={grid}>{g.projects.map(renderCard)}</div>
          </section>
        ))
      ) : (
        <div className={grid}>{projects.map(renderCard)}</div>
      )}

      {menu && (
        <div
          ref={menuRef}
          style={{
            left: Math.max(0, Math.min(menu.x, window.innerWidth - 210)),
            top: Math.min(menu.y, window.innerHeight - 210),
          }}
          className="fixed z-50 min-w-[200px] rounded border border-edge bg-panel py-1 text-[12px] shadow-lg"
        >
          <MenuItem icon={<Settings size={13} />} label={t.menuSettings} onClick={run(onEdit)} />
          <MenuItem icon={<GitBranchPlus size={13} />} label={t.menuNewVersion} onClick={run(setNewVersionTarget)} />
          <MenuItem icon={<GitCompare size={13} />} label={t.menuCompare} onClick={run(setCompareBase)} />
          <MenuItem icon={<Copy size={13} />} label={t.menuDuplicate} onClick={run((p) => void handleDuplicate(p))} />
          <MenuItem
            icon={<ExternalLink size={13} />}
            label={t.menuOpenWindow}
            onClick={run((p) => openErdWindow({ kind: "editor", projectId: p.id }))}
          />
          <MenuItem icon={<Trash2 size={13} />} label={t.menuDelete} danger onClick={run(handleDelete)} />
        </div>
      )}

      {newVersionTarget && (
        <ErdNewVersionModal base={newVersionTarget} onClose={() => setNewVersionTarget(null)} onSaved={onChanged} />
      )}
      {compareBase && (
        <ErdCompareModal base={compareBase} candidates={projects} onClose={() => setCompareBase(null)} />
      )}
    </>
  );
}
