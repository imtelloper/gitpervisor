import {
  Globe,
  Maximize2,
  Minimize2,
  SplitSquareHorizontal,
  SplitSquareVertical,
  Terminal as TerminalIcon,
  X,
} from "lucide-react";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { splitPaneWith, useStartAgent } from "../../lib/agent-launch";
import { useBrowsers } from "../../stores/browser";
import { useOccludesWebview } from "../../stores/occlusion";
import { collectPanes, type PaneKind, useTerminals } from "../../stores/terminals";
import { useDelayedClose, ZoomWidthMenu } from "./ZoomWidthMenu";

/**
 * 패널 컨트롤 버튼들 — 웹↔터미널 전환 / 우·하 분할 / 최대화 / 닫기.
 * 터미널 패널은 떠다니는 호버 오버레이로, 브라우저 패널은 주소창 바 안에 넣어 재사용한다.
 */
export function PaneControls({
  tabId,
  paneId,
  content,
}: {
  tabId: string;
  paneId: string;
  content: PaneKind;
}) {
  const msg = useMessages();
  // 분할로 새로 뜨는 터미널은 설정 "새 터미널 시작"을 따른다(lib/agent-launch.ts). 웹→터미널 전환은
  // 따르지 않는다 — 같은 paneId의 살아 있는 PTY를 다시 붙이는 경우라 예약이 소비되지 않고 남는다.
  const agent = useStartAgent();
  const setPaneContent = useTerminals((s) => s.setPaneContent);
  const closePane = useTerminals((s) => s.closePane);
  const toggleMaximize = useTerminals((s) => s.toggleMaximize);
  const ensurePane = useBrowsers((s) => s.ensurePane);
  const projectId = useTerminals(
    (s) => s.terminals.find((t) => t.id === tabId)?.projectId ?? "",
  );
  // 확대 — 모아보기 셀과 같은 꼴(사용자 요청 2026-11-25): 아이콘 클릭은 지난번 폭으로 확대/복원, 아이콘에 올리면
  // 폭(1/3·1/2·전체)을 고르는 팝오버. 칸이 하나뿐이면 고를 폭이 없어 팝오버를 열지 않는다.
  const zoomed = useTerminals((s) => s.terminals.find((t) => t.id === tabId)?.maximizedPaneId === paneId);
  const multi = useTerminals((s) => {
    const t = s.terminals.find((x) => x.id === tabId);
    return !!t && collectPanes(t.layout).length > 1;
  });
  const zoomWidth = useTerminals((s) => s.paneZoomWidth);
  const zoomPane = useTerminals((s) => s.zoomPane);
  const [zoomMenu, setZoomMenu] = useState<{ right: number; top: number } | null>(null);
  const { hold: holdZoomMenu, schedule: scheduleZoomMenuClose } = useDelayedClose(() => setZoomMenu(null));
  // 이웃 브라우저 칸의 네이티브 webview 가 팝오버를 덮는다 — 열린 동안 숨긴다(모아보기와 같다).
  useOccludesWebview(!!zoomMenu);

  const toggleType = () => {
    if (content === "terminal") {
      ensurePane(paneId, projectId);
      setPaneContent(tabId, paneId, "browser");
    } else {
      // 웹→터미널: 웹뷰 정리는 BrowserPane 언마운트가 처리(참조 사라짐→dispose)
      setPaneContent(tabId, paneId, "terminal");
    }
  };

  return (
    <div className="flex shrink-0 items-center gap-0.5">
      <TBtn
        title={
          content === "terminal"
            ? msg.git.paneControls.switchToWeb
            : msg.git.paneControls.switchToTerminal
        }
        onClick={toggleType}
      >
        {content === "terminal" ? <Globe size={13} /> : <TerminalIcon size={13} />}
      </TBtn>
      <TBtn
        title={msg.git.paneMenu.splitRight}
        onClick={() => splitPaneWith(tabId, paneId, "row", false, agent)}
      >
        <SplitSquareHorizontal size={13} />
      </TBtn>
      <TBtn
        title={msg.git.paneMenu.splitDown}
        onClick={() => splitPaneWith(tabId, paneId, "col", false, agent)}
      >
        <SplitSquareVertical size={13} />
      </TBtn>
      {/* hover 는 래퍼 span 이 받는다 — 버튼→팝오버로 건너가는 공백의 leave 를 유예해야 한다(모아보기 확대 아이콘과 같다). */}
      <span
        className="flex shrink-0"
        onMouseEnter={(e) => {
          if (!multi) return;
          holdZoomMenu();
          const r = e.currentTarget.getBoundingClientRect();
          setZoomMenu({ right: window.innerWidth - r.right, top: r.bottom + 4 });
        }}
        onMouseLeave={scheduleZoomMenuClose}
      >
        <TBtn
          title={msg.git.paneControls.maximizeRestore}
          onClick={() => {
            setZoomMenu(null);
            toggleMaximize(tabId, paneId);
          }}
        >
          {zoomed ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
        </TBtn>
      </span>
      {zoomMenu && multi && (
        <ZoomWidthMenu
          right={zoomMenu.right}
          top={zoomMenu.top}
          active={zoomed ? zoomWidth : null}
          onPick={(width) => {
            zoomPane(tabId, paneId, width);
            setZoomMenu(null);
          }}
          onMouseEnter={holdZoomMenu}
          onMouseLeave={scheduleZoomMenuClose}
        />
      )}
      <TBtn title={msg.git.paneMenu.closePane} danger onClick={() => closePane(tabId, paneId)}>
        <X size={13} />
      </TBtn>
    </div>
  );
}

function TBtn({
  title,
  danger,
  onClick,
  children,
}: {
  title: string;
  danger?: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      title={title}
      onClick={(e) => {
        e.stopPropagation();
        onClick();
      }}
      className={`rounded p-1 text-fg-dim hover:bg-raised ${
        danger ? "hover:text-danger" : "hover:text-fg"
      }`}
    >
      {children}
    </button>
  );
}
