// 원격 제어 화면 — 접속하면 탭이 붙는 창(라벨 "remote-viewer-<n>", DOCS/remote-desktop-design.md §9.3 D-U5). 접속 하나 = 탭 하나,
// 탭을 우클릭해 새 창으로 띄울 수 있다(접속은 끊기지 않는다).
//
// **이 창은 허용 목록의 `remote_viewer_*` 커맨드만 부를 수 있다**(그 밖은 Rust 가 거절한다 — 디코더 결함으로 이 창의
// 스크립트 실행을 얻은 호스트가 앱 전체를 쓰지 못하게). 그래서 이 파일과 여기서 import 하는 것은 일반 커맨드 ·
// 플러그인 API · 쿼리 캐시 · 다른 스토어를 하나도 쓰지 않는다. 언어와 테마도 `remote_viewer_bootstrap` 한 번으로 받는다.
import { useCallback, useEffect, useState } from "react";

import { applyLocale, useMessages } from "../../i18n/ui-language";
import {
  errorMessage,
  ipc,
  type RemoteViewerBootstrap,
  type RemoteViewerTab,
  type RemoteViewerWindowEvent,
} from "../../lib/ipc";
import {
  focusRemoteViewerTab,
  removeRemoteViewerTab,
  remoteViewerTabMenuItems,
  remoteViewerTabsFromAttach,
  selectRemoteViewerTab,
  type RemoteViewerTabsState,
} from "../../lib/remote-viewer-tabs";
import { WindowControls } from "../WindowControls";
import { closeRemoteViewerWindow, enqueueRemoteViewerCommand } from "./remote-viewer-commands";
import { RemoteViewerSession } from "./RemoteViewerSession";
import { RemoteViewerViewWindow } from "./RemoteViewerViewWindow";
import { RemoteViewerTabBar, type RemoteViewerTabSummary } from "./RemoteViewerToolbar";

export type RemoteViewerBoot =
  | { ok: true; view: false; bootstrap: RemoteViewerBootstrap; tabs: RemoteViewerTab[] }
  /** 보조 화면 창(모니터를 새 창으로) — 탭 창의 붙기(attach)를 하지 않는다. 무엇을 볼지는 그 창이 붙을 때 Rust 가 정한다. */
  | { ok: true; view: true; bootstrap: RemoteViewerBootstrap }
  | { ok: false; error: string };

// 창 알림은 React 가 뜨기 전에도 온다(붙자마자 메인 창이 새 탭을 열 수 있다) — 듣는 쪽이 없는 동안은 쌓아 둔다.
let remoteViewerWindowEventListener: ((event: RemoteViewerWindowEvent) => void) | null = null;
const remoteViewerWindowEventBacklog: RemoteViewerWindowEvent[] = [];

function deliverRemoteViewerWindowEvent(event: RemoteViewerWindowEvent): void {
  if (remoteViewerWindowEventListener) remoteViewerWindowEventListener(event);
  else remoteViewerWindowEventBacklog.push(event);
}

function listenRemoteViewerWindowEvents(listener: (event: RemoteViewerWindowEvent) => void): () => void {
  remoteViewerWindowEventListener = listener;
  for (const event of remoteViewerWindowEventBacklog.splice(0)) listener(event);
  return () => {
    if (remoteViewerWindowEventListener === listener) remoteViewerWindowEventListener = null;
  };
}

/**
 * 첫 화면 **전에** 한 번 — 언어와 테마를 먼저 맞춰야 영어 사용자가 한국어 화면을 한 프레임 보지 않는다. 던지지 않는다.
 * 창에 붙기(attach)도 여기서 한 번만 한다 — 붙기는 이 창 몫의 Channel 큐를 비우므로, StrictMode 의 두 번째 마운트가 다시 붙으면
 * 그 사이에 건 접속의 메시지를 지운다.
 */
export async function loadRemoteViewerBootstrap(): Promise<RemoteViewerBoot> {
  try {
    const bootstrap = await ipc.remoteViewerBootstrap();
    applyLocale(bootstrap.uiLanguage);
    document.documentElement.dataset.theme = bootstrap.theme;
    if (new URLSearchParams(window.location.search).has("remoteView")) return { ok: true, view: true, bootstrap };
    const tabs = await ipc.remoteViewerWindowAttach(deliverRemoteViewerWindowEvent);
    return { ok: true, view: false, bootstrap, tabs };
  } catch (e) {
    return { ok: false, error: errorMessage(e) };
  }
}

