// 채팅 보기의 상태 — 기록 조회 · 보내기 · 터미널 드러내기(DOCS/agent-chat-view-design.md §6). 그리는 일은 AgentChatView 가 한다.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { answerAsMessage, answerQuestions, type ChatQuestionPick } from "../../lib/agent-chat-answer";
import { chatRows, CLAUDE_QUESTION, mergeChatItems, openQuestion, promptLanded, summarizeTools, type ChatRow } from "../../lib/agent-chat-items";
import { dialogRows, screenAwaitsChoice, type AgentScreen } from "../../lib/agent-chat-screen";
import { cleanChatText, sendChatMessage } from "../../lib/agent-chat-send";
import { errorMessage, ipc, type AgentChatCursor, type AgentChatItem, type AgentChatState, type SessionAgent } from "../../lib/ipc";
import { getTerminal, showTerminalAsChat } from "../../lib/terminal";
import { useAgentActivity } from "../../stores/agentActivity";
import { useAgentChatView } from "../../stores/agentChatView";

const POLL_MS = 700;
/** 열어 둔 채 앱을 다시 켜면 에이전트가 되살아날 때까지 기다린다 — 이만큼 안 나타나면 터미널로 돌아간다. */
const NO_AGENT_GIVE_UP_MS = 60_000;
/** 도구 호출이 끝나지 않았는데 일하는 표시도 없으면 사람을 기다리는 것으로 본다(상태 파일이 없는 Codex). */
const STALLED_MS = 1_500;
/** 보낸 말이 이만큼 지나도 기록에 없으면 알린다. 기록은 몇 초 늦게 써진다 — Codex 새 대화의 첫 말은 28초 걸린 적이 있어(실측), 알린 뒤에도 계속 기다린다. */
const LAND_MS = 10_000;
/** 질문 창에 답을 다 넣었는데 이만큼 지나도 기록에 없으면 터미널을 드러낸다. */
const ANSWER_LAND_MS = 6_000;
/** 채팅 쪽에 남겨 둘 높이 — 입력칸은 늘 보여야 한다. */
const MIN_CHAT_PX = 110;

export interface AgentChatPage {
  agent: SessionAgent;
  state: AgentChatState;
  items: AgentChatItem[];
  olderFrom: number | null;
}

export interface SentMessage {
  id: string;
  text: string;
  at: number;
  /** 일하는 중에 보냈다 — 지금 일이 끝나야 읽는다. */
  queued: boolean;
  /** `LAND_MS` 가 지나도록 기록에 없어 알렸다. */
  late?: boolean;
}

export function readAgentScreen(termId: string): AgentScreen | null {
  const term = getTerminal(termId)?.term;
  if (!term) return null;
  const b = term.buffer.active;
  return {
    lines: Array.from({ length: term.rows }, (_, r) => b.getLine(b.baseY + r)?.translateToString(true) ?? ""),
    cursorRow: b.cursorY,
    cursorCol: b.cursorX,
  };
}

/** 터미널 아랫부분을 드러낼 높이(px) — 떠 있는 창의 맨 윗줄까지. */
function revealHeight(termId: string): number {
  const inst = getTerminal(termId);
  const screen = readAgentScreen(termId);
  const grid = inst?.host.querySelector(".xterm-screen")?.getBoundingClientRect();
  if (!inst || !screen || !grid) return 0;
  const box = inst.host.getBoundingClientRect();
  const top = grid.top - box.top + ((inst.term.rows - dialogRows(screen)) * grid.height) / inst.term.rows;
  return Math.max(0, Math.round(Math.min(box.height - top, box.height - MIN_CHAT_PX)));
}

/** 드러낸 까닭 — `untilReply` 는 새 답이 오면 저절로 접힌다. */
type Reveal = "user" | "untilReply" | null;

