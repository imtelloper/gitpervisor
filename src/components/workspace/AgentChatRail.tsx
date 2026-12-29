// 오른쪽 눈금 — 내가 한 말마다 하나. 올리거나 초점을 주면 말의 목록이 펼쳐지고, 누르면 그 자리로 간다.
import { useLayoutEffect, useRef } from "react";

import { useMessages } from "../../i18n/ui-language";

/** 눈금으로 그리는 수 — 목록에는 불러온 말이 다 나온다. */
const TICKS = 24;

export function AgentChatRail({ prompts, onJump }: { prompts: { id: string; text: string }[]; onJump: (id: string) => void }) {
  const msg = useMessages();
  const list = useRef<HTMLUListElement>(null);
  const last = prompts[prompts.length - 1]?.id;
  // 목록은 최근 말이 보이는 자리에서 펼쳐진다.
  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = list.current.scrollHeight;
  }, [last]);
  if (prompts.length < 2) return null;
  return (
    <nav aria-label={msg.agentChat.myPrompts} className="group/rail absolute right-3 top-1/2 z-10 -translate-y-1/2">
      <div aria-hidden className="flex flex-col items-end gap-1 py-2 pl-4 group-focus-within/rail:invisible group-hover/rail:invisible">
        {prompts.slice(-TICKS).map((p) => (
          <span key={p.id} className="h-0.5 w-3 rounded bg-fg-dim" />
        ))}
      </div>
      {/* 숨기지 않고 투명하게 둔다 — 키보드로도 들어올 수 있어야 한다. */}
      <ul
        ref={list}
        className="pointer-events-none absolute right-0 top-1/2 max-h-72 w-72 -translate-y-1/2 overflow-y-auto rounded border border-edge bg-panel py-1 text-xs opacity-0 shadow-lg group-focus-within/rail:pointer-events-auto group-focus-within/rail:opacity-100 group-hover/rail:pointer-events-auto group-hover/rail:opacity-100"
      >
        {prompts.map((p) => (
          <li key={p.id}>
            <button onClick={() => onJump(p.id)} title={p.text.slice(0, 500)} className="block w-full truncate px-2.5 py-1 text-left text-fg-muted hover:bg-raised hover:text-fg">
              {p.text}
            </button>
          </li>
        ))}
      </ul>
    </nav>
  );
}