const remoteViewerCardBtnCls = "shrink-0 rounded border border-edge px-3 py-1.5 text-[12px] hover:bg-raised";

export function RemoteViewerWindow({ boot }: { boot: RemoteViewerBoot }) {
  const msg = useMessages();
  if (boot.ok && boot.view) return <RemoteViewerViewWindow bootstrap={boot.bootstrap} />;
  if (boot.ok) return <RemoteViewerTabs bootstrap={boot.bootstrap} initialTabs={boot.tabs} />;
  return (
    <div
      data-gpv="remote-viewer-root"
      data-state="bootFailed"
      className="flex h-screen w-screen flex-col bg-base text-[12px] text-fg"
    >
      {/* OS 제목줄이 없는 창이다 — 탭 줄이 없는 이 화면에도 끌기 · 창 버튼은 있어야 한다 */}
      <header data-tauri-drag-region className="flex h-8 shrink-0 select-none items-center justify-end border-b border-edge bg-panel">
        <WindowControls onClose={closeRemoteViewerWindow} />
      </header>
      <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
        <div className="max-w-md break-words text-danger">{msg.remote.viewer.bootstrapFailed(boot.error)}</div>
        <button onClick={closeRemoteViewerWindow} className={remoteViewerCardBtnCls}>
          {msg.remote.viewer.close}
        </button>
      </div>
    </div>
  );
}

interface RemoteViewerTabMenu {
  sessionId: number;
  x: number;
  y: number;
}

