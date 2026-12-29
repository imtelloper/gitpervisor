// 채팅 보기 밑에 깔린 터미널 화면을 읽는 규칙(DOCS/agent-chat-view-design.md §6.2·§6.3) — 순수 함수.
// 근거는 2026-12-28 실화면: Claude Code 2.1.358 · Codex 0.180.0.

export interface AgentScreen {
  /** 보이는 화면(스크롤백 제외), 위에서 아래로. 오른쪽 공백은 잘려 있다. */
  lines: string[];
  cursorRow: number;
  cursorCol: number;
}

/** 입력칸의 첫 줄 — 두 프로그램 모두 0열에 기호를 그린다. 자동 완성 목록 · 승인 창의 `❯` 는 한두 칸 들어가 있어 걸리지 않는다. */
const PROMPT_ROW_RE = /^[❯›](?:\s|$)/;
/** 칸막이 줄 — 입력칸 위아래와 창(승인 · 질문 · 메뉴)의 맨 위에 그린다. */
const RULE_RE = /^\s*[─━▔]{20,}/;
/** 입력칸이 이보다 길면 입력칸으로 보지 않는다. */
const MAX_BOX_ROWS = 60;

const squash = (s: string) => s.replace(/\s+/g, "");

function promptRow(s: AgentScreen): number | null {
  for (let r = s.cursorRow; r >= 0 && s.cursorRow - r <= MAX_BOX_ROWS; r--) {
    const line = s.lines[r] ?? "";
    if (PROMPT_ROW_RE.test(line)) return r;
    if (RULE_RE.test(line)) return null;
  }
  return null;
}

/** 입력칸이 비어 있는가. 빈 칸에도 안내 글(`Try "…"`)이 그려져 있어 글자로는 모른다 — 커서가 첫 글자 자리에 있으면 빈 칸이다. */
export function isInputBoxEmpty(s: AgentScreen): boolean {
  return promptRow(s) === s.cursorRow && s.cursorCol <= 2;
}

/** 입력칸에 **이 글만** 있는가 — Enter 를 눌러도 되는지의 유일한 근거다. 줄바꿈 자리가 화면 폭마다 달라 공백은 빼고 견준다.
 *  긴 글은 프로그램이 `[Pasted text #1 +11 lines]` 로 접어 그린다. */
export function inputBoxHoldsOnly(s: AgentScreen, text: string): boolean {
  const from = promptRow(s);
  if (from === null || isInputBoxEmpty(s)) return false;
  const box = squash(s.lines.slice(from, s.cursorRow + 1).join("\n").replace(PROMPT_ROW_RE, ""));
  return box === squash(text) || /^\[Pasted[^[\]]*\]$/.test(box);
}

/** 화면으로 보는 "사람을 기다리는 중" — 상태 파일이 없는 Codex 용. 고르는 창은 마지막 `›` 줄이 `› 1. …` 꼴이다(신뢰 확인 · 승인 창 실화면).
 *  묻는 창(`request_user_input`)은 두 칸 들여 그린다. */
export function screenAwaitsChoice(s: AgentScreen): boolean {
  const last = s.lines.filter((l) => /^\s*›\s/.test(l)).pop();
  return last !== undefined && /^\s*›\s+\d+\.\s/.test(last);
}

/** 떠 있는 창(질문)의 줄 — 마지막 칸막이 줄 아래 전부. 입력칸이 있는 평소 화면이면 칸막이 아래가 상태 줄뿐이다. */
export function dialogLines(s: AgentScreen): string[] | null {
  for (let r = s.lines.length - 1; r >= 0; r--) if (RULE_RE.test(s.lines[r])) return s.lines.slice(r + 1);
  return null;
}

/** 창을 드러낼 줄 수 — 마지막 칸막이 줄부터 화면 끝까지. 창 안에 입력칸이 또 있으면(승인 창에 글을 쓴 때) 더 위의 줄을 쓴다.
 *  못 찾으면 화면의 60%. */
export function dialogRows(s: AgentScreen): number {
  const total = s.lines.length;
  const fallback = Math.ceil(total * 0.6);
  for (let r = total - 1; r >= 0; r--) {
    if (!RULE_RE.test(s.lines[r])) continue;
    const below = s.lines.slice(r + 1).filter((l) => l.trim()).length;
    if (below >= 6) return Math.min(total - r + 1, Math.ceil(total * 0.85));
  }
  return fallback;
}
