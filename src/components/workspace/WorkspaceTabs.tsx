import {
  Bot,
  Code2,
  Database,
  ExternalLink,
  FileText,
  Globe,
  PanelBottom,
  PanelBottomClose,
  PanelRight,
  PanelRightClose,
  Plus,
  Send,
  Sparkles,
  SplitSquareHorizontal,
  SplitSquareVertical,
  Tag,
  Terminal as TerminalIcon,
  X,
} from "lucide-react";
import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { openTerminalWith } from "../../lib/agent-launch";
import { getTerminal } from "../../lib/terminal";
import type { SplitDir } from "../../lib/pane-tree";
import { useSettings } from "../../queries";
import { useAgentActivity } from "../../stores/agentActivity";
import { useApiClient } from "../../stores/apiclient";
import { useBrowsers } from "../../stores/browser";
import { useOccludesWebview } from "../../stores/occlusion";
import { collectPanes, IS_AGGREGATE_WINDOW, useTerminals } from "../../stores/terminals";
import { useTermTitles } from "../../stores/termTitles";
import { selectActiveDiff, useUi } from "../../stores/ui";
import { BrowserPane } from "./BrowserPane";
import { Favicon } from "./Favicon";
import { PaneTreeRoot } from "./PaneTree";
import { Divider } from "./SplitView";
import { askSessionTitle } from "./TermSessionControls";
import { MenuItem as PaneMenuItem } from "./TerminalPane";
import { ViewerTab } from "./ViewerTab";

// DB 탐색기는 monaco 에디터(~2-3MB)를 끌어온다 — DB 탭을 처음 열 때만 로드해
// 초기 번들에서 monaco를 빼고 첫 화면을 빠르게 한다.
const DbWorkspace = lazy(() =>
  import("../db/DbWorkspace").then((m) => ({ default: m.DbWorkspace })),
);

// API 클라이언트 탭도 monaco(~2-3MB)를 끌어온다 — named export라 동일하게 lazy 래핑.
const ApiClientTab = lazy(() =>
  import("../apiclient/ApiClientTab").then((m) => ({ default: m.ApiClientTab })),
);

