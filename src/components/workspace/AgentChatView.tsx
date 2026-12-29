// 터미널 칸을 대화로 보는 덮개(DOCS/agent-chat-view-design.md) — 밑의 xterm 은 떼지도 줄이지도 않는다. 승인 · 질문이 뜨면
// 덮개가 위로 줄어 진짜 터미널의 아랫부분이 드러나고, 사용자는 거기서 답한다.
import { ArrowDown, ArrowUp, ChevronRight, CircleAlert, Loader2, Square, SquareTerminal } from "lucide-react";
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type SyntheticEvent } from "react";

import { useMessages } from "../../i18n/ui-language";
import { parseChatFileRef, shortChatPath } from "../../lib/agent-chat-file-ref";
import { summarizeTools, type ChatRow, type ChatToolRun } from "../../lib/agent-chat-items";
import { openChatFile } from "../../lib/agent-chat-open-file";
import { errorMessage, ipc, type SessionAgent } from "../../lib/ipc";
import { getTerminal, pasteIntoTerminal } from "../../lib/terminal";
import { agentChatComposer, registerAgentChatComposer, useAgentChatView } from "../../stores/agentChatView";
import { useUi } from "../../stores/ui";
import { MarkdownBody } from "../diff/MarkdownView";
import { useChatCompletion } from "./AgentChatCompletion";
import { EditCounts, FileEditView, FilePathLink } from "./AgentChatFileEdit";
import { AnsweredQuestions, QuestionCard } from "./AgentChatQuestion";
import { AgentChatRail } from "./AgentChatRail";
import { AgentModelChip } from "./TermSessionControls";
import { useAgentChat } from "./useAgentChat";

/** 한 번에 그리는 줄 — 도구가 많은 대화는 수천 줄이 된다. */
const ROWS_STEP = 150;
const AT_BOTTOM_PX = 40;

/** 이 칸을 채팅으로 보는 중이면 덮는다. 부모는 xterm 만 감싸는 `relative` 상자여야 한다. */
export function AgentChatView({ termId }: { termId: string }) {
  const open = useAgentChatView((s) => !!s.open[termId]);
  return open ? <AgentChatOverlay key={termId} termId={termId} /> : null;
}

