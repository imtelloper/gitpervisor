import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { PmProject } from "../../lib/pm-types";
import { PM_NONE_KEY, pmGroupChange, type PmGroupBy } from "../../lib/pm-view-engine";
import { pmKeys, usePmActions } from "../../queries";
import { usePm } from "../../stores/pm";

/**
 * 그룹(목록) · 열(보드) 맨 아래 빠른 추가 — Enter 로 추가하고 입력에 포커스를 남긴다(연달아 치기), Esc 로 취소.
 * 상태가 아닌 그룹이면 작업을 만든 뒤 그 그룹의 값을 넣는다(만들기 계약에는 상태만 있다). first 면 툴바 [+ 작업] 요청을 받는다.
 */
export function PmQuickAddField({
  project,
  groupBy,
  groupKey,
  first,
}: {
  project: PmProject;
  groupBy: PmGroupBy | null;
  groupKey: string | null;
  first: boolean;
}) {
  const msg = useMessages();
  const actions = usePmActions();
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const requested = usePm((s) => first && s.quickAddFirst);
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!requested) return;
    usePm.getState().setQuickAddFirst(false);
    setOpen(true);
  }, [requested]);
  useEffect(() => {
    if (open) inputRef.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [open]);

  const create = async (title: string) => {
    const id = crypto.randomUUID();
    const statusId = groupBy === "status" ? groupKey : null;
    const ok = await actions.createTask(project.id, { id, title, parentId: null, statusId });
    if (!ok || groupBy === null || groupBy === "status" || groupKey === null) return;
    // 만든 뒤의 작업은 응답으로 갈아 끼운 캐시에 있다 — props 의 project 는 만들기 전 사본이다.
    const task = qc.getQueryData<PmProject>(pmKeys.project(project.id))?.tasks.find((t) => t.id === id);
    if (!task) return;
    const changes = pmGroupChange(project, groupBy, task, PM_NONE_KEY, groupKey);
    if (changes.length > 0) void actions.changeTasks(project.id, [id], changes);
  };

  return open ? (
    <input
      ref={inputRef}
      autoFocus
      placeholder={msg.pm.rows.quickAddPlaceholder}
      aria-label={msg.pm.rows.quickAdd}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          setOpen(false);
        } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
          const title = e.currentTarget.value.trim();
          if (!title) return;
          e.currentTarget.value = "";
          void create(title);
        }
      }}
      onBlur={(e) => {
        if (!e.currentTarget.value.trim()) setOpen(false);
      }}
      className="h-6 min-w-0 flex-1 rounded border border-accent bg-raised px-2 text-[13px] text-fg outline-none"
    />
  ) : (
    <button
      onClick={() => setOpen(true)}
      className="flex h-full min-h-6 flex-1 items-center gap-1.5 rounded px-1 text-left text-[12px] text-fg-dim hover:bg-raised hover:text-fg"
    >
      <Plus size={13} /> {msg.pm.rows.quickAdd}
    </button>
  );
}
