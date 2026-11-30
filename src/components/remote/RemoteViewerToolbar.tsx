// 뷰어 창 위쪽 줄(DOCS/remote-desktop-design.md §5.4·§6.8) — 누구에게 · 어떤 권한으로 · 어떤 경로로 붙어 있는지와
// 모니터 선택 · 일시정지 · 끊기. 창 테두리는 OS 것을 쓰므로(창 플러그인 권한을 하나도 받지 않는다) 여기에 창 버튼은 없다.
import { Monitor, Pause, Play } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import type { RemoteViewerSessionView } from "../../lib/remote-viewer-session";

const remoteViewerChipCls = "shrink-0 rounded border px-1.5 py-0.5 text-[11px] capitalize";
const remoteViewerToolBtnCls =
  "flex shrink-0 items-center gap-1 rounded border border-edge px-2 py-0.5 text-[11px] text-fg-muted hover:bg-raised hover:text-fg";

export function RemoteViewerToolbar({
  hostName,
  view,
  userPaused,
  onTogglePause,
  onToggleHangul,
  onSelectDisplay,
  onDisconnect,
}: {
  hostName: string;
  view: RemoteViewerSessionView;
  userPaused: boolean;
  onTogglePause: () => void;
  /** 입력이 나갈 때(제어 · 접속 중 · 일시정지 아님)만 준다 — 없으면 버튼을 그리지 않는다. */
  onToggleHangul?: () => void;
  onSelectDisplay: (displayId: number) => void;
  onDisconnect: () => void;
}) {
  const msg = useMessages();
  const t = msg.remote.viewer;
  const link = view.link;
  return (
    <header className="flex h-9 shrink-0 select-none items-center gap-2 border-b border-edge bg-panel px-3 text-[12px] text-fg">
      <span className="min-w-0 truncate font-semibold">{hostName}</span>
      {link.phase === "connected" && (
        <>
          <span
            data-gpv="remote-viewer-permission"
            data-permission={link.permission}
            title={t.permissionTitle(link.permission)}
            className={`${remoteViewerChipCls} ${
              link.permission === "control" ? "border-warn/40 text-warn" : "border-edge text-fg-muted"
            }`}
          >
            {t.permission(link.permission)}
          </span>
          <span
            data-gpv="remote-viewer-path"
            data-path={view.path?.path ?? ""}
            title={view.path ? t.pathTitle(view.path.path) : undefined}
            className="shrink-0 font-mono text-[11px] tabular-nums text-fg-dim"
          >
            {view.path ? t.pathLine(view.path.path, view.path.rttMs) : t.pathUnknown}
          </span>
        </>
      )}
      <div className="min-w-0 flex-1" />
      {link.phase === "connected" && (
        <>
          {link.displays.length > 0 && (
            <label className="flex shrink-0 items-center gap-1 text-fg-dim" title={t.displayLabel}>
              <Monitor size={13} aria-hidden />
              <select
                data-gpv="remote-viewer-display-select"
                aria-label={t.displayLabel}
                disabled={link.displays.length < 2}
                value={view.displayId ?? link.displays.find((d) => d.primary)?.id ?? link.displays[0].id}
                onChange={(e) => onSelectDisplay(Number(e.target.value))}
                className="rounded border border-edge bg-base px-1 py-0.5 text-[11px] text-fg outline-none focus:border-accent disabled:opacity-60"
              >
                {link.displays.map((display, index) => (
                  <option key={display.id} value={display.id}>
                    {t.displayOption(index + 1, display)}
                  </option>
                ))}
              </select>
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
              {t.hangulToggle}
            </button>
          )}
          <button
            data-gpv="remote-viewer-pause"
            aria-pressed={userPaused}
            title={userPaused ? t.resumeTitle : t.pauseTitle}
            onClick={onTogglePause}
            className={remoteViewerToolBtnCls}
          >
            {userPaused ? <Play size={12} aria-hidden /> : <Pause size={12} aria-hidden />}
            {userPaused ? t.resume : t.pause}
          </button>
        </>
      )}
      {link.phase !== "disconnected" && (
        <button
          data-gpv="remote-viewer-disconnect"
          onClick={onDisconnect}
          className="shrink-0 rounded border border-danger/40 px-2 py-0.5 text-[11px] text-danger hover:bg-danger/10"
        >
          {t.disconnect}
        </button>
      )}
    </header>
  );
}
