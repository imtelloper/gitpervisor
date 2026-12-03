import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { agentOf, openTerminalWith, useStartAgent } from "../../lib/agent-launch";
import type { Project } from "../../lib/ipc";
import { useCreateWorktree } from "../../queries";
import { useUi } from "../../stores/ui";

/** 새 워크트리 — 이름(브랜치·폴더) · 기준 · 시작 에이전트를 받아 만들고, 그 프로젝트를 골라 터미널을 연다
 *  (DOCS/agent-worktree-orchestration-design.md §3.4). 이름 검사는 백엔드가 한다(git check-ref-format). */
export function WorktreeCreateDialog({ project, onClose }: { project: Project; onClose: () => void }) {
  const msg = useMessages();
  const t = msg.git.worktree;
  const create = useCreateWorktree();
  const startAgent = useStartAgent();
  const [name, setName] = useState("");
  const [base, setBase] = useState("");
  const [agent, setAgent] = useState(startAgent);
  const trimmed = name.trim();

  const submit = () => {
    if (!trimmed || create.isPending) return;
    create.mutate(
      { projectId: project.id, name: trimmed, base: base.trim() || null },
      {
        onSuccess: (created) => {
          useUi.getState().selectProject(created.id);
          openTerminalWith(created.id, agent);
          onClose();
        },
      },
    );
  };

  const onEnter = (e: React.KeyboardEvent) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    e.stopPropagation();
    submit();
  };

  const inputClass =
    "mt-1 w-full rounded border border-edge bg-raised px-2.5 py-1.5 text-[13px] outline-none focus:border-accent";

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50" onClick={onClose}>
      <div
        data-worktree-create-dialog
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
        <div className="font-semibold">{t.createTitle(project.name)}</div>
        <div className="mt-1 break-all text-[12px] text-fg-dim">{t.createHint(`${project.path}.worktrees`)}</div>
        <label className="mt-3 block text-[12px] text-fg-muted">
          {t.nameLabel}
          <input
            autoFocus
            name="worktree-name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={onEnter}
            placeholder={t.namePlaceholder}
            className={inputClass}
          />
        </label>
        <label className="mt-3 block text-[12px] text-fg-muted">
          {t.baseLabel}
          <input
            name="worktree-base"
            value={base}
            onChange={(e) => setBase(e.target.value)}
            onKeyDown={onEnter}
            placeholder={t.basePlaceholder}
            className={inputClass}
          />
        </label>
        <label className="mt-3 block text-[12px] text-fg-muted">
          {t.agentLabel}
          <select
            name="worktree-agent"
            value={agent ?? ""}
            onChange={(e) => setAgent(agentOf(e.target.value))}
            className={inputClass}
          >
            <option value="">{t.agentNone}</option>
            <option value="claude">Claude Code</option>
            <option value="codex">Codex</option>
            <option value="opencode">OpenCode</option>
          </select>
        </label>
        <div className="mt-4 flex justify-end gap-2">
          <button onClick={onClose} className="rounded px-3 py-1.5 text-[13px] text-fg-muted hover:bg-raised">
            {msg.shell.dialogButtons.cancel}
          </button>
          <button
            onClick={submit}
            disabled={!trimmed || create.isPending}
            title={trimmed ? undefined : t.nameRequired}
            className="rounded bg-accent px-3 py-1.5 text-[13px] font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {create.isPending ? t.creating : t.create}
          </button>
        </div>
      </div>
    </div>
  );
}
