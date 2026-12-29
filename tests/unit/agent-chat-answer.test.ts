// 질문 카드의 답을 질문 창에 옮기는 순서 · `/` · `@` 자동 완성 · 답 속의 경로 읽기.
import assert from "node:assert/strict";
import { test } from "node:test";

import { answerAsMessage, answerQuestions, canAnswerInCard, readQuestionView, type ChatAnswerIo, type ChatQuestionPick } from "../../src/lib/agent-chat-answer.ts";
import { chatCompletionAt, chatFileMention, rankChatCommands, rankChatFiles } from "../../src/lib/agent-chat-complete.ts";
import { parseChatFileRef, shortChatPath } from "../../src/lib/agent-chat-file-ref.ts";
import { chatRows, openQuestion, summarizeTools } from "../../src/lib/agent-chat-items.ts";
import type { AgentScreen } from "../../src/lib/agent-chat-screen.ts";
import type { AgentChatItem, AgentChatQuestion } from "../../src/lib/ipc.ts";
import { questionDialog } from "../e2e/lib/fake-question-dialog.mjs";

const ask = (question: string, header: string, labels: string[], multiSelect = false): AgentChatQuestion => ({
  question, header, multiSelect, hasPreview: false, options: labels.map((label) => ({ label, description: `${label} 설명` })),
});
const COLOR = ask("어떤 색으로 할까요? 벽 전체에 쓰이는 색이라 한 줄보다 길게 씁니다", "색", ["파랑 (Recommended)", "빨강"]);
const FRUIT = ask("과일은?", "과일", ["사과", "배", "귤"], true);
const SIZE = ask("크기는?", "크기", ["작게", "크게"]);
const pick = (...options: number[]): ChatQuestionPick => ({ options, other: "" });
const write = (other: string, ...options: number[]): ChatQuestionPick => ({ options, other });

/** 실측을 옮긴 질문 창을 터미널처럼 돌린다. `break_` 는 키를 받은 뒤 화면을 바꿔치기한다. */
function fakeTui(questions: AgentChatQuestion[], swap?: (key: string, n: number) => string[] | null) {
  const dialog = questionDialog(questions);
  const IDLE = ["─".repeat(80), "❯ ", "─".repeat(80), "", "  ⏸ manual mode on"];
  let answered: Record<string, string> | null = null;
  let swapped: string[] | null = null;
  const keys: string[] = [];
  const screen = (): AgentScreen => ({ lines: ["● 물어보겠습니다", ...(swapped ?? (answered ? IDLE : dialog.lines()))], cursorRow: 0, cursorCol: 0 });
  const io: ChatAnswerIo = {
    waiting: async () => true,
    screen,
    sleep: async () => {},
    write: (d) => {
      keys.push(d);
      swapped = swap?.(d, keys.length) ?? null;
      if (!swapped && !answered) answered = dialog.key(d);
    },
  };
  return { io, keys, screen, answered: () => answered };
}

test("고른 답이 질문 창에 그대로 들어간다", async () => {
  for (const [questions, picks, want] of [
    [[COLOR], [pick(1)], { [COLOR.question]: "빨강" }],
    [[COLOR], [write("  연한\n초록 ")], { [COLOR.question]: "연한 초록" }],
    [[FRUIT], [pick(0, 2)], { [FRUIT.question]: "사과, 귤" }],
    [[FRUIT], [write("참외", 1)], { [FRUIT.question]: "배, 참외" }],
    [[COLOR, FRUIT, SIZE], [pick(0), pick(1), pick(1)], { [COLOR.question]: "파랑 (Recommended)", [FRUIT.question]: "배", [SIZE.question]: "크게" }],
    [[FRUIT, SIZE], [write("참외"), write("중간")], { [FRUIT.question]: "참외", [SIZE.question]: "중간" }],
    [[SIZE, FRUIT], [pick(0), pick(0, 1, 2)], { [SIZE.question]: "작게", [FRUIT.question]: "사과, 배, 귤" }],
  ] as const) {
    const t = fakeTui([...questions]);
    const got = await answerQuestions([...questions], picks as unknown as ChatQuestionPick[], t.io);
    assert.deepEqual([got, t.answered()], ["answered", want], JSON.stringify(t.keys));
  }
});

const PERMISSION = ["─".repeat(80), " Bash command", " Do you want to proceed?", " ❯ 1. Yes", "   2. Yes, and don't ask again", "   3. No"];

