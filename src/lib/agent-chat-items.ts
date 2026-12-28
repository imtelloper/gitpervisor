// 채팅 항목 합치기 · 묶기(DOCS/agent-chat-view-design.md §5·§7) — 순수 함수.
// 도구 호출과 결과는 따로 온다(결과는 보통 다음 조회에) — 짝은 여기서 짓는다.

import type { AgentChatItem } from "./ipc.ts";

type ItemOf<K extends AgentChatItem["kind"]> = Extract<AgentChatItem, { kind: K }>;

export interface ChatToolRun {
  call: ItemOf<"toolCall">;
  /** 아직 안 끝났으면 없다. */
  outcome?: ItemOf<"toolOutcome">;
}

export type ChatRow =
  | { kind: "prompt"; id: string; item: ItemOf<"userPrompt"> }
  | { kind: "reply"; id: string; item: ItemOf<"agentReply"> }
  | { kind: "tools"; id: string; runs: ChatToolRun[] }
  | { kind: "notice"; id: string; item: ItemOf<"chatNotice"> };

/** 새로 온 항목을 뒤에 붙인다(`older` 는 앞에). 같은 id 는 한 번만 — 조회가 겹쳐도 두 번 그리지 않는다. */
export function mergeChatItems(have: AgentChatItem[], got: AgentChatItem[], older = false): AgentChatItem[] {
  if (got.length === 0) return have;
  const seen = new Set(have.map((i) => i.id));
  const fresh = got.filter((i) => !seen.has(i.id));
  if (fresh.length === 0) return have;
  return older ? [...fresh, ...have] : [...have, ...fresh];
}

/** 화면의 줄 — 글과 글 사이의 도구 호출은 한 묶음이다. 짝 없는 결과(호출이 더 앞쪽 기록에 있다)는 버린다. */
export function chatRows(items: AgentChatItem[]): ChatRow[] {
  const outcomes = new Map<string, ItemOf<"toolOutcome">>();
  for (const i of items) if (i.kind === "toolOutcome") outcomes.set(i.callId, i);
  const rows: ChatRow[] = [];
  for (const item of items) {
    switch (item.kind) {
      case "userPrompt":
        rows.push({ kind: "prompt", id: item.id, item });
        break;
      case "agentReply":
        rows.push({ kind: "reply", id: item.id, item });
        break;
      case "chatNotice":
        rows.push({ kind: "notice", id: item.id, item });
        break;
      case "toolCall": {
        const run = { call: item, outcome: outcomes.get(item.callId) };
        const last = rows[rows.length - 1];
        if (last?.kind === "tools") last.runs.push(run);
        else rows.push({ kind: "tools", id: item.id, runs: [run] });
        break;
      }
      case "toolOutcome":
        break;
      default: {
        const never: never = item;
        return never;
      }
    }
  }
  return rows;
}

const EDIT_TOOLS = new Set(["Edit", "Write", "MultiEdit", "NotebookEdit"]);

export interface ToolGroupSummary {
  total: number;
  editedFiles: number;
  failed: number;
  /** 아직 결과가 없는 마지막 호출. */
  running?: ItemOf<"toolCall">;
}

export function summarizeTools(runs: ChatToolRun[]): ToolGroupSummary {
  const edited = new Set(runs.filter((r) => EDIT_TOOLS.has(r.call.name) && !r.outcome?.failed).map((r) => r.call.summary));
  const pending = runs.filter((r) => !r.outcome);
  return {
    total: runs.length,
    editedFiles: edited.size,
    failed: runs.filter((r) => r.outcome?.failed).length,
    running: pending[pending.length - 1]?.call,
  };
}

const squash = (s: string) => s.replace(/\s+/g, "");

/** 보낸 말이 기록에 나타났는가. 프로그램이 그림 표시 · 붙여넣기 태그를 걷고 적을 수 있어 앞부분만 견준다. */
export function promptLanded(items: AgentChatItem[], text: string, sentAtMs: number): boolean {
  const want = squash(text).slice(0, 80);
  // 시계가 어긋나거나 줄이 먼저 찍힐 수 있어 5초를 봐준다. 같은 말을 연달아 보낸 때 옛 말을 새 말로 치지 않으려는 문이다.
  return items.some((i) => i.kind === "userPrompt" && (i.atMs == null || i.atMs >= sentAtMs - 5000) && squash(i.text).startsWith(want));
}
