import {
  ArrowLeft,
  ArrowRight,
  Bookmark,
  CornerUpLeft,
  Globe,
  Lock,
  Plug,
  RotateCw,
  Search,
  Star,
  Unlock,
  X,
} from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import {
  back,
  blurBrowser,
  type Bounds,
  ensureBrowserEvents,
  forward,
  isBrowserCreated,
  lastKnownUrl,
  navigate,
  openBrowser,
  releaseBrowser,
  reload,
  scanDevPorts,
  setBounds,
  setVisible,
  stop,
} from "../../lib/browser";
import {
  type BookmarkEntry,
  type BrowserItem,
  remintPreview,
  resolveOmnibox,
  suggestOmnibox,
  THIS_WINDOW_LABEL,
  useBrowsers,
} from "../../stores/browser";
import { useOccludesWebview, useWebviewBlocked } from "../../stores/occlusion";
import { EmptyState } from "../common/EmptyState";
import { usePreviewExternalLinks } from "../common/usePreviewExternalLinks";
import { Favicon } from "./Favicon";

/** 자동완성에 채워 넣는 모양 — scheme·www 를 뺀 주소(사람이 치는 모양). */
const bareUrl = (url: string) => url.replace(/^[a-z]+:\/\/(www\.)?/i, "");

function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return "";
  }
}

function rectOf(el: HTMLElement | null): Bounds {
  if (!el) return { x: 0, y: 0, width: 0, height: 0 };
  const r = el.getBoundingClientRect();
  // CSS(logical) 픽셀을 그대로 — Tauri Logical 단위와 1:1 (devicePixelRatio 곱 금지).
  return { x: r.left, y: r.top, width: r.width, height: r.height };
}

// title 은 렌더 때 현재 언어로 채운다(BrowserPane).
const EMPTY_ITEM: Omit<BrowserItem, "title"> = {
  id: "",
  projectId: "",
  url: "",
  mode: "native",
};

/**
 * 브라우저 패널 — 독립 탭과 분할 패널 양쪽에서 재사용. 외부 URL은 네이티브 자식 webview,
 * localhost는 <iframe>. `active`는 호출자가 계산한 "차단 모달이 없으면 보여야 하는가" 신호다
 * (탭=활성탭 여부, 패널=다른 패널 maximize/분할드래그 아님).
 */