/** 중앙 워크스페이스 — Viewer ↔ DB ↔ 터미널 탭 전환 (설계 §16.6, §17). */
export function WorkspaceTabs({ projectId }: { projectId: string }) {
  const msg = useMessages();
  const allTerminals = useTerminals((s) => s.terminals);
  const terminals = allTerminals.filter((t) => t.projectId === projectId);
  const sessionTitles = useTermTitles((s) => s.byTerminal);
  const activeTab = useTerminals((s) => s.activeTab[projectId]) ?? "viewer";
  const setActiveTab = useTerminals((s) => s.setActiveTab);
  const openTerminal = useTerminals((s) => s.openTerminal);
  const closeTab = useTerminals((s) => s.closeTab);
  const floatPane = useTerminals((s) => s.floatPane);
  // 터미널·브라우저 탭 우클릭 메뉴 — Float 분리·닫기(모아보기 칩 메뉴와 같은 기능 계열).
  const [tabMenu, setTabMenu] = useState<
    | ({ x: number; y: number; title: string } & (
        | { kind: "terminal"; tabId: string; paneId: string }
        | { kind: "browser"; id: string }
      ))
    | null
  >(null);
  useOccludesWebview(!!tabMenu);
  const dbOpen = useTerminals((s) => s.dbProjects.includes(projectId));
  const closeDbTab = useTerminals((s) => s.closeDbTab);
  const tabIds = useBrowsers((s) => s.tabIds);
  const items = useBrowsers((s) => s.items);
  const browsers = tabIds
    .map((id) => items[id])
    .filter((b): b is NonNullable<typeof b> => !!b && b.projectId === projectId);
  const openBrowser = useBrowsers((s) => s.openBrowser);
  const closeBrowser = useBrowsers((s) => s.closeBrowser);
  const popOutBrowser = useBrowsers((s) => s.popOut);
  const apiTabIds = useApiClient((s) => s.tabIds);
  const apiItems = useApiClient((s) => s.items);
  // API 클라이언트는 메인 창에서만 — 저장을 메인만 하므로(stores/apiclient.ts) 프로젝트 창에서 고치면 조용히 사라진다.
  const apiTabs = (IS_AGGREGATE_WINDOW ? [] : apiTabIds)
    .map((id) => apiItems[id])
    .filter((t): t is NonNullable<typeof t> => !!t && t.projectId === projectId);
  const openApiClient = useApiClient((s) => s.openTab);
  const closeApiClient = useApiClient((s) => s.closeTab);
  // 오른쪽·아래쪽에 나란히 둔 터미널(stores/terminals.ts SideTerminal) — activeTab 이 그 터미널이어도 왼쪽(위쪽)은 보던 탭을 그린다.
  const side = useTerminals((s) => s.sideTerminal[projectId]);
  const dockTerminal = useTerminals((s) => s.dockTerminal);
  const undockTerminal = useTerminals((s) => s.undockTerminal);
  const setSideRatio = useTerminals((s) => s.setSideRatio);
  const setDraggingSplit = useTerminals((s) => s.setDraggingSplit);
  const sideTab = side && terminals.find((t) => t.id === side.tabId);
  const sideBelow = side?.dir === "col";
  const SideIcon = sideBelow ? PanelBottom : PanelRight;
  const SideCloseIcon = sideBelow ? PanelBottomClose : PanelRightClose;
  const sideFocused = !!sideTab && activeTab === sideTab.id;
  const leftTab = sideFocused ? side.main : activeTab;
  // 없는 탭을 가리키면 뷰어 — 프로젝트 창은 새 탭을 메인이 만들어 돌려줄 때까지, 또 다른 창이 그 탭을 닫았을 때 그렇다.
  const active =
    (leftTab === "db" && dbOpen) || [...terminals, ...browsers, ...apiTabs].some((t) => t.id === leftTab)
      ? leftTab
      : "viewer";
  const bodyRef = useRef<HTMLDivElement>(null);
  const sideRef = useRef<HTMLDivElement>(null);
  const sidePaneId = sideTab?.activePaneId;
  // 탭 줄·단축키로 쓰는 쪽을 바꾸면 키 입력도 따라간다(반대로 눌러서 바꾼 쪽은 아래 onFocusCapture 가 activeTab 에 적는다).
  useEffect(() => {
    const inside = !!sideRef.current?.contains(document.activeElement);
    if (sideFocused && !inside && sidePaneId) getTerminal(sidePaneId)?.term.focus();
    else if (!sideFocused && inside && document.activeElement instanceof HTMLElement) document.activeElement.blur();
    // sidePaneId 는 일부러 뺐다 — 칸을 눌러 활성 칸이 바뀔 때는 xterm 이 스스로 포커스를 잡는다.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sideFocused]);
  const focusSide = (tab: string) => {
    if (sideTab && activeTab !== tab) setActiveTab(projectId, tab);
  };
  // 터미널 탭별 AI 작업 상태 — 패널(paneId)별 상태를 탭 단위로 집계해 무지개 배경 표시
  const byTerminal = useAgentActivity((s) => s.byTerminal);
  const tabAgentClass = (t: (typeof terminals)[number]): string => {
    let done = false;
    for (const paneId of collectPanes(t.layout)) {
      if (byTerminal[paneId] === "working") return "ai-working";
      if (byTerminal[paneId] === "done") done = true;
    }
    return done ? "ai-done" : "";
  };

  const activeDiff = useUi((s) => selectActiveDiff(s)?.target ?? null);
  const { data: settings } = useSettings();
  const fontSize = settings?.terminalFontSize ?? 13;

  // 파일을 열면(어디서든) Viewer 탭으로 자동 전환 — "쉽게쉽게" 전환(설계 §16.6). 단, 프로젝트
  // 전환으로 selectedDiff가 "복원"된 경우엔 그 프로젝트의 복원된 워크스페이스 뷰(terminals.activeTab —
  // 예: db/terminal)를 존중해 강제로 viewer로 덮어쓰지 않는다.
  const prevProjRef = useRef<string | null>(null); // null = 최초 마운트 전
  useEffect(() => {
    const first = prevProjRef.current === null;
    const switched = !first && prevProjRef.current !== projectId;
    prevProjRef.current = projectId;
    // 최초 마운트(재시작 복원)·프로젝트 전환(복원)에서는 강제 전환 안 함 — 복원된 뷰 존중.
    // 같은 프로젝트에서 파일을 "새로 열" 때만 viewer로 전환.
    if (activeDiff && !first && !switched) setActiveTab(projectId, "viewer");
  }, [activeDiff, projectId, setActiveTab]);

  return (
    <section className="flex min-w-0 flex-1 flex-col bg-base">
      <div className="flex h-9 shrink-0 items-center gap-1 overflow-x-auto border-b border-edge px-2">
        <TabChip
          active={active === "viewer"}
          icon={<FileText size={13} />}
          label="Viewer"
          onClick={() => setActiveTab(projectId, "viewer")}
        />
        {dbOpen && (
          <TabChip
            active={active === "db"}
            icon={<Database size={13} />}
            label="DB"
            onClick={() => setActiveTab(projectId, "db")}
            onClose={() => closeDbTab(projectId)}
          />
        )}
        {terminals.map((t) => (
          <TabChip
            key={t.id}
            active={active === t.id || sideTab?.id === t.id}
            icon={sideTab?.id === t.id ? <SideIcon size={13} /> : <TerminalIcon size={13} />}
            label={t.title}
            // 분할 탭이면 활성 패널의 제목 — 패널마다의 제목은 그 패널의 호버 칩에 보인다.
            sub={sessionTitles[t.activePaneId]}
            extraClass={tabAgentClass(t)}
            onClick={() => setActiveTab(projectId, t.id)}
            onClose={() => closeTab(t.id)}
            onContextMenu={(e) => {
              e.preventDefault();
              setTabMenu({
                x: e.clientX,
                y: e.clientY,
                kind: "terminal",
                tabId: t.id,
                paneId: t.activePaneId,
                title: t.title,
              });
            }}
          />
        ))}
        {browsers.map((b) => (
          <TabChip
            key={b.id}
            active={active === b.id}
            icon={b.url ? <Favicon url={b.url} /> : <Globe size={13} />}
            label={b.title}
            onClick={() => setActiveTab(projectId, b.id)}
            onClose={() => closeBrowser(b.id)}
            onContextMenu={(e) => {
              e.preventDefault();
              setTabMenu({ x: e.clientX, y: e.clientY, kind: "browser", id: b.id, title: b.title });
            }}
          />
        ))}
        {apiTabs.map((t) => (
          <TabChip
            key={t.id}
            active={active === t.id}
            icon={<Send size={13} />}
            label={t.title}
            onClick={() => setActiveTab(projectId, t.id)}
            onClose={() => closeApiClient(t.id)}
          />
        ))}
        <NewTabControls
          onNewTerminal={() => openTerminal(projectId)}
          onNewClaude={() => openTerminalWith(projectId, "claude")}
          onNewCodex={() => openTerminalWith(projectId, "codex")}
          // 앱이 받아 둔 OpenCode를 띄운다(첫 사용이면 안내·다운로드 — lib/agent-launch.ts).
          // 이 메뉴는 종류를 고르는 곳이라 "새 터미널"은 설정 기본값과 무관하게 셸이다.
          onNewOpenCode={() => openTerminalWith(projectId, "opencode")}
          onNewBrowser={() => openBrowser(projectId)}
          onNewApiClient={IS_AGGREGATE_WINDOW ? undefined : () => openApiClient(projectId)}
        />
      </div>

      <div ref={bodyRef} className={`flex min-h-0 flex-1 ${sideBelow ? "flex-col" : ""}`}>
        {/* 이 래퍼는 나란히 보기가 아닐 때도 있다 — 켜고 끌 때 뷰어·DB·브라우저가 다시 마운트되지 않게. */}
        <div
          data-gpv="workspace-main"
          className="min-h-0 min-w-0 shrink-0 grow-0 overflow-hidden"
          style={{ flexBasis: sideTab ? `${side.ratio * 100}%` : "100%" }}
          onMouseDownCapture={() => focusSide(active)}
          onFocusCapture={() => focusSide(active)}
        >
        <div className={active === "viewer" ? "h-full" : "hidden"}>
          <ViewerTab projectId={projectId} />
        </div>
        {dbOpen && (
          <div className={active === "db" ? "h-full" : "hidden"}>
            <Suspense fallback={null}>
              <DbWorkspace />
            </Suspense>
          </div>
        )}
        {terminals.map((t) => (
          <div key={t.id} className={active === t.id ? "h-full" : "hidden"}>
            {active === t.id && (
              <PaneTreeRoot tab={t} projectId={projectId} fontSize={fontSize} />
            )}
          </div>
        ))}
        {/* 브라우저 탭은 항상 마운트 — 네이티브 webview rect 추적(ResizeObserver)이
            끊기지 않게 한다(터미널과 의도된 차이). 비활성은 hidden→rect 0→자동 hide. */}
        {browsers.map((b) => (
          <div key={b.id} className={active === b.id ? "h-full" : "hidden"}>
            <BrowserPane id={b.id} active={active === b.id} />
          </div>
        ))}
        {/* API 클라이언트 탭 — 한 번 열면 마운트 유지(hidden 토글)해 탭 복귀 시 Monaco
            재초기화를 없애고 즉시 전환되게 한다. 첫 마운트에만 monaco 청크가 lazy 로드된다. */}
        {apiTabs.map((t) => (
          <div key={t.id} className={active === t.id ? "h-full" : "hidden"}>
            <Suspense fallback={null}>
              <ApiClientTab
                tabId={t.id}
                projectId={projectId}
                active={active === t.id}
              />
            </Suspense>
          </div>
        ))}
        </div>
        {sideTab && (
          <>
            <Divider
              dir={sideBelow ? "col" : "row"}
              splitId={projectId}
              containerRef={bodyRef}
              setRatio={setSideRatio}
              setDraggingSplit={setDraggingSplit}
            />
            <div
              ref={sideRef}
              data-gpv="workspace-side"
              className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
              onMouseDownCapture={() => focusSide(sideTab.id)}
              onFocusCapture={() => focusSide(sideTab.id)}
            >
              <div className="flex h-8 shrink-0 items-center gap-1.5 border-b border-edge bg-panel px-2 text-xs text-fg">
                <TerminalIcon size={13} className="shrink-0" />
                <span className="min-w-0 truncate">{sideTab.title}</span>
                <button
                  onClick={() => undockTerminal(projectId)}
                  title={msg.git.workspaceTabs.endSideBySide}
                  aria-label={msg.git.workspaceTabs.endSideBySide}
                  className="ml-auto shrink-0 rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
                >
                  <SideCloseIcon size={13} />
                </button>
              </div>
              <div className="min-h-0 flex-1">
                <PaneTreeRoot tab={sideTab} projectId={projectId} fontSize={fontSize} />
              </div>
            </div>
          </>
        )}
      </div>

      {tabMenu && (
        <TabMenu
          x={tabMenu.x}
          y={tabMenu.y}
          title={tabMenu.title}
          onClose={() => setTabMenu(null)}
          onFloat={() =>
            tabMenu.kind === "terminal"
              ? floatPane(tabMenu.tabId, tabMenu.paneId)
              : popOutBrowser(tabMenu.id)
          }
          onCloseTab={() =>
            tabMenu.kind === "terminal" ? closeTab(tabMenu.tabId) : closeBrowser(tabMenu.id)
          }
          onSessionTitle={
            tabMenu.kind === "terminal" ? () => askSessionTitle(tabMenu.paneId) : undefined
          }
          dockedDir={
            tabMenu.kind === "terminal" && sideTab?.id === tabMenu.tabId ? (sideBelow ? "col" : "row") : null
          }
          onDock={
            tabMenu.kind === "terminal" ? (dir) => dockTerminal(projectId, tabMenu.tabId, dir) : undefined
          }
          onUndock={() => undockTerminal(projectId)}
        />
      )}
    </section>
  );
}

/** 터미널 탭 우클릭 메뉴 — 닫힘 규칙(창 클릭·Esc)·모양은 PaneMenu와 동일(MenuItem 재사용). */
function TabMenu({
  x,
  y,
  title,
  onClose,
  onFloat,
  onCloseTab,
  onSessionTitle,
  dockedDir,
  onDock,
  onUndock,
}: {
  x: number;
  y: number;
  title: string;
  onClose: () => void;
  onFloat: () => void;
  onCloseTab: () => void;
  /** 터미널 탭만 — 활성 패널의 세션 제목. */
  onSessionTitle?: () => void;
  /** 이 터미널을 지금 나란히 둔 자리 — 그 방향 항목은 감추고 끝내기를 보인다. */
  dockedDir: SplitDir | null;
  /** 터미널 탭만 — 보던 화면 옆(row)·아래(col)에 나란히 두기. */
  onDock?: (dir: SplitDir) => void;
  onUndock: () => void;
}) {
  const msg = useMessages();
  useEffect(() => {
    const close = () => onClose();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [onClose]);
  const run = (fn: () => void) => () => {
    fn();
    onClose();
  };
  return (
    <div
      className="fixed z-50 min-w-52 rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl"
      style={{
        left: Math.min(x, window.innerWidth - 220),
        top: Math.min(y, window.innerHeight - 212),
      }}
      onClick={(e) => e.stopPropagation()}
      onContextMenu={(e) => e.preventDefault()}
    >
      <div className="truncate px-3 py-1 text-[11px] text-fg-dim">{title}</div>
      <div className="my-1 border-t border-edge" />
      {onSessionTitle && (
        <PaneMenuItem icon={<Tag size={14} />} label={msg.git.termSession.sessionTitleMenu} onClick={run(onSessionTitle)} />
      )}
      {onDock && dockedDir !== "row" && (
        <PaneMenuItem
          icon={<SplitSquareHorizontal size={14} />}
          label={msg.git.paneMenu.splitRight}
          onClick={run(() => onDock("row"))}
        />
      )}
      {onDock && dockedDir !== "col" && (
        <PaneMenuItem
          icon={<SplitSquareVertical size={14} />}
          label={msg.git.paneMenu.splitDown}
          onClick={run(() => onDock("col"))}
        />
      )}
      {dockedDir && (
        <PaneMenuItem
          icon={dockedDir === "col" ? <PanelBottomClose size={14} /> : <PanelRightClose size={14} />}
          label={msg.git.workspaceTabs.endSideBySide}
          onClick={run(onUndock)}
        />
      )}
      <PaneMenuItem
        icon={<ExternalLink size={14} />}
        label={msg.git.paneMenu.popOut}
        onClick={run(onFloat)}
      />
      <PaneMenuItem
        icon={<X size={14} />}
        label={msg.git.viewerTabs.closeTab}
        danger
        onClick={run(onCloseTab)}
      />
    </div>
  );
}

/** 새 탭 — "+" 하나로 종류(터미널/브라우저/API 클라이언트)를 고른다.
 *  예전엔 "+"(빠른 새 터미널) + "▾"(종류 선택) 두 개였는데, 나란한 두 버튼이 무엇을 하는지
 *  구분되지 않아 하나로 합쳤다(터미널도 메뉴에서 한 번 더 눌러야 하는 비용은 감수). */
function NewTabControls({
  onNewTerminal,
  onNewClaude,
  onNewCodex,
  onNewOpenCode,
  onNewBrowser,
  onNewApiClient,
}: {
  onNewTerminal: () => void;
  onNewClaude: () => void;
  onNewCodex: () => void;
  onNewOpenCode: () => void;
  onNewBrowser: () => void;
  /** 없으면 항목을 감춘다(프로젝트 창). */
  onNewApiClient?: () => void;
}) {
  const msg = useMessages();
  const [menu, setMenu] = useState(false);
  // 탭줄 바로 아래가 곧 브라우저 뷰포트다 — 메뉴가 열린 동안 네이티브 webview를 숨긴다.
  useOccludesWebview(menu);
  const btnRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  // 탭 줄은 overflow-x-auto라 그 안의 absolute 드롭다운이 세로로 잘린다.
  useLayoutEffect(() => {
    const button = btnRef.current;
    const dropdown = menuRef.current;
    if (!menu || !button || !dropdown) return;

    const position = () => {
      const anchor = button.getBoundingClientRect();
      const { width, height } = dropdown.getBoundingClientRect();
      const margin = 8;
      const gap = 4;
      const below = anchor.bottom + gap;
      const above = anchor.top - gap - height;
      const top = below + height > window.innerHeight - margin && above >= margin ? above : below;
      dropdown.style.left = `${Math.max(margin, Math.min(anchor.left, window.innerWidth - width - margin))}px`;
      dropdown.style.top = `${Math.max(margin, Math.min(top, window.innerHeight - height - margin))}px`;
    };

    position();
    window.addEventListener("resize", position);
    return () => window.removeEventListener("resize", position);
  }, [menu, msg]);

  return (
    <div className="flex shrink-0 items-center">
      <button
        ref={btnRef}
        onClick={() => setMenu((open) => !open)}
        title={msg.git.workspaceTabs.newTab}
        className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
      >
        <Plus size={14} />
      </button>
      {menu && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setMenu(false)} />
          <div
            ref={menuRef}
            className="fixed left-0 top-0 z-50 w-max min-w-[min(10rem,calc(100vw-16px))] max-w-[calc(100vw-16px)] max-h-[calc(100vh-16px)] overflow-auto rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl"
          >
            <MenuItem
              icon={<TerminalIcon size={14} />}
              label={msg.git.workspaceTabs.newTerminal}
              onClick={() => {
                onNewTerminal();
                setMenu(false);
              }}
            />
            {/* 새 터미널과 같되, 셸이 뜨면 `claude`를 입력해 바로 Claude Code 세션으로 들어간다. */}
            <MenuItem
              icon={<Sparkles size={14} />}
              label={msg.git.workspaceTabs.newClaudeTerminal}
              onClick={() => {
                onNewClaude();
                setMenu(false);
              }}
            />
            <MenuItem
              icon={<Code2 size={14} />}
              label={msg.git.workspaceTabs.newCodexTerminal}
              onClick={() => {
                onNewCodex();
                setMenu(false);
              }}
            />
            {/* 앱이 관리하는 OpenCode — 설치 없이 무료 모델로 바로 쓴다(lib/opencode.ts). */}
            <MenuItem
              icon={<Bot size={14} />}
              label={msg.git.workspaceTabs.newOpenCodeTerminal}
              onClick={() => {
                onNewOpenCode();
                setMenu(false);
              }}
            />
            <MenuItem
              icon={<Globe size={14} />}
              label={msg.git.workspaceTabs.newBrowser}
              onClick={() => {
                onNewBrowser();
                setMenu(false);
              }}
            />
            {onNewApiClient && (
              <MenuItem
                icon={<Send size={14} />}
                label={msg.git.workspaceTabs.newApiClient}
                onClick={() => {
                  onNewApiClient();
                  setMenu(false);
                }}
              />
            )}
          </div>
        </>
      )}
    </div>
  );
}

function MenuItem({
  icon,
  label,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  onClick: () => void;
}) {
  return (
    <button
      onClick={onClick}
      className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:bg-raised hover:text-fg"
    >
      <span className="shrink-0">{icon}</span>
      <span>{label}</span>
    </button>
  );
}

function TabChip({
  active,
  icon,
  label,
  sub,
  dim,
  extraClass,
  onClick,
  onClose,
  onContextMenu,
}: {
  active: boolean;
  icon: React.ReactNode;
  label: string;
  /** 탭 이름 뒤에 붙는 사용자 제목(세션 제목) — 길면 잘리고 전체는 툴팁에. */
  sub?: string;
  dim?: boolean;
  /** ai-working/ai-done 등 추가 클래스 (무지개 배경) */
  extraClass?: string;
  onClick: () => void;
  onClose?: () => void;
  onContextMenu?: (e: React.MouseEvent) => void;
}) {
  const msg = useMessages();
  return (
    <div
      onClick={onClick}
      onContextMenu={onContextMenu}
      title={sub ? `${label} · ${sub}` : label}
      className={`group flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded px-2 text-xs ${
        active ? "bg-raised text-fg" : "text-fg-muted hover:bg-raised/60 hover:text-fg"
      } ${dim ? "opacity-60" : ""} ${extraClass ?? ""}`}
    >
      <span className="shrink-0">{icon}</span>
      <span className="whitespace-nowrap">{label}</span>
      {sub && <span className="max-w-[12rem] truncate font-medium text-accent">{sub}</span>}
      {onClose && (
        <button
          onClick={(e) => {
            e.stopPropagation();
            onClose();
          }}
          title={msg.git.viewerTabs.closeTab}
          className="ml-0.5 shrink-0 rounded p-0.5 text-fg-dim opacity-0 hover:bg-edge hover:text-fg group-hover:opacity-100"
        >
          <X size={12} />
        </button>
      )}
    </div>
  );
}
