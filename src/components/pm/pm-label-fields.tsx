import { Check, Palette, Pencil, Plus, Trash2 } from "lucide-react";
import { Fragment, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { PmLabel, PmProject } from "../../lib/pm-types";
import { usePmActions } from "../../queries";
import { useUi } from "../../stores/ui";
import { PmMenu, type PmMenuAt } from "./pm-fields";
import { PM_PROJECT_COLORS } from "./PmSidebar";

// 태그 · 담당자 부품 — 목록 · 보드 · 상세가 같은 것을 쓴다. 둘은 같은 PmLabel 모양이라 kind 만 갈린다.

export type PmLabelKind = "tags" | "members";

/** 지금 가장 덜 쓰인 색 — 같은 색이 연달아 나오지 않게 한다. */
function leastUsedColor(labels: PmLabel[]): string {
  const used = (c: string) => labels.filter((l) => l.color === c).length;
  return PM_PROJECT_COLORS.reduce((best, c) => (used(c) < used(best) ? c : best), PM_PROJECT_COLORS[0]);
}

function pickLabels(labels: PmLabel[], ids: string[]): PmLabel[] {
  return ids.flatMap((id) => labels.find((l) => l.id === id) ?? []);
}

function overflow<T>(items: T[], max: number | undefined): { shown: T[]; rest: number } {
  const n = max === undefined ? items.length : Math.max(0, max);
  return { shown: items.slice(0, n), rest: items.length - n };
}

function MoreCount({ rest }: { rest: number }) {
  return rest > 0 ? <span className="shrink-0 text-[11px] text-fg-dim">+{rest}</span> : null;
}

export function PmTagChips({ project, ids, max }: { project: PmProject; ids: string[]; max?: number }) {
  const { shown, rest } = overflow(pickLabels(project.tags, ids), max);
  if (shown.length === 0) return null;
  return (
    <span className="flex shrink-0 items-center gap-1">
      {shown.map((t) => (
        <span
          key={t.id}
          className="max-w-24 shrink-0 truncate rounded-full px-1.5 py-px text-[11px] leading-4 whitespace-nowrap"
          style={{ background: `color-mix(in srgb, ${t.color} 20%, transparent)`, color: t.color }}
        >
          {t.name}
        </span>
      ))}
      <MoreCount rest={rest} />
    </span>
  );
}

/** 이름 첫 1~2자 — 공백으로 나뉜 이름이면 단어 머리글자 두 개, 아니면 앞 두 글자. */
function initials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  const chars = words.length > 1 ? words.slice(0, 2).map((w) => [...w][0]) : [...(words[0] ?? "")].slice(0, 2);
  return chars.join("").toUpperCase();
}

export function PmAssigneeChips({ project, ids, max }: { project: PmProject; ids: string[]; max?: number }) {
  const { shown, rest } = overflow(pickLabels(project.members, ids), max);
  if (shown.length === 0) return null;
  return (
    <span className="flex shrink-0 items-center gap-0.5">
      {shown.map((m) => (
        <span
          key={m.id}
          title={m.name}
          aria-label={m.name}
          className="inline-flex h-5 min-w-5 shrink-0 items-center justify-center rounded-full px-0.5 text-[11px] leading-none font-semibold whitespace-nowrap text-white"
          style={{ background: m.color }}
        >
          {initials(m.name)}
        </span>
      ))}
      <MoreCount rest={rest} />
    </span>
  );
}

/** 이름이 겹치는지(대소문자 무시) — except 는 이름을 바꾸는 중인 자기 자신. */
const hasName = (labels: PmLabel[], name: string, except?: string) =>
  labels.some((l) => l.id !== except && l.name.toLowerCase() === name.toLowerCase());

