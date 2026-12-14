import { skipToken, useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { Loader2 } from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { agentName } from "../../i18n/text-git";
import { useMessages } from "../../i18n/ui-language";
import { DOC_KEY, docTarget } from "../../lib/floating";
import { relativeTime } from "../../lib/format";
import {
  errorMessage,
  isIpcError,
  ipc,
  type CodeMapNode,
  type CodeMapSource,
  type DiffTarget,
  type SessionAgent,
} from "../../lib/ipc";
import { useCommitDetail, useProjects, useSettings } from "../../queries";
import { ConfirmHost } from "../common/ConfirmDialog";
import { EmptyState } from "../common/EmptyState";
import { PromptHost } from "../common/PromptDialog";
import { Toasts } from "../common/Toast";
import { FloatTitleBar } from "../FloatTitleBar";
import { CommitList } from "../log/CommitList";
import { HtmlLiveView } from "../diff/HtmlLiveView";
import { cellColor } from "../report/Heatmap";
import { placeCwd, projectKeys, rowTitle } from "../sessions/session-history";
import { CodeMapChangedFiles } from "./CodeMapChangedFiles";
import { CodeMapTreemap } from "./CodeMapTreemap";
import { changedFilesUnder, changedOnly, nodeAt } from "./code-map-tree";

// 로그 창과 같은 이유로 lazy — 이 파일이 정적 import 하면 Monaco 가 doc 창 진입 청크에 실린다.
const DiffViewer = lazy(() => import("../diff/DiffViewer"));

type Kind = CodeMapSource["kind"];
const KINDS: Kind[] = ["worktree", "commit", "session", "churn"];
const CHURN_DAYS = [7, 30, 90];
type View = "all" | "changed";
const VIEW_KEY = "gp:code-map-view";
const readView = (): View => (localStorage.getItem(VIEW_KEY) === "changed" ? "changed" : "all");
/** Atlas 플러그인이 만드는 한 장짜리 페이지(code-map-design §9.1) — 옆의 diffs.json · source.json 을 스스로 읽는다. */
const ATLAS_PAGE = ".atlas/atlas.html";

type SessionPick = { agent: SessionAgent; projectDir: string; id: string };
/** 원천마다 고른 값을 따로 들고 있다 — 탭을 오가도 고른 커밋 · 세션 · 기간이 남는다. */
interface Picks {
  kind: Kind;
  sha: string | null;
  session: SessionPick | null;
  days: number;
}
const INITIAL_PICKS: Picks = { kind: "worktree", sha: null, session: null, days: 30 };

function withSource(p: Picks, s: CodeMapSource): Picks {
  switch (s.kind) {
    case "worktree":
      return { ...p, kind: s.kind };
    case "commit":
      return { ...p, kind: s.kind, sha: s.sha };
    case "session":
      return { ...p, kind: s.kind, session: { agent: s.agent, projectDir: s.projectDir, id: s.id } };
    case "churn":
      return { ...p, kind: s.kind, days: s.days };
    default: {
      const never: never = s;
      return never;
    }
  }
}

/** 지금 그릴 원천 — 커밋 · 세션은 아직 안 골랐으면 null. */
function sourceOf(p: Picks): CodeMapSource | null {
  switch (p.kind) {
    case "worktree":
      return { kind: "worktree" };
    case "commit":
      return p.sha ? { kind: "commit", sha: p.sha } : null;
    case "session":
      return p.session ? { kind: "session", ...p.session } : null;
    case "churn":
      return { kind: "churn", days: p.days };
    default: {
      const never: never = p.kind;
      return never;
    }
  }
}

/** 파일을 눌렀을 때 여는 것(code-map-design §3 표) — 새 DiffTarget 모드는 만들지 않는다. */
function diffTargetFor(s: CodeMapSource, path: string): DiffTarget {
  switch (s.kind) {
    case "worktree":
      return { mode: "worktree", path };
    case "commit":
      return { mode: "commit", sha: s.sha, path };
    case "session":
    case "churn":
      return { mode: "file", path };
    default: {
      const never: never = s;
      return never;
    }
  }
}

/** 창 로컬 선택 — 로그 창과 같은 계약(메인 창의 전역 `selectedDiff` 를 건드리지 않는다). */
type Sel = { target: DiffTarget; repoId: string };

/**
 * 코드 지도 창(DOCS/code-map-design.md §3) — 원천 고르기 · 보기 전환 · 경로 줄 · [고르기 목록 |] 트리맵 | 바뀐 파일 + diff.
 * 프로젝트당 창 하나라, 이미 떠 있는 창에 다른 원천으로 다시 열면 `gp:doc-windows` 의 이 창 항목이 바뀐다 —
 * 그 `storage` 이벤트를 받아 원천을 갈아탄다(TitleBarTools 의 핀 동기화와 같은 방식).
 */
export function CodeMapWindow({
  docId,
  projectId,
  name,
  initialSource,
}: {
  docId: string;
  projectId: string;
  name: string;
  initialSource: CodeMapSource;
}) {
  const msg = useMessages();
  const t = msg.codeMap;
  const qc = useQueryClient();
  const { data: settings } = useSettings();
  useEffect(() => {
    if (settings?.theme) document.documentElement.dataset.theme = settings.theme;
  }, [settings?.theme]);

  const [picks, setPicks] = useState<Picks>(() => withSource(INITIAL_PICKS, initialSource));
  const [view, setView] = useState<View>(readView);
  const [dirParts, setDirParts] = useState<string[]>([]);
  const [sel, setSel] = useState<Sel | null>(null);
  const [hover, setHover] = useState<string | null>(null);
  const changePicks = useCallback((f: (p: Picks) => Picks) => {
    setPicks(f);
    setSel(null);
  }, []);

  // 다른 원천으로 다시 열렸다. 비교 기준은 **마지막으로 받은 항목**이다 — 다른 문서 창이 열려도 같은 키가 바뀌므로,
  // 지금 화면의 원천과 비교하면 창 안에서 갈아탄 원천이 옛 항목으로 되돌아간다.
  const lastTarget = useRef(JSON.stringify(initialSource));
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key !== DOC_KEY) return;
      const s = docTarget(docId)?.codeMap?.source;
      if (!s) return;
      const key = JSON.stringify(s);
      if (key === lastTarget.current) return;
      lastTarget.current = key;
      changePicks((p) => withSource(p, s));
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [docId, changePicks]);

  /**
   * **이 창이 직접 들어야 한다** — `attachRepoEvents` 는 메인 창에만 있다(로그 창과 같은 이유). 작업트리 지도는 파일을
   * 고칠 때마다, 커밋 목록은 커밋할 때마다 바뀐다. 커밋 · 세션 · 최근 변경 지도는 이 신호로 다시 읽지 않는다.
   */
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<{ projectId: string }>("repo://changed", (e) => {
      // 중첩 저장소 파일 변경은 최상위 id 로 온다.
      if (e.payload.projectId !== projectId.split("::")[0]) return;
      void qc.invalidateQueries({ queryKey: ["code-map", projectId, { kind: "worktree" }] });
      void qc.invalidateQueries({ queryKey: ["log", projectId] });
    }).then((un) => {
      if (disposed) un();
      else unlisten = un;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [qc, projectId]);

  const source = useMemo(() => sourceOf(picks), [picks]);
  const scan = useQuery({
    queryKey: ["code-map", projectId, source],
    queryFn: source ? () => ipc.codeMapScan(projectId, source) : skipToken,
    // 작업트리는 repo://changed 무효화로 따라간다. 나머지는 그 원천이 정한 과거라 다시 읽을 까닭이 없다.
    staleTime: Infinity,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const commit = useCommitDetail(projectId, picks.kind === "commit" ? picks.sha : null);

  // 페이지가 없는 것이 보통이라 실패(NOT_FOUND — 프리뷰 서버를 띄우기 전에 돌아온다)는 알리지 않고 탭만 감춘다.
  const atlas = useQuery({
    queryKey: ["code-map-atlas", projectId],
    queryFn: () => ipc.previewLocalUrl(projectId, ATLAS_PAGE),
    retry: false,
    staleTime: Infinity,
    refetchOnWindowFocus: true,
  });
  const [atlasOn, setAtlasOn] = useState(false);
  // 자동으로 다시 읽지 않는다 — 페이지가 다시 그려지면 사용자가 펼쳐 둔 상자가 닫힌다. 다시 읽기는 [새로 고침]만.
  const [atlasReload, setAtlasReload] = useState(0);
  const showAtlas = atlasOn && atlas.isSuccess;

  const data = scan.data;
  const metric = data?.metric ?? "lines";
  const shownRoot = useMemo(() => {
    if (!data) return null;
    if (view === "all") return data.root;
    return changedOnly(data.root, data.metric) ?? { ...data.root, weight: 0, children: [] };
  }, [data, view]);
  const here = shownRoot ? nodeAt(shownRoot, dirParts) : null;
  const herePath = here ? here.parts.join("/") : "";
  const hereNode = here?.node ?? null;
  const files = useMemo(
    () => (hereNode ? changedFilesUnder(hereNode, herePath, metric) : []),
    [hereNode, herePath, metric],
  );

  const fileMode = source?.kind === "session" || source?.kind === "churn";
  // 지금은 없는 파일은 작업트리 · 커밋 diff 로는 열린다(삭제 diff). 파일 보기(세션 · 최근 변경)로는 열 것이 없다.
  const canOpen = useCallback((n: CodeMapNode) => !(fileMode && n.missing), [fileMode]);
  const openFile = useCallback(
    (path: string) => {
      if (!source) return;
      setSel({ target: diffTargetFor(source, path), repoId: projectId });
    },
    [source, projectId],
  );
  // DiffViewer 가 정의 이동용으로 모듈 컨텍스트에 들고 있어 신원이 안정해야 한다(로그 창과 동일).
  const onDiffOpen = useCallback((target: DiffTarget, repoId: string) => setSel({ target, repoId }), []);
  const enterDir = useCallback(
    (path: string) => {
      // 경로 → 이름 성분. 합친 폴더(`a/b`)는 이름에 `/` 가 들어 있어 그냥 나누면 안 된다 — 트리를 따라 맞춘다.
      if (!shownRoot) return;
      const parts: string[] = [];
      let node = shownRoot;
      let rest = path;
      while (rest) {
        const next = node.children.find((c) => c.isDir && (rest === c.name || rest.startsWith(`${c.name}/`)));
        if (!next) break;
        parts.push(next.name);
        node = next;
        rest = rest.slice(next.name.length + 1);
      }
      setDirParts(parts);
      setHover(null);
    },
    [shownRoot],
  );

  const changeView = (v: View) => {
    setView(v);
    localStorage.setItem(VIEW_KEY, v);
  };

  const kindLabel: Record<Kind, string> = {
    worktree: t.sourceWorktree,
    commit: t.sourceCommit,
    session: t.sourceSession,
    churn: t.sourceChurn,
  };
  const kindTitle: Record<Kind, string> = {
    worktree: t.sourceWorktreeTitle,
    commit: t.sourceCommitTitle,
    session: t.sourceSessionTitle,
    churn: t.sourceChurnTitle,
  };

  // 화면에 적는 한계(code-map-design §8) — 원천의 성질이라 지도 위에 늘 보인다.
  const notes: string[] = [];
  if (source?.kind === "session") notes.push(t.limitSession);
  if (source?.kind === "churn" && data?.truncated) notes.push(t.limitTruncated(data.commitCount));
  if (source?.kind === "commit" && (commit.data?.commit.parents.length ?? 0) > 1) notes.push(t.limitMerge);

  const node = hereNode;
  const summary = node
    ? metric === "lines"
      ? t.summaryLines(node.changedFiles, node.added, node.deleted)
      : t.summaryTouches(node.changedFiles, node.touches)
    : "";

  let mapArea: ReactNode;
  if (!source) {
    mapArea = <EmptyState title={picks.kind === "commit" ? t.pickCommit : t.pickSession} />;
  } else if (scan.isPending) {
    mapArea = <EmptyState title={t.loading} />;
  } else if (isIpcError(scan.error) && scan.error.code === "NOT_A_REPO") {
    // git 저장소가 아닌 폴더(다운로드 · 동영상 같은 탐색용 폴더)도 프로젝트로 등록된다 — 고장이 아니므로 [다시 시도]를 달지 않는다.
    mapArea = <EmptyState title={t.notARepo} desc={t.notARepoHint} />;
  } else if (scan.isError) {
    mapArea = (
      <EmptyState
        title={t.loadFailed}
        desc={[errorMessage(scan.error), isIpcError(scan.error) ? scan.error.stderr?.trim().split("\n")[0] : null].filter(Boolean).join(" — ")}
        action={
          <button
            type="button"
            onClick={() => void scan.refetch()}
            className="rounded border border-edge px-3 py-1 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            {t.retry}
          </button>
        }
      />
    );
  } else if (!node || node.children.length === 0) {
    mapArea = <EmptyState title={view === "changed" ? t.noChanges : t.emptyMap} />;
  } else {
    mapArea = (
      <CodeMapTreemap
        node={node}
        basePath={herePath}
        metric={metric}
        highlight={hover}
        selected={sel?.target.path ?? null}
        canOpen={canOpen}
        onEnterDir={enterDir}
        onOpenFile={openFile}
      />
    );
  }

  const tabClass = (on: boolean) =>
    `rounded px-2 py-0.5 text-[12px] ${on ? "bg-raised font-medium text-fg" : "text-fg-muted hover:text-fg"}`;

  return (
    <div className="flex h-screen flex-col bg-base">
      <FloatTitleBar title={t.windowTitle(name)} badge={t.name} />

      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-edge px-3 py-1.5">
        <div role="tablist" className="flex shrink-0 rounded-md border border-edge bg-base p-0.5">
          {KINDS.map((k) => (
            <button
              key={k}
              type="button"
              role="tab"
              aria-selected={!showAtlas && picks.kind === k}
              data-gpv="codemap-source"
              data-kind={k}
              title={kindTitle[k]}
              onClick={() => {
                setAtlasOn(false);
                changePicks((p) => ({ ...p, kind: k }));
              }}
              className={tabClass(!showAtlas && picks.kind === k)}
            >
              {kindLabel[k]}
            </button>
          ))}
        </div>
        {atlas.isSuccess && (
          <div role="tablist" className="flex shrink-0 rounded-md border border-edge bg-base p-0.5">
            <button
              type="button"
              role="tab"
              aria-selected={showAtlas}
              data-gpv="codemap-atlas"
              title={t.atlasTabTitle}
              onClick={() => setAtlasOn(true)}
              className={tabClass(showAtlas)}
            >
              {t.atlasTab}
            </button>
          </div>
        )}
        {!showAtlas && picks.kind === "churn" && (
          <div className="flex shrink-0 rounded-md border border-edge bg-base p-0.5">
            {CHURN_DAYS.map((d) => (
              <button
                key={d}
                type="button"
                aria-pressed={picks.days === d}
                data-gpv="codemap-days"
                data-days={d}
                title={t.daysTitle(d)}
                onClick={() => changePicks((p) => ({ ...p, days: d }))}
                className={tabClass(picks.days === d)}
              >
                {t.days(d)}
              </button>
            ))}
          </div>
        )}
        {!showAtlas && picks.kind === "churn" && data && (
          <span className="shrink-0 text-[11px] text-fg-dim">{t.churnCommits(data.commitCount)}</span>
        )}
        {!showAtlas && picks.kind === "commit" && picks.sha && (
          <span className="min-w-0 truncate text-[11px] text-fg-dim">
            <span className="font-mono text-fg-muted">{picks.sha.slice(0, 7)}</span> {commit.data?.commit.subject ?? ""}
          </span>
        )}
        <div className="flex-1" />
        {!showAtlas && scan.isFetching && (
          <Loader2 size={13} className="shrink-0 animate-spin text-fg-dim" aria-label={t.loading} />
        )}
        {showAtlas ? (
          <button
            type="button"
            data-gpv="codemap-atlas-reload"
            title={t.atlasReloadTitle}
            onClick={() => setAtlasReload((n) => n + 1)}
            className="shrink-0 rounded border border-edge px-2 py-0.5 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            {t.atlasReload}
          </button>
        ) : (
          <div role="group" className="flex shrink-0 rounded-md border border-edge bg-base p-0.5">
            {(["all", "changed"] as const).map((v) => (
              <button
                key={v}
                type="button"
                aria-pressed={view === v}
                data-gpv="codemap-view"
                data-view={v}
                title={v === "all" ? t.viewAllTitle : t.viewChangedTitle}
                onClick={() => changeView(v)}
                className={tabClass(view === v)}
              >
                {v === "all" ? t.viewAll : t.viewChanged}
              </button>
            ))}
          </div>
        )}
      </div>

      {showAtlas ? (
        <div className="min-h-0 flex-1">
          <HtmlLiveView projectId={projectId} path={ATLAS_PAGE} version={String(atlasReload)} dirty={false} />
        </div>
      ) : (
        <>
          {/* 경로 줄 — 성분을 누르면 그 폴더로 돌아간다. 오른쪽은 지금 폴더의 합계(Rust 가 낸 값)와 색 범례. */}
          <div className="flex shrink-0 items-center gap-0.5 overflow-x-auto border-b border-edge/60 bg-panel px-2 py-1 text-[11px] text-fg-dim">
            <button
              type="button"
              data-gpv="codemap-crumb"
              data-path=""
              title={t.crumbTitle(name)}
              onClick={() => enterDir("")}
              className={`shrink-0 rounded px-1 py-0.5 hover:bg-raised ${herePath === "" ? "text-fg" : "hover:text-fg"}`}
            >
              {name}
            </button>
            {(here?.parts ?? []).map((seg, i, all) => {
              const path = all.slice(0, i + 1).join("/");
              return (
                <span key={path} className="flex shrink-0 items-center gap-0.5">
                  <span className="text-fg-dim/60">›</span>
                  <button
                    type="button"
                    data-gpv="codemap-crumb"
                    data-path={path}
                    title={t.crumbTitle(path)}
                    onClick={() => setDirParts(all.slice(0, i + 1))}
                    className={`rounded px-1 py-0.5 hover:bg-raised ${i === all.length - 1 ? "text-fg" : "hover:text-fg"}`}
                  >
                    {seg}
                  </button>
                </span>
              );
            })}
            <span data-gpv="codemap-summary" className="ml-auto shrink-0 pl-3 font-mono tabular-nums">
              {summary}
            </span>
            <span
              className="ml-3 flex shrink-0 items-center gap-0.5"
              title={metric === "lines" ? t.legendTitleLines : t.legendTitleTouches}
            >
              <span className="mr-0.5">{t.legendLess}</span>
              {[0, 1, 2, 3, 4].map((l) => (
                <span
                  key={l}
                  style={{ background: cellColor(l) }}
                  className="inline-block h-2.5 w-2.5 rounded-[2px] border border-edge/70"
                />
              ))}
              <span className="ml-0.5">{t.legendMore}</span>
            </span>
          </div>

          {notes.length > 0 && (
            <div data-gpv="codemap-limits" className="shrink-0 border-b border-edge/60 px-3 py-1 text-[11px] text-fg-dim">
              {notes.map((n) => (
                <div key={n}>{n}</div>
              ))}
            </div>
          )}

          <div className="flex min-h-0 flex-1">
            {picks.kind === "commit" && (
              <div className="flex w-[320px] shrink-0 flex-col overflow-hidden border-r border-edge">
                <CommitList
                  projectId={projectId}
                  selectedSha={picks.sha}
                  onSelectCommit={(sha) => changePicks((p) => ({ ...p, sha }))}
                />
              </div>
            )}
            {picks.kind === "session" && (
              <SessionPicker
                projectId={projectId}
                picked={picks.session}
                onPick={(session) => changePicks((p) => ({ ...p, session }))}
              />
            )}
            <div className="flex min-h-0 min-w-0 flex-1 flex-col">{mapArea}</div>
            <div className="flex w-[42%] min-w-[360px] max-w-[640px] shrink-0 flex-col border-l border-edge">
              {/* 파일을 고르기 전에는 목록이 칸을 다 쓴다 — 40% 로 고정했을 때 빈 diff 자리가 화면의 절반을 차지했다. */}
              <div className={sel ? "h-[40%] min-h-[120px] shrink-0 overflow-hidden border-b border-edge" : "min-h-0 flex-1 overflow-hidden"}>
                <CodeMapChangedFiles
                  files={files}
                  metric={metric}
                  selected={sel?.target.path ?? null}
                  canOpen={canOpen}
                  onOpen={openFile}
                  onHover={setHover}
                  offMapPaths={data?.offMapPaths ?? []}
                  offMapCount={data?.offMapCount ?? 0}
                />
              </div>
              {sel && (
                <div className="min-h-0 flex-1">
                  <Suspense fallback={<EmptyState title={msg.git.diff.diffViewerLoading} />}>
                    <DiffViewer projectId={sel.repoId} target={sel.target} onOpenFile={onDiffOpen} />
                  </Suspense>
                </div>
              )}
            </div>
          </div>
        </>
      )}
      {/* 로그 창과 같은 이유로 이 창의 호스트를 둔다 — 스토어가 창마다 별개라 메인 창의 호스트가 대신 그려 주지 않는다. */}
      <Toasts />
      <ConfirmHost />
      <PromptHost />
    </div>
  );
}

/**
 * 이 프로젝트의 세션 목록 — 세션 기록 대화상자와 같은 키 · 같은 조회다(창마다 QueryClient 가 따로라 공유되지는 않는다).
 * "이 프로젝트" = 세션 cwd 가 프로젝트 루트이거나 그 아래(세션 기록의 "이 프로젝트" 범위와 같은 판정).
 */
function SessionPicker({
  projectId,
  picked,
  onPick,
}: {
  projectId: string;
  picked: SessionPick | null;
  onPick: (s: SessionPick) => void;
}) {
  const t = useMessages().codeMap;
  const { data: projects } = useProjects();
  const list = useQuery({
    queryKey: ["agent-sessions"],
    queryFn: ipc.agentSessionsList,
    staleTime: 15_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const mine = useMemo(() => {
    const keys = projectKeys(projects ?? []);
    return (list.data?.sessions ?? [])
      .filter((s) => placeCwd(s.cwd, keys, projectId).inOpener)
      .sort((a, b) => b.updatedAtMs - a.updatedAtMs);
  }, [list.data, projects, projectId]);
  const now = Date.now();

  return (
    <div className="flex w-[300px] shrink-0 flex-col overflow-hidden border-r border-edge">
      <div className="min-h-0 flex-1 overflow-y-auto">
        {list.isPending ? (
          <EmptyState title={t.sessionsLoading} />
        ) : list.isError ? (
          <EmptyState title={t.sessionsLoadFailed} desc={errorMessage(list.error)} />
        ) : mine.length === 0 ? (
          <EmptyState title={t.noSessions} />
        ) : (
          mine.map((s) => {
            const on = picked?.id === s.id && picked.agent === s.agent;
            return (
              <button
                key={`${s.agent}:${s.id}`}
                type="button"
                data-gpv="codemap-session"
                data-id={s.id}
                aria-pressed={on}
                onClick={() => onPick({ agent: s.agent, projectDir: s.projectDir, id: s.id })}
                className={`block w-full border-b border-edge/40 px-3 py-1.5 text-left ${
                  on ? "bg-selection" : "hover:bg-raised"
                }`}
              >
                <div className="truncate text-[12px] text-fg">{rowTitle(s) ?? t.untitled}</div>
                <div className="mt-0.5 flex items-center gap-2 text-[11px] text-fg-dim">
                  <span className="shrink-0">{agentName(s.agent)}</span>
                  <span className="ml-auto shrink-0">{relativeTime(s.updatedAtMs, now)}</span>
                </div>
              </button>
            );
          })
        )}
      </div>
    </div>
  );
}

export default CodeMapWindow;