function AgentChatOverlay({ termId }: { termId: string }) {
  const msg = useMessages();
  const chat = useAgentChat(termId);
  const { page, rows, sent, revealPx, busy, running, question } = chat;
  const scroller = useRef<HTMLDivElement>(null);
  const [atBottom, setAtBottom] = useState(true);
  // 앞쪽에 감춰 둔 줄 수. 새 줄은 뒤에 붙으므로 읽던 자리가 밀리지 않는다.
  const [hidden, setHidden] = useState<number | null>(null);
  const skip = Math.min(hidden ?? Math.max(0, rows.length - ROWS_STEP), rows.length);
  useEffect(() => {
    if (page && hidden === null) setHidden(Math.max(0, rows.length - ROWS_STEP));
    else if (hidden !== null && atBottom && rows.length - hidden > ROWS_STEP * 3) setHidden(rows.length - ROWS_STEP);
  }, [page, hidden, rows.length, atBottom]);

  // 위에 붙일 때 읽던 자리를 지킨다 — 맨 아래에서 잰 거리로 되돌린다.
  const keepFromBottom = useRef<number | null>(null);
  const showOlder = async () => {
    const el = scroller.current;
    if (el) keepFromBottom.current = el.scrollHeight - el.scrollTop;
    if (skip > 0) return setHidden(Math.max(0, skip - ROWS_STEP));
    await chat.loadOlder();
  };
  /** 눈금에서 고른 말 — 감춘 줄이면 먼저 펼친 뒤에 간다. */
  const [jumpTo, setJumpTo] = useState<string | null>(null);
  const jump = (id: string) => {
    setHidden(Math.min(skip, rows.findIndex((r) => r.id === id)));
    setAtBottom(false);
    setJumpTo(id);
    scroller.current?.focus({ preventScroll: true }); // 초점이 목록에 남으면 펼쳐진 채로 있다
  };
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (jumpTo !== null) {
      el.querySelector(`[data-chat-row="${CSS.escape(jumpTo)}"]`)?.scrollIntoView({ block: "start" });
      setJumpTo(null);
    } else if (keepFromBottom.current !== null) {
      el.scrollTop = el.scrollHeight - keepFromBottom.current;
      if (!chat.olderLoading) keepFromBottom.current = null;
    } else if (atBottom) el.scrollTop = el.scrollHeight;
  }, [page?.items, sent, skip, revealPx, busy, atBottom, chat.olderLoading, jumpTo, question?.id]);
  // 카드의 단추는 답하면 사라진다 — 초점이 떠돌지 않게 입력칸으로 옮긴다. macOS 의 웹뷰는 누른 단추에 초점을 주지 않고 그것을 담은 목록에 준다.
  useEffect(() => {
    if (!question) return;
    return () => {
      const at = document.activeElement;
      if (at === document.body || at === scroller.current) agentChatComposer(termId)?.focus();
    };
  }, [question?.id, termId]);
  const prompts = useMemo(() => rows.flatMap((r) => (r.kind === "prompt" ? [{ id: r.id, text: r.item.text }] : [])), [page?.items]);

  if (!page) return null; // 첫 답이 오기 전에는 덮지 않는다 — 에이전트가 없으면 터미널이 그대로 보여야 한다

  const openLink = (e: SyntheticEvent) => {
    if (!(e.target instanceof Element)) return;
    const link = e.target.closest("a[href]");
    const href = link?.getAttribute("href") ?? "";
    if (/^https?:\/\//i.test(href)) {
      e.preventDefault();
      ipc.openExternalUrl(href).catch((err) => useUi.getState().pushToast("error", errorMessage(err)));
      return;
    }
    const file = e.target.closest<HTMLElement>("[data-chat-file]");
    if (!link && !file) return;
    e.preventDefault();
    // 글을 긁어 고르는 중이면 여는 것이 아니다.
    if (e.type === "click" && window.getSelection()?.toString()) return;
    // `[이름](F:\폴더\a.ts)` 는 마크다운이 주소를 비운다 — 보이는 글에서라도 찾는다.
    const text = [file?.dataset.chatFile, safeDecode(href), link?.textContent].find((t) => t && parseChatFileRef(t));
    if (text) void openChatFile(termId, text);
  };

  return (
    <div
      data-agent-chat={termId}
      data-agent-chat-state={chat.waiting ? "waiting" : busy ? "busy" : "idle"}
      style={{ bottom: revealPx }}
      className={`absolute inset-x-0 top-0 z-20 flex flex-col bg-base text-[13px] text-fg ${revealPx ? "border-b-2 border-accent" : ""}`}
    >
      <div
        ref={scroller}
        role="log"
        aria-label={msg.agentChat.conversation(page.agent)}
        tabIndex={0}
        onClick={openLink}
        onKeyDown={(e) => {
          if (e.key === "Enter" && e.target instanceof Element && e.target.matches("code[data-chat-file]")) openLink(e);
        }}
        onScroll={(e) => {
          const el = e.currentTarget;
          setAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < AT_BOTTOM_PX);
        }}
        className="min-h-0 flex-1 select-text space-y-3 overflow-y-auto pb-3 pl-4 pr-8 pt-10 outline-none [overflow-anchor:none]"
      >
        {(skip > 0 || page.olderFrom !== null) && (
          <button
            onClick={() => void showOlder()}
            disabled={chat.olderLoading}
            className="mx-auto block rounded px-3 py-1 text-xs text-fg-dim hover:bg-raised hover:text-fg"
          >
            {chat.olderLoading ? msg.agentChat.olderLoading : msg.agentChat.older}
          </button>
        )}
        {rows.length === 0 && sent.length === 0 && <p className="py-8 text-center text-fg-dim">{msg.agentChat.empty}</p>}
        {rows.slice(skip).map((row) =>
          row.id === question?.id && question.questions ? (
            <QuestionCard key={row.id} questions={question.questions} busy={chat.answering || chat.sending} onAnswer={(picks) => void chat.answer(picks)} />
          ) : (
            <ChatRowView key={row.id} row={row} />
          ),
        )}
        {sent.map((m) => (
          <div key={m.id} className="flex flex-col items-end gap-0.5">
            <PromptBubble text={m.text} dim />
            <span className="text-[11px] text-fg-dim">{m.queued ? msg.agentChat.queued : msg.agentChat.sending}</span>
          </div>
        ))}
        {busy && !chat.waiting && (
          <p className="flex min-w-0 items-center gap-1.5 text-xs text-fg-muted">
            <Loader2 size={12} className="shrink-0 animate-spin text-accent" />
            <span className="shrink-0">{msg.agentChat.working}</span>
            {running && (
              <span className="truncate font-mono text-[11px] text-fg-dim">
                {running.name} {running.summary}
              </span>
            )}
          </p>
        )}
      </div>
      {!atBottom && (
        <div className="relative">
          <button
            onClick={() => setAtBottom(true)}
            title={msg.agentChat.toBottom}
            aria-label={msg.agentChat.toBottom}
            className="absolute bottom-2 left-1/2 -translate-x-1/2 rounded-full border border-edge bg-panel p-1.5 text-fg-muted shadow-lg hover:bg-raised hover:text-fg"
          >
            <ArrowDown size={14} />
          </button>
        </div>
      )}
      <ChatComposer termId={termId} agent={page.agent} chat={chat} />
      <AgentChatRail prompts={prompts} onJump={jump} />
    </div>
  );
}

