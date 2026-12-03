// MCP 쓰기 도구의 터미널 열기·닫기(DOCS/agent-worktree-orchestration-design.md §4.3). Rust(mcp_terminal_tools.rs)가
// id 를 정해 메인 창에 보내고 `state.terminals` 에 그 id 가 나타나기를 기다린다 — 여기서 사람이 메뉴로 여는 것과 같은
// 경로로 연다. 메인 창만 듣는다: Tauri 는 `emitTo("main")` 이벤트도 다른 창의 `listen()` 에 전달하므로(stores/terminals.ts
// 의 WindowRole 주석), 모아보기·분리 창이 같이 들으면 터미널이 창 수만큼 생긴다.
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useRef } from "react";

import { currentMessages } from "../i18n/ui-language";
import { useProjects, useSettings } from "../queries";
import { collectPanes, terminalLabel, useTerminals } from "../stores/terminals";
import { useUi } from "../stores/ui";
import { agentOf, openTerminalWithPaneId } from "./agent-launch";
import { errorMessage } from "./ipc";
import { createTerminal } from "./terminal";

interface McpOpenTerminal {
  projectId: string;
  paneId: string;
  agent: string | null;
}

interface McpCloseTerminal {
  paneId: string;
}

const IS_MAIN_WINDOW = (() => {
  try {
    return getCurrentWebviewWindow().label === "main";
  } catch {
    return false; // Tauri 밖(vite 단독) — 보낼 Rust 가 없다
  }
})();

function openFromMcp(e: McpOpenTerminal, fontSize: number, projectName: string): void {
  const msg = currentMessages().lib.mcpTerminal;
  const prevTab = useTerminals.getState().activeTab[e.projectId];
  openTerminalWithPaneId(e.projectId, e.paneId, agentOf(e.agent), (tabId) => {
    const ts = useTerminals.getState();
    useTerminals.setState({
      terminals: ts.terminals.map((t) => (t.id === tabId ? { ...t, title: msg.tabTitle(t.title) } : t)),
    });
    // 화면을 뺏지 않는다 — 지금 보고 있는 프로젝트면 원래 탭을 그대로 둔다. 다른 프로젝트면 나중에 가 봤을 때 새 탭이 보이게 둔다.
    if (useUi.getState().selectedProjectId === e.projectId) ts.setActiveTab(e.projectId, prevTab ?? "viewer");
    // 탭이 화면에 없으면 pane 이 마운트되지 않아 PTY 가 뜨지 않는다 — Rust 는 PTY 가 생기기를 기다리므로 여기서 띄운다.
    // 나중에 탭을 열면 TerminalPane 이 이 인스턴스를 그대로 붙인다(createTerminal 은 id 로 멱등).
    createTerminal({ id: e.paneId, projectId: e.projectId, fontSize, label: terminalLabel(e.paneId) }).catch((err: unknown) =>
      useUi.getState().pushToast("error", errorMessage(err)),
    );
    useUi.getState().pushToast("info", msg.openedToast(projectName));
  });
}

function closeFromMcp(e: McpCloseTerminal): void {
  const ts = useTerminals.getState();
  const tab = ts.terminals.find((t) => collectPanes(t.layout).includes(e.paneId));
  // 탭에 없으면(분리 창으로 옮겨진 칸) 닫지 못한다 — Rust 가 5초 뒤 그 사실을 모델에게 돌려준다.
  if (tab) ts.closePane(tab.id, e.paneId);
}

/** 메인 창에서 한 번 마운트한다(App). */
export function useMcpTerminalEvents(): void {
  const fontSize = useSettings().data?.terminalFontSize ?? 13;
  const projects = useProjects().data;
  const latest = useRef({ fontSize, projects });
  latest.current = { fontSize, projects };
  useEffect(() => {
    if (!IS_MAIN_WINDOW) return;
    const offs = [
      listen<McpOpenTerminal>("mcp://open-terminal", ({ payload }) => {
        const { fontSize: size, projects: list } = latest.current;
        const name = list?.find((p) => p.id === payload.projectId)?.name ?? payload.projectId;
        openFromMcp(payload, size, name);
      }),
      listen<McpCloseTerminal>("mcp://close-terminal", ({ payload }) => closeFromMcp(payload)),
    ];
    return () => {
      // 해제 실패는 창이 사라지는 중뿐이다 — 리스너도 같이 사라진다.
      for (const off of offs) void off.then((f) => f()).catch(() => {});
    };
  }, []);
}
