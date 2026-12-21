import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { ChevronRight, CornerDownRight, Loader2, Sparkles, TextSearch, TriangleAlert } from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";

import { fmtDate, fmtDateTime } from "../../i18n/format-locale";
import { agentName } from "../../i18n/text-git";
import { useMessages } from "../../i18n/ui-language";
import { formatBytes } from "../../lib/format";
import { errorMessage, ipc, type Project, type SessionSearchHit, type SessionSearchRoute } from "../../lib/ipc";
import {
  SESSION_SEARCH_MODEL_BYTES,
  useSessionSearchModelDownload,
  useSessionSearchStatus,
} from "../../lib/session-search-model";
import { inScope, placeCwd, type AnnotatedSession, type ProjectKey, type SessionScope } from "./session-history";

const SEARCH_MIN_CHARS = 2;
const SEARCH_DEBOUNCE_MS = 250;
// 색인 · 임베딩 중이면 들어가는 대로 결과가 늘어난다 — 진행률과 함께 다시 묻는다.
const INDEXING_POLL_MS = 2_000;

type Progress = { done: number; total: number };

export interface TurnHitRow {
  hit: SessionSearchHit;
  /** 대화상자의 세션 목록에 있는 세션이면 그 행 — 없으면(원본이 지워졌거나 목록 밖) null. */
  session: AnnotatedSession | null;
  /** 작업 경로를 품은 등록 프로젝트 — 목록에 없는 hit 은 hit.cwd 로 정한다. */
  home: Project | null;
  /** 뜻 검색으로 찾았다(글자가 안 겹칠 수 있다). */
  semantic: boolean;
}

export interface SessionTurnSearch {
  /** 질의가 짧아 내용 검색을 하지 않는다. */
  idle: boolean;
  /** 결과를 낸 질의(디바운스 뒤). */
  query: string;
  rows: TurnHitRow[];
  indexing: Progress | null;
  error: unknown;
  /** 키워드 조회가 고른 길 — 모델 안내 줄은 자연어(keyword) 질의에만 띄운다. */
  route: SessionSearchRoute | null;
  /** 뜻 검색 모델이 있는가(상태를 아직 모르면 null). */
  modelInstalled: boolean | null;
  semanticLoading: boolean;
  /** 아직 임베딩 안 된 턴이 남아 있으면 진행률. */
  embedding: Progress | null;
  semanticError: unknown;
}

const rowKey = (h: SessionSearchHit) => `${h.agent}:${h.sessionId}:${h.turnNo}`;

/**
 * 세션 내용 검색(DOCS/session-search-design.md §8) — 대화상자의 검색창 글을 그대로 받아 턴 단위로 찾는다. 범위(scope)는
 * 백엔드가 아니라 여기서 거른다: 목록에 있는 세션은 그 판정을, 없는 hit(원본이 지워진 턴)은 hit.cwd 를 같은 규칙으로 가른다.
 * 뜻 검색은 키워드와 따로 돌아 늦게 오면 앞에 얹는다.
 */