const PromptBubble = ({ text, dim }: { text: string; dim?: boolean }) => (
  <div
    className={`max-h-72 max-w-[85%] overflow-y-auto whitespace-pre-wrap break-words rounded-lg bg-raised px-3 py-2 leading-relaxed ${
      dim ? "opacity-60" : ""
    }`}
  >
    {text}
  </div>
);

/** 주소 속의 한글 · 빈칸은 `%xx` 로 와 있다. */
function safeDecode(href: string): string {
  try {
    return decodeURIComponent(href);
  } catch {
    return href; // `%` 가 든 진짜 파일 이름
  }
}

/** 답 속의 그림은 주소만 링크로 보인다 — 앱 CSP 가 `https:` 그림을 허용해서, 그리는 것만으로 밖에 요청이 나간다. */
const REPLY_COMPONENTS = {
  img: ({ src, alt }: { src?: string | Blob; alt?: string }) => {
    const url = typeof src === "string" ? src : "";
    return <a href={url}>{alt || url}</a>;
  },
  // 파일 경로로 보이는 코드 글은 눌러서 연다.
  code: ({ className, children }: { className?: string; children?: ReactNode }) =>
    typeof children === "string" && !className && !children.includes("\n") && parseChatFileRef(children) ? (
      <code role="link" tabIndex={0} data-chat-file={children} className="cursor-pointer hover:text-accent hover:underline">
        {children}
      </code>
    ) : (
      <code className={className}>{children}</code>
    ),
};

const sameRow = (a: { row: ChatRow }, b: { row: ChatRow }): boolean => {
  if (a.row.kind === "question" && b.row.kind === "question") return a.row.id === b.row.id && a.row.run.outcome?.id === b.row.run.outcome?.id;
  if (a.row.kind !== "tools" || b.row.kind !== "tools") return a.row.id === b.row.id;
  const [x, y] = [a.row.runs, b.row.runs];
  return a.row.id === b.row.id && x.length === y.length && x.every((r, i) => r.outcome?.id === y[i].outcome?.id);
};

/** 0.7초마다 새로 묶으므로 바뀐 줄만 다시 그린다 — 긴 대화의 마크다운을 매번 풀지 않게. */
const ChatRowView = memo(function ChatRowView({ row }: { row: ChatRow }) {
  const msg = useMessages();
  switch (row.kind) {
    case "prompt":
      return (
        <div data-chat-row={row.id} className="flex scroll-mt-10 justify-end">
          <PromptBubble text={row.item.text} />
        </div>
      );
    case "reply":
      return <MarkdownBody content={row.item.markdown} className="chat-md" components={REPLY_COMPONENTS} />;
    case "tools":
      return <ToolRuns runs={row.runs} />;
    case "question":
      return <AnsweredQuestions run={row.run} />;
    case "notice": {
      const { notice, text } = row.item;
      if (notice === "apiError")
        return (
          <p className="flex gap-1.5 whitespace-pre-wrap break-words text-danger">
            <CircleAlert size={14} className="mt-0.5 shrink-0" /> {text || msg.agentChat.noticeApiError}
          </p>
        );
      return (
        <p className="text-center text-[11px] text-fg-dim">
          {notice === "compacted" ? msg.agentChat.noticeCompacted : msg.agentChat.noticeInterrupted}
        </p>
      );
    }
    default: {
      const never: never = row;
      return never;
    }
  }
}, sameRow);

