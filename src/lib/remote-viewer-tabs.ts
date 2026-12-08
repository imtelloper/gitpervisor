// 원격 뷰어 창의 탭 목록(DOCS/remote-desktop-design.md §9.3 D-U5) — 접속 하나 = 탭 하나. 화면에 보이는 탭 하나만 입력을 보내고
// 영상을 받는다(숨은 탭은 일시정지). DOM·IPC 를 모르는 순수 함수들.
import type { RemoteViewerTab } from "./ipc";
import type { RemoteViewerFilesAvailability } from "./remote-viewer-session";

export interface RemoteViewerTabsState {
  /** 연 순서 그대로. */
  tabs: RemoteViewerTab[];
  /** 보이는 탭의 sessionId — 탭이 없으면 null. */
  selected: number | null;
  /** 메인 창의 [접속]이 그 탭을 다시 가리킨 횟수 — 탭은 이 값이 바뀔 때 끝난 접속이면 다시 접속한다. */
  focusCounts: Record<number, number>;
}

export function remoteViewerTabsFromAttach(tabs: RemoteViewerTab[]): RemoteViewerTabsState {
  // 새 창은 방금 연(또는 옮겨 온) 탭을 보여 준다 — 붙을 때 받는 목록에서는 마지막 것이다
  return { tabs, selected: tabs[tabs.length - 1]?.sessionId ?? null, focusCounts: {} };
}

/** Rust 의 `focusTab` — 없으면 맨 뒤에 붙이고, 있으면 이름·권한을 새로 받는다. 어느 쪽이든 그 탭을 보인다. */
export function focusRemoteViewerTab(state: RemoteViewerTabsState, tab: RemoteViewerTab): RemoteViewerTabsState {
  const known = state.tabs.some((t) => t.sessionId === tab.sessionId);
  return {
    tabs: known ? state.tabs.map((t) => (t.sessionId === tab.sessionId ? tab : t)) : [...state.tabs, tab],
    selected: tab.sessionId,
    // 처음 붙는 탭은 어차피 접속부터 한다 — 다시 접속 신호는 이미 있던 탭에만
    focusCounts: known
      ? { ...state.focusCounts, [tab.sessionId]: (state.focusCounts[tab.sessionId] ?? 0) + 1 }
      : state.focusCounts,
  };
}

export function selectRemoteViewerTab(state: RemoteViewerTabsState, sessionId: number): RemoteViewerTabsState {
  if (state.selected === sessionId || !state.tabs.some((t) => t.sessionId === sessionId)) return state;
  return { ...state, selected: sessionId };
}

/** 탭을 뺀다(닫기 · 새 창으로 옮기기). 보이던 탭이면 그 오른쪽 탭을, 없으면 왼쪽 탭을 보인다. */
export function removeRemoteViewerTab(state: RemoteViewerTabsState, sessionId: number): RemoteViewerTabsState {
  const at = state.tabs.findIndex((t) => t.sessionId === sessionId);
  if (at < 0) return state;
  const tabs = state.tabs.filter((t) => t.sessionId !== sessionId);
  const { [sessionId]: _removed, ...focusCounts } = state.focusCounts;
  const selected = state.selected === sessionId ? (tabs[Math.min(at, tabs.length - 1)]?.sessionId ?? null) : state.selected;
  return { tabs, selected, focusCounts };
}

/**
 * 그 탭이 지금 호스트에 일시정지를 걸어 둬야 하는가 — 사용자가 멈췄거나, 창이 가려졌거나(최소화), 다른 탭이 보이는 중이다.
 * 숨은 탭을 멈추는 것은 호스트의 캡쳐 · 인코딩을 아끼려는 것이다(다시 보이면 resume 이 새 run 을 키프레임부터 연다).
 */
export function remoteViewerTabPaused(tab: { userPaused: boolean; windowHidden: boolean; selected: boolean }): boolean {
  return tab.userPaused || tab.windowHidden || !tab.selected;
}

/**
 * 탭의 우클릭 메뉴 — 새 창으로 띄우기는 이 창에 탭이 둘 이상일 때만(하나뿐이면 창을 옮기는 것과 같다).
 * 파일은 그 탭이 접속 중일 때만(`files` 가 null 이 아님) — 보기 전용 · 미지원이면 항목은 있되 꺼진다.
 */
export function remoteViewerTabMenuItems(
  tabCount: number,
  files: RemoteViewerFilesAvailability | null,
): ("openFiles" | "moveToNewWindow" | "close")[] {
  const rest = tabCount > 1 ? (["moveToNewWindow", "close"] as const) : (["close"] as const);
  return files === null ? [...rest] : ["openFiles", ...rest];
}
