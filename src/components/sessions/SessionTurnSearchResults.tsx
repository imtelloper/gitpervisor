import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { ChevronRight, CornerDownRight, Loader2, TextSearch, TriangleAlert } from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";

import { fmtDate, fmtDateTime } from "../../i18n/format-locale";
import { agentName } from "../../i18n/text-git";
import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type SessionSearchHit } from "../../lib/ipc";
import { inScope, type AnnotatedSession, type SessionScope } from "./session-history";

const SEARCH_MIN_CHARS = 2;
const SEARCH_DEBOUNCE_MS = 250;
// 색인 중이면 들어가는 대로 결과가 늘어난다 — 진행률과 함께 다시 묻는다.
const INDEXING_POLL_MS = 2_000;

export interface TurnHitRow {
  hit: SessionSearchHit;
  /** 대화상자의 세션 목록에 있는 세션이면 그 행 — 없으면("전체" 범위에서만 보인다) null. */
  session: AnnotatedSession | null;
}

export interface SessionTurnSearch {
  /** 질의가 짧아 내용 검색을 하지 않는다. */
  idle: boolean;
  /** 결과를 낸 질의(디바운스 뒤). */
  query: string;
  rows: TurnHitRow[];
  indexing: { done: number; total: number } | null;
  error: unknown;
}

/**
 * 세션 내용 검색(DOCS/session-search-design.md §8) — 대화상자의 검색창 글을 그대로 받아 턴 단위로 찾는다. 범위(scope)는
 * 백엔드가 아니라 여기서 거른다: 대화상자가 이미 가진 세션 목록(annotated)과 sessionId 로 잇는다.
 */