test("화면이 그 질문이 아니면 한 키도 누르지 않는다", async () => {
  const gone = fakeTui([SIZE]);
  gone.io.waiting = async () => false;
  assert.equal(await answerQuestions([SIZE], [pick(0)], gone.io), "stopped");
  assert.deepEqual(gone.keys, []);

  // 창이 승인 창으로 바뀌었다 — 숫자 1 은 승인이 된다.
  const approval = fakeTui([SIZE]);
  approval.io.screen = () => ({ lines: PERMISSION, cursorRow: 0, cursorCol: 0 });
  assert.equal(await answerQuestions([SIZE], [pick(0)], approval.io), "stopped");
  assert.deepEqual(approval.keys, []);

  // 물음은 같은데 보기의 순서가 다르다.
  const other = fakeTui([ask("크기는?", "크기", ["크게", "작게"])]);
  assert.equal(await answerQuestions([SIZE], [pick(0)], other.io), "stopped");
  assert.deepEqual(other.keys, []);
});

test("답하는 도중 다른 창이 뜨면 거기서 멈춘다", async () => {
  const t = fakeTui([SIZE, FRUIT], (_, n) => (n === 1 ? PERMISSION : null));
  assert.equal(await answerQuestions([SIZE, FRUIT], [pick(0), pick(0)], t.io), "stopped");
  assert.deepEqual(t.keys, ["1"], "첫 답 뒤로는 누르지 않는다");
  const paste = fakeTui([SIZE], (k) => (k.startsWith("\x1b[200~") ? PERMISSION : null));
  assert.equal(await answerQuestions([SIZE], [write("중간")], paste.io), "stopped");
  assert.ok(!paste.keys.includes("\r"), "글을 확인하지 못하면 Enter 를 누르지 않는다");
});

test("확인 화면이 고른 것과 다르면 내지 않는다", async () => {
  const review = [...PERMISSION.slice(0, 1), "  Ask   크기 ✔   과일 ✔   Submit", "  크기:  크게", "  과일:  사과", "  ❯ 1. Submit answers", "    2. Cancel"];
  const t = fakeTui([SIZE, FRUIT], (k) => (k === "\x1b[C" ? review : null));
  assert.equal(await answerQuestions([SIZE, FRUIT], [pick(0), pick(0)], t.io), "stopped");
  assert.equal(t.keys[t.keys.length - 1], "\x1b[C");
});

test("답 속의 창 읽기 — 한 물음이 다른 물음의 일부여도 헷갈리지 않는다", () => {
  const long = ask("전체 크기는?", "전체", ["작게", "크게"]);
  const view = (q: AgentChatQuestion) => readQuestionView(fakeTui([q]).screen(), [SIZE, long]);
  assert.deepEqual([view(SIZE), view(long)].map((v) => v.kind === "question" && v.index), [0, 1]);
  assert.equal(canAnswerInCard([SIZE, { ...SIZE, hasPreview: true }]), false);
  assert.equal(canAnswerInCard([]), false);
});

test("Codex 의 질문은 다음 말로 답한다", () => {
  assert.equal(answerAsMessage([SIZE], [pick(1)]), "크게");
  assert.equal(answerAsMessage([SIZE, FRUIT], [pick(0), write("참외", 0)]), "크기는?: 작게\n과일은?: 사과, 참외");
});

const call = (id: string, name: string, questions?: AgentChatQuestion[]): AgentChatItem => ({ kind: "toolCall", id, callId: id, name, summary: "", atMs: 0, questions });
const done = (id: string, more: Partial<Extract<AgentChatItem, { kind: "toolOutcome" }>> = {}): AgentChatItem => ({ kind: "toolOutcome", id: `o${id}`, callId: id, failed: false, preview: "", ...more });
const said: AgentChatItem = { kind: "userPrompt", id: "u", text: "말", atMs: 0 };

test("답을 기다리는 질문만 카드가 된다", () => {
  const q = call("q", "AskUserQuestion", [SIZE]);
  assert.equal(openQuestion([said, q], true)?.id, "q");
  assert.equal(openQuestion([said, q], false), null, "창이 아직 안 떴다");
  assert.equal(openQuestion([said, q, done("q")], true), null, "이미 답했다 — 떠 있는 것은 다른 창이다");
  assert.equal(openQuestion([said, q, call("q2", "AskUserQuestion", [FRUIT])], true)?.id, "q", "먼저 물은 것부터");
  assert.equal(openQuestion([q, said, call("b", "Bash")], true), null, "지난 대화의 답 없는 질문");
  const codex = call("c", "request_user_input_async", [SIZE]);
  assert.equal(openQuestion([said, codex, done("c")], false)?.id, "c");
  assert.equal(openQuestion([codex, done("c"), said], false), null, "다음 말을 했다");
  assert.equal(openQuestion([said, call("s", "request_user_input", [SIZE])], true), null, "창으로 묻는 Codex 도구는 터미널에서");
});

