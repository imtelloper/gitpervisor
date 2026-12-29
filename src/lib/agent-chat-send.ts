// 채팅에서 쓴 말을 터미널의 에이전트에게 보내는 순서(DOCS/agent-chat-view-design.md §6.3).
//
// 가장 위험한 자리다: 승인 창이 떠 있을 때 Enter 를 밀어 넣으면 그게 **승인**이 되고, 에이전트가 끝난 뒤라면 글이 **셸 명령**으로 돈다.
// 그래서 글을 먼저 넣고, 입력칸에 우리 글만 있는 것을 화면에서 본 뒤에만 Enter 를 누른다. 확인이 안 되면 누르지 않는다.

import { inputBoxHoldsOnly, isInputBoxEmpty, type AgentScreen } from "./agent-chat-screen.ts";

/** 보내기에 필요한 바깥 일 — 테스트가 가짜 화면으로 바꿔 끼운다. */
export interface ChatSendIo {
  /** 지금 이 터미널의 에이전트를 **캐시 없이** 다시 확인한다. */
  agent: () => Promise<"none" | "waiting" | "ready">;
  screen: () => AgentScreen | null;
  /** 키 입력과 같은 길로 쓴다. */
  write: (data: string) => void;
  sleep: (ms: number) => Promise<void>;
}

export type ChatSendResult =
  | "sent"
  /** 에이전트가 없다(막 끝났다) — 아무것도 쓰지 않았다. */
  | "noAgent"
  /** 승인 · 질문 · 메뉴가 떠 있다 — 아무것도 쓰지 않았다. */
  | "waiting"
  /** 터미널 입력칸에 쓰다 만 글이 있거나 입력칸을 못 찾았다 — 아무것도 쓰지 않았다. */
  | "boxNotEmpty"
  /** 글은 넣었지만 입력칸에서 확인하지 못했다 — Enter 는 누르지 않았다. */
  | "notEchoed"
  /** Enter 를 눌렀지만 글이 입력칸에 그대로다. */
  | "notSubmitted";

const TICK_MS = 50;
const BOX_READY_MS = 1000;
const ECHO_MS = 2000;
/** 글과 Enter 를 붙여 보내면 프로그램이 Enter 까지 붙여넣기로 받는다(`mcp_terminal_tools.rs` SUBMIT_DELAY 와 같은 값). */
const ENTER_DELAY_MS = 150;
const SUBMIT_MS = 1500;
/** Codex 첫 화면은 Enter 한 번이 대화 화면으로 넘어가는 데 쓰이고 글이 남는다(실측 0.180.0). */
const ENTER_TRIES = 2;

/** 입력칸으로 보낼 글 — 붙여넣기 틀을 빠져나갈 수 있는 제어 문자를 뺀다(줄바꿈 · 탭만 남는다). */
export function cleanChatText(text: string): string {
  // eslint-disable-next-line no-control-regex
  const clean = text.replace(/\r\n?/g, "\n").replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, "").trim();
  // 끝이 `@이름` 이면 파일 고르기 목록이 떠서 Enter 가 "고르기"가 된다 — 빈칸 하나로 닫는다.
  // 정규식 속 따옴표는 \x22 로 적는다 — 한글 문구 검사(e2e 66)가 짝 없는 따옴표를 문자열의 시작으로 읽는다.
  return /(?:^|\s)@(?:\x22[^\x22\n]*\x22|\S*)$/.test(clean) ? `${clean} ` : clean;
}

export async function sendChatMessage(raw: string, io: ChatSendIo): Promise<ChatSendResult> {
  const text = cleanChatText(raw);
  const agent = await io.agent();
  if (agent === "none") return "noAgent";
  if (agent === "waiting") return "waiting";

  const until = async (ms: number, ok: (s: AgentScreen) => boolean): Promise<boolean> => {
    for (let waited = 0; ; waited += TICK_MS) {
      const s = io.screen();
      if (s && ok(s)) return true;
      if (waited >= ms) return false;
      await io.sleep(TICK_MS);
    }
  };

  // 일하는 중에는 화면을 다시 그리느라 커서가 잠깐 다른 데 있을 수 있다 — 조금 기다려 본다.
  if (!(await until(BOX_READY_MS, isInputBoxEmpty))) return "boxNotEmpty";
  // 붙여넣기 틀을 직접 씌운다: 창을 옮겨 온 xterm 은 모드 표시(2004)를 못 봐 `term.paste()` 가 줄마다 Enter 를 보낼 수 있다.
  io.write(`\x1b[200~${text.replace(/\n/g, "\r")}\x1b[201~`);
  if (!(await until(ECHO_MS, (s) => inputBoxHoldsOnly(s, text)))) return "notEchoed";

  for (let n = 0; n < ENTER_TRIES; n++) {
    await io.sleep(ENTER_DELAY_MS);
    // 기다리는 사이 승인 창이 떴을 수 있다 — 누르기 직전에 한 번 더 본다.
    const now = io.screen();
    if (!now || !inputBoxHoldsOnly(now, text)) return n === 0 ? "notEchoed" : "sent";
    io.write("\r");
    if (await until(SUBMIT_MS, (s) => !inputBoxHoldsOnly(s, text))) return "sent";
  }
  return "notSubmitted";
}
