// 도구 줄을 펼쳤을 때의 수정 내용 — 줄마다 색만 입힌다. 전체 비교는 파일을 열어 본다.
import { useMessages } from "../../i18n/ui-language";
import { shortChatPath } from "../../lib/agent-chat-file-ref";
import type { AgentChatFileEdit } from "../../lib/ipc";

const LINE_CLASS: Record<string, string> = { "+": "bg-add/15 text-fg", "-": "bg-danger/15 text-fg" };

export const EditCounts = ({ edits }: { edits: AgentChatFileEdit[] }) => {
  const sum = (k: "added" | "removed") => edits.reduce((n, e) => n + e[k], 0);
  return (
    <span className="shrink-0 font-mono text-[11px]">
      <span className="text-add">+{sum("added")}</span> <span className="text-danger">−{sum("removed")}</span>
    </span>
  );
};

/** 누르면 앱 뷰어로 연다 — 여는 일은 대화 상자가 한곳에서 한다(AgentChatView 의 openLink). */
export const FilePathLink = ({ path, className = "" }: { path: string; className?: string }) => (
  <a href={path} data-chat-file={path} title={path} className={`truncate text-fg-muted hover:text-accent hover:underline ${className}`}>
    {shortChatPath(path)}
  </a>
);

export function FileEditView({ edit }: { edit: AgentChatFileEdit }) {
  const msg = useMessages();
  // 줄 번호는 새 파일의 것 — 뺀 줄에는 없다.
  return (
    <div className="my-1 overflow-hidden rounded border border-edge bg-panel font-mono text-[11px]">
      <p className="flex items-baseline gap-2 border-b border-edge px-2 py-1">
        <FilePathLink path={edit.path} className="min-w-0 flex-1" />
        <EditCounts edits={[edit]} />
      </p>
      <div className="max-h-80 overflow-auto py-1">
        <div className="w-max min-w-full">
          {edit.hunks.map((h, n) => {
            let at = h.newStart;
            return (
              <div key={n} className={n > 0 ? "mt-1 border-t border-dashed border-edge pt-1" : undefined}>
                {h.lines.map((l, i) => (
                  <div key={i} className={`flex whitespace-pre pr-2 ${LINE_CLASS[l[0]] ?? "text-fg-muted"}`}>
                    <span aria-hidden className="w-10 shrink-0 select-none pr-2 text-right text-fg-dim">
                      {l[0] === "-" || l[0] === "\\" ? "" : at++}
                    </span>
                    <span className="w-3 shrink-0">{l[0]}</span>
                    <span>{l.slice(1)}</span>
                  </div>
                ))}
              </div>
            );
          })}
        </div>
      </div>
      {edit.cut && <p className="border-t border-edge px-2 py-1 text-fg-dim">{msg.agentChat.editCut}</p>}
    </div>
  );
}