export function useSessionTurnSearch(
  query: string,
  annotated: readonly AnnotatedSession[],
  scope: SessionScope,
  projects: readonly ProjectKey[],
  openerProjectId: string,
): SessionTurnSearch {
  const trimmed = query.trim();
  const [debounced, setDebounced] = useState(trimmed);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(trimmed), SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [trimmed]);
  const idle = trimmed.length < SEARCH_MIN_CHARS;
  const enabled = !idle && debounced.length >= SEARCH_MIN_CHARS;
  const status = useSessionSearchStatus(enabled);
  const modelInstalled = status.data?.modelInstalled ?? null;
  // 데이터에 질의를 같이 싣는다 — 두 조회가 따로 끝나니 keepPreviousData 의 옛 결과끼리 섞이지 않게 질의로 맞춰 본다.
  const kw = useQuery({
    queryKey: ["session-search", debounced],
    queryFn: async () => ({ q: debounced, res: await ipc.sessionSearchQuery(debounced) }),
    enabled,
    // 글자를 더 치는 동안 앞 결과를 비우지 않는다 — 구역이 깜빡이며 목록이 위아래로 뛴다.
    placeholderData: keepPreviousData,
    refetchInterval: (q) => (q.state.data?.res.indexing ? INDEXING_POLL_MS : false),
    // 창이 뒤에 있으면 react-query 가 주기 조회를 멈춘다 — 첫 색인을 걸어 두고 다른 창을 보다 오면 "0/133" 에 멈춰 있다.
    refetchIntervalInBackground: true,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const semEnabled = enabled && modelInstalled === true;
  const sem = useQuery({
    queryKey: ["session-search-semantic", debounced],
    queryFn: async () => ({ q: debounced, res: await ipc.sessionSearchSemanticQuery(debounced) }),
    enabled: semEnabled,
    placeholderData: keepPreviousData,
    refetchInterval: (q) => (q.state.data?.res?.embedding ? INDEXING_POLL_MS : false),
    refetchIntervalInBackground: true,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const byId = useMemo(() => new Map(annotated.map((a) => [a.s.id, a])), [annotated]);
  // 질의가 바뀐 직후엔 한쪽만 새 결과일 수 있다 — 뜻 결과는 지금 보이는 키워드 결과와 같은 질의일 때만 얹는다.
  const semHits =
    semEnabled && kw.data && sem.data?.q === kw.data.q ? (sem.data.res?.hits ?? null) : null;
  const rows = useMemo(() => {
    const seen = new Set<string>();
    const out: TurnHitRow[] = [];
    const add = (hit: SessionSearchHit, semantic: boolean) => {
      const key = rowKey(hit);
      if (seen.has(key)) return;
      seen.add(key);
      const session = byId.get(hit.sessionId) ?? null;
      const place = session ?? (hit.cwd ? placeCwd(hit.cwd, projects, openerProjectId) : null);
      // cwd 를 모르는 hit 은 어느 프로젝트 것인지 가를 수 없어 "전체"에서만 보인다.
      if (place ? inScope(place, scope) : scope === "all")
        out.push({ hit, session, home: place?.home ?? null, semantic });
    };
    for (const h of semHits ?? []) add(h, true);
    for (const h of kw.data?.res.hits ?? []) add(h, false);
    return out;
  }, [semHits, kw.data, byId, projects, openerProjectId, scope]);
  if (idle)
    return {
      idle,
      query: debounced,
      rows: [],
      indexing: null,
      error: null,
      route: null,
      modelInstalled,
      semanticLoading: false,
      embedding: null,
      semanticError: null,
    };
  return {
    idle,
    query: debounced,
    rows,
    indexing: kw.data?.res.indexing ?? null,
    error: kw.error,
    route: kw.data?.res.route ?? null,
    modelInstalled,
    // 이 질의의 뜻 결과가 아직 없다 — 서버 첫 기동은 3초쯤 걸린다. 임베딩 진행 중 주기 조회는 진행률이 대신 알린다.
    semanticLoading: semEnabled && sem.data?.q !== debounced && !sem.isError,
    embedding: semEnabled ? (sem.data?.res?.embedding ?? null) : null,
    semanticError: semEnabled ? sem.error : null,
  };
}

const ROW_SNIPPET_LEAD_CHARS = 40;
/** 이 이상이면 배지를 강조한다 — 분석 프롬프트(§13)의 "설계 선택 · 눈에 띄는 수정 · 잰 값" 구간의 시작. */
const IMPORTANCE_HIGHLIGHT_MIN = 7;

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
  const download = useSessionSearchModelDownload();
  if (search.idle) return null;
  if (search.error)
    return (
      <div className="flex items-center gap-2 border-b border-edge px-3 py-2 text-[11px] text-danger">
        <TriangleAlert size={12} className="shrink-0" />
        <span className="min-w-0 truncate" title={errorMessage(search.error)}>
          {t.contentFailed} — {errorMessage(search.error)}
        </span>
      </div>
    );
  // 색인 · 임베딩 · 뜻 조회가 겹쳐 돌 수 있다 — 스피너 하나에 한 줄로 잇는다.
  const busyParts = [
    search.indexing && search.indexing.total > 0 && t.contentIndexing(search.indexing.done, search.indexing.total),
    search.embedding && t.semanticEmbedding(search.embedding.done, search.embedding.total),
    search.semanticLoading && t.semanticSearching,
  ].filter((p): p is string => !!p);
  const progress = busyParts.length > 0 && (
    <span className="flex min-w-0 items-center gap-1 font-normal text-fg-dim">
      <Loader2 size={11} className="shrink-0 animate-spin" />
      <span className="truncate" title={busyParts.join(" · ")}>
        {busyParts.join(" · ")}
      </span>
    </span>
  );
  // 모델이 없을 때 자연어 질의에만 — 표현이 달라 못 찾은 때가 뜻 검색이 필요한 때다(키워드 0건이어도 보인다).
  const modelLine = (search.modelInstalled === false && search.route === "keyword") || download.busy;
  const notes = (modelLine || !!search.semanticError) && (
    <div className="flex flex-col gap-0.5 border-b border-edge/50 px-3 py-1 text-[11px] text-fg-dim">
      {!!search.semanticError && (
        <div className="flex min-w-0 items-center gap-1.5 text-warn">
          <TriangleAlert size={11} className="shrink-0" />
          <span className="min-w-0 truncate" title={errorMessage(search.semanticError)}>
            {t.semanticFailed} — {errorMessage(search.semanticError)}
          </span>
        </div>
      )}
      {modelLine && (
        <div className="flex min-w-0 items-center gap-1.5">
          {download.busy ? (
            <>
              <Loader2 size={11} className="shrink-0 animate-spin" />
              <span className="min-w-0 truncate">{download.progressText}</span>
              <button
                onClick={download.cancel}
                disabled={!download.canCancel}
                className="shrink-0 rounded px-1.5 py-px text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50"
              >
                {t.modelCancel}
              </button>
            </>
          ) : (
            <>
              <Sparkles size={11} className="shrink-0" />
              <span className="shrink-0">{t.modelHint} —</span>
              <button
                onClick={download.start}
                title={t.modelDownloadTitle}
                className="shrink-0 rounded px-1.5 py-px text-accent hover:bg-accent/15"
              >
                {t.modelDownload(formatBytes(SESSION_SEARCH_MODEL_BYTES))}
              </button>
              {download.error && (
                <span className="min-w-0 truncate text-warn" title={download.error}>
                  {t.modelDownloadFailed} — {download.error}
                </span>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
  if (search.rows.length === 0)
    return progress || notes ? (
      <div>
        {progress && <div className="flex h-7 items-center px-3 text-[11px]">{progress}</div>}
        {notes}
      </div>
    ) : null;
  return (
    <section>
      <div className="sticky top-0 z-[1] flex h-7 w-full items-center gap-1.5 border-b border-edge bg-panel px-3 text-[11px]">
        <TextSearch size={12} className="shrink-0 text-fg-dim" />
        <span className="shrink-0 font-semibold text-fg">{t.contentHeading(search.rows.length)}</span>
        <div className="min-w-2 flex-1" />
        {progress}
      </div>
      {notes}
      {search.rows.map(({ hit, session, home, semantic }) => {
        const key = rowKey(hit);
        const open = expanded === key;
        const cwd = session?.s.cwd ?? hit.cwd;
        const project = home?.name || cwd?.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || hit.projectDir;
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
                  <span className="max-w-[10rem] shrink-0 truncate text-[11px] text-fg-muted" title={cwd ?? project}>
                    {project}
                  </span>
                )}
                {semantic && (
                  <span
                    className="shrink-0 rounded bg-accent/15 px-1.5 py-px text-[10px] leading-4 text-accent"
                    title={t.semanticBadgeTitle}
                  >
                    {t.semanticBadge}
                  </span>
                )}
                {hit.sourceMissing && (
                  <span
                    className="shrink-0 rounded bg-warn/15 px-1.5 py-px text-[10px] leading-4 text-warn"
                    title={t.sourceMissingTitle}
                  >
                    {t.sourceMissing}
                  </span>
                )}
                {hit.importance != null && (
                  <span
                    className={`shrink-0 rounded px-1.5 py-px text-[10px] tabular-nums leading-4 ${
                      hit.importance >= IMPORTANCE_HIGHLIGHT_MIN ? "bg-accent/15 text-accent" : "bg-raised text-fg-dim"
                    }`}
                    title={t.importanceTitle(Math.round(hit.importance))}
                  >
                    ★{Math.round(hit.importance)}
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
                {hit.facts.length > 0 && (
                  <div className="rounded-md border border-edge/60 bg-base/60 px-2.5 py-1 text-[11px] leading-4">
                    <div className="mb-0.5 font-medium text-fg-muted">{t.factsHeading}</div>
                    <ul className="flex flex-col gap-0.5">
                      {hit.facts.map((f) => (
                        <li key={f.key} className="break-words text-fg">
                          <span className="mr-1.5 font-mono text-[10px] text-fg-dim">{f.key}</span>
                          {hl(f.value)}
                        </li>
                      ))}
                    </ul>
                  </div>
                )}
                <div className="max-h-64 overflow-y-auto whitespace-pre-wrap break-words rounded-md border border-edge bg-base px-2.5 py-1.5 text-[12px] leading-[18px] text-fg">
                  {hl(hit.answerText)}
                </div>
                {session && !hit.sourceMissing && (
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
