// 질문 카드에서 고른 답을 터미널의 질문 창에 옮기는 순서(DOCS/agent-chat-view-design.md §6.6).
//
// Claude 의 질문 창은 숫자 키로 고른다. 잘못 누르면 되돌릴 수 없으므로(고르나 하나짜리 질문은 숫자 하나로 끝난다) 키마다 **그 질문이 화면에
// 있고 보기가 같은 순서인지** 본 뒤에 누르고, 다르면 바로 멈춘다 — 나머지는 사용자가 드러난 터미널에서 한다.
// 근거는 2026-12-29 실화면: Claude Code 2.1.358.

import { dialogLines, type AgentScreen } from "./agent-chat-screen.ts";
import type { AgentChatQuestion } from "./ipc.ts";

/** 질문 하나의 답 — 고른 보기의 번호(0부터)와 직접 쓴 글(없으면 빈 글). */
export interface ChatQuestionPick {
  options: number[];
  other: string;
}

export interface ChatAnswerIo {
  /** 지금도 사람을 기다리는가 — **캐시 없이** 확인한다. */
  waiting: () => Promise<boolean>;
  screen: () => AgentScreen | null;
  write: (data: string) => void;
  sleep: (ms: number) => Promise<void>;
}

export type ChatAnswerResult =
  | "answered"
  /** 화면이 예상과 달라 멈췄다 — 일부만 골라져 있을 수 있다. */
  | "stopped";

const TICK_MS = 50;
const STEP_MS = 3000;
/** 글과 Enter 를 붙여 보내면 프로그램이 Enter 까지 붙여넣기로 받는다(agent-chat-send.ts 와 같은 값). */
const ENTER_DELAY_MS = 150;

interface OptionRow {
  cursor: boolean;
  /** 여러 개 고르기에만 있다. */
  checked?: boolean;
  text: string;
}

export type QuestionView =
  | { kind: "question"; index: number; rows: OptionRow[]; onAdvance: boolean }
  /** 질문이 여럿일 때 마지막에 나오는 확인 화면. */
  | { kind: "review"; text: string; submitRow: number }
  | { kind: "none" };

const squash = (s: string) => s.replace(/[\s│]+/g, "");

/** 질문 창에서 지금 어느 질문이 보이는가. 물음의 글과 보기 이름이 모두 맞아야 그 질문이다. */
export function readQuestionView(s: AgentScreen, questions: AgentChatQuestion[]): QuestionView {
  const lines = dialogLines(s);
  if (!lines) return { kind: "none" };
  const rows: OptionRow[] = [];
  for (const line of lines) {
    const m = /^\s*(❯)?\s*(\d)\.\s+(?:\[(.)\]\s+)?(.*)$/.exec(line);
    if (m && Number(m[2]) === rows.length + 1) rows.push({ cursor: !!m[1], checked: m[3] === undefined ? undefined : m[3] !== " ", text: m[4].trim() });
  }
  const text = squash(lines.join(""));
  const submitRow = rows.findIndex((r) => r.text === "Submit answers");
  if (submitRow >= 0) return { kind: "review", text, submitRow };
  let index = -1;
  questions.forEach((q, i) => {
    const shown =
      text.includes(squash(q.question)) &&
      rows.length > q.options.length &&
      // 긴 이름은 다음 줄로 꺾인다 — 첫 줄만 견준다.
      q.options.every((o, n) => rows[n].text !== "" && squash(o.label).startsWith(squash(rows[n].text))) &&
      q.multiSelect === (rows[0].checked !== undefined);
    // 한 물음이 다른 물음의 일부일 수 있다 — 더 긴 쪽이 화면의 것이다.
    if (shown && (index < 0 || q.question.length > questions[index].question.length)) index = i;
  });
  if (index < 0) return { kind: "none" };
  return { kind: "question", index, rows, onAdvance: lines.some((l) => /^\s*❯\s+(?:Next|Submit)\s*$/.test(l)) };
}

const cleanOther = (s: string) =>
  s
    .replace(/\s+/g, " ")
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u001f\u007f-\u009f]/g, "")
    .trim();

/** 카드로 답할 수 있는 모양인가 — 미리보기가 딸린 질문은 화면 배치가 달라 터미널에 맡긴다. */
export const canAnswerInCard = (questions: AgentChatQuestion[]): boolean =>
  questions.length > 0 && questions.every((q) => !q.hasPreview && q.question.trim() !== "" && q.options.length > 0 && q.options.length <= 8);

