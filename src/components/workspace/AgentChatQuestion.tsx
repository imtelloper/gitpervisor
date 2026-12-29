// 채팅 속의 질문(DOCS/agent-chat-view-design.md §6.6) — 답을 기다리면 버튼 카드로, 끝난 것은 물음과 답으로 보인다.
import { Check, CircleHelp, Loader2 } from "lucide-react";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { isPickComplete, type ChatQuestionPick } from "../../lib/agent-chat-answer";
import type { ChatToolRun } from "../../lib/agent-chat-items";
import type { AgentChatQuestion } from "../../lib/ipc";

const Heading = ({ q, id }: { q: AgentChatQuestion; id?: string }) => (
  <p id={id} className="flex items-baseline gap-2 leading-relaxed">
    {q.header && <span className="shrink-0 rounded bg-raised px-1.5 text-[11px] text-fg-muted">{q.header}</span>}
    <span className="min-w-0 whitespace-pre-wrap break-words">{q.question}</span>
  </p>
);

export function AnsweredQuestions({ run: { call, outcome } }: { run: ChatToolRun }) {
  const msg = useMessages();
  return (
    <div className="space-y-2 border-l-2 border-edge pl-3">
      {call.questions?.map((q) => {
        const answer = outcome?.answers?.[q.question];
        return (
          <div key={q.question} className="space-y-0.5">
            <Heading q={q} />
            {answer ? (
              <p className="flex gap-1.5 break-words text-fg-muted">
                <Check size={13} className="mt-1 shrink-0 text-add" />
                <span className="min-w-0">{answer}</span>
              </p>
            ) : (
              <p className="break-words text-xs text-fg-dim">{q.options.map((o) => o.label).join(" · ")}</p>
            )}
          </div>
        );
      })}
      {outcome?.failed && <p className="text-xs text-fg-dim">{msg.agentChat.questionSkipped}</p>}
    </div>
  );
}

export function QuestionCard({
  questions,
  busy,
  onAnswer,
}: {
  questions: AgentChatQuestion[];
  /** 답을 옮기는 중. */
  busy: boolean;
  onAnswer: (picks: ChatQuestionPick[]) => void;
}) {
  const msg = useMessages();
  const [picks, setPicks] = useState<ChatQuestionPick[]>(() => questions.map(() => ({ options: [], other: "" })));
  // 하나만 고르는 질문 하나면 누르는 즉시 답이다(터미널에서도 숫자 하나로 끝난다).
  const oneTap = questions.length === 1 && !questions[0].multiSelect;
  const set = (i: number, pick: ChatQuestionPick) => setPicks((l) => l.map((p, n) => (n === i ? pick : p)));
  const ready = isPickComplete(picks) && !busy;

  const choose = (i: number, n: number) => {
    const { options, other } = picks[i];
    if (questions[i].multiSelect) return set(i, { other, options: options.includes(n) ? options.filter((o) => o !== n) : [...options, n].sort((a, b) => a - b) });
    const pick = { options: [n], other: "" };
    set(i, pick);
    if (oneTap) onAnswer([pick]);
  };

  return (
    <section data-agent-chat-question aria-label={msg.agentChat.questionTitle} aria-busy={busy} className="space-y-4 rounded-lg border border-accent bg-panel p-3">
      <p className="flex items-center gap-1.5 text-xs text-fg-muted">
        {busy ? <Loader2 size={13} className="animate-spin text-accent" /> : <CircleHelp size={13} className="text-accent" />}
        {busy ? msg.agentChat.questionAnswering : msg.agentChat.questionTitle}
      </p>
      {questions.map((q, i) => (
        <fieldset key={q.question} disabled={busy} aria-label={q.question} className="min-w-0 space-y-1.5 disabled:opacity-60">
          <Heading q={q} />
          {q.multiSelect && <p className="text-[11px] text-fg-dim">{msg.agentChat.questionMany}</p>}
          {q.options.map((o, n) => {
            const on = picks[i].options.includes(n);
            return (
              <button
                key={o.label}
                type="button"
                aria-pressed={on}
                onClick={() => choose(i, n)}
                className={`flex w-full items-start gap-2 rounded border px-2.5 py-1.5 text-left enabled:hover:bg-raised ${on ? "border-accent bg-raised" : "border-edge"}`}
              >
                <span
                  aria-hidden
                  className={`mt-1 flex size-3 shrink-0 items-center justify-center border ${q.multiSelect ? "rounded-sm" : "rounded-full"} ${
                    on ? "border-accent bg-accent text-on-accent" : "border-fg-dim"
                  }`}
                >
                  {on && <Check size={9} strokeWidth={4} />}
                </span>
                <span className="min-w-0 flex-1 break-words">
                  {o.label}
                  {o.description && <span className="block text-xs text-fg-dim">{o.description}</span>}
                </span>
              </button>
            );
          })}
          <input
            value={picks[i].other}
            spellCheck={false}
            aria-label={msg.agentChat.questionOther}
            placeholder={msg.agentChat.questionOther}
            onChange={(e) => set(i, { other: e.target.value, options: q.multiSelect || !e.target.value ? picks[i].options : [] })}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.nativeEvent.isComposing || e.keyCode === 229) return;
              e.preventDefault();
              if (ready) onAnswer(picks);
            }}
            className="w-full rounded border border-edge bg-base px-2.5 py-1.5 text-fg outline-none placeholder:text-fg-dim focus:border-accent"
          />
        </fieldset>
      ))}
      {(!oneTap || picks[0].other.trim() !== "") && (
        <button
          type="button"
          onClick={() => onAnswer(picks)}
          disabled={!ready}
          className="rounded bg-accent px-3 py-1.5 text-xs text-on-accent disabled:opacity-30"
        >
          {msg.agentChat.questionSubmit}
        </button>
      )}
    </section>
  );
}
