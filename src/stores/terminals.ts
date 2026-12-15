import { emitTo, listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { create } from "zustand";

import { currentMessages } from "../i18n/ui-language";
import { openFloatingWindow } from "../lib/floating";
import { errorMessage, ipc } from "../lib/ipc";
import {
  collectPanes,
  removePane,
  replaceLeaf,
  setRatioAt,
  splitAt,
  type Pane as PaneOf,
  type SplitDir,
} from "../lib/pane-tree";
import { PROJECT_WINDOW_LABEL_PREFIX } from "../lib/project-window";
import { detachTerminalKeepPty, disposeTerminal, onTermExit } from "../lib/terminal";
import { readZoomWidth, type ZoomWidth } from "../lib/zoom-width";
import { usePromptHistory } from "./promptHistory";
import { useTermThemes } from "./termThemes";
import { useTermTitles } from "./termTitles";

/** 패널을 영영 없앤다 — PTY 종료 + 그 패널의 프롬프트 기록·세션 컬러 스킴·세션 제목 정리(닫힌 터미널
 *  잔재가 쌓이지 않게). 셸만 되살리는 "재시작"은 disposeTerminal만 부르므로 셋 다 남는다(의도). */
function dropPane(paneId: string): void {
  disposeTerminal(paneId);
  // 영영 닫은 터미널의 "재시작하면 이어서 열 Claude·Codex 세션"도 버린다(태스크 78) — 실패해도 닫기는 그대로 진행한다.
  void ipc.agentResumeForget(paneId).catch((e: unknown) =>
    console.warn(`[claude-resume] forget 실패 term=${paneId.slice(0, 8)}: ${errorMessage(e)}`),
  );
  usePromptHistory.getState().clear(paneId);
  useTermThemes.getState().clear(paneId);
  useTermTitles.getState().clear(paneId);
}

// 보조 창들은 메인 창과 같은 origin이라 localStorage(gp:terminals)를 공유한다. 역할별로
// "불러오기"와 "저장하기"를 따로 정한다 — 보조 창이 저장하면 메인 창 탭을 스테일 스냅샷으로
// 덮어쓰기 때문에 **저장은 메인만** 한다.
//
//  - main    : 불러옴 + 저장함 + 보조 창 명령 실행
//  - float-* : 불러오지 않음(FloatingTerminal이 단일 pane을 시드) + 저장 안 함
//  - mirror  : 그 밖의 보조 창 전부(모아보기·문서 창·리소스 모니터·캡처). **불러옴**(모아보기는 그리드에
//              메인의 터미널을 그려야 한다) + 저장 안 함. 메인이 이후 만든 터미널은 storage 이벤트로
//              따라간다(아래 구독). **변경은 메인에 위임한다**(terminals://cmd) — 아래 sendTerminalsCmd.
//
// "main"은 라벨이 main인 창 **하나뿐**이어야 한다. 예전엔 float-·aggregate가 아니면 전부 main으로 봐서
// 리소스 모니터·문서 창·캡처 창도 저장하고 terminals://cmd를 같이 실행했다 — Tauri는 `listen()`(대상 Any)
// 리스너에게 `emitTo("main")` 이벤트도 전달하므로, 모아보기에서 Float 분리를 누르면 그 창들도 분리 창을
// 하나씩 더 띄웠다(2026-10-27 실측: 리소스 모니터 창이 위임된 새 터미널을 자기 스토어에도 만들었다).
type WindowRole = "main" | "float" | "mirror";
const WINDOW_LABEL = (() => {
  try {
    return getCurrentWebviewWindow().label;
  } catch {
    return "main";
  }
})();
const ROLE: WindowRole =
  WINDOW_LABEL === "main" ? "main" : WINDOW_LABEL.startsWith("float-") ? "float" : "mirror";
/** 모아보기를 그리는 별도 창 — 전체 모아보기(`aggregate`) 또는 프로젝트 하나만 거른 프로젝트 창(`project-<id>`).
 *  둘 다 헤더 닫기 = 창 닫기이고, 세션 이어서 열기가 메인의 선택 프로젝트를 바꾸지 않는다. */
export const IS_AGGREGATE_WINDOW =
  WINDOW_LABEL === "aggregate" || WINDOW_LABEL.startsWith(PROJECT_WINDOW_LABEL_PREFIX);

/** 보조 창이 메인에 내리는 터미널 변경 명령 — 스토어 액션과 1:1. */
export type TerminalsCmd =
  | { op: "openTerminal"; projectId: string; paneId: string; tabId?: string; home?: boolean; ssh?: TermTabSsh }
  | { op: "closePane"; tabId: string; paneId: string }
  | { op: "floatPane"; tabId: string; paneId: string };

/** 보조 창 → 메인. 메인만 스토어를 저장하므로 변경은 메인이 하고, 결과는 storage 이벤트로 돌아온다. */
export const sendTerminalsCmd = (cmd: TerminalsCmd) =>
  void emitTo("main", "terminals://cmd", cmd).catch((e) =>
    console.error("메인 위임 실패:", e),
  );

export type { SplitDir };

/** 리프 패널의 내용 종류 — 터미널(PTY) 또는 브라우저(웹뷰). */
export type PaneKind = "terminal" | "browser";

/** 터미널 트리의 리프 payload — **영속 데이터의 형태 그 자체**라 필드명을 바꾸면
 *  저장된 레이아웃이 로드되지 않는다. */
export interface TermLeaf {
  paneId: string;
  content: PaneKind;
}

/** 한 탭의 분할 레이아웃 트리. 리프 = 패널(paneId). content로 터미널/웹 구분.
 *  트리 자체와 순수 함수는 뷰어와 공유한다(`lib/pane-tree.ts`) — 여긴 리프 payload만 정한다. */
export type Pane = PaneOf<TermLeaf>;

export interface TermTab {
  id: string;
  projectId: string;
  title: string;
  layout: Pane;
  /** 포커스된 패널 — 분할/닫기·단축키의 기준 */
  activePaneId: string;
  /** 설정 시 해당 패널만 전체 표시 (나머지는 백그라운드 유지) */
  maximizedPaneId: string | null;
  /** 프로젝트 폴더 대신 사용자 홈에서 셸을 띄우는 탭(모아보기 "+ → 홈"). projectId 는 칩 묶음용으로만 남는다. */
  home?: boolean;
  /** 셸 대신 내장 SSH 로 이 호스트에 붙는 탭(DOCS/ssh-manager-design.md). projectId 는 home 처럼 칩 묶음용으로만 남는다. */
  ssh?: TermTabSsh;
}

/** SSH 탭의 대상 — 접속 정보는 Rust 가 id 로 저장 파일에서 읽는다. label 은 탭·헤더에 보일 이름(연 순간의 값). */
export interface TermTabSsh {
  hostId: string;
  label: string;
}

type PaneStatus = "live" | "exited";

const PANE_ZOOM_WIDTH_KEY = "gp:pane-zoom-width";

// ---- 레이아웃 트리 헬퍼 ----
// 순수 함수(collectPanes·splitAt·replaceLeaf·removePane·setRatioAt)는 lib/pane-tree.ts로
// 옮겨 뷰어와 공유한다. 아래는 터미널 전용(리프의 content를 다루는 것들)만 남는다.

/** 노드 배열을 한 방향(dir)으로 균형 분할 트리로 묶는다(절반씩 재귀 → 칸이 고르게 나뉜다). */
function makeBalanced(nodes: Pane[], dir: SplitDir): Pane {
  if (nodes.length === 1) return nodes[0];
  const mid = Math.ceil(nodes.length / 2);
  return {
    kind: "split",
    id: crypto.randomUUID(),
    dir,
    ratio: mid / nodes.length,
    a: makeBalanced(nodes.slice(0, mid), dir),
    b: makeBalanced(nodes.slice(mid), dir),
  };
}

/** paneId 목록을 cols열 그리드(행=row 분할, 행 묶음=col 분할)로 배치한다. */
function buildGrid(paneIds: string[], cols: number): Pane {
  const leaves: Pane[] = paneIds.map((id) => ({
    kind: "leaf",
    paneId: id,
    content: "terminal",
  }));
  const rows: Pane[] = [];
  for (let i = 0; i < leaves.length; i += cols)
    rows.push(makeBalanced(leaves.slice(i, i + cols), "row"));
  return makeBalanced(rows, "col");
}

/** 리프의 content(터미널↔브라우저)만 바꾼다. */
function setContentAt(node: Pane, target: string, content: PaneKind): Pane {
  if (node.kind === "leaf")
    return node.paneId === target ? { ...node, content } : node;
  return {
    ...node,
    a: setContentAt(node.a, target, content),
    b: setContentAt(node.b, target, content),
  };
}

/** 트리를 순회하며 특정 content의 paneId만 모은다 (예: 브라우저 패널 정리용). */
function collectByContent(node: Pane, content: PaneKind): string[] {
  if (node.kind === "leaf")
    return node.content === content ? [node.paneId] : [];
  return [...collectByContent(node.a, content), ...collectByContent(node.b, content)];
}

/** 영속 데이터 마이그레이션 — content 없는 구버전 리프를 terminal로 채운다. */
function migrateLeafContent(node: Pane): Pane {
  if (node.kind === "leaf")
    return { ...node, content: node.content ?? "terminal" };
  return { ...node, a: migrateLeafContent(node.a), b: migrateLeafContent(node.b) };
}

export { collectByContent, collectPanes };

/** 탭 제목 — 분할이면 칸 번호를 붙인다("터미널 (1/2)"). 그 탭의 칸이 아니면 undefined.
 *  PTY 이름(`terminalLabel`)과 플로팅 창 분할 칸 헤더(PaneTree)가 같은 이름을 쓴다. */
function paneLabelIn(t: TermTab, paneId: string): string | undefined {
  const panes = collectPanes(t.layout);
  const i = panes.indexOf(paneId);
  if (i < 0) return undefined;
  return panes.length > 1 ? `${t.title} (${i + 1}/${panes.length})` : t.title;
}

/** 이 칸이 속한 탭 제목(`paneLabelIn`). `term_open`이 Rust에 넘겨 MCP `list_terminals`가
 *  사용자가 보는 이름으로 보여 준다. 여는 순간의 값이라 나중의 분할·닫기로 번호가 바뀌어도 따라가지 않는다. */
export function terminalLabel(paneId: string): string | undefined {
  for (const t of useTerminals.getState().terminals) {
    const label = paneLabelIn(t, paneId);
    if (label !== undefined) return label;
  }
  return undefined;
}

interface TerminalsState {
  terminals: TermTab[];
  /** 프로젝트별 활성 탭 ("viewer" 또는 tabId) */
  activeTab: Record<string, string>;
  paneStatus: Record<string, PaneStatus>;
  /** 새 터미널 탭(단일 리프)을 연다 — 신규 pane을 바로 다루도록 paneId까지 반환.
   *  ids를 넘기면 그 id로 만든다: 보조 창의 위임(같은 id가 storage로 되돌아온다)과
   *  Float 되돌리기(살아 있는 PTY의 paneId를 그대로 담은 새 탭)가 쓴다. */
  openTerminal: (
    projectId: string,
    ids?: { tabId?: string; paneId?: string; home?: boolean; ssh?: TermTabSsh },
  ) => { tabId: string; paneId: string };
  closeTab: (tabId: string) => void;
  closeProjectTerminals: (projectId: string) => void;
  setActiveTab: (projectId: string, tab: string) => void;
  /** DB 탐색기 탭이 열린 프로젝트들 */
  dbProjects: string[];
  openDbTab: (projectId: string) => void;
  closeDbTab: (projectId: string) => void;
  splitPane: (
    tabId: string,
    paneId: string,
    dir: SplitDir,
    newFirst: boolean,
    content?: PaneKind,
  ) => string; // 새 패널 id — 에이전트 초기 입력 예약용(lib/agent-launch.ts)
  /** 활성 패널을 기준으로 탭 레이아웃을 N개(2/4/8) 터미널 그리드로 한 번에 구성 */
  splitGrid: (tabId: string, paneId: string, count: number) => void;
  /** 패널을 트리에서 떼어 별도 OS 창으로 띄운다(PTY 유지 — 새 창이 term_attach로 이어받음) */
  floatPane: (tabId: string, paneId: string) => void;
  closePane: (tabId: string, paneId: string) => void;
  setActivePane: (tabId: string, paneId: string) => void;
  toggleMaximize: (tabId: string, paneId: string) => void;
  /** 분할 칸 확대 폭 — 1/3·1/2 면 확대 칸 옆에 나머지 칸을 나란히 둔다(PaneTreeRoot). 모아보기 셀 확대와 같은 선택지고,
   *  고른 폭은 다음 확대(아이콘 클릭·우클릭 메뉴)에도 그대로 쓴다. localStorage 영속(창마다 시작 시 읽는다). */
  paneZoomWidth: ZoomWidth;
  /** 이 칸을 그 폭으로 확대한다 — 이미 확대 중이면 폭만 바뀐다. */
  zoomPane: (tabId: string, paneId: string, width: ZoomWidth) => void;
  setRatio: (tabId: string, splitId: string, ratio: number) => void;
  setPaneStatus: (paneId: string, status: PaneStatus) => void;
  /** 리프 패널의 내용을 터미널↔브라우저로 전환 */
  setPaneContent: (tabId: string, paneId: string, content: PaneKind) => void;
  /** 분할 divider 드래그 중 여부 — 브라우저 웹뷰 jank 차단용(전이 상태) */
  draggingSplit: boolean;
  setDraggingSplit: (v: boolean) => void;
}

// 터미널 탭 구성을 localStorage에 영속화한다 — 앱 재시작 시 같은 탭/분할 레이아웃으로
// 복구한다. PTY는 재시작 시 죽으므로 스크롤백·실행 중 프로세스는 복구하지 못하고,
// 탭/레이아웃/제목만 되살려 새 셸을 같은 모양으로 다시 띄운다.
const PERSIST_KEY = "gp:terminals";
interface PersistedTerminals {
  terminals: TermTab[];
  activeTab: Record<string, string>;
  dbProjects: string[];
}
function loadPersistedTerminals(): PersistedTerminals {
  try {
    const raw = localStorage.getItem(PERSIST_KEY);
    if (raw) {
      const p = JSON.parse(raw) as Partial<PersistedTerminals>;
      const terminals = Array.isArray(p.terminals) ? p.terminals : [];
      return {
        // 구버전 레이아웃(content 없는 리프)을 terminal로 마이그레이션
        terminals: terminals.map((t) => ({
          ...t,
          layout: migrateLeafContent(t.layout),
        })),
        activeTab:
          p.activeTab && typeof p.activeTab === "object" ? p.activeTab : {},
        dbProjects: Array.isArray(p.dbProjects) ? p.dbProjects : [],
      };
    }
  } catch {
    /* 손상된 데이터는 빈 상태로 무시 */
  }
  return { terminals: [], activeTab: {}, dbProjects: [] };
}

const persisted =
  ROLE === "float"
    ? { terminals: [], activeTab: {}, dbProjects: [] }
    : loadPersistedTerminals();

export const useTerminals = create<TerminalsState>((set, get) => ({
  terminals: persisted.terminals,
  activeTab: persisted.activeTab,
  paneStatus: {},
  dbProjects: persisted.dbProjects,
  draggingSplit: false,
  setDraggingSplit: (v) => set({ draggingSplit: v }),

  openDbTab: (projectId) =>
    set((s) => ({
      dbProjects: s.dbProjects.includes(projectId)
        ? s.dbProjects
        : [...s.dbProjects, projectId],
      activeTab: { ...s.activeTab, [projectId]: "db" },
    })),

  closeDbTab: (projectId) =>
    set((s) => ({
      dbProjects: s.dbProjects.filter((p) => p !== projectId),
      activeTab: {
        ...s.activeTab,
        [projectId]:
          s.activeTab[projectId] === "db" ? "viewer" : s.activeTab[projectId],
      },
    })),

  openTerminal: (projectId, ids) => {
    const tabId = ids?.tabId ?? crypto.randomUUID();
    const paneId = ids?.paneId ?? crypto.randomUUID();
    if (ROLE === "mirror") {
      sendTerminalsCmd({ op: "openTerminal", projectId, tabId, paneId, home: ids?.home, ssh: ids?.ssh });
      return { tabId, paneId }; // 호출부는 이 id로 selected에 넣는다 — 같은 id가 storage로 돌아온다
    }
    const n = get().terminals.filter((t) => t.projectId === projectId).length + 1;
    set((s) => ({
      terminals: [
        ...s.terminals,
        {
          id: tabId,
          projectId,
          title: ids?.ssh
            ? ids.ssh.label
            : ids?.home
              ? currentMessages().stores.terminals.homeTitle
              : currentMessages().stores.terminals.defaultTitle(n),
          layout: { kind: "leaf", paneId, content: "terminal" },
          activePaneId: paneId,
          maximizedPaneId: null,
          ...(ids?.home ? { home: true } : {}),
          ...(ids?.ssh ? { ssh: ids.ssh } : {}),
        },
      ],
      activeTab: { ...s.activeTab, [projectId]: tabId },
      paneStatus: { ...s.paneStatus, [paneId]: "live" },
    }));
    return { tabId, paneId };
  },

  closeTab: (tabId) => {
    const tab = get().terminals.find((t) => t.id === tabId);
    if (tab) collectPanes(tab.layout).forEach((p) => dropPane(p));
    set((s) => {
      const activeTab = { ...s.activeTab };
      if (tab && activeTab[tab.projectId] === tabId) {
        // 활성 터미널 탭을 닫으면 왼쪽(이전) 터미널 탭으로 순차 포커스 이동한다 — 없으면 오른쪽
        // 이웃, 남은 터미널이 없으면 viewer로. (s.terminals는 아직 닫는 탭을 포함한 상태)
        const sibs = s.terminals.filter((t) => t.projectId === tab.projectId);
        const idx = sibs.findIndex((t) => t.id === tabId);
        const next = sibs[idx - 1] ?? sibs[idx + 1] ?? null;
        activeTab[tab.projectId] = next ? next.id : "viewer";
      }
      const paneStatus = { ...s.paneStatus };
      if (tab) collectPanes(tab.layout).forEach((p) => delete paneStatus[p]);
      return {
        terminals: s.terminals.filter((t) => t.id !== tabId),
        activeTab,
        paneStatus,
      };
    });
  },

  closeProjectTerminals: (projectId) => {
    const tabs = get().terminals.filter((t) => t.projectId === projectId);
    tabs.forEach((t) => collectPanes(t.layout).forEach((p) => dropPane(p)));
    set((s) => {
      const activeTab = { ...s.activeTab };
      delete activeTab[projectId];
      const paneStatus = { ...s.paneStatus };
      tabs.forEach((t) =>
        collectPanes(t.layout).forEach((p) => delete paneStatus[p]),
      );
      return {
        terminals: s.terminals.filter((t) => t.projectId !== projectId),
        activeTab,
        paneStatus,
      };
    });
  },

  setActiveTab: (projectId, tab) =>
    set((s) => ({ activeTab: { ...s.activeTab, [projectId]: tab } })),

  splitPane: (tabId, paneId, dir, newFirst, content = "terminal") => {
    const newPaneId = crypto.randomUUID();
    set((s) => ({
      terminals: s.terminals.map((t) =>
        t.id === tabId
          ? {
              ...t,
              layout: splitAt(
                t.layout,
                paneId,
                dir,
                { kind: "leaf", paneId: newPaneId, content },
                newFirst,
              ),
              activePaneId: newPaneId,
              maximizedPaneId: null,
            }
          : t,
      ),
      paneStatus: { ...s.paneStatus, [newPaneId]: "live" },
    }));
    return newPaneId;
  },

  splitGrid: (tabId, paneId, count) => {
    const tab = get().terminals.find((t) => t.id === tabId);
    if (!tab) return;
    const cols = count >= 8 ? 4 : 2; // 2→2×1, 4→2×2, 8→4×2
    // 우클릭한 그 패널만 N분할한다. 첫 칸은 기존 터미널(paneId/PTY 유지), 나머지는 새 패널.
    // 대상 리프만 그리드로 교체하므로 탭의 다른 패널은 보존되고, 분할된 칸에서 다시 분할하면
    // 그 칸이 또 N분할된다(중첩).
    const ids = [paneId];
    for (let i = 1; i < count; i++) ids.push(crypto.randomUUID());
    const layout = replaceLeaf(tab.layout, paneId, buildGrid(ids, cols));
    set((s) => {
      const paneStatus = { ...s.paneStatus };
      ids.forEach((id) => {
        paneStatus[id] = "live";
      });
      return {
        terminals: s.terminals.map((t) =>
          t.id === tabId
            ? { ...t, layout, activePaneId: paneId, maximizedPaneId: null }
            : t,
        ),
        paneStatus,
      };
    });
  },

  floatPane: (tabId, paneId) => {
    if (ROLE === "mirror")
      return sendTerminalsCmd({ op: "floatPane", tabId, paneId });
    const tab = get().terminals.find((t) => t.id === tabId);
    if (!tab) return;
    // PTY는 살린 채 메인 창의 xterm만 정리하고 트리에서 패널을 뺀다(closePane과 달리 term_close 안 함).
    detachTerminalKeepPty(paneId);
    const layout = removePane(tab.layout, paneId);
    set((s) => {
      const paneStatus = { ...s.paneStatus };
      delete paneStatus[paneId];
      if (layout === null) {
        // 패널이 이 하나뿐이던 탭 → 탭 제거 + Viewer로 전환
        const activeTab = { ...s.activeTab };
        if (activeTab[tab.projectId] === tabId) activeTab[tab.projectId] = "viewer";
        return {
          terminals: s.terminals.filter((t) => t.id !== tabId),
          activeTab,
          paneStatus,
        };
      }
      const remaining = collectPanes(layout);
      return {
        terminals: s.terminals.map((t) =>
          t.id === tabId
            ? {
                ...t,
                layout,
                activePaneId: remaining.includes(t.activePaneId)
                  ? t.activePaneId
                  : remaining[remaining.length - 1],
                maximizedPaneId:
                  t.maximizedPaneId && remaining.includes(t.maximizedPaneId)
                    ? t.maximizedPaneId
                    : null,
              }
            : t,
        ),
        paneStatus,
      };
    });
    // 별도 OS 창을 띄운다 — 새 창이 term_attach로 살아있는 PTY 출력을 이어받는다.
    openFloatingWindow(paneId, tab.projectId);
  },

  setPaneContent: (tabId, paneId, content) =>
    set((s) => ({
      terminals: s.terminals.map((t) =>
        t.id === tabId
          ? { ...t, layout: setContentAt(t.layout, paneId, content) }
          : t,
      ),
    })),

  closePane: (tabId, paneId) => {
    if (ROLE === "mirror")
      return sendTerminalsCmd({ op: "closePane", tabId, paneId });
    dropPane(paneId);
    const tab = get().terminals.find((t) => t.id === tabId);
    if (!tab) return;
    const layout = removePane(tab.layout, paneId);
    if (layout === null) {
      get().closeTab(tabId);
      return;
    }
    const remaining = collectPanes(layout);
    set((s) => {
      const paneStatus = { ...s.paneStatus };
      delete paneStatus[paneId];
      return {
        terminals: s.terminals.map((t) =>
          t.id === tabId
            ? {
                ...t,
                layout,
                activePaneId: remaining.includes(t.activePaneId)
                  ? t.activePaneId
                  : remaining[remaining.length - 1],
                maximizedPaneId:
                  t.maximizedPaneId && remaining.includes(t.maximizedPaneId)
                    ? t.maximizedPaneId
                    : null,
              }
            : t,
        ),
        paneStatus,
      };
    });
  },

  setActivePane: (tabId, paneId) =>
    set((s) => ({
      terminals: s.terminals.map((t) =>
        t.id === tabId ? { ...t, activePaneId: paneId } : t,
      ),
    })),

  toggleMaximize: (tabId, paneId) =>
    set((s) => ({
      terminals: s.terminals.map((t) =>
        t.id === tabId
          ? {
              ...t,
              maximizedPaneId: t.maximizedPaneId === paneId ? null : paneId,
            }
          : t,
      ),
    })),

  paneZoomWidth: readZoomWidth(PANE_ZOOM_WIDTH_KEY),
  zoomPane: (tabId, paneId, width) => {
    localStorage.setItem(PANE_ZOOM_WIDTH_KEY, width);
    set((s) => ({
      paneZoomWidth: width,
      terminals: s.terminals.map((t) => (t.id === tabId ? { ...t, maximizedPaneId: paneId } : t)),
    }));
  },

  setRatio: (tabId, splitId, ratio) =>
    set((s) => ({
      terminals: s.terminals.map((t) =>
        t.id === tabId ? { ...t, layout: setRatioAt(t.layout, splitId, ratio) } : t,
      ),
    })),

  setPaneStatus: (paneId, status) =>
    set((s) => ({ paneStatus: { ...s.paneStatus, [paneId]: status } })),
}));

// 셸 종료(term://exit) → 해당 패널을 exited로 표시 (모듈 로드 시 1회 구독)
onTermExit((id) => useTerminals.getState().setPaneStatus(id, "exited"));

// 탭/레이아웃이 바뀔 때마다 localStorage에 저장 — 다음 실행에서 복구한다.
// **메인 창만** 저장한다(보조 창이 스테일 스냅샷으로 메인 탭을 덮어쓰지 않게).
if (ROLE === "main")
  useTerminals.subscribe((s) => {
    try {
      localStorage.setItem(
        PERSIST_KEY,
        JSON.stringify({
          terminals: s.terminals,
          activeTab: s.activeTab,
          dbProjects: s.dbProjects,
        }),
      );
    } catch {
      /* localStorage 불가 환경 무시 */
    }
  });

// 보조 창(모아보기·플로팅)이 보낸 변경 명령을 메인이 대신 실행한다 — 스토어를 저장하는 창이
// 메인 하나뿐이라, 변경도 메인이 해야 결과가 영속되고 다른 창에 storage로 퍼진다.
if (ROLE === "main")
  void listen<TerminalsCmd>("terminals://cmd", ({ payload: c }) => {
    const ts = useTerminals.getState();
    if (c.op === "openTerminal")
      ts.openTerminal(c.projectId, { tabId: c.tabId, paneId: c.paneId, home: c.home, ssh: c.ssh });
    else if (c.op === "closePane") ts.closePane(c.tabId, c.paneId);
    else if (c.op === "floatPane") ts.floatPane(c.tabId, c.paneId);
  });

// 보조 창(mirror)은 메인이 저장한 내용을 따라간다 — storage 이벤트는 **다른 창**에서만 발화하므로
// 메인이 터미널을 새로 열거나 닫으면 모아보기 그리드에도 반영된다(단방향: 메인 → 보조 창).
if (ROLE === "mirror")
  window.addEventListener("storage", (e) => {
    if (e.key !== PERSIST_KEY || !e.newValue) return;
    try {
      const p = JSON.parse(e.newValue) as Partial<PersistedTerminals>;
      if (!Array.isArray(p.terminals)) return;
      useTerminals.setState({
        terminals: p.terminals.map((t) => ({ ...t, layout: migrateLeafContent(t.layout) })),
        activeTab: p.activeTab && typeof p.activeTab === "object" ? p.activeTab : {},
      });
    } catch {
      /* 손상된 값 무시 */
    }
  });