export function useSessionTurnSearch(
  query: string,
  annotated: readonly AnnotatedSession[],
  scope: SessionScope,
): SessionTurnSearch {
  const trimmed = query.trim();
  const [debounced, setDebounced] = useState(trimmed);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(trimmed), SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [trimmed]);
  const idle = trimmed.length < SEARCH_MIN_CHARS;
  const res = useQuery({
    queryKey: ["session-search", debounced],
    queryFn: () => ipc.sessionSearchQuery(debounced),
    enabled: !idle && debounced.length >= SEARCH_MIN_CHARS,
    // 글자를 더 치는 동안 앞 결과를 비우지 않는다 — 구역이 깜빡이며 목록이 위아래로 뛴다.
    placeholderData: keepPreviousData,
    refetchInterval: (q) => (q.state.data?.indexing ? INDEXING_POLL_MS : false),
    // 창이 뒤에 있으면 react-query 가 주기 조회를 멈춘다 — 첫 색인을 걸어 두고 다른 창을 보다 오면 "0/133" 에 멈춰 있다.
    refetchIntervalInBackground: true,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const byId = useMemo(() => new Map(annotated.map((a) => [a.s.id, a])), [annotated]);
  const rows = useMemo(
    () =>
      (res.data?.hits ?? []).flatMap((hit): TurnHitRow[] => {
        const session = byId.get(hit.sessionId) ?? null;
        const shown = session ? inScope(session, scope) : scope === "all";
        return shown ? [{ hit, session }] : [];
      }),
    [res.data, byId, scope],
  );
  return idle
    ? { idle, query: debounced, rows: [], indexing: null, error: null }
    : { idle, query: debounced, rows, indexing: res.data?.indexing ?? null, error: res.error };
}

const rowKey = (h: SessionSearchHit) => `${h.agent}:${h.sessionId}:${h.turnNo}`;

const ROW_SNIPPET_LEAD_CHARS = 40;

/** 행은 한 줄 말줄임이라 스니펫 앞 문맥(최대 100자)에 일치가 밀려 안 보일 수 있다 — 가장 긴 질의 낱말 40자 앞부터 보인다. */
function rowSnippet(snippet: string, query: string): string {
  const lower = snippet.toLowerCase();
  const at = query
    .toLowerCase()
    .split(/\s+/)
    .sort((a, b) => b.length - a.length)
    .map((w) => (w ? lower.indexOf(w) : -1))
    .find((i) => i >= 0);
  return at === undefined || at <= ROW_SNIPPET_LEAD_CHARS ? snippet : `…${snippet.slice(at - ROW_SNIPPET_LEAD_CHARS)}`;
}

/** 세션 목록 아래의 "내용에서 찾음" 구역. 결과도 진행 중인 색인도 없으면 아무것도 그리지 않는다. */
export function SessionTurnSearchResults({
  search,
  hl,
  onGoToSession,
}: {
  search: SessionTurnSearch;
  /** 대화상자의 질의어 강조. */
  hl: (text: string) => ReactNode;
  onGoToSession: (sessionId: string) => void;
}) {
  const t = useMessages().sessions;
  const [expanded, setExpanded] = useState<string | null>(null);
  if (search.idle) return null;
  const progress = search.indexing && (
    <span className="flex shrink-0 items-center gap-1 font-normal text-fg-dim">
      <Loader2 size={11} className="animate-spin" />
      {t.contentIndexing(search.indexing.done, search.indexing.total)}
    </span>
  );
  if (search.error)
    return (
      <div className="flex items-center gap-2 border-b border-edge px-3 py-2 text-[11px] text-danger">
        <TriangleAlert size={12} className="shrink-0" />
        <span className="min-w-0 truncate" title={errorMessage(search.error)}>
          {t.contentFailed} — {errorMessage(search.error)}
        </span>
      </div>
    );
  if (search.rows.length === 0)
    return progress ? <div className="flex h-7 items-center px-3 text-[11px]">{progress}</div> : null;
  return (
    <section>
      <div className="sticky top-0 z-[1] flex h-7 w-full items-center gap-1.5 border-b border-edge bg-panel px-3 text-[11px]">
        <TextSearch size={12} className="shrink-0 text-fg-dim" />
        <span className="shrink-0 font-semibold text-fg">{t.contentHeading(search.rows.length)}</span>
        <div className="flex-1" />
        {progress}
      </div>
      {search.rows.map(({ hit, session }) => {
        const key = rowKey(hit);
        const open = expanded === key;
        const project =
          session?.home?.name ||
          session?.s.cwd?.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ||
          hit.projectDir;
        const promptLine = hit.answerText.split("\n")[0];
        return (
          <div key={key} className={`border-b border-edge/50 ${open ? "bg-base/40" : ""}`}>
            <button
              onClick={() => setExpanded((cur) => (cur === key ? null : key))}
              aria-expanded={open}
              className="flex w-full min-w-0 flex-col gap-0.5 py-1.5 pl-3 pr-3 text-left text-[12px] hover:bg-raised/50"
            >
              <div className="flex w-full min-w-0 items-center gap-2">
                <ChevronRight
                  size={12}
                  className={`shrink-0 text-fg-dim transition-transform ${open ? "rotate-90" : ""}`}
                />
                <span
                  className="w-20 shrink-0 text-[11px] tabular-nums text-fg-dim"
                  title={hit.tsMs != null ? fmtDateTime(new Date(hit.tsMs)) : undefined}
                >
                  {hit.tsMs != null ? fmtDate(new Date(hit.tsMs)) : "?"}
                </span>
                <span className="shrink-0 rounded bg-raised px-1.5 py-px text-[10px] leading-4 text-fg-muted">
                  {agentName(hit.agent)}
                </span>
                {project && (
                  <span className="max-w-[10rem] shrink-0 truncate text-[11px] text-fg-muted" title={session?.s.cwd ?? project}>
                    {project}
                  </span>
                )}
                <span className="min-w-0 flex-1 truncate text-fg">{hl(promptLine)}</span>
              </div>
              {hit.matchSnippet && (
                <div className="w-full truncate pl-5 text-[11px] text-fg-dim">
                  <span className="mr-1 font-medium text-fg-muted">{t.matchedIn}</span>
                  {hl(rowSnippet(hit.matchSnippet, search.query))}
                </div>
              )}
            </button>
            {open && (
              <div className="flex flex-col gap-1.5 pb-2 pl-8 pr-3">
                {hit.matchSnippet && (
                  <div className="break-words rounded-md border border-edge/60 bg-base/60 px-2.5 py-1 text-[11px] leading-4 text-fg-muted">
                    <span className="mr-1 font-medium">{t.matchedIn}</span>
                    {hl(hit.matchSnippet)}
                  </div>
                )}
                <div className="max-h-64 overflow-y-auto whitespace-pre-wrap break-words rounded-md border border-edge bg-base px-2.5 py-1.5 text-[12px] leading-[18px] text-fg">
                  {hl(hit.answerText)}
                </div>
                {session && (
                  <div className="flex">
                    <button
                      onClick={() => onGoToSession(hit.sessionId)}
                      className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
                    >
                      <CornerDownRight size={11} /> {t.goToSession}
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
        );
      })}
    </section>
  );
}