export function BrowserPane({
  id,
  active,
  paneControls,
  layoutKey,
}: {
  id: string;
  active: boolean;
  paneControls?: React.ReactNode;
  /** 크기 불변·위치만 변하는 리플로우(모아보기 칩 토글로 셀 이동 등)는 ResizeObserver에
   *  안 잡힌다 — 호출자가 슬롯 좌표 등을 넣어주면 변경 시 bounds를 재동기화한다. */
  layoutKey?: string;
}) {
  const msg = useMessages();
  const viewportRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const iframeRef = useRef<HTMLIFrameElement>(null);
  usePreviewExternalLinks(iframeRef);

  const item: BrowserItem = useBrowsers((s) => s.items[id]) ?? {
    ...EMPTY_ITEM,
    title: msg.git.browser.newBrowserTitle,
  };
  const url = item.url;
  const mode = item.mode;
  const setUrl = useBrowsers((s) => s.setUrl);
  const loading = useBrowsers((s) => s.loading[id] ?? false);
  const history = useBrowsers((s) => s.history);
  const bookmarks = useBrowsers((s) => s.bookmarks);
  const toggleBookmark = useBrowsers((s) => s.toggleBookmark);
  const forgetHistory = useBrowsers((s) => s.forgetHistory);
  const isBookmarked = bookmarks.some((b) => b.url === url);

  // 점유(occlusion) 조건 — active(호출자) & 네이티브 & URL 있음 & 가리는 오버레이 없음.
  // 오버레이 판정은 stores/occlusion.ts가 단일 진실이다(전역 모달 + DB 다이얼로그 + 로컬
  // 메뉴 레지스트리). 여기서 플래그를 손으로 나열하면 또 낡는다 — 목록을 늘리지 말 것.
  const blocked = useWebviewBlocked();

  const shouldShow = active && mode === "native" && !!url && !blocked;
  // 네이티브 webview를 지금 가진 창 — 다른 창(모아보기 별도 창·분리 창)이 가져가면 여기엔 안내만 남는다.
  // 바뀔 때마다 아래 표시 효과를 다시 돌린다: 그 창이 닫혀 webview가 같이 사라지면("") 이 창이 다시
  // 보이려 하고, 백엔드가 "없음"을 돌려주면 setVisible이 새로 만든다.
  const host = useBrowsers((s) => s.host[id]);
  const heldElsewhere = mode === "native" && !!host && host !== THIS_WINDOW_LABEL;

  // 안정 리스너에서 최신 shouldShow를 읽기 위한 ref
  const shouldShowRef = useRef(shouldShow);
  shouldShowRef.current = shouldShow;

  // iframe 새로고침 세대 — key 교체로 리마운트해 구현(iframe엔 네이티브 reload 경로가 없다)
  const [iframeGen, setIframeGen] = useState(0);

  // 주소창 입력 로컬 상태 (미포커스 시 url을 따라감). 화면 값은 draft + inline — draft 는 사용자가 친 것만이고
  // 제안은 이것으로 찾는다(채워 넣은 주소로 찾으면 목록이 그 한 줄로 좁아진다).
  const [draft, setDraft] = useState(url);
  /** 마지막 입력이 끝에 글자를 친 것인가 — 지우는 중·IME 조합 중·중간 편집에는 채워 넣지 않는다(Chrome처럼). */
  const [typedAtEnd, setTypedAtEnd] = useState(false);
  const [focused, setFocused] = useState(false);
  const [sel, setSel] = useState(-1); // 자동완성 선택 인덱스 (-1=입력값 사용)
  useEffect(() => {
    if (!focused) setDraft(url);
  }, [url, focused]);
  useEffect(() => setSel(-1), [draft]);

  const q = draft.trim().toLowerCase();
  // 주소창을 "실제로 편집 중"인가 — 포커스만으론 부족하다(포커스 시 draft가 현재 url로 채워진다).
  const editingOmnibox = focused && !!q && q !== url.toLowerCase();
  const matches = useMemo(
    () => (editingOmnibox ? suggestOmnibox(q, bookmarks, history) : []),
    [editingOmnibox, q, bookmarks, history],
  );
  // 인라인 자동완성 — 첫 제안의 주소가 친 글자로 시작하면 나머지를 입력칸에 채우고 선택해 둔다(그대로 Enter 면
  // 그 주소, 계속 치면 선택이 덮인다). 검색어 줄·제목으로만 맞은 줄은 채우지 않는다.
  const top = matches[0];
  const topBare = top && !top.query ? bareUrl(top.url) : "";
  const inline =
    typedAtEnd && topBare && draft === draft.trimStart() && topBare.toLowerCase().startsWith(draft.toLowerCase())
      ? topBare.slice(draft.length)
      : "";
  useLayoutEffect(() => {
    const el = inputRef.current;
    if (inline && el && document.activeElement === el) el.setSelectionRange(draft.length, draft.length + inline.length);
  }, [draft, inline]);

  // 자동완성 목록은 컨트롤 바 아래(=네이티브 webview 점유 영역)로 펼쳐지므로, 열려 있는 동안
  // webview를 숨겨야 보인다. 등록 기준은 matches.length가 아니라 editingOmnibox다 — 매치 수는
  // 타이핑 중 0을 넘나들어(예: "git"→매치, "gitzz"→없음) webview가 show/hide를 반복하며 깜빡인다.
  // 반대로 focused만 쓰면 주소창 클릭만으로 페이지가 비므로, "현재 URL과 다른 입력"이 맞는 신호다.
  useOccludesWebview(editingOmnibox);

  // 모듈 1회 이벤트 구독
  useEffect(() => {
    ensureBrowserEvents();
  }, []);

  // 언마운트 정리 — 여전히 참조되면 hide(탭 전환), 아니면 dispose(닫힘/터미널 전환)
  useEffect(() => {
    return () => releaseBrowser(id);
  }, [id]);

  // 프리뷰(로컬 HTML) 탭으로 돌아올 때 URL을 재발급한다 — 프리뷰 서버는 유휴 10분에 스스로
  // 종료하므로 탭만 열려 있으면 죽은 포트를 가리킨다. 서버가 살아 있으면 같은 URL이 돌아와
  // iframe 재로드가 없다(멱등).
  useEffect(() => {
    if (active) remintPreview(id);
  }, [active, id]);

  // 생성/네비게이션 (네이티브 · 활성일 때만 lazy 생성). 마지막 URL 비교는 컴포넌트 ref가
  // 아니라 모듈 레벨(lastKnownUrl) — 리마운트(모아보기 여닫기·그리드 재배치)로 ref가
  // 초기화돼 이미 그 URL에 있는 webview를 재탐색(=전체 리로드)하는 것을 막는다.
  useEffect(() => {
    if (mode !== "native" || !url || !active) return;
    if (!isBrowserCreated(id)) {
      void openBrowser(id, url, rectOf(viewportRef.current));
    } else if (lastKnownUrl(id) !== url) {
      navigate(id, url);
    }
  }, [id, mode, url, active]);

  // 표시/숨김 (점유 제어). iframe 모드면 네이티브는 항상 hide.
  useEffect(() => {
    if (mode !== "native") {
      if (isBrowserCreated(id)) void setVisible(id, false);
      return;
    }
    if (shouldShow) void setVisible(id, true, rectOf(viewportRef.current));
    else void setVisible(id, false);
  }, [shouldShow, mode, id, host]);

  // bounds 동기화 — 콘텐츠 rect 변화가 단일 진실(ResizeObserver). LogPanel/FileTree/분할
  // 토글 등 모든 리플로우는 viewport 크기를 바꾸므로 여기서 잡힌다.
  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    const sync = () => {
      if (mode === "native" && isBrowserCreated(id)) setBounds(id, rectOf(el));
    };
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => ro.disconnect();
  }, [id, mode]);

  // 위치만 변한 리플로우 보정 — layoutKey가 바뀌면(그리드 슬롯 이동) rect를 다시 잰다.
  useEffect(() => {
    if (mode === "native" && isBrowserCreated(id))
      setBounds(id, rectOf(viewportRef.current));
  }, [layoutKey, id, mode]);

  // 창 리사이즈 jank 차단 — 리사이즈 중엔 hide, 멈추면 show+bounds(보일 조건일 때만)
  useEffect(() => {
    if (mode !== "native") return;
    let t: number | undefined;
    const onResize = () => {
      if (!shouldShowRef.current) return;
      void setVisible(id, false);
      window.clearTimeout(t);
      t = window.setTimeout(() => {
        if (shouldShowRef.current) void setVisible(id, true, rectOf(viewportRef.current));
      }, 160);
    };
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      window.clearTimeout(t);
    };
  }, [id, mode]);

  const go = (raw: string) => {
    const resolved = resolveOmnibox(raw);
    if (!resolved) return;
    setUrl(id, resolved);
    inputRef.current?.blur();
  };

  const secure = url.startsWith("https://");
  const hasUrl = !!url;

  return (
    <div className="flex h-full w-full flex-col bg-base">
      {/* 컨트롤 바 — 항상 React DOM (네이티브 webview bounds는 이 아래 viewport로만 한정) */}
      <div className="flex h-9 shrink-0 items-center gap-1 border-b border-edge px-2">
        {/* 뒤로/앞으로는 네이티브 전용 — iframe(localhost·프리뷰)은 cross-origin이라
            contentWindow.history에 접근할 수 없다. 새로고침은 iframe도 key 교체로 지원. */}
        <NavBtn
          label={msg.git.browser.back}
          onClick={() => back(id)}
          disabled={!hasUrl || mode === "iframe"}
        >
          <ArrowLeft size={15} />
        </NavBtn>
        <NavBtn
          label={msg.git.browser.forward}
          onClick={() => forward(id)}
          disabled={!hasUrl || mode === "iframe"}
        >
          <ArrowRight size={15} />
        </NavBtn>
        <NavBtn
          label={loading ? msg.git.browser.stop : msg.git.browser.reload}
          onClick={() => {
            if (mode === "iframe") setIframeGen((g) => g + 1);
            else if (loading) stop(id);
            else reload(id);
          }}
          disabled={!hasUrl}
        >
          {loading ? <X size={15} /> : <RotateCw size={15} />}
        </NavBtn>

        <div className="relative mx-1 min-w-0 flex-1">
          <div className="flex h-7 items-center gap-1.5 rounded bg-raised px-2 text-xs focus-within:outline focus-within:outline-1 focus-within:outline-accent">
            {secure ? (
              <Lock size={12} className="shrink-0 text-add" />
            ) : (
              <Unlock size={12} className="shrink-0 text-fg-dim" />
            )}
            <input
              ref={inputRef}
              value={draft + inline}
              onChange={(e) => {
                const ne = e.nativeEvent as InputEvent;
                const v = e.target.value;
                setTypedAtEnd(ne.inputType === "insertText" && !ne.isComposing && e.target.selectionEnd === v.length);
                setDraft(v);
              }}
              onFocus={(e) => {
                setFocused(true);
                e.target.select();
              }}
              onBlur={() => {
                setFocused(false);
                setTypedAtEnd(false);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  go(sel >= 0 && matches[sel] ? matches[sel].url : inline && top ? top.url : draft);
                } else if (e.key === "Delete" && e.shiftKey && sel >= 0 && matches[sel] && !matches[sel].bookmarked) {
                  // Chrome 과 같은 키 — 고른 기록 한 줄을 지운다(북마크는 별 버튼으로).
                  e.preventDefault();
                  forgetHistory(matches[sel].url);
                } else if (e.key === "ArrowDown" && matches.length) {
                  e.preventDefault();
                  setSel((i) => (i + 1) % matches.length);
                } else if (e.key === "ArrowUp" && matches.length) {
                  e.preventDefault();
                  setSel((i) => (i <= 0 ? matches.length - 1 : i - 1));
                } else if (e.key === "Escape") {
                  setDraft(url);
                  inputRef.current?.blur();
                }
              }}
              placeholder={msg.git.browser.omniboxPlaceholder}
              spellCheck={false}
              className="min-w-0 flex-1 bg-transparent text-fg outline-none placeholder:text-fg-dim"
            />
          </div>
          {matches.length > 0 && (
            <div className="absolute left-0 right-0 top-full z-50 mt-1 overflow-hidden rounded-md border border-edge bg-panel py-1 shadow-xl">
              {matches.map((m, i) => (
                <button
                  key={m.url}
                  // onMouseDown(blur보다 먼저) 으로 선택 — onBlur가 닫기 전에 처리
                  onMouseDown={(e) => {
                    e.preventDefault();
                    go(m.url);
                  }}
                  className={`group flex w-full items-center gap-2 px-3 py-1 text-left text-xs ${
                    i === sel ? "bg-raised text-fg" : "text-fg-muted hover:bg-raised"
                  }`}
                >
                  {m.query ? (
                    <Search size={12} className="shrink-0 text-fg-dim" />
                  ) : m.bookmarked ? (
                    <Star size={12} className="shrink-0 fill-accent text-accent" />
                  ) : (
                    <Globe size={12} className="shrink-0 text-fg-dim" />
                  )}
                  <span className="min-w-0 truncate">{m.query ?? (m.title || m.url)}</span>
                  <span className="ml-auto min-w-0 max-w-[45%] shrink-0 truncate text-[11px] text-fg-dim">
                    {m.query ? hostOf(m.url) : m.url.replace(/^https?:\/\//, "")}
                  </span>
                  {!m.bookmarked && (
                    <span
                      role="button"
                      title={msg.git.browser.forgetHistory}
                      onMouseDown={(e) => {
                        e.preventDefault();
                        e.stopPropagation();
                        forgetHistory(m.url);
                      }}
                      className="-mr-1 shrink-0 rounded p-0.5 text-fg-dim opacity-0 hover:bg-panel hover:text-fg group-hover:opacity-100"
                    >
                      <X size={11} />
                    </span>
                  )}
                </button>
              ))}
            </div>
          )}
        </div>

        {hasUrl && (
          <NavBtn
            label={isBookmarked ? msg.git.browser.removeBookmark : msg.git.browser.addBookmark}
            onClick={() => toggleBookmark(url, item.title)}
          >
            <Star
              size={15}
              className={isBookmarked ? "fill-accent text-accent" : ""}
            />
          </NavBtn>
        )}
        {mode === "native" && hasUrl && (
          <NavBtn label={msg.git.browser.focusApp} onClick={() => blurBrowser()}>
            <CornerUpLeft size={15} />
          </NavBtn>
        )}
        <BookmarksMenu bookmarks={bookmarks} onPick={(u) => go(u)} />
        <DevPorts onPick={(u) => go(u)} />
        {paneControls && (
          <>
            <div className="mx-0.5 h-5 w-px shrink-0 bg-edge" />
            {paneControls}
          </>
        )}
      </div>

      {/* 로딩 바 */}
      <div className="relative h-0.5 shrink-0 overflow-hidden">
        {loading && <div className="absolute inset-y-0 left-0 w-full animate-pulse bg-accent" />}
      </div>

      {/* 뷰포트 — 네이티브 webview가 이 사각형에 bounds-clip (localhost면 iframe) */}
      <div ref={viewportRef} className="relative min-h-0 flex-1 bg-base">
        {!hasUrl ? (
          <BrowserEmpty onPick={(u) => go(u)} bookmarks={bookmarks} />
        ) : mode === "iframe" ? (
          <iframe
            key={iframeGen}
            ref={iframeRef}
            title={item.title}
            src={url}
            className="h-full w-full border-0 bg-white"
            // allow-same-origin은 유지해야 한다 — 없으면 opaque origin이 되어 페이지가 자기
            // data.json을 fetch하는 흔한 프리뷰가 CORS로 깨진다. 대신 유출·방해 채널을 줄인다:
            // allow-popups 제거(window.open 유출 차단), allow-modals 제거(프리뷰의 alert()가
            // 앱 webview를 블로킹하는 사고 예방), allow-forms 제거(CSP form-action과 이중 방어).
            sandbox="allow-same-origin allow-scripts"
          />
        ) : (
          // 네이티브 모드: webview가 위를 덮는다. 숨겨질 때 보이는 중립 배경.
          <div className="flex h-full w-full items-center justify-center text-xs text-fg-dim">
            {(!active || heldElsewhere) && msg.git.browser.shownElsewhere}
          </div>
        )}
      </div>
    </div>
  );
}

