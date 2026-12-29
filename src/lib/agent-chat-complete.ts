// 채팅 입력칸의 `/` · `@` 자동 완성(DOCS/agent-chat-view-design.md §5) — 순수 함수. 목록은 Rust 가 준다(agent_chat_assist.rs).
import { fuzzyMatch } from "./fuzzy.ts";
import type { AgentChatCommand, SessionAgent } from "./ipc.ts";

export interface ChatCompletion {
  kind: "command" | "file";
  query: string;
  /** 바꿔 넣을 구간 — 기호(`/` · `@`)부터 낱말 끝까지. */
  from: number;
  to: number;
}

/** 커서가 `/명령`(글의 맨 앞에서만) 이나 `@파일` 위에 있는가. */
export function chatCompletionAt(text: string, caret: number): ChatCompletion | null {
  const head = text.slice(0, caret);
  const to = caret + (/^\S*/.exec(text.slice(caret))?.[0].length ?? 0);
  const command = /^\/(\S*)$/.exec(head);
  if (command) return { kind: "command", query: command[1], from: 0, to };
  const file = /(?:^|\s)@([^\s@\x22]*)$/.exec(head);
  return file ? { kind: "file", query: file[1], from: caret - file[1].length - 1, to } : null;
}

const LIMIT = 50;

const best = <T,>(scored: { item: T; score: number }[]): T[] =>
  scored
    .sort((a, b) => b.score - a.score)
    .slice(0, LIMIT)
    .map((s) => s.item);

/** 이름이 맞는 것을 폴더가 맞는 것보다 앞에(빠른 열기와 같은 순서). 빈 물음에는 얕은 파일부터. */
export function rankChatFiles(files: string[], query: string): string[] {
  if (!query) return best(files.map((item) => ({ item, score: -item.split("/").length })));
  const scored: { item: string; score: number }[] = [];
  for (const item of files) {
    const name = fuzzyMatch(query, item.slice(item.lastIndexOf("/") + 1));
    const hit = name ?? fuzzyMatch(query, item);
    if (hit) scored.push({ item, score: hit.score + (name ? 25 : 0) });
  }
  return best(scored);
}

/** 앞에서부터 맞는 것 → 글자가 순서대로 든 것. `have` 의 순서가 빈 물음의 순서다. 같은 이름은 앞의 것만. */
export function rankChatCommands(have: AgentChatCommand[], query: string): AgentChatCommand[] {
  const seen = new Set<string>();
  const scored: { item: AgentChatCommand; score: number }[] = [];
  for (const item of have) {
    if (seen.has(item.name)) continue;
    seen.add(item.name);
    const hit = fuzzyMatch(query, item.name);
    if (hit) scored.push({ item, score: hit.score + (query && item.name.toLowerCase().startsWith(query.toLowerCase()) ? 100 : 0) });
  }
  return best(scored);
}

/** 고른 파일을 글에 넣는 모양. Codex 의 `@` 는 화면의 고르기 창을 여는 기호일 뿐이라 경로만 넣는다. */
export function chatFileMention(agent: SessionAgent, path: string): string {
  const quoted = /\s/.test(path) ? `"${path}"` : path;
  return agent === "claude" ? `@${quoted} ` : `${quoted} `;
}