export function useAgentChat(termId: string) {
  const msg = useMessages();
  const [page, setPage] = useState<AgentChatPage | null>(null);
  const [ambiguous, setAmbiguous] = useState(false);
  const [readError, setReadError] = useState<string | null>(null);
  const [choice, setChoice] = useState(false);
  const [reveal, setReveal] = useState<Reveal>(null);
  const [revealPx, setRevealPx] = useState(0);
  const [sent, setSent] = useState<SentMessage[]>([]);
  const [sending, setSending] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [olderLoading, setOlderLoading] = useState(false);
  /** 답을 옮기는 질문(호출 id) — `done` 은 다 넣고 기록을 기다리는 중. */
  const [answering, setAnswering] = useState<{ id: string; done: boolean } | null>(null);
  /** 카드로 답하지 못한 질문 — 나머지는 드러난 터미널에서 한다. */
  const [handedOver, setHandedOver] = useState<string | null>(null);
  const cursor = useRef<AgentChatCursor>(undefined);
  const activity = useAgentActivity((s) => s.byTerminal[termId]);

  useEffect(() => {
    let stopped = false;
    let timer = 0;
    let seen = false;
    let misses = 0;
    const since = Date.now();
    cursor.current = undefined;
    const tick = async () => {
      if (!document.hidden) {
        try {
          const got = await ipc.agentChatRead(termId, { after: cursor.current });
          if (stopped) return;
          setReadError(null);
          setAmbiguous(got.kind === "ambiguous");
          // 상태 파일을 쓰는 순간에 걸리면 한 번쯤 없다고 나온다 — 연달아 두 번이어야 끝난 것이다.
          misses = got.kind === "noAgent" ? misses + 1 : 0;
          if (got.kind === "page") {
            seen = true;
            cursor.current = got.cursor;
            setPage((prev) => {
              if (!prev || got.reset) return { agent: got.agent, state: got.state, items: got.items, olderFrom: got.olderFrom };
              const items = mergeChatItems(prev.items, got.items);
              return items === prev.items && got.state === prev.state ? prev : { ...prev, state: got.state, items };
            });
            const screen = got.state === "unknown" ? readAgentScreen(termId) : null;
            setChoice(screen !== null && screenAwaitsChoice(screen));
          } else if (got.kind === "noAgent" && (seen ? misses >= 2 : Date.now() - since > NO_AGENT_GIVE_UP_MS)) {
            // 셸 프롬프트가 덮개 밑에 숨지 않게 걷는다. 다른 칸에서 쓰는 중이면 초점은 건드리지 않는다.
            if (document.activeElement?.closest(`[data-agent-chat="${CSS.escape(termId)}"]`)) showTerminalAsChat(termId, false);
            else useAgentChatView.getState().setChatOpen(termId, false);
            return;
          }
        } catch (e) {
          if (stopped) return;
          setReadError(errorMessage(e));
        }
      }
      timer = window.setTimeout(() => void tick(), POLL_MS);
    };
    void tick();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [termId]);

  const items = page?.items;
  const rows: ChatRow[] = items ? chatRows(items) : [];
  // 보내기가 끝났다고 알기 전에 기록에 먼저 나타날 수 있다 — 그릴 때마다 걸러야 "보내는 중"이 깜빡이지 않는다.
  const notLanded = useMemo(() => (items ? sent.filter((m) => !promptLanded(items, m.text, m.at)) : sent), [items, sent]);
  const lastRow = rows[rows.length - 1];
  const running =
    lastRow?.kind === "tools" ? summarizeTools(lastRow.runs).running : lastRow?.kind === "question" && !lastRow.run.outcome ? lastRow.run.call : undefined;
  const busy = page?.state === "busy" || (page?.state === "unknown" && activity === "working");
  const waiting = page?.state === "waiting" || choice;
  const open = items ? openQuestion(items, waiting) : null;
  // 이미 답을 보냈으면(Codex) 기록에 나타날 때까지 다시 묻지 않는다.
  const question = open && open.id !== handedOver && (open.name === CLAUDE_QUESTION || notLanded.length === 0) ? open : null;
  /** 창이 떠 있는 질문을 카드로 보이는 중 — 터미널을 드러내지 않는다. */
  const asking = question?.name === CLAUDE_QUESTION;

  const stalledCall = page?.state === "unknown" && !busy ? running?.id : undefined;
  useEffect(() => {
    if (!stalledCall) return;
    const t = window.setTimeout(() => setReveal("untilReply"), STALLED_MS);
    return () => window.clearTimeout(t);
  }, [stalledCall]);

  // 새 답이 왔다 — 저절로 드러낸 것은 접고, 지난 안내는 지운다.
  const lastReplyId = items?.filter((i) => i.kind === "agentReply").pop()?.id;
  useEffect(() => {
    setReveal((r) => (r === "untilReply" ? null : r));
    setNotice(null);
  }, [lastReplyId]);

  useEffect(() => {
    if (notLanded.length === sent.length) return;
    setSent(notLanded);
    if (sent.some((m) => m.late)) {
      setNotice(null);
      setReveal((r) => (r === "untilReply" ? null : r));
    }
  }, [notLanded, sent]);

  // `/model` 같은 메뉴를 닫았다 — 메뉴 때문에 드러낸 터미널도 접는다.
  useEffect(() => {
    if (!waiting) setReveal((r) => (r === "untilReply" ? null : r));
  }, [waiting]);

  // 할 일이 없는데도 보낸 말이 기록에 없다 — 중지하면 대기하던 말이 터미널 입력칸으로 되돌아가기도 한다.
  const unlanded = sent.filter((m) => !m.late).length;
  useEffect(() => {
    if (!unlanded || busy || waiting) return;
    const t = window.setTimeout(() => {
      setSent((l) => l.map((m) => ({ ...m, late: true })));
      setNotice(msg.agentChat.notLanded);
      setReveal("untilReply");
    }, LAND_MS);
    return () => window.clearTimeout(t);
  }, [unlanded, busy, waiting, msg]);

  const revealed = (waiting && !asking) || reveal !== null;
  useEffect(() => {
    if (!revealed) return;
    const measure = () => setRevealPx(revealHeight(termId));
    measure();
    const t = window.setInterval(measure, 300); // 창이 바뀌거나(질문 다음 장) 칸 크기가 바뀌면 따라간다
    return () => window.clearInterval(t);
  }, [revealed, termId]);

  /** `message` 가 없으면 입력칸의 글을 보낸다. */
  const send = useCallback(async (message?: string) => {
    const text = message ?? useAgentChatView.getState().drafts[termId] ?? "";
    if (sending || !text.trim()) return;
    if (asking) return setNotice(msg.agentChat.answerFirst);
    setSending(true);
    setNotice(null);
    const at = Date.now();
    try {
      const result = await sendChatMessage(text, {
        agent: async () => {
          const got = await ipc.agentChatRead(termId, { after: cursor.current, fresh: true });
          if (got.kind !== "page") return "none";
          if (got.state === "waiting") return "waiting";
          const screen = got.state === "unknown" ? readAgentScreen(termId) : null;
          return screen && screenAwaitsChoice(screen) ? "waiting" : "ready";
        },
        screen: () => readAgentScreen(termId),
        write: (data) => getTerminal(termId)?.term.input(data),
        sleep: (ms) => new Promise((r) => window.setTimeout(r, ms)),
      });
      if (result !== "sent") {
        setNotice(msg.agentChat.sendFailed(result));
        if (result !== "noAgent") setReveal("untilReply");
        return;
      }
      if (message === undefined) useAgentChatView.getState().setChatDraft(termId, "");
      const said = cleanChatText(text);
      // `/` 명령의 결과는 대개 터미널 화면에만 나온다.
      if (said.startsWith("/")) setReveal("untilReply");
      else setSent((l) => [...l.filter((m) => !m.late), { id: `${at}`, text: said, at, queued: busy }]);
    } catch (e) {
      setNotice(errorMessage(e));
    } finally {
      setSending(false);
    }
  }, [termId, sending, busy, asking, msg]);

  const answer = useCallback(
    async (picks: ChatQuestionPick[]) => {
      if (!question?.questions || answering) return;
      if (!asking) return send(answerAsMessage(question.questions, picks));
      const { id, questions } = question;
      setAnswering({ id, done: false });
      setNotice(null);
      // 까닭이 무엇이든 끝은 하나다 — 누르다 만 창을 사용자에게 넘긴다.
      const got = await answerQuestions(questions, picks, {
        waiting: async () => {
          const now = await ipc.agentChatRead(termId, { after: cursor.current, fresh: true });
          return now.kind === "page" && now.state === "waiting";
        },
        screen: () => readAgentScreen(termId),
        write: (data) => getTerminal(termId)?.term.input(data),
        sleep: (ms) => new Promise((r) => window.setTimeout(r, ms)),
      }).catch((e: unknown) => {
        setReadError(errorMessage(e));
        return "stopped" as const;
      });
      if (got === "answered") return setAnswering({ id, done: true });
      setAnswering(null);
      setHandedOver(id);
    },
    [termId, question, asking, answering, send],
  );
  useEffect(() => {
    if (!answering?.done) return;
    // 답이 기록에 나타나 카드가 사라졌다.
    if (question?.id !== answering.id) return setAnswering(null);
    const t = window.setTimeout(() => {
      setAnswering(null);
      setHandedOver(answering.id);
    }, ANSWER_LAND_MS);
    return () => window.clearTimeout(t);
  }, [answering, question?.id]);
  useEffect(() => {
    if (!asking) setNotice((n) => (n === msg.agentChat.answerFirst ? null : n));
  }, [asking, msg]);

  const stop = useCallback(() => getTerminal(termId)?.term.input("\x1b"), [termId]);

  const olderFrom = page?.olderFrom ?? null;
  const loadOlder = useCallback(async () => {
    if (olderFrom === null) return;
    setOlderLoading(true);
    try {
      const got = await ipc.agentChatRead(termId, { before: olderFrom });
      // 읽는 사이 `/clear` 로 다른 대화가 됐으면 버린다.
      if (got.kind !== "page" || got.cursor.sessionId !== cursor.current?.sessionId) return;
      setPage((prev) => prev && { ...prev, items: mergeChatItems(prev.items, got.items, true), olderFrom: got.olderFrom });
    } catch (e) {
      setReadError(errorMessage(e));
    } finally {
      setOlderLoading(false);
    }
  }, [termId, olderFrom]);

  return {
    page, rows, running, ambiguous, readError, busy, waiting, sent: notLanded, sending, notice, send, stop,
    question, asking, answer, answering: answering !== null,
    /** 카드로 답하다 멈춘 질문이 터미널에 떠 있다. */
    handedOver: waiting && open !== null && open.id === handedOver,
    olderLoading, loadOlder,
    revealed, revealPx: revealed ? revealPx : 0,
    toggleReveal: () => setReveal((r) => (r === null ? "user" : null)),
  };
}