function RemoteViewerTabs({ bootstrap, initialTabs }: { bootstrap: RemoteViewerBootstrap; initialTabs: RemoteViewerTab[] }) {
  const msg = useMessages();
  const t = msg.remote.viewer;
  const [state, setState] = useState<RemoteViewerTabsState>(() => remoteViewerTabsFromAttach(initialTabs));
  const [summaries, setSummaries] = useState<Record<number, RemoteViewerTabSummary>>({});
  const [controlsSlot, setControlsSlot] = useState<HTMLDivElement | null>(null);
  const [menu, setMenu] = useState<RemoteViewerTabMenu | null>(null);
  // 탭마다 "복사한 텍스트가 너무 커서 보내지 않았다"의 크기 — 닫거나 다음 알림이 올 때까지 둔다.
  const [clipboardTooLarge, setClipboardTooLarge] = useState<Record<number, number>>({});

  useEffect(() => listenRemoteViewerWindowEvents((event) => {
    switch (event.type) {
      case "focusTab":
        setState((s) => focusRemoteViewerTab(s, event.tab));
        return;
      case "clipboardTooLarge":
        setClipboardTooLarge((all) => ({ ...all, [event.sessionId]: event.bytes }));
        return;
      default:
        void (event satisfies never);
    }
  }), []);

  // 탭이 하나도 없으면 빈 창이다 — 마지막 탭을 닫았거나 옮겼다(붙을 때 받은 목록이 비어 있어도 같다).
  const empty = state.tabs.length === 0;
  useEffect(() => {
    if (empty) closeRemoteViewerWindow();
  }, [empty]);

  const onSummary = useCallback((sessionId: number, summary: RemoteViewerTabSummary) => {
    setSummaries((all) =>
      all[sessionId]?.phase === summary.phase && all[sessionId]?.path === summary.path && all[sessionId]?.files === summary.files
        ? all
        : { ...all, [sessionId]: summary },
    );
  }, []);

  const dismissClipboardTooLarge = useCallback((sessionId: number) => {
    setClipboardTooLarge(({ [sessionId]: _dismissed, ...rest }) => rest);
  }, []);

  const dropTab = useCallback((sessionId: number) => {
    setState((s) => removeRemoteViewerTab(s, sessionId));
    setSummaries(({ [sessionId]: _dropped, ...rest }) => rest);
    dismissClipboardTooLarge(sessionId);
  }, [dismissClipboardTooLarge]);

  const closeTab = useCallback((sessionId: number) => {
    dropTab(sessionId);
    void enqueueRemoteViewerCommand("close_tab", () => ipc.remoteViewerCloseTab(sessionId));
  }, [dropTab]);

  const moveTabToNewWindow = (sessionId: number) => {
    // 성공한 뒤에만 뺀다 — 새 창을 못 만들면 Rust 가 탭을 이 창에 되돌려 둔다
    enqueueRemoteViewerCommand("move_tab_to_new_window", () => ipc.remoteViewerMoveTabToNewWindow(sessionId))
      .then(() => dropTab(sessionId))
      .catch(() => {
        // 실패 사유는 커맨드 줄이 콘솔에 남겼다 — 탭은 그대로 이 창에서 산다
      });
  };

  // 메뉴는 바깥을 누르거나 Esc · 창이 포커스를 잃으면 닫는다.
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", close);
    };
  }, [menu]);

  const menuFiles = menu ? (summaries[menu.sessionId]?.files ?? null) : null;
  const selectedPhase = state.selected === null ? null : (summaries[state.selected]?.phase ?? "connecting");

  return (
    <div
      data-gpv="remote-viewer-root"
      data-state={selectedPhase ?? "empty"}
      data-tab-count={state.tabs.length}
      className="flex h-screen w-screen flex-col bg-base text-fg"
    >
      <RemoteViewerTabBar
        tabs={state.tabs}
        selected={state.selected}
        summaries={summaries}
        controlsSlotRef={setControlsSlot}
        onSelect={(sessionId) => setState((s) => selectRemoteViewerTab(s, sessionId))}
        onCloseTab={closeTab}
        onTabMenu={(sessionId, x, y) => setMenu({ sessionId, x, y })}
        onCloseWindow={closeRemoteViewerWindow}
      />
      {/* 탭마다 접속 · 디코더를 쥔 채 살아 있다 — 보이지 않는 탭은 가리기만 한다(그 탭이 스스로 일시정지를 건다). */}
      {state.tabs.map((tab) => (
        <RemoteViewerSession
          key={tab.sessionId}
          tab={tab}
          bootstrap={bootstrap}
          selected={tab.sessionId === state.selected}
          focusCount={state.focusCounts[tab.sessionId] ?? 0}
          controlsSlot={controlsSlot}
          clipboardTooLargeBytes={clipboardTooLarge[tab.sessionId] ?? null}
          onDismissClipboardTooLarge={dismissClipboardTooLarge}
          onSummary={onSummary}
          onCloseTab={closeTab}
        />
      ))}
      {menu && (
        <div
          role="menu"
          data-gpv="remote-viewer-tab-menu"
          // 메뉴 안을 누른 것은 바깥 누름(위의 닫기)으로 치지 않는다
          onPointerDown={(e) => e.stopPropagation()}
          style={{ left: Math.min(menu.x, window.innerWidth - 200), top: menu.y }}
          className="fixed z-50 min-w-[180px] rounded-md border border-edge bg-panel py-1 text-[12px] text-fg shadow-lg"
        >
          {remoteViewerTabMenuItems(state.tabs.length, menuFiles).map((item) => {
            const filesBlocked = item === "openFiles" && menuFiles !== "ready";
            return (
              <button
                key={item}
                role="menuitem"
                data-gpv={`remote-viewer-tab-menu-${item}`}
                disabled={filesBlocked}
                title={item === "openFiles" && menuFiles ? t.filesTitle(menuFiles) : undefined}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => {
                  setMenu(null);
                  switch (item) {
                    case "openFiles":
                      void enqueueRemoteViewerCommand("open_files", () => ipc.remoteViewerOpenFiles(menu.sessionId));
                      return;
                    case "moveToNewWindow":
                      moveTabToNewWindow(menu.sessionId);
                      return;
                    case "close":
                      closeTab(menu.sessionId);
                      return;
                    default:
                      void (item satisfies never);
                  }
                }}
                className="flex w-full items-center px-3 py-1.5 text-left hover:bg-raised disabled:opacity-50 disabled:hover:bg-transparent"
              >
                {item === "openFiles" ? t.files : item === "moveToNewWindow" ? t.moveTabToNewWindow : t.closeTab}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
