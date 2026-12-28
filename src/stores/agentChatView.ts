// 터미널 칸을 채팅으로 보는가(DOCS/agent-chat-view-design.md §5) — 열림 상태는 창끼리 나누고, 쓰던 글은 이 창에만 둔다.
import { create } from "zustand";

const OPEN_KEY = "gp:agent-chat-open";

function parseOpen(raw: string | null): Record<string, true> {
  if (!raw) return {};
  try {
    const v: unknown = JSON.parse(raw);
    if (!v || typeof v !== "object" || Array.isArray(v)) return {};
    return Object.fromEntries(Object.entries(v).filter(([, on]) => on === true)) as Record<string, true>;
  } catch {
    return {}; // 손상된 값 — 모두 터미널로 보는 것이 안전한 기본값이다
  }
}

function readOpen(): Record<string, true> {
  try {
    return parseOpen(localStorage.getItem(OPEN_KEY));
  } catch {
    return {}; // localStorage 불가 — 열림 상태는 메모리에만 남는다
  }
}

/** termId 하나만 읽고-고쳐-쓴다 — 창마다 자기 터미널을 쓰므로 통째로 덮으면 상대 창의 것이 날아간다(promptHistory 와 같은 규칙). */
function saveOpen(termId: string, open: boolean): void {
  try {
    const cur = readOpen();
    if (open) cur[termId] = true;
    else delete cur[termId];
    localStorage.setItem(OPEN_KEY, JSON.stringify(cur));
  } catch {
    /* localStorage 불가 · 용량 초과 — 이 창에서는 그대로 동작한다 */
  }
}

interface AgentChatViewState {
  open: Record<string, true>;
  /** 보내지 않은 글 — 터미널로 갔다 와도 남는다. */
  drafts: Record<string, string>;
  setChatOpen: (termId: string, open: boolean) => void;
  setChatDraft: (termId: string, text: string) => void;
  /** 터미널을 영영 닫을 때. */
  forgetChat: (termId: string) => void;
}

const without = <T,>(map: Record<string, T>, key: string): Record<string, T> => {
  if (!(key in map)) return map;
  const next = { ...map };
  delete next[key];
  return next;
};

export const useAgentChatView = create<AgentChatViewState>((set) => ({
  open: readOpen(),
  drafts: {},
  setChatOpen: (termId, open) => {
    set((s) => ({ open: open ? { ...s.open, [termId]: true } : without(s.open, termId) }));
    saveOpen(termId, open);
  },
  setChatDraft: (termId, text) => set((s) => ({ drafts: text ? { ...s.drafts, [termId]: text } : without(s.drafts, termId) })),
  forgetChat: (termId) => {
    set((s) => ({ open: without(s.open, termId), drafts: without(s.drafts, termId) }));
    saveOpen(termId, false);
  },
}));

// storage 이벤트는 **다른 창**에서만 온다.
window.addEventListener("storage", (e) => {
  if (e.key === OPEN_KEY) useAgentChatView.setState({ open: parseOpen(e.newValue) });
});

/** 화면에 떠 있는 채팅 입력칸 — 키보드 초점과 붙여넣기가 밑에 깔린 터미널로 새지 않게 이리로 돌린다(§6.5). */
export interface AgentChatComposer {
  focus: () => void;
  insert: (text: string) => void;
}

const composers = new Map<string, AgentChatComposer>();

export function registerAgentChatComposer(termId: string, composer: AgentChatComposer): () => void {
  composers.set(termId, composer);
  return () => {
    if (composers.get(termId) === composer) composers.delete(termId);
  };
}

export const agentChatComposer = (termId: string): AgentChatComposer | undefined => composers.get(termId);