function NavBtn({
  label,
  onClick,
  disabled,
  children,
}: {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      title={label}
      className="shrink-0 rounded p-1.5 text-fg-dim hover:bg-raised hover:text-fg disabled:opacity-40 disabled:hover:bg-transparent"
    >
      {children}
    </button>
  );
}

/** localhost dev 서버 빠른 접속 드롭다운 — 감지된 포트만 노출. */
function DevPorts({ onPick }: { onPick: (url: string) => void }) {
  const msg = useMessages();
  const [ports, setPorts] = useState<number[] | null>(null);
  const [open, setOpen] = useState(false);
  // 드롭다운이 webview 점유 영역으로 펼쳐진다 — 열린 동안 webview를 숨긴다.
  // (백드롭 `fixed inset-0`도 webview 위에선 클릭을 못 받으므로 숨김이 필수다.)
  useOccludesWebview(open);

  const scan = async () => {
    setOpen(true);
    setPorts(null);
    setPorts(await scanDevPorts());
  };

  return (
    <div className="relative shrink-0">
      <button
        onClick={() => (open ? setOpen(false) : void scan())}
        title={msg.git.browser.devServersTitle}
        className="rounded p-1.5 text-fg-dim hover:bg-raised hover:text-fg"
      >
        <Plug size={15} />
      </button>
      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div className="absolute right-0 top-full z-50 mt-1 min-w-44 rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl">
            {ports === null ? (
              <div className="px-3 py-1.5 text-fg-dim">{msg.git.browser.devServersScanning}</div>
            ) : ports.length === 0 ? (
              <div className="px-3 py-1.5 text-fg-dim">{msg.git.browser.devServersNone}</div>
            ) : (
              ports.map((p) => (
                <button
                  key={p}
                  onClick={() => {
                    onPick(`http://localhost:${p}`);
                    setOpen(false);
                  }}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:bg-raised hover:text-fg"
                >
                  <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-add" />
                  localhost:{p}
                </button>
              ))
            )}
          </div>
        </>
      )}
    </div>
  );
}

