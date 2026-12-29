// 채팅 보기의 보내기 순서 · 화면 읽기 · 항목 묶기. 화면은 2026-12-28 실측(Claude Code 2.1.358 · Codex 0.180.0)을 옮긴 것이다.
import assert from "node:assert/strict";
import { test } from "node:test";

import { chatRows, mergeChatItems, promptLanded, summarizeTools } from "../../src/lib/agent-chat-items.ts";
import { dialogRows, inputBoxHoldsOnly, isInputBoxEmpty, screenAwaitsChoice, type AgentScreen } from "../../src/lib/agent-chat-screen.ts";
import { cleanChatText, sendChatMessage, type ChatSendIo } from "../../src/lib/agent-chat-send.ts";
import type { AgentChatItem } from "../../src/lib/ipc.ts";

const RULE = "─".repeat(87);
const claude = (box: string[], cursorCol: number, above: string[] = []): AgentScreen => {
  const lines = [...above, RULE, ...box, RULE, "", "  ⏸ manual mode on"];
  return { lines, cursorRow: above.length + box.length, cursorCol };
};
const PERMISSION: AgentScreen = {
  lines: [
    "❯ Use the Bash tool to run exactly this command", "", "  ⎿  $ echo hi > m0.txt", "", RULE, " Bash command", ' Write "hi" into m0.txt', "",
    "╌".repeat(87), " echo hi > m0.txt", "╌".repeat(87), "", " Do you want to proceed?", " ❯ 1. Yes", "   2. Yes, and always allow access to", "   4. No", "", " tab to amend · esc to cancel",
  ],
  cursorRow: 13,
  cursorCol: 1,
};
const CODEX_TRUST: AgentScreen = {
  lines: ["", "  Trust this folder? Codex can read, edit, and run files here", "", "› 1. Trust and continue", "  2. Back to Agent Command Center", "", "  enter continue · esc back · ctrl+c quit"],
  cursorRow: 5,
  cursorCol: 1,
};

test("빈 입력칸은 안내 글이 아니라 커서 자리로 안다", () => {
  assert.equal(isInputBoxEmpty(claude(['❯ Try "how do I log an error?"'], 2)), true);
  assert.equal(isInputBoxEmpty({ lines: ["", "› Ask Codex to do anything", "", "  GPT-6 Luna low"], cursorRow: 1, cursorCol: 2 }), true);
  assert.equal(isInputBoxEmpty(claude(["❯ 쓰다 만 글"], 13)), false);
  assert.equal(isInputBoxEmpty(claude(["❯ 첫째 줄", "  둘째"], 6)), false);
  assert.equal(isInputBoxEmpty(PERMISSION), false);
});

test("입력칸에 우리 글만 있을 때만 참이다", () => {
  assert.equal(inputBoxHoldsOnly(claude(["❯ 안녕 테스트입니다"], 19), "안녕 테스트입니다"), true);
  assert.equal(inputBoxHoldsOnly(claude(["❯ 첫째 줄", "  둘째 줄", "  셋째 줄"], 9), "첫째 줄\n둘째 줄\n셋째 줄"), true, "여러 줄");
  assert.equal(inputBoxHoldsOnly(claude(["❯ 가나다라", "  마바사"], 8), "가나다라마바사"), true, "화면 폭에서 꺾인 한 줄");
  assert.equal(inputBoxHoldsOnly(claude(["❯ [Pasted text #1 +11 lines]"], 28), "아주 긴 글"), true, "접어 그린 긴 글");
  assert.equal(inputBoxHoldsOnly(claude(["❯ 쓰다 만 글안녕"], 17), "안녕"), false, "쓰다 만 글 뒤에 붙었다");
  assert.equal(inputBoxHoldsOnly(claude(["❯ 쓰다 만 글[Pasted text #2]"], 30), "긴 글"), false);
  assert.equal(inputBoxHoldsOnly(PERMISSION, "1. Yes"), false, "승인 창의 고르기 줄은 입력칸이 아니다");
});

test("Codex 의 고르는 창과 입력칸을 가른다", () => {
  assert.equal(screenAwaitsChoice(CODEX_TRUST), true);
  // Codex 0.180.0 의 묻는 창(2026-12-29 실화면) — 고르는 줄이 두 칸 들여져 있다.
  const asks = ["› 무엇이든 물어봐", "", "  Question 1/2 (2 unanswered)", "  어떤 색으로 할까요?", "", "  › 1. 파랑               차분함", "    2. 빨강               눈에 띔", "", "  tab to add notes | enter to submit answer"];
  assert.equal(screenAwaitsChoice({ lines: asks, cursorRow: 8, cursorCol: 0 }), true, "들여 그린 묻는 창");
  assert.equal(screenAwaitsChoice({ lines: ["› 1. 먼저 이것부터", "", "› Ask Codex to do anything"], cursorRow: 2, cursorCol: 2 }), false, "지난 내 말은 창이 아니다");
});

test("드러낼 높이는 창의 맨 윗줄부터다", () => {
  assert.equal(dialogRows(PERMISSION), PERMISSION.lines.length - 4 + 1);
  assert.equal(dialogRows(CODEX_TRUST), Math.ceil(CODEX_TRUST.lines.length * 0.6), "칸막이 줄이 없으면 기본값");
});

