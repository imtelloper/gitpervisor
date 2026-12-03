import { ArrowLeft, ArrowRight, Pencil, Trash2 } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import type { PmProject, PmStatus, PmStatusKind } from "../../lib/pm-types";
import { pmStatusDeletePlan, pmStatusesCoverKinds, pmStatusMoved } from "../../lib/pm-view-engine";
import { usePmActions } from "../../queries";
import { useUi } from "../../stores/ui";
import { PmMenu, PmMenuItem, PmStatusDot, type PmMenuAt } from "./pm-fields";
import { PM_PROJECT_COLORS } from "./PmSidebar";

const PM_STATUS_KINDS: PmStatusKind[] = ["todo", "active", "done"];

/**
 * 상태 하나의 관리 메뉴 — 보드 열 머리와 목록 그룹 헤더가 같은 것을 쓴다. 바꿀 때마다 상태 세트 전체를 보낸다
 * (`PmProjectChange` statuses). Rust 는 할 일 · 진행 중 · 완료 종류가 하나씩은 남아야 받으므로, 그걸 깨는 항목은 미리 막는다.
 */
export function PmStatusManageMenu({
  project,
  status,
  at,
  onClose,
}: {
  project: PmProject;
  status: PmStatus;
  at: PmMenuAt;
  onClose: () => void;
}) {
  const msg = useMessages();
  const actions = usePmActions();
  const ui = useUi.getState;
  const save = (statuses: PmStatus[], remap: Record<string, string> = {}) =>
    void actions.updateProject(project.id, [{ field: "statuses", value: { statuses, remap } }]);
  const patched = (patch: Partial<PmStatus>) =>
    project.statuses.map((s) => (s.id === status.id ? { ...s, ...patch } : s));
  const index = project.statuses.findIndex((s) => s.id === status.id);
  const plan = pmStatusDeletePlan(project, status.id);

  const rename = () =>
    ui().askPrompt({
      title: msg.pm.statuses.renameTitle,
      defaultValue: status.name,
      confirmLabel: msg.pm.statuses.renameConfirm,
      validate: (v) => (v.trim() ? null : msg.pm.statuses.nameEmpty),
      onConfirm: (v) => {
        if (v.trim() !== status.name) save(patched({ name: v.trim() }));
      },
    });
  const remove = () => {
    if (!plan) return;
    ui().askConfirm({
      title: msg.pm.statuses.deleteTitle,
      message: msg.pm.statuses.deleteMessage(status.name, plan.count, plan.target.name),
      confirmLabel: msg.pm.statuses.deleteConfirm,
      danger: true,
      onConfirm: () => save(plan.statuses, plan.remap),
    });
  };

  return (
    <PmMenu at={at} onClose={onClose}>
      <PmMenuItem onClick={() => (onClose(), rename())}>
        <Pencil size={13} /> {msg.pm.statuses.rename}
      </PmMenuItem>
      <div className="flex items-center gap-1.5 px-3 py-1.5">
        <span className="mr-1 text-fg-dim">{msg.pm.statuses.color}</span>
        {PM_PROJECT_COLORS.map((c) => (
          <button
            key={c}
            onClick={() => {
              onClose();
              if (c !== status.color) save(patched({ color: c }));
            }}
            title={msg.pm.statuses.colorTitle(c)}
            aria-label={msg.pm.statuses.colorTitle(c)}
            className={`size-3.5 rounded-full ${c === status.color ? "ring-2 ring-fg" : "hover:ring-2 hover:ring-edge"}`}
            style={{ background: c }}
          />
        ))}
      </div>
      <div className="my-1 border-t border-edge" />
      {PM_STATUS_KINDS.map((k) => {
        const locked = k !== status.kind && !pmStatusesCoverKinds(patched({ kind: k }));
        return (
          <PmMenuItem
            key={k}
            active={k === status.kind}
            disabled={locked}
            title={locked ? msg.pm.statuses.kindLocked : undefined}
            onClick={() => {
              onClose();
              if (k !== status.kind) save(patched({ kind: k }));
            }}
          >
            <PmStatusDot status={{ ...status, kind: k }} size={12} />
            {msg.pm.statuses.kindNames[k]}
          </PmMenuItem>
        );
      })}
      <div className="my-1 border-t border-edge" />
      <PmMenuItem disabled={index <= 0} onClick={() => (onClose(), save(pmStatusMoved(project.statuses, status.id, -1)))}>
        <ArrowLeft size={13} /> {msg.pm.statuses.moveLeft}
      </PmMenuItem>
      <PmMenuItem
        disabled={index < 0 || index >= project.statuses.length - 1}
        onClick={() => (onClose(), save(pmStatusMoved(project.statuses, status.id, 1)))}
      >
        <ArrowRight size={13} /> {msg.pm.statuses.moveRight}
      </PmMenuItem>
      <div className="my-1 border-t border-edge" />
      <PmMenuItem
        danger
        disabled={!plan}
        title={plan ? undefined : msg.pm.statuses.deleteLocked}
        onClick={() => (onClose(), remove())}
      >
        <Trash2 size={13} /> {msg.pm.statuses.delete}
      </PmMenuItem>
    </PmMenu>
  );
}
