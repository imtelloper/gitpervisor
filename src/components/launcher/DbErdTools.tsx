import { Database, Workflow } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { openDbWindow } from "../../lib/floating";
import { useErd } from "../../stores/erd";

/** 모아보기(AggregateTerminals)가 이 창에 떠 있으면 이 이벤트를 받아 그 안의 DB 탭을 연다(preventDefault 로 "받았다"를 알린다). */
export const AGGREGATE_OPEN_DB_EVENT = "gp:aggregate-open-db";

const TOOL_CLASS = "mr-2.5 px-1.5 py-0.5 text-[10px]";

/** 기능 모음 [DB] — 모아보기가 떠 있으면 그 안의 탭, 아니면 DB 창(사용자 지시 2026-12-15: 모아보기 [+] 메뉴에서 옮김). */
export function DbToolButton({ className }: { className?: string }) {
  const msg = useMessages();
  const open = () => {
    const unhandled = window.dispatchEvent(new Event(AGGREGATE_OPEN_DB_EVENT, { cancelable: true }));
    if (unhandled) openDbWindow();
  };
  return (
    <button
      onClick={open}
      data-gpv="db-tool-button"
      title={msg.shell.toolbar.dbExplorerTitle}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg ${className ?? TOOL_CLASS}`}
    >
      <Database size={11} /> {msg.app.aggregate.dbTab}
    </button>
  );
}

/** 기능 모음 [ERD] — 갈래는 스토어가 정한다(모아보기가 떠 있으면 탭, 아니면 ERD 창). */
export function ErdToolButton({ className }: { className?: string }) {
  const msg = useMessages();
  return (
    <button
      onClick={() => useErd.getState().openRoute({ kind: "list" })}
      data-gpv="erd-tool-button"
      title={msg.erd.entry.tabShow}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg ${className ?? TOOL_CLASS}`}
    >
      <Workflow size={11} /> {msg.erd.entry.tab}
    </button>
  );
}