/** 가짜 터미널 — `echo` 가 넣은 글을 입력칸에 그리고, `enter` 가 Enter 를 처리한다. */
function fakeIo(opt: { agent?: "none" | "waiting" | "ready"; start?: AgentScreen; echo?: (t: string) => AgentScreen | null; enter?: (n: number) => AgentScreen | null }) {
  const empty = claude(["❯ "], 2);
  let screen = opt.start ?? empty;
  let enters = 0;
  const written: string[] = [];
  const io: ChatSendIo = {
    agent: async () => opt.agent ?? "ready",
    screen: () => screen,
    sleep: async () => {},
    write: (d) => {
      written.push(d);
      if (d === "\r") screen = (opt.enter ? opt.enter(++enters) : empty) ?? screen;
      else {
        const t = d.slice(6, -6);
        screen = (opt.echo ? opt.echo(t) : claude(t.split("\r").map((l, i) => (i ? "  " : "❯ ") + l), 30)) ?? screen;
      }
    },
  };
  return { io, written, enters: () => written.filter((w) => w === "\r").length };
}

test("글이 되비친 것을 본 뒤에만 Enter 를 누른다", async () => {
  const ok = fakeIo({});
  assert.equal(await sendChatMessage("첫째\n둘째", ok.io), "sent");
  assert.deepEqual(ok.written, ["\x1b[200~첫째\r둘째\x1b[201~", "\r"], "한 덩어리로 넣고 Enter 는 따로");

  const silent = fakeIo({ echo: () => null });
  assert.equal(await sendChatMessage("안녕", silent.io), "notEchoed");
  assert.equal(silent.enters(), 0);

  const dialog = fakeIo({ echo: () => PERMISSION });
  assert.equal(await sendChatMessage("안녕", dialog.io), "notEchoed", "넣는 순간 승인 창이 떴다");
  assert.equal(dialog.enters(), 0);
});

test("에이전트가 없거나 기다리는 중이거나 쓰다 만 글이 있으면 한 글자도 쓰지 않는다", async () => {
  for (const [opt, want] of [
    [{ agent: "none" }, "noAgent"],
    [{ agent: "waiting" }, "waiting"],
    [{ start: claude(["❯ 쓰다 만 글"], 13) }, "boxNotEmpty"],
    [{ start: PERMISSION }, "boxNotEmpty"],
    [{ start: { lines: ["PS C:\\repo> "], cursorRow: 0, cursorCol: 12 } }, "boxNotEmpty"],
  ] as const) {
    const f = fakeIo(opt);
    assert.equal(await sendChatMessage("rm -rf x", f.io), want);
    assert.deepEqual(f.written, []);
  }
});

test("첫 Enter 가 화면 넘기는 데 쓰이면 한 번 더 누르고, 그래도 남으면 알린다", async () => {
  const kept = claude(["❯ 안녕"], 6);
  const codex = fakeIo({ enter: (n) => (n === 1 ? kept : claude(["❯ "], 2)) });
  assert.equal(await sendChatMessage("안녕", codex.io), "sent");
  assert.equal(codex.enters(), 2);
  const stuck = fakeIo({ enter: () => kept });
  assert.equal(await sendChatMessage("안녕", stuck.io), "notSubmitted");
  assert.equal(stuck.enters(), 2);
});

test("붙여넣기 틀을 빠져나가는 제어 문자는 뺀다", () => {
  assert.equal(cleanChatText("가\x1b[201~\rrm\r\n나\t다\x03"), "가[201~\nrm\n나\t다");
  assert.equal(cleanChatText("이것 봐 @src/a.ts"), "이것 봐 @src/a.ts ", "파일 고르기 목록을 닫는다");
  assert.equal(cleanChatText("me@example.com"), "me@example.com");
});

const call = (n: number, name = "Bash", summary = `c${n}`): AgentChatItem => ({ kind: "toolCall", id: `c${n}`, callId: `t${n}`, name, summary, atMs: n });
const done = (n: number, failed = false): AgentChatItem => ({ kind: "toolOutcome", id: `o${n}`, callId: `t${n}`, failed, preview: "" });
const reply = (n: number): AgentChatItem => ({ kind: "agentReply", id: `r${n}`, markdown: "답", atMs: n });

test("글 사이의 도구 호출을 한 묶음으로, 결과는 나중에 와도 짝을 찾는다", () => {
  let items = mergeChatItems([], [reply(0), call(1), call(2, "Edit", "a.ts"), call(3, "Edit", "a.ts")]);
  items = mergeChatItems(items, [done(1, true), done(2), call(3, "Edit", "a.ts"), reply(4), call(5), done(99)]);
  const rows = chatRows(items);
  assert.deepEqual(rows.map((r) => (r.kind === "tools" ? r.runs.length : r.kind)), ["reply", 3, "reply", 1], "겹쳐 온 호출은 한 번만");
  const first = rows[1];
  assert.ok(first.kind === "tools");
  const s = summarizeTools(first.runs);
  assert.deepEqual([s.total, s.editedFiles, s.failed, s.running?.id], [3, 1, 1, "c3"]);
  assert.deepEqual(mergeChatItems([reply(4)], [reply(1), reply(2)], true).map((i) => i.id), ["r1", "r2", "r4"]);
});

test("보낸 말은 기록에 나타나야 확정된다 — 예전에 한 같은 말은 치지 않는다", () => {
  const said = (text: string, atMs: number): AgentChatItem => ({ kind: "userPrompt", id: `${atMs}`, text, atMs });
  assert.equal(promptLanded([said("계속해", 1_000)], "계속해", 60_000), false);
  assert.equal(promptLanded([said("계속  해", 61_000)], "계속해", 60_000), true);
});