/** 북마크 드롭다운 — 저장된 북마크 목록, 클릭 시 이동. */
function BookmarksMenu({
  bookmarks,
  onPick,
}: {
  bookmarks: BookmarkEntry[];
  onPick: (url: string) => void;
}) {
  const msg = useMessages();
  const [open, setOpen] = useState(false);
  // max-h-80(최대 320px)이 webview 점유 영역을 파고든다 — 열린 동안 webview를 숨긴다.
  useOccludesWebview(open);
  return (
    <div className="relative shrink-0">
      <button
        onClick={() => setOpen((v) => !v)}
        title={msg.git.browser.bookmarksTitle}
        className="rounded p-1.5 text-fg-dim hover:bg-raised hover:text-fg"
      >
        <Bookmark size={15} />
      </button>
      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div className="absolute right-0 top-full z-50 mt-1 max-h-80 min-w-56 overflow-auto rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl">
            {bookmarks.length === 0 ? (
              <div className="px-3 py-1.5 text-fg-dim">
                {msg.git.browser.bookmarksNone}
              </div>
            ) : (
              bookmarks.map((b) => (
                <button
                  key={b.url}
                  onClick={() => {
                    onPick(b.url);
                    setOpen(false);
                  }}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:bg-raised hover:text-fg"
                >
                  <Favicon url={b.url} size={13} />
                  <span className="truncate">{b.title || b.url}</span>
                </button>
              ))
            )}
          </div>
        </>
      )}
    </div>
  );
}

