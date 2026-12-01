// 뷰어 창 위쪽 줄(DOCS/remote-desktop-design.md §5.4·§6.8) — 누구에게 · 어떤 권한으로 · 어떤 경로로 붙어 있는지와
// 모니터 선택 · 일시정지 · 끊기, 그리고 창 제목줄 몫(끌기 · 창 버튼). OS 제목줄은 끈다 — 흰 OS 제목줄이 어두운 앱과 따로 놀았다
// (2026-12-01 사용자). 이 창이 받는 창 권한은 자기 창 끌기 · 최소화 · 최대화뿐이다(capabilities/remote-viewer.json).
import { ChevronDown, Eye, Languages, Monitor, MousePointer2, Pause, Play, ScreenShare, Unplug } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import type { RemoteConnectionPath } from "../../lib/ipc";
import type { RemoteViewerSessionView } from "../../lib/remote-viewer-session";
import { WindowControls } from "../WindowControls";

const remoteViewerFocusCls = "outline-none focus-visible:ring-1 focus-visible:ring-accent";
const remoteViewerToolBtnBaseCls = `flex h-6 shrink-0 items-center gap-1.5 rounded-md px-2 text-[11px] transition-colors ${remoteViewerFocusCls}`;
const remoteViewerToolBtnCls = `${remoteViewerToolBtnBaseCls} text-fg-muted hover:bg-raised hover:text-fg`;
const remoteViewerDividerCls = "h-4 w-px shrink-0 bg-edge";

function remoteViewerPathDotCls(path: RemoteConnectionPath | undefined): string {
  switch (path) {
    case "direct":
      return "bg-ok";
    case "relayed":
      return "bg-warn";
    case undefined:
      return "animate-pulse bg-fg-dim";
    default: {
      const unreachable: never = path;
      return unreachable;
    }
  }
}

export function RemoteViewerToolbar({
  hostName,
  view,
  userPaused,
  onTogglePause,
  onToggleHangul,
  onSelectDisplay,
  onDisconnect,
  onCloseWindow,
}: {
  hostName: string;
  view: RemoteViewerSessionView;
  userPaused: boolean;
  onTogglePause: () => void;
  /** 입력이 나갈 때(제어 · 접속 중 · 일시정지 아님)만 준다 — 없으면 버튼을 그리지 않는다. */
  onToggleHangul?: () => void;
  onSelectDisplay: (displayId: number) => void;
  onDisconnect: () => void;
  /** 창 닫기(X) — 접속 정리를 거치는 뷰어의 닫기 커맨드. */
  onCloseWindow: () => void;
}) {
  const msg = useMessages();
  const t = msg.remote.viewer;
  const link = view.link;
  return (
    <header data-tauri-drag-region className="flex h-8 shrink-0 select-none items-center gap-2 border-b border-edge bg-panel pl-3 text-[12px] text-fg">
      <div data-tauri-drag-region className="flex min-w-0 items-center gap-2">
        <ScreenShare size={14} className="shrink-0 text-accent" aria-hidden />
        <span className="min-w-0 truncate font-semibold tracking-wide">{hostName}</span>
        {link.phase === "connected" && (
          <>
            <span className={remoteViewerDividerCls} aria-hidden />
            <span
              data-gpv="remote-viewer-permission"
              data-permission={link.permission}
              title={t.permissionTitle(link.permission)}
              className="flex h-5 shrink-0 items-center gap-1 rounded-full bg-raised px-2 text-[11px] capitalize text-fg-muted"
            >
              {link.permission === "control" ? (
                <MousePointer2 size={11} className="text-warn" aria-hidden />
              ) : (
                <Eye size={11} aria-hidden />
              )}
              {t.permission(link.permission)}
            </span>
            <span
              data-gpv="remote-viewer-path"
              data-path={view.path?.path ?? ""}
              title={view.path ? t.pathTitle(view.path.path) : undefined}
              className="flex shrink-0 items-center gap-1.5 font-mono text-[11px] tabular-nums text-fg-muted"
            >
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${remoteViewerPathDotCls(view.path?.path)}`} aria-hidden />
              {view.path ? t.pathLine(view.path.path, view.path.rttMs) : t.pathUnknown}
            </span>
          </>
        )}
      </div>
      <div data-tauri-drag-region className="h-full min-w-0 flex-1" />
      <div data-tauri-drag-region className="flex shrink-0 items-center gap-1">
        {link.phase === "connected" && (
          <>
            {link.displays.length > 0 && (
              <label
                className={`relative mr-1 flex h-6 shrink-0 items-center rounded-md border border-edge bg-base text-fg-muted transition-colors focus-within:border-accent ${
                  link.displays.length > 1 ? "hover:border-fg-dim" : ""
                }`}
                title={t.displayLabel}
              >
                <Monitor size={12} className="pointer-events-none absolute left-2" aria-hidden />
                <select
                  data-gpv="remote-viewer-display-select"
                  aria-label={t.displayLabel}
                  disabled={link.displays.length < 2}
                  value={view.displayId ?? link.displays.find((d) => d.primary)?.id ?? link.displays[0].id}
                  onChange={(e) => onSelectDisplay(Number(e.target.value))}
                  className="h-full cursor-pointer appearance-none bg-transparent pl-6 pr-6 text-[11px] text-fg outline-none disabled:cursor-default disabled:pr-2.5"
                >
                  {link.displays.map((display, index) => (
                    <option key={display.id} value={display.id} className="bg-panel">
                      {t.displayOption(index + 1, display)}
                    </option>
                  ))}
                </select>
                {link.displays.length > 1 && <ChevronDown size={12} className="pointer-events-none absolute right-1.5" aria-hidden />}
              </label>
            )}
            {onToggleHangul && (
              <button
                data-gpv="remote-viewer-hangul"
                title={t.hangulToggleTitle}
                // 포커스를 canvas 에 둔다 — 버튼이 가져가면 canvas blur 가 눌린 키를 전부 떼고, 다음 타자가 원격으로 안 간다
                onMouseDown={(e) => e.preventDefault()}
                onClick={onToggleHangul}
                className={remoteViewerToolBtnCls}
              >
                <Languages size={12} aria-hidden />
                {t.hangulToggle}
              </button>
            )}
            <button
              data-gpv="remote-viewer-pause"
              aria-pressed={userPaused}
              title={userPaused ? t.resumeTitle : t.pauseTitle}
              onClick={onTogglePause}
              className={userPaused ? `${remoteViewerToolBtnBaseCls} bg-accent/15 text-accent hover:bg-accent/25` : remoteViewerToolBtnCls}
            >
              {userPaused ? <Play size={12} aria-hidden /> : <Pause size={12} aria-hidden />}
              {userPaused ? t.resume : t.pause}
            </button>
          </>
        )}
        {link.phase !== "disconnected" && (
          <>
            {link.phase === "connected" && <span className={`mx-1 ${remoteViewerDividerCls}`} aria-hidden />}
            <button
              data-gpv="remote-viewer-disconnect"
              onClick={onDisconnect}
              className={`flex h-6 shrink-0 items-center gap-1.5 rounded-md bg-danger/10 px-2.5 text-[11px] font-medium text-danger transition-colors hover:bg-danger/20 ${remoteViewerFocusCls} focus-visible:ring-danger`}
            >
              <Unplug size={12} aria-hidden />
              {t.disconnect}
            </button>
          </>
        )}
      </div>
      <span className={remoteViewerDividerCls} aria-hidden />
      <WindowControls onClose={onCloseWindow} />
    </header>
  );
}