export const isPickComplete = (picks: ChatQuestionPick[]): boolean => picks.every((p) => p.options.length > 0 || cleanOther(p.other) !== "");

export async function answerQuestions(questions: AgentChatQuestion[], picks: ChatQuestionPick[], io: ChatAnswerIo): Promise<ChatAnswerResult> {
  if (!(await io.waiting())) return "stopped";
  const look = (): QuestionView => {
    const s = io.screen();
    return s ? readQuestionView(s, questions) : { kind: "none" };
  };
  const until = async (ok: (v: QuestionView) => boolean): Promise<boolean> => {
    for (let waited = 0; ; waited += TICK_MS) {
      if (ok(look())) return true;
      if (waited >= STEP_MS) return false;
      await io.sleep(TICK_MS);
    }
  };
  /** 누르기 직전의 화면이 맞을 때만 누른다. */
  const press = (key: string, ok: (v: QuestionView) => boolean): boolean => {
    if (!ok(look())) return false;
    io.write(key);
    return true;
  };

  for (const [i, q] of questions.entries()) {
    const other = cleanOther(picks[i].other);
    const chosen = picks[i].options;
    const freeRow = q.options.length;
    const here = (ok: (v: Extract<QuestionView, { kind: "question" }>) => boolean = () => true) => (v: QuestionView) =>
      v.kind === "question" && v.index === i && ok(v);
    const typed = here(({ rows: { [freeRow]: row } }) => {
      const text = squash(row?.text ?? "");
      return !!row?.cursor && row.checked !== false && text !== "" && (squash(other).startsWith(text) || /^\[Pasted[^[\]]*\]$/.test(text));
    });
    if (!(await until(here()))) return "stopped";

    if (!q.multiSelect) {
      if (!other) {
        if (!press(String(chosen[0] + 1), here())) return "stopped";
        continue;
      }
      if (!press(String(freeRow + 1), here()) || !(await until(here((v) => !!v.rows[freeRow]?.cursor)))) return "stopped";
      if (!press(`\x1b[200~${other}\x1b[201~`, here()) || !(await until(typed))) return "stopped";
      await io.sleep(ENTER_DELAY_MS);
      if (!press("\r", typed)) return "stopped";
      continue;
    }

    for (let n = 0; n < q.options.length; n++) {
      const right = here((v) => v.rows[n].checked === chosen.includes(n));
      if (right(look())) continue;
      if (!press(String(n + 1), here()) || !(await until(right))) return "stopped";
    }
    if (other) {
      // 붙여넣으면 커서가 "직접 쓰기" 줄로 가고 그 줄이 켜진다. Enter 는 아직 넘어가지 않고 [Next]·[Submit] 으로 옮긴다.
      if (!press(`\x1b[200~${other}\x1b[201~`, here()) || !(await until(typed))) return "stopped";
      await io.sleep(ENTER_DELAY_MS);
      if (!press("\r", typed)) return "stopped";
    } else if (!press("\x1b[C", here())) return "stopped";
    // 질문이 여럿이면 → 가 바로 다음으로 넘기고, 하나뿐이면 [Submit] 에 선다.
    const onAdvance = here((v) => v.onAdvance);
    if (!(await until((v) => onAdvance(v) || !here()(v)))) return "stopped";
    if (onAdvance(look())) io.write("\r");
  }

  if (questions.length > 1) {
    if (!(await until((v) => v.kind === "review"))) return "stopped";
    const v = look();
    // 확인 화면에 고른 것이 다 적혀 있어야 낸다.
    const wanted = questions.flatMap((q, i) => [...picks[i].options.map((n) => q.options[n].label), cleanOther(picks[i].other)]);
    if (v.kind !== "review" || !wanted.every((w) => v.text.includes(squash(w)))) return "stopped";
    io.write(String(v.submitRow + 1));
  }
  return (await until((v) => v.kind === "none")) ? "answered" : "stopped";
}

/** Codex 의 비동기 질문(0.180.0)은 창이 없다 — 다음 말이 곧 답이다. */
export function answerAsMessage(questions: AgentChatQuestion[], picks: ChatQuestionPick[]): string {
  const answers = questions.map((q, i) => [...picks[i].options.map((n) => q.options[n].label), cleanOther(picks[i].other)].filter(Boolean).join(", "));
  return questions.length === 1 ? answers[0] : questions.map((q, i) => `${q.question}: ${answers[i]}`).join("\n");
}