/** 글과 글 사이의 도구 호출 — 접혀 있어도 실패 개수는 보인다. 펼치기 전에는 안쪽을 그리지 않는다. */
function ToolRuns({ runs }: { runs: ChatToolRun[] }) {
  const msg = useMessages();
  const [open, setOpen] = useState(false);
  const { total, editedFiles, failed } = summarizeTools(runs);
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)} className="group/tools text-xs text-fg-dim">
      <summary className="flex cursor-pointer list-none items-center gap-1 rounded py-0.5 hover:text-fg">
        <ChevronRight size={12} className="shrink-0 transition-transform group-open/tools:rotate-90" />
        <span>{msg.agentChat.tools(total)}</span>
        {editedFiles > 0 && <span>· {msg.agentChat.toolsEdited(editedFiles)}</span>}
        {failed > 0 && <span className="text-danger">· {msg.agentChat.toolsFailed(failed)}</span>}
      </summary>
      {open && (
        <div className="ml-1.5 mt-1 space-y-0.5 border-l border-edge pl-3">
          {runs.map((r) => (
            <ToolRun key={r.call.id} run={r} />
          ))}
        </div>
      )}
    </details>
  );
}

/** 요약이 파일 경로 하나인 도구. */
const FILE_TOOLS = new Set(["Read", "Edit", "Write", "MultiEdit", "NotebookEdit"]);

function ToolRun({ run: { call, outcome } }: { run: ChatToolRun }) {
  const msg = useMessages();
  return (
    <details>
      <summary className="flex cursor-pointer list-none items-baseline gap-2 rounded hover:text-fg">
        <span className="shrink-0 text-fg-muted">{call.name}</span>
        <span className="min-w-0 flex-1 truncate font-mono text-[11px]" title={call.summary}>
          {outcome?.edits || FILE_TOOLS.has(call.name) ? shortChatPath(call.summary) : call.summary}
        </span>
        {outcome?.edits && <EditCounts edits={outcome.edits} />}
        {outcome?.failed && <span className="shrink-0 text-danger">{msg.agentChat.toolFailed}</span>}
        {!outcome && <span className="shrink-0">{msg.agentChat.toolRunning}</span>}
      </summary>
      {outcome?.edits?.map((e) => <FileEditView key={e.path} edit={e} />)}
      {/* 위의 줄은 펼치기만 한다 — 거기 링크를 두면 펼치려다 파일이 열린다. */}
      {!outcome?.edits && FILE_TOOLS.has(call.name) && <FilePathLink path={call.summary} className="block font-mono text-[11px]" />}
      {outcome && (!outcome.edits || outcome.failed) && (
        <pre className="my-1 max-h-60 overflow-auto whitespace-pre-wrap break-words rounded bg-panel p-2 font-mono text-[11px] text-fg-muted">
          {outcome.preview || msg.agentChat.toolNoOutput}
        </pre>
      )}
    </details>
  );
}