test("질문은 도구 묶음에서 빠져 나오고, 고친 파일은 결과로 센다", () => {
  const edit = (path: string) => ({ path, added: 1, removed: 0, hunks: [], cut: false });
  const rows = chatRows([call("a", "apply_patch"), done("a", { edits: [edit("x"), edit("y")] }), call("b", "Edit"), done("b", { edits: [edit("x")] }), call("q", "AskUserQuestion", [SIZE]), call("c", "Bash")]);
  assert.deepEqual(rows.map((r) => (r.kind === "tools" ? r.runs.length : r.kind)), [2, "question", 1]);
  assert.ok(rows[0].kind === "tools" && summarizeTools(rows[0].runs).editedFiles === 2);
});

test("자동 완성이 뜨는 자리", () => {
  const at = (text: string, caret = text.length) => {
    const c = chatCompletionAt(text, caret);
    return c && [c.kind, c.query, c.from, c.to];
  };
  assert.deepEqual(at("/cl"), ["command", "cl", 0, 3]);
  assert.deepEqual(at("/clear", 2), ["command", "c", 0, 6], "낱말 전체를 바꾼다");
  assert.equal(at("/clear 뒤"), null);
  assert.equal(at("이 /cl"), null, "명령은 글의 맨 앞에서만");
  assert.deepEqual(at("이것 봐 @src/a"), ["file", "src/a", 5, 11]);
  assert.deepEqual(at("줄\n@"), ["file", "", 2, 3]);
  assert.equal(at("me@example.com"), null);
});

test("자동 완성의 순서와 넣는 모양", () => {
  assert.deepEqual(rankChatFiles(["lib/config/x.ts", "src/config.ts", "b.md"], "config"), ["src/config.ts", "lib/config/x.ts"]);
  assert.deepEqual(rankChatFiles(["a/b/c.ts", "z.ts"], ""), ["z.ts", "a/b/c.ts"], "얕은 것부터");
  const c = (name: string) => ({ name, description: "" });
  assert.deepEqual(rankChatCommands([c("sc:clean"), c("clear"), c("clear"), c("model")], "cl").map((x) => x.name), ["clear", "sc:clean"]);
  assert.deepEqual([chatFileMention("claude", "a b.ts"), chatFileMention("claude", "a.ts"), chatFileMention("codex", "a.ts")], ['@"a b.ts" ', "@a.ts ", "a.ts "]);
});

test("경로로 보이는 글만 링크가 된다", () => {
  for (const [text, want] of [
    ["src/a.ts", ["src/a.ts", undefined, undefined]],
    ["src/a.ts:12", ["src/a.ts", 12, undefined]],
    ["F:\\r\\a.rs:12:5", ["F:\\r\\a.rs", 12, 5]],
    ["a.ts:3-9", ["a.ts", 3, undefined]],
    ["src/a.ts#L7-L9", ["src/a.ts", 7, undefined]],
    ["src/한글 이름.txt", ["src/한글 이름.txt", undefined, undefined]],
    ["CLAUDE.md", ["CLAUDE.md", undefined, undefined]],
    [".github/workflows/ci.yml", [".github/workflows/ci.yml", undefined, undefined]],
    [".gitignore", [".gitignore", undefined, undefined]],
  ] as const) {
    const r = parseChatFileRef(text);
    assert.deepEqual(r && [r.path, r.line, r.column], want, text);
  }
  for (const text of ["npm run build", "node src/a.ts", "state.items", ".map", "console.log", "origin/main", "v1.2.3", "1.5/2.0", "https://a.dev/x.html", "foo()", "/release", "..", "a/..", "*.ts"])
    assert.equal(parseChatFileRef(text), null, text);
});

test("긴 경로는 앞을 줄여 파일 이름이 보이게 한다", () => {
  assert.equal(shortChatPath("F:\\repo\\src\\lib\\a.ts"), "…/src\\lib\\a.ts");
  assert.equal(shortChatPath("/home/me/a b/c/d.rs"), "…/a b/c/d.rs");
  assert.equal(shortChatPath("src/lib/a.ts"), "src/lib/a.ts");
});
