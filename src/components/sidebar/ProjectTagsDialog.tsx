import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { Project } from "../../lib/ipc";
import { useSetProjectTags } from "../../queries";

const sameTag = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** 프로젝트 하나의 태그 편집 — 이미 쓰이는 태그는 토글, 새 태그는 입력해 Enter. */
export function ProjectTagsDialog({
  project,
  allProjects,
  onClose,
}: {
  project: Project;
  allProjects: Project[];
  onClose: () => void;
}) {
  const msg = useMessages();
  const t = msg.shell.projectList;
  const setTags = useSetProjectTags();
  // 순서가 의미를 갖는다 — 첫 태그가 묶어 보기의 기준이라 켠 순서대로 둔다.
  const [selected, setSelected] = useState<string[]>(project.tags);
  const [draft, setDraft] = useState("");

  const known: string[] = [];
  for (const tag of [...allProjects.flatMap((p) => p.tags), ...selected]) {
    if (!known.some((k) => sameTag(k, tag))) known.push(tag);
  }
  known.sort((a, b) => a.localeCompare(b));

  const toggle = (tag: string) =>
    setSelected((s) =>
      s.some((x) => sameTag(x, tag)) ? s.filter((x) => !sameTag(x, tag)) : [...s, tag],
    );

  const addDraft = () => {
    const tag = draft.trim();
    if (tag && !selected.some((x) => sameTag(x, tag))) setSelected((s) => [...s, tag]);
    setDraft("");
  };

  const save = () => {
    // 입력만 하고 Enter 를 안 누른 태그도 넣는다 — 중복은 백엔드가 걷어낸다.
    const tag = draft.trim();
    setTags.mutate({ id: project.id, tags: tag ? [...selected, tag] : selected });
    onClose();
  };

  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50"
      onClick={onClose}
    >
      <div
        className="w-100 rounded-lg border border-edge bg-panel p-4 shadow-xl"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onClose();
          }
        }}
      >
        <div className="font-semibold">{t.tagsDialogTitle(project.name)}</div>
        <div className="mt-1 text-[12px] text-fg-dim">{t.tagsDialogHint}</div>
        <div className="mt-3 flex max-h-48 flex-wrap gap-1.5 overflow-y-auto">
          {known.length === 0 && (
            <span className="text-[12px] text-fg-dim">{t.tagsDialogNone}</span>
          )}
          {known.map((tag) => {
            const on = selected.some((x) => sameTag(x, tag));
            return (
              <button
                key={tag}
                onClick={() => toggle(tag)}
                aria-pressed={on}
                className={`rounded-full border px-2 py-0.5 text-[12px] ${
                  on
                    ? "border-accent bg-accent text-on-accent"
                    : "border-edge text-fg-muted hover:bg-raised hover:text-fg"
                }`}
              >
                {tag}
              </button>
            );
          })}
        </div>
        <input
          autoFocus
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "Enter") return;
            e.preventDefault();
            e.stopPropagation();
            // 빈 입력에서 Enter = 저장 — 태그를 하나 넣고 Enter 두 번이면 끝난다.
            if (draft.trim()) addDraft();
            else save();
          }}
          placeholder={t.tagsDialogNewPlaceholder}
          className="mt-3 w-full rounded border border-edge bg-raised px-2.5 py-1.5 text-[13px] outline-none focus:border-accent"
        />
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded px-3 py-1.5 text-[13px] text-fg-muted hover:bg-raised"
          >
            {msg.shell.dialogButtons.cancel}
          </button>
          <button
            onClick={save}
            className="rounded bg-accent px-3 py-1.5 text-[13px] font-medium text-on-accent hover:bg-accent-hover"
          >
            {t.tagsDialogSave}
          </button>
        </div>
      </div>
    </div>
  );
}