function ChatComposer({ termId, agent, chat }: { termId: string; agent: SessionAgent; chat: ReturnType<typeof useAgentChat> }) {
  const msg = useMessages();
  const ref = useRef<HTMLTextAreaElement>(null);
  const draft = useAgentChatView((s) => s.drafts[termId] ?? "");
  const setChatDraft = useAgentChatView((s) => s.setChatDraft);

  useEffect(() => {
    const unregister = registerAgentChatComposer(termId, {
      focus: () => ref.current?.focus(),
      insert: (text) => {
        const el = ref.current;
        if (!el) return;
        el.setRangeText(text, el.selectionStart, el.selectionEnd, "end");
        setChatDraft(termId, el.value);
      },
    });
    // 터미널에서 넘어왔을 때만 초점을 받는다 — 다른 칸이나 검색칸에서 쓰는 중이면 뺏지 않는다.
    const at = document.activeElement;
    if (!at || at === document.body || at.tagName === "BUTTON" || getTerminal(termId)?.host.contains(at)) ref.current?.focus();
    return unregister;
  }, [termId, setChatDraft]);

  const completion = useChatCompletion(termId, agent, draft, (from, to, text) => {
    const el = ref.current;
    if (!el) return;
    el.setRangeText(text, from, to, "end");
    setChatDraft(termId, el.value);
  });

  // 승인을 마치면 덮개가 터미널을 다시 가린다 — 초점이 거기 남으면 다음 글자가 안 보이는 곳으로 들어간다. 거꾸로 드러날 때는 옮기지
  // 않는다: 막 쓰기 시작한 "1번 …" 의 1 이 새 승인 창의 선택이 된다.
  const { revealed } = chat;
  useEffect(() => {
    if (!revealed && getTerminal(termId)?.host.contains(document.activeElement)) ref.current?.focus();
  }, [revealed, termId]);

  const status =
    chat.waiting && !chat.asking
      ? chat.handedOver
        ? msg.agentChat.answerStopped
        : msg.agentChat.waiting
      : (chat.notice ?? (chat.ambiguous ? msg.agentChat.ambiguous : null));
  const warn = chat.readError ? msg.agentChat.readFailed(chat.readError) : status;
  const revealLabel = chat.revealed ? msg.agentChat.hideTerminal : msg.agentChat.revealTerminal;
  return (
    <div className="relative shrink-0 border-t border-edge bg-panel px-3 py-2">
      {completion.open && completion.list}
      {warn && (
        <p role="status" className="mb-1.5 flex gap-1.5 text-xs text-warn">
          <CircleAlert size={13} className="mt-px shrink-0" /> {warn}
        </p>
      )}
      <textarea
        ref={ref}
        rows={Math.min(6, draft.split("\n").length)}
        value={draft}
        readOnly={chat.sending}
        spellCheck={false}
        aria-label={msg.agentChat.placeholder(agent)}
        placeholder={msg.agentChat.placeholder(agent)}
        {...completion.field}
        onChange={(e) => {
          setChatDraft(termId, e.target.value);
          completion.caretMoved(e);
        }}
        onKeyDown={(e) => {
          if (completion.onKeyDown(e)) return;
          // 한글 조합을 끝내는 Enter 는 보내기가 아니다(WebKit 은 isComposing 없이 229 로만 온다).
          if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing || e.keyCode === 229) return;
          e.preventDefault();
          void chat.send();
        }}
        onPaste={(e) => {
          // 그림 · 파일은 터미널과 같은 길로 — 임시 파일 경로가 되어 이 입력칸에 들어온다.
          if (e.clipboardData.getData("text/plain")) return;
          e.preventDefault();
          void pasteIntoTerminal(termId);
        }}
        className="block max-h-48 w-full resize-none bg-transparent leading-relaxed text-fg outline-none [field-sizing:content] placeholder:text-fg-dim"
      />
      <div className="mt-1 flex items-center gap-1.5">
        <AgentModelChip termId={termId} />
        <span className="flex-1" />
        {(!chat.waiting || chat.asking) && (
          <button
            onClick={chat.toggleReveal}
            title={revealLabel}
            aria-label={revealLabel}
            aria-pressed={chat.revealed}
            className={`rounded p-1 ${chat.revealed ? "bg-raised text-accent" : "text-fg-dim hover:bg-raised hover:text-fg"}`}
          >
            <SquareTerminal size={14} />
          </button>
        )}
        {chat.busy && !chat.waiting && (
          <button
            onClick={chat.stop}
            title={msg.agentChat.stop}
            aria-label={msg.agentChat.stop}
            className="rounded p-1 text-danger hover:bg-raised"
          >
            <Square size={14} fill="currentColor" />
          </button>
        )}
        <button
          onClick={() => void chat.send()}
          disabled={chat.sending || chat.waiting || !draft.trim()}
          title={msg.agentChat.send}
          aria-label={msg.agentChat.send}
          className="rounded bg-accent p-1 text-on-accent disabled:opacity-30"
        >
          {chat.sending ? <Loader2 size={14} className="animate-spin" /> : <ArrowUp size={14} />}
        </button>
      </div>
    </div>
  );
}