/**
 * 이름표 고르기 메뉴 — 검색 · 체크 목록 · 만들기 · 이름 바꾸기 · 색 바꾸기 · 삭제.
 * 항목을 눌러도 메뉴는 열려 있다(여러 개를 연달아 고른다). Esc 는 PmMenu 가 캡처 단계에서 먹으므로
 * 이름 바꾸는 중이거나 색 줄이 펼쳐져 있으면 그 onClose 가 그것만 접는다(안쪽부터 닫기).
 */
export function PmLabelPicker({
  kind,
  project,
  value,
  onChange,
  at,
  onClose,
}: {
  kind: PmLabelKind;
  project: PmProject;
  value: string[];
  onChange: (ids: string[]) => void;
  at: PmMenuAt;
  onClose: () => void;
}) {
  const msg = useMessages().pm.labels;
  const actions = usePmActions();
  const [query, setQuery] = useState("");
  const [renaming, setRenaming] = useState<{ id: string; name: string } | null>(null);
  const [coloring, setColoring] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const busy = useRef(false);

  const labels = project[kind];
  const q = query.trim();
  const shown = labels.filter((l) => l.name.toLowerCase().includes(q.toLowerCase()));
  const canCreate = q !== "" && !hasName(labels, q);
  const selected = value.filter((id) => labels.some((l) => l.id === id));

  const toggle = (id: string) => onChange(selected.includes(id) ? selected.filter((x) => x !== id) : [...selected, id]);

  const create = async () => {
    if (!canCreate || busy.current) return;
    busy.current = true;
    try {
      const label: PmLabel = { id: crypto.randomUUID(), name: q, color: leastUsedColor(labels) };
      // 프로젝트 변경이 끝난 뒤에 작업 변경을 보낸다 — 순서가 바뀌면 Rust 가 없는 id 라며 거절한다.
      await actions.updateProject(project.id, [{ field: kind, value: [...labels, label] }]);
      onChange([...selected, label.id]);
      setQuery("");
    } finally {
      busy.current = false;
    }
  };

  const commitRename = () => {
    if (!renaming) return;
    const name = renaming.name.trim();
    const current = labels.find((l) => l.id === renaming.id);
    if (!name) return setError(msg.nameEmpty);
    if (hasName(labels, name, renaming.id)) return setError(msg.nameTaken(name));
    setRenaming(null);
    setError(null);
    if (current && current.name !== name) {
      void actions.updateProject(project.id, [
        { field: kind, value: labels.map((l) => (l.id === renaming.id ? { ...l, name } : l)) },
      ]);
    }
  };

  const recolor = (l: PmLabel, color: string) => {
    if (l.color === color) return;
    void actions.updateProject(project.id, [
      { field: kind, value: labels.map((x) => (x.id === l.id ? { ...x, color } : x)) },
    ]);
  };

  const remove = (l: PmLabel) =>
    useUi.getState().askConfirm({
      title: msg.deleteTitle[kind],
      message: msg.deleteMessage[kind](l.name),
      confirmLabel: msg.deleteConfirm,
      danger: true,
      onConfirm: () =>
        void actions.updateProject(project.id, [{ field: kind, value: labels.filter((x) => x.id !== l.id) }]),
    });

  return (
    <PmMenu
      at={at}
      onClose={() => {
        // 지워졌거나 검색어에 걸러진 줄의 입력 · 색 줄은 화면에 없다 — 그걸 접는 데 Esc 를 쓰지 않는다.
        const isShown = (id: string) => shown.some((l) => l.id === id);
        if (renaming && isShown(renaming.id)) {
          setRenaming(null);
          setError(null);
        } else if (coloring && isShown(coloring)) setColoring(null);
        else onClose();
      }}
    >
      <div className="w-56 px-2 pb-1">
        <input
          autoFocus
          value={query}
          placeholder={msg.searchPlaceholder[kind]}
          aria-label={msg.searchPlaceholder[kind]}
          onChange={(e) => setQuery(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) {
              e.preventDefault();
              void create();
            }
          }}
          className="h-7 w-full rounded border border-edge bg-raised px-1.5 text-[12px] text-fg outline-none focus:border-accent"
        />
      </div>
      <div className="max-h-60 overflow-y-auto">
        {shown.map((l) => {
          const on = selected.includes(l.id);
          return renaming?.id === l.id ? (
            <div key={l.id} data-pm-label-id={l.id} className="px-3 py-1">
              <input
                autoFocus
                value={renaming.name}
                aria-label={msg.rename}
                onChange={(e) => {
                  setRenaming({ id: l.id, name: e.currentTarget.value });
                  setError(null);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    commitRename();
                  }
                }}
                className="h-6 w-full rounded border border-accent bg-raised px-1.5 text-[12px] text-fg outline-none"
              />
              {error && <div className="pt-0.5 text-[11px] text-danger">{error}</div>}
            </div>
          ) : (
            <Fragment key={l.id}>
              <div data-pm-label-id={l.id} className="group flex items-center hover:bg-raised">
                <button
                  role="menuitemcheckbox"
                  aria-checked={on}
                  onClick={() => toggle(l.id)}
                  className="flex min-w-0 flex-1 items-center gap-2 py-1.5 pr-1 pl-3 text-left text-fg-muted group-hover:text-fg"
                >
                  <span className="flex w-3 shrink-0 justify-center">{on && <Check size={12} className="text-accent" />}</span>
                  <span className="size-2.5 shrink-0 rounded-full" style={{ background: l.color }} />
                  <span className="truncate">{l.name}</span>
                </button>
                <button
                  onClick={() => {
                    setRenaming({ id: l.id, name: l.name });
                    setError(null);
                  }}
                  title={msg.rename}
                  aria-label={msg.rename}
                  className="shrink-0 rounded p-1 text-fg-dim opacity-0 hover:text-fg group-hover:opacity-100 focus:opacity-100"
                >
                  <Pencil size={12} />
                </button>
                <button
                  onClick={() => setColoring(coloring === l.id ? null : l.id)}
                  title={msg.color}
                  aria-label={msg.color}
                  aria-expanded={coloring === l.id}
                  className={`shrink-0 rounded p-1 text-fg-dim hover:text-fg group-hover:opacity-100 focus:opacity-100 ${coloring === l.id ? "text-fg opacity-100" : "opacity-0"}`}
                >
                  <Palette size={12} />
                </button>
                <button
                  onClick={() => remove(l)}
                  title={msg.delete}
                  aria-label={msg.delete}
                  className="mr-2 shrink-0 rounded p-1 text-fg-dim opacity-0 hover:text-danger group-hover:opacity-100 focus:opacity-100"
                >
                  <Trash2 size={12} />
                </button>
              </div>
              {coloring === l.id && (
                <div className="flex items-center gap-1.5 py-1.5 pr-3 pl-8">
                  {PM_PROJECT_COLORS.map((c) => (
                    <button
                      key={c}
                      data-gpv="pm-label-color"
                      data-pm-color={c}
                      aria-pressed={c === l.color}
                      onClick={() => recolor(l, c)}
                      title={msg.colorTitle(c)}
                      aria-label={msg.colorTitle(c)}
                      className={`size-3.5 rounded-full ${c === l.color ? "ring-2 ring-fg" : "hover:ring-2 hover:ring-edge"}`}
                      style={{ background: c }}
                    />
                  ))}
                </div>
              )}
            </Fragment>
          );
        })}
        {shown.length === 0 && !canCreate && <div className="px-3 py-1.5 text-fg-dim">{msg.empty[kind]}</div>}
      </div>
      {canCreate && (
        <button
          role="menuitem"
          onClick={() => void create()}
          className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-accent hover:bg-raised"
        >
          <Plus size={12} className="shrink-0" />
          <span className="truncate">{msg.create(q)}</span>
        </button>
      )}
    </PmMenu>
  );
}
