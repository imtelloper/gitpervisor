import { ArrowLeft, RotateCcw, Trash2 } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { pmShortDateTime } from "../../lib/pm-dates";
import type { PmProject } from "../../lib/pm-types";
import { pmTrashBundleSize, pmTrashRoots } from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";
import { EmptyState } from "../common/EmptyState";

/** 휴지통 — 지운 묶음의 맨 위 작업만 보이고, 복원하면 함께 지워진 하위 작업도 돌아온다(설계 §5). */
export function PmTrash({ project }: { project: PmProject }) {
  const msg = useMessages();
  const actions = usePmActions();
  const setTrashOpen = usePm((s) => s.setTrashOpen);
  const roots = pmTrashRoots(project);
  return (
    <div data-gpv="pm-trash" className="flex h-full flex-col">
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-edge px-3">
        <button
          onClick={() => setTrashOpen(false)}
          className="flex items-center gap-1 rounded px-1.5 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
        >
          <ArrowLeft size={13} /> {msg.pm.header.backToList}
        </button>
        <span className="text-[12px] text-fg-dim">{msg.pm.trash.note}</span>
      </div>
      {roots.length === 0 ? (
        <EmptyState icon={Trash2} title={msg.pm.trash.empty} />
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto">
          {roots.map((t) => {
            const bundle = pmTrashBundleSize(project, t.id);
            return (
              <div key={t.id} className="flex h-9 items-center gap-3 border-b border-edge/50 px-4">
                <span className="w-14 shrink-0 truncate font-mono text-[11px] text-fg-dim">
                  {project.key}-{t.seq}
                </span>
                <span title={t.title} className="min-w-0 flex-1 truncate text-[13px] text-fg">{t.title}</span>
                {bundle > 0 && <span className="shrink-0 text-[11px] text-fg-dim">{msg.pm.trash.withSubtasks(bundle)}</span>}
                <span className="shrink-0 text-[11px] text-fg-dim">
                  {msg.pm.trash.deletedAt(pmShortDateTime(t.deletedAt ?? ""))}
                </span>
                <button
                  onClick={() => void actions.restoreTasks(project.id, [t.id])}
                  className="flex shrink-0 items-center gap-1 rounded px-2 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
                >
                  <RotateCcw size={12} /> {msg.pm.trash.restore}
                </button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
