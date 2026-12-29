// 채팅 입력칸의 `/` · `@` 목록(DOCS/agent-chat-view-design.md §5) — 고르면 글에 넣기만 한다. 보내기는 그대로 Enter 다.
import { useQuery } from "@tanstack/react-query";
import { useMemo, useState, type KeyboardEvent } from "react";

import { useMessages } from "../../i18n/ui-language";
import { chatCompletionAt, chatFileMention, rankChatCommands, rankChatFiles } from "../../lib/agent-chat-complete";
import { ipc, type SessionAgent } from "../../lib/ipc";

interface Choice {
  key: string;
  label: string;
  detail: string;
  insert: string;
}

const LIST_ID = "agent-chat-completion";

export function useChatCompletion(termId: string, agent: SessionAgent, draft: string, replace: (from: number, to: number, text: string) => void) {
  const msg = useMessages();
  const [caret, setCaret] = useState(0);
  const [active, setActive] = useState(0);
  /** Esc · 고른 뒤 · 초점을 잃은 뒤의 글 — 글이 바뀌면 다시 뜬다. */
  const [closedFor, setClosedFor] = useState<string | null>(null);
  const at = useMemo(() => (closedFor === draft ? null : chatCompletionAt(draft, caret)), [closedFor, draft, caret]);
  const kind = at?.kind;
  const query = at?.query ?? "";

  const files = useQuery({ queryKey: ["agent-chat-files", termId], queryFn: () => ipc.agentChatFiles(termId), enabled: kind === "file", staleTime: 30_000 });
  const added = useQuery({ queryKey: ["agent-chat-commands", termId], queryFn: () => ipc.agentChatCommands(termId), enabled: kind === "command", staleTime: 60_000 });
  const choices = useMemo((): Choice[] => {
    if (kind === "file")
      return rankChatFiles(files.data?.files ?? [], query).map((path) => ({ key: path, label: path, detail: "", insert: chatFileMention(agent, path) }));
    if (kind !== "command") return [];
    const builtin = Object.entries(agent === "claude" ? msg.agentChat.claudeCommands : msg.agentChat.codexCommands);
    return rankChatCommands([...builtin.map(([name, description]) => ({ name, description })), ...(added.data ?? [])], query).map((c) => ({
      key: c.name,
      label: `/${c.name}`,
      detail: c.description,
      insert: `/${c.name} `,
    }));
  }, [kind, query, files.data, added.data, agent, msg]);

  const index = Math.min(active, choices.length - 1);
  const current = choices[index];
  const loading = (kind === "file" && files.isLoading) || (kind === "command" && added.isLoading);
  // 이미 다 친 낱말이면 Enter 는 고르기가 아니라 보내기다.
  const typed = at && draft.slice(at.from, at.to);
  const pick = (c: Choice) => {
    if (!at) return;
    replace(at.from, at.to, c.insert);
    setCaret(at.from + c.insert.length);
    setActive(0);
  };

  const caretMoved = (e: { currentTarget: HTMLTextAreaElement }) => {
    setCaret(e.currentTarget.selectionStart);
    setActive(0);
  };

  return {
    open: at !== null && (choices.length > 0 || loading),
    caretMoved,
    /** 처리했으면 true — 입력칸은 그 키를 더 다루지 않는다. */
    onKeyDown: (e: KeyboardEvent): boolean => {
      if (!at || !current || e.nativeEvent.isComposing || e.keyCode === 229) return false;
      const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
      if (step) setActive((index + step + choices.length) % choices.length);
      else if (e.key === "Escape") setClosedFor(draft);
      else if (e.key === "Tab" && !e.shiftKey) pick(current);
      else if (e.key === "Enter" && !e.shiftKey && current.insert.trim() !== typed) pick(current);
      else return false;
      e.preventDefault();
      return true;
    },
    field: {
      onSelect: caretMoved,
      onBlur: () => setClosedFor(draft),
      onFocus: () => setClosedFor(null),
      "aria-autocomplete": "list" as const,
      "aria-controls": at ? LIST_ID : undefined,
      "aria-activedescendant": at && current ? `${LIST_ID}-${index}` : undefined,
    },
    list: at && (
      <ul
        id={LIST_ID}
        role="listbox"
        aria-label={kind === "file" ? msg.agentChat.completeFiles : msg.agentChat.completeCommands}
        className="absolute inset-x-2 bottom-full z-10 mb-1 max-h-60 overflow-y-auto rounded border border-edge bg-panel py-1 text-xs shadow-lg"
      >
        {choices.map((c, n) => (
          <li
            key={c.key}
            id={`${LIST_ID}-${n}`}
            role="option"
            aria-selected={n === index}
            ref={n === index ? (el) => el?.scrollIntoView({ block: "nearest" }) : undefined}
            // 초점을 입력칸에 둔 채 고른다.
            onMouseDown={(e) => {
              e.preventDefault();
              pick(c);
            }}
            className={`flex cursor-pointer items-baseline gap-3 px-2.5 py-1 ${n === index ? "bg-raised text-fg" : "text-fg-muted hover:bg-raised"}`}
          >
            <span className={`truncate font-mono text-[11px] ${c.detail ? "max-w-[45%] shrink-0" : ""}`}>{c.label}</span>
            {c.detail && <span className="min-w-0 truncate text-fg-dim">{c.detail}</span>}
          </li>
        ))}
        {choices.length === 0 && loading && <li className="px-2.5 py-1 text-fg-dim">{msg.agentChat.completeLoading}</li>}
      </ul>
    ),
  };
}