function BrowserEmpty({
  onPick,
  bookmarks,
}: {
  onPick: (url: string) => void;
  bookmarks: BookmarkEntry[];
}) {
  const msg = useMessages();
  const [ports, setPorts] = useState<number[]>([]);
  useEffect(() => {
    void scanDevPorts().then(setPorts);
  }, []);

  return (
    <EmptyState
      icon={Globe}
      title={msg.git.browser.emptyTitle}
      desc={msg.git.browser.emptyDesc}
      action={
        <div className="flex max-w-md flex-wrap justify-center gap-2">
          {bookmarks.slice(0, 8).map((b) => (
            <button
              key={b.url}
              onClick={() => onPick(b.url)}
              title={b.url}
              className="flex items-center gap-1.5 rounded border border-edge px-3 py-1.5 text-xs text-fg-muted hover:bg-raised hover:text-fg"
            >
              <Favicon url={b.url} size={12} />
              <span className="max-w-32 truncate">{b.title || b.url}</span>
            </button>
          ))}
          {ports.map((p) => (
            <button
              key={p}
              onClick={() => onPick(`http://localhost:${p}`)}
              className="rounded border border-edge px-3 py-1.5 text-xs text-fg-muted hover:bg-raised hover:text-fg"
            >
              {msg.git.browser.openLocalhost(p)}
            </button>
          ))}
        </div>
      }
    />
  );
}
