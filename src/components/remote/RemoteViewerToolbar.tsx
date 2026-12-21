// 뷰어 창 위쪽 줄(DOCS/remote-desktop-design.md §5.4·§6.8·§9.3) — 왼쪽에 탭(접속 하나 = 탭 하나), 오른쪽에 **보이는 탭**의 권한 ·
// 경로 · 모니터 선택 · 배율 · 스냅샷 · 한/영 · 일시정지 · 끊기, 그리고 창 제목줄 몫(끌기 · 전체 화면 · 창 버튼). OS 제목줄은 끈다 — 흰 OS 제목줄이 어두운 앱과
// 따로 놀았다(2026-12-01 사용자). 높이는 32px 그대로 — 원격 화면 면적이 중요하다. 이 창이 받는 창 권한은 자기 창 끌기 · 최소화 ·
// 최대화 · 전체 화면뿐이다(capabilities/remote-viewer.json).
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Camera, ChevronDown, ClipboardCheck, ClipboardX, Download, Eye, Film, FolderOpen, Keyboard, Languages, Lock, Maximize, Minimize, MousePointer2, Pause, Play, Proportions, RefreshCw, TimerReset, Unplug, X, ZoomIn } from "lucide-react";
import { type Ref, useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, type RemoteConnectionPath, type RemoteScreenProfile, type RemoteViewerTab } from "../../lib/ipc";
import { parseRemoteScreenProfile, REMOTE_SCREEN_PROFILE_H264_FALLBACK_VALUE } from "../../lib/remote-screen-profile";
import { parseRemoteViewerCursorShape, REMOTE_VIEWER_CURSOR_SHAPES, type RemoteViewerCursorShape } from "../../lib/remote-viewer-cursor";
import { REMOTE_VIEWER_SCALE_PERCENTS, type RemoteVideoStats, type RemoteViewerScale } from "../../lib/remote-video-decoder";
import type { RemoteDisplayThumbnailState } from "../../lib/remote-display-thumbnail";
import { isRemoteScreenCodecName } from "../../lib/screen-codec-client";
import {
  remoteViewerDisconnectShown,
  type RemoteViewerDisplayModeChoice,
  type RemoteViewerFilesAvailability,
  type RemoteViewerLinkView,
  type RemoteViewerSessionView,
} from "../../lib/remote-viewer-session";
import { WindowControls } from "../WindowControls";
import { RemoteViewerDisplayPicker } from "./RemoteViewerDisplayPicker";

const remoteViewerFocusCls = "outline-none focus-visible:ring-1 focus-visible:ring-accent";
const remoteViewerToolBtnBaseCls = `flex h-6 shrink-0 items-center gap-1.5 rounded-md px-2 text-[11px] transition-colors ${remoteViewerFocusCls}`;
const remoteViewerToolBtnCls = `${remoteViewerToolBtnBaseCls} text-fg-muted hover:bg-raised hover:text-fg`;
const remoteViewerDividerCls = "h-4 w-px shrink-0 bg-edge";
// 창 폭이 줄면 글자부터 접는다(2026-12-14 사용자) — 2xl 아래는 select 를 아이콘 + ▾ 로(고른 값은 펼치거나 툴팁으로 본다), xl 아래는
// 권한 · 경로 · 끊기 · 다시 시작 같은 버튼 글자를 숨긴다. 탭 줄은 언제나 창 폭이라 화면 폭 기준 접두어로 충분하다.
const remoteViewerSelectBoxBaseCls =
  "relative mr-1 flex h-6 shrink-0 items-center rounded-md border transition-colors focus-within:border-accent hover:border-fg-dim";
const remoteViewerSelectBoxCls = `${remoteViewerSelectBoxBaseCls} border-edge bg-base text-fg-muted`;
// 글자가 흐려지는 [화면] 단계 — 켠 토글과 같은 강조색으로 상자를 칠한다(좁은 창에서 값 글자를 접어도 보인다)
const remoteViewerSelectBoxAccentCls = `${remoteViewerSelectBoxBaseCls} border-accent/50 bg-accent/15 text-accent`;
const remoteViewerSelectCls =
  "h-full cursor-pointer appearance-none bg-transparent pl-6 pr-6 text-[11px] text-fg outline-none max-2xl:w-12 max-2xl:text-transparent";
// select 가 글자를 투명하게 접어도 펼친 목록은 읽혀야 한다 — option 은 select 의 글자색을 물려받는다.
const remoteViewerOptionCls = "bg-panel text-fg";
const remoteViewerNarrowHiddenCls = "max-xl:hidden";

/** 스냅샷 [복사] · [파일로 저장]을 방금 누른 결과 — 잠깐 보인다. */
export type RemoteViewerSnapshotResult = "copied" | "failed" | "saved" | "saveFailed";

/** 탭 줄에 그리는 그 탭의 요약 — 탭 컴포넌트가 올려 준다. */
export interface RemoteViewerTabSummary {
  phase: RemoteViewerLinkView["phase"];
  path: RemoteConnectionPath | null;
  /** 탭 우클릭 메뉴의 [파일] — 접속 중이 아니면 null. */
  files: RemoteViewerFilesAvailability | null;
}

function remoteViewerPathDotCls(path: RemoteConnectionPath | null): string {
  switch (path) {
    case "direct":
      return "bg-ok";
    case "relayed":
      return "bg-warn";
    case null:
      return "animate-pulse bg-fg-dim";
    default: {
      const unreachable: never = path;
      return unreachable;
    }
  }
}

function remoteViewerTabDotCls(summary: RemoteViewerTabSummary | undefined): string {
  if (!summary) return "animate-pulse bg-fg-dim";
  switch (summary.phase) {
    case "connected":
      return remoteViewerPathDotCls(summary.path);
    case "connecting":
    case "awaitingApproval":
      return "animate-pulse bg-fg-dim";
    case "disconnected":
      return "bg-fg-dim";
    default: {
      const unreachable: never = summary.phase;
      return unreachable;
    }
  }
}

const remoteViewerAppWindow = getCurrentWindow();
// 전체 화면에서 탭 줄을 내리기까지 위쪽 가장자리에 머무는 시간 — 원격 화면 맨 위(창 제목줄 · 탭)로 가던 마우스가 스치기만 해서는
// 내려오지 않게. [가정 — 실측 없음]
const REMOTE_VIEWER_FULLSCREEN_REVEAL_MS = 400;

// 단축키는 두지 않는다 — 이 창의 키는 전부 원격 PC 의 것이다(remote_viewer_menu.rs). 전체 화면을 끝내는 길은 위쪽 가장자리로 내린
// 탭 줄의 같은 버튼이다. 창 이벤트 권한이 없어 DOM resize 로 상태를 다시 읽는다(WindowControls 의 최대화 버튼과 같다).
function useRemoteViewerFullscreen(): { fullscreen: boolean; toggle: () => void } {
  const [fullscreen, setFullscreen] = useState(false);
  useEffect(() => {
    const refresh = () =>
      void remoteViewerAppWindow
        .isFullscreen()
        .then(setFullscreen, (e: unknown) => console.warn(`[remote-viewer] is_fullscreen failed: ${errorMessage(e)}`));
    refresh();
    window.addEventListener("resize", refresh);
    return () => window.removeEventListener("resize", refresh);
  }, []);
  const toggle = () =>
    void remoteViewerAppWindow
      .setFullscreen(!fullscreen)
      .then(() => remoteViewerAppWindow.isFullscreen())
      .then(setFullscreen, (e: unknown) => console.warn(`[remote-viewer] set_fullscreen(${!fullscreen}) failed: ${errorMessage(e)}`));
  return { fullscreen, toggle };
}

export function RemoteViewerTabBar({
  tabs,
  selected,
  summaries,
  controlsSlotRef,
  onSelect,
  onCloseTab,
  onTabMenu,
  onCloseWindow,
}: {
  tabs: RemoteViewerTab[];
  selected: number | null;
  summaries: Record<number, RemoteViewerTabSummary>;
  /** 보이는 탭이 자기 조작 버튼을 이 자리에 그린다(portal). */
  controlsSlotRef: Ref<HTMLDivElement>;
  onSelect: (sessionId: number) => void;
  onCloseTab: (sessionId: number) => void;
  onTabMenu: (sessionId: number, x: number, y: number) => void;
  /** 창 닫기(X) — 이 창의 탭(접속)을 전부 끝내는 뷰어의 닫기 커맨드. */
  onCloseWindow: () => void;
}) {
  const msg = useMessages();
  const t = msg.remote.viewer;
  const { fullscreen, toggle: toggleFullscreen } = useRemoteViewerFullscreen();
  // 전체 화면에서 탭 줄이 내려와 있는가 — 전체 화면이 아니면 쓰지 않는다.
  const [revealed, setRevealed] = useState(false);
  const headerRef = useRef<HTMLElement>(null);
  const revealTimerRef = useRef(0);
  useEffect(() => {
    if (!fullscreen) setRevealed(false);
  }, [fullscreen]);
  useEffect(() => () => window.clearTimeout(revealTimerRef.current), []);
  // 모니터 고르기 목록을 펼친 채 마우스가 목록(별도 팝업)으로 가도 탭 줄이 사라지면 안 된다 — 포커스가 안에 있으면 둔다.
  const hideUnlessInUse = () => {
    const header = headerRef.current;
    if (header && !header.matches(":hover") && !header.contains(document.activeElement)) setRevealed(false);
  };
  const hidden = fullscreen && !revealed;
  // 전체 화면에서는 끌기 · 두 번 눌러 최대화를 끈다.
  const drag = fullscreen ? undefined : true;
  return (
    <>
    {hidden && (
      <div
        data-gpv="remote-viewer-fullscreen-edge"
        aria-hidden
        // 이 띠를 누른 것은 원격으로 가지 않는다 — canvas 의 포커스도 빼앗지 않는다.
        onMouseDown={(e) => e.preventDefault()}
        onMouseEnter={() => {
          window.clearTimeout(revealTimerRef.current);
          revealTimerRef.current = window.setTimeout(() => setRevealed(true), REMOTE_VIEWER_FULLSCREEN_REVEAL_MS);
        }}
        onMouseLeave={() => window.clearTimeout(revealTimerRef.current)}
        className="fixed inset-x-0 top-0 z-40 h-0.5"
      />
    )}
    <header
      ref={headerRef}
      data-tauri-drag-region={drag}
      data-gpv="remote-viewer-tab-bar"
      data-fullscreen={fullscreen}
      onMouseLeave={fullscreen ? hideUnlessInUse : undefined}
      onBlur={fullscreen ? () => window.setTimeout(hideUnlessInUse) : undefined}
      className={`${hidden ? "hidden" : "flex"} h-8 shrink-0 select-none items-stretch border-b border-edge bg-panel text-[12px] text-fg ${
        fullscreen ? "fixed inset-x-0 top-0 z-40 shadow-lg" : ""
      }`}
    >
      <div role="tablist" aria-label={t.tabsLabel} className="flex min-w-0 shrink items-stretch overflow-x-auto [scrollbar-width:none]">
        {tabs.map((tab) => {
          const isSelected = tab.sessionId === selected;
          const summary = summaries[tab.sessionId];
          const ended = summary?.phase === "disconnected";
          return (
            <div
              key={tab.sessionId}
              role="tab"
              tabIndex={isSelected ? 0 : -1}
              aria-selected={isSelected}
              data-gpv="remote-viewer-tab"
              data-session-id={tab.sessionId}
              data-selected={isSelected}
              data-state={summary?.phase ?? "connecting"}
              title={tab.hostName}
              // 포커스를 가져가지 않는다 — 원격 PC 에 치던 타자가 탭 줄로 새지 않게(고른 탭의 canvas 가 받는다)
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => onSelect(tab.sessionId)}
              onAuxClick={(e) => {
                if (e.button === 1) onCloseTab(tab.sessionId);
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                onTabMenu(tab.sessionId, e.clientX, e.clientY);
              }}
              className={`group relative flex min-w-[96px] max-w-[220px] shrink cursor-default items-center gap-1.5 border-r border-edge pl-3 pr-1 transition-colors ${remoteViewerFocusCls} ${
                isSelected
                  ? "bg-base text-fg before:absolute before:inset-x-0 before:top-0 before:h-0.5 before:bg-accent"
                  : "text-fg-muted hover:bg-raised hover:text-fg"
              } ${ended ? "opacity-55" : ""}`}
            >
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${remoteViewerTabDotCls(summary)}`} aria-hidden />
              <span className="min-w-0 flex-1 truncate font-medium">{tab.hostName}</span>
              <button
                data-gpv="remote-viewer-tab-close"
                title={t.closeTabTitle(tab.hostName)}
                aria-label={t.closeTabTitle(tab.hostName)}
                tabIndex={-1}
                onMouseDown={(e) => e.preventDefault()}
                onClick={(e) => {
                  e.stopPropagation();
                  onCloseTab(tab.sessionId);
                }}
                className={`flex h-5 w-5 shrink-0 items-center justify-center rounded text-fg-muted hover:bg-raised hover:text-fg ${
                  isSelected ? "" : "opacity-0 group-hover:opacity-100"
                }`}
              >
                <X size={12} aria-hidden />
              </button>
            </div>
          );
        })}
      </div>
      <div data-tauri-drag-region={drag} className="h-full min-w-4 flex-1" />
      <div ref={controlsSlotRef} data-tauri-drag-region={drag} className="flex shrink-0 items-center gap-1 pr-2" />
      <button
        data-gpv="remote-viewer-fullscreen"
        aria-pressed={fullscreen}
        title={fullscreen ? t.fullscreenExitTitle : t.fullscreenEnterTitle}
        aria-label={fullscreen ? t.fullscreenExitTitle : t.fullscreenEnterTitle}
        // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
        onMouseDown={(e) => e.preventDefault()}
        onClick={toggleFullscreen}
        className={`mr-1 self-center ${remoteViewerToolBtnCls}`}
      >
        {fullscreen ? <Minimize size={12} aria-hidden /> : <Maximize size={12} aria-hidden />}
      </button>
      <span className={`self-center ${remoteViewerDividerCls}`} aria-hidden />
      <WindowControls onClose={onCloseWindow} />
    </header>
    </>
  );
}

/** 보이는 탭의 조작 — 그 탭이 탭 줄의 자리에 portal 로 그린다. */
export function RemoteViewerSessionControls({
  view,
  videoStats,
  userPaused,
  onTogglePause,
  screenProfile,
  onScreenRefresh,
  onSecureAttention,
  onToggleHangul,
  scale,
  snapshot,
  cursor,
  clipboardSync,
  files,
  lock,
  displayMode,
  onSelectDisplay,
  displayThumbnails,
  onOpenDisplayWindow,
  reconnectPending,
  onDisconnect,
}: {
  view: RemoteViewerSessionView;
  /** 1초 묶음 측정 — 아직 없으면 null. */
  videoStats: RemoteVideoStats | null;
  userPaused: boolean;
  onTogglePause: () => void;
  /** [화면] 단계 — 접속해 있고 `choices` 가 있을 때만 준다(remoteScreenProfileChoices). `now` = 지금 받는 영상 크기(통계), `h264Fallback` = 화면
   *  코덱이 거듭 실패해 H.264 로 받는 중. */
  screenProfile?: {
    value: RemoteScreenProfile;
    choices: readonly RemoteScreenProfile[];
    h264Fallback: boolean;
    now: { width: number; height: number } | null;
    onChange: (profile: RemoteScreenProfile) => void;
  };
  /** [새로 고침](초기화 장) — 지금 그리는 것이 자체 화면 코덱(gsc1)일 때만 준다. */
  onScreenRefresh?: () => void;
  /** 한/영과 같은 조건에 호스트가 Windows 일 때만 준다(SAS 는 Windows 호스트만 낸다) — 없으면 버튼을 그리지 않는다. */
  onSecureAttention?: () => void;
  /** 입력이 나갈 때(제어 · 접속 중 · 일시정지 아님)만 준다 — 없으면 버튼을 그리지 않는다. */
  onToggleHangul?: () => void;
  /** 화면 배율 — 접속해 있을 때만 준다. */
  scale?: { value: RemoteViewerScale; onChange: (scale: RemoteViewerScale) => void };
  /** 지금 화면을 이미지로 복사 — 화면을 한 장이라도 그렸을 때만 준다. `result` 는 방금 누른 결과(잠깐 보인다). */
  snapshot?: { result: RemoteViewerSnapshotResult | null; onCopy: () => void; onSave: () => void };
  /** 내 커서 모양 — 제어 권한으로 접속해 있을 때만 준다(보기 전용 세션은 지금 그대로). */
  cursor?: { value: RemoteViewerCursorShape; onChange: (shape: RemoteViewerCursorShape) => void };
  /** 클립보드 공유 토글 — 제어 권한으로 접속해 있을 때만 준다(보기 전용은 어느 방향도 공유하지 않는다). */
  clipboardSync?: { enabled: boolean; onToggle: () => void };
  /** 파일 창 열기 — 접속해 있을 때만 준다. `ready` 가 아니면 이유를 툴팁에 단 비활성 버튼이다. */
  files?: { availability: RemoteViewerFilesAvailability; onOpen: () => void };
  /** [잠그기] · "끝나면 잠그기" — 원격 PC 를 잠글 수 있는 제어 세션에만 준다(§8-K). */
  lock?: { lockOnEnd: boolean; onLockNow: () => void; onToggleLockOnEnd: () => void };
  /** 지금 보는 모니터의 해상도 메뉴 — 제어 세션이고 고를 것이 둘 이상일 때만 준다(§8-N). */
  displayMode?: { choice: RemoteViewerDisplayModeChoice; onChange: (displayId: number, width: number, height: number) => void };
  onSelectDisplay: (displayId: number) => void;
  /** 모니터 고르기 카드의 그림 — 카드를 열 때 `onOpen` 으로 새로 청한다. */
  displayThumbnails: { states: ReadonlyMap<number, RemoteDisplayThumbnailState>; onOpen: () => void };
  /** 그 모니터를 새 창(보조 화면)으로 — `displayNumber` 는 카드의 순번(1부터). */
  onOpenDisplayWindow: (displayId: number, displayNumber: number) => void;
  /** 자동 재접속을 기다리거나 다시 거는 중 — 끊긴 사이에도 [끊기]를 남긴다(그때 누르면 재접속을 멈춘다). */
  reconnectPending: boolean;
  onDisconnect: () => void;
}) {
  const msg = useMessages();
  const t = msg.remote.viewer;
  const link = view.link;
  // fps · 전송량 · 화질 단 · 입력 지연은 진단할 때만 본다 — 늘 탭 줄에 두면 줄이 가득 차 버튼이 묻힌다(2026-12-11 사용자).
  const [statsShown, setStatsShown] = useState(false);
  return (
    <>
      {link.phase === "connected" && (
        <>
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
            <span className={remoteViewerNarrowHiddenCls}>{t.permission(link.permission)}</span>
          </span>
          <span className="relative ml-1 flex shrink-0 items-center">
            <button
              data-gpv="remote-viewer-path"
              data-path={view.path?.path ?? ""}
              aria-expanded={statsShown}
              title={[
                view.path &&
                  `${t.pathTitle(view.path.path)}${typeof view.linkHealth?.rttMs === "number" ? ` ${t.appRttTitle(view.linkHealth.rttMs)}` : ""}`,
                t.statsToggleTitle,
                statsShown && t.videoStatsTitle,
                statsShown && !isRemoteScreenCodecName(videoStats?.codec) && t.qualityTitle,
                statsShown &&
                  videoStats &&
                  videoStats.inputEchoMs !== null &&
                  t.inputEchoTitle(videoStats.inputEchoMs, videoStats.inputEchoMaxMs ?? videoStats.inputEchoMs, videoStats.inputEchoCount),
              ]
                .filter(Boolean)
                .join("\n")}
              // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => setStatsShown((shown) => !shown)}
              className={`font-mono tabular-nums ${remoteViewerToolBtnCls}`}
            >
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${remoteViewerPathDotCls(view.path?.path ?? null)}`} aria-hidden />
              <span className={remoteViewerNarrowHiddenCls}>{view.path ? t.pathLine(view.path.path, view.path.rttMs) : t.pathUnknown}</span>
            </button>
            {/* 탭 줄 안에 펼치면 1920px 창에서도 [끊기] · 창 버튼이 밖으로 밀린다 — 원격 화면 위에 띄운다. 그 자리의 원격 조작을 막지 않게
                마우스는 통과시킨다(그래서 수치 설명은 위 버튼의 툴팁에 붙였다). */}
            {statsShown && (videoStats || view.quality) && (
              <div
                data-gpv="remote-viewer-stats-panel"
                className="pointer-events-none absolute left-0 top-full z-50 mt-1.5 flex flex-col gap-0.5 whitespace-nowrap rounded-md border border-edge bg-panel px-2 py-1 font-mono text-[11px] tabular-nums text-fg-muted shadow-lg"
              >
                {videoStats && <span data-gpv="remote-viewer-video-stats">{t.videoStatsLine(videoStats)}</span>}
                {/* 화질 단은 H.264 사다리의 것 — 화면 코덱은 자식이 장마다 눈금을 정해 늘 "단 0" 으로만 보인다 */}
                {view.quality && !isRemoteScreenCodecName(videoStats?.codec) && (
                  <span data-gpv="remote-viewer-quality" data-rung={view.quality.rung} data-boost={view.quality.boost}>
                    {t.qualityLine(view.quality.rung, view.quality.boost, view.encoderFallback)}
                  </span>
                )}
                {videoStats && videoStats.inputEchoMs !== null && (
                  <span data-gpv="remote-viewer-input-echo">{t.inputEchoLine(videoStats.inputEchoMs)}</span>
                )}
              </div>
            )}
          </span>
          {view.linkHealth?.unstable && (
            <span
              data-gpv="remote-viewer-link-unstable"
              role="status"
              title={t.linkUnstableTitle}
              className="ml-1 flex h-5 shrink-0 items-center gap-1 rounded-full bg-warn/15 px-2 text-[11px] font-medium text-warn"
            >
              <span className="h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-warn" aria-hidden />
              {t.linkUnstable}
            </span>
          )}
          <span className={`mx-1 ${remoteViewerDividerCls}`} aria-hidden />
          {link.displays.length > 1 && (
            <RemoteViewerDisplayPicker
              displays={link.displays}
              currentDisplayId={view.displayId ?? link.displays.find((d) => d.primary)?.id ?? link.displays[0].id}
              thumbnails={displayThumbnails.states}
              onOpen={displayThumbnails.onOpen}
              onSelect={onSelectDisplay}
              onOpenWindow={onOpenDisplayWindow}
            />
          )}
          {displayMode && (
            <label
              className={remoteViewerSelectBoxCls}
              title={`${t.displayModeLabel} — ${t.displayModeHint}`}
            >
              <Proportions size={12} className="pointer-events-none absolute left-2" aria-hidden />
              <select
                data-gpv="remote-viewer-display-mode-select"
                aria-label={t.displayModeLabel}
                aria-description={t.displayModeHint}
                value={displayMode.choice.current}
                onChange={(e) => {
                  const mode = displayMode.choice.modes.find((m) => m.value === e.target.value);
                  if (mode) displayMode.onChange(displayMode.choice.displayId, mode.width, mode.height);
                }}
                className={remoteViewerSelectCls}
              >
                {/* 메뉴를 펼치면 맨 위에 보이는 한 줄 — 바꾼 해상도는 이 접속 동안만이다 */}
                <optgroup label={t.displayModeHint} className={remoteViewerOptionCls}>
                  {displayMode.choice.modes.map((mode) => (
                    <option key={mode.value} value={mode.value} className={remoteViewerOptionCls}>
                      {mode.width}×{mode.height}
                    </option>
                  ))}
                </optgroup>
              </select>
              <ChevronDown size={12} className="pointer-events-none absolute right-1.5" aria-hidden />
            </label>
          )}
          {scale && (
            <label
              className={remoteViewerSelectBoxCls}
              title={t.scaleTitle}
            >
              <ZoomIn size={12} className="pointer-events-none absolute left-2" aria-hidden />
              <select
                data-gpv="remote-viewer-scale-select"
                aria-label={t.scaleLabel}
                value={String(scale.value)}
                onChange={(e) => scale.onChange(REMOTE_VIEWER_SCALE_PERCENTS.find((p) => String(p) === e.target.value) ?? "fit")}
                className={remoteViewerSelectCls}
              >
                <option value="fit" className={remoteViewerOptionCls}>
                  {t.scaleFit}
                </option>
                {REMOTE_VIEWER_SCALE_PERCENTS.map((percent) => (
                  <option key={percent} value={String(percent)} className={remoteViewerOptionCls}>
                    {t.scalePercent(percent)}
                  </option>
                ))}
              </select>
              <ChevronDown size={12} className="pointer-events-none absolute right-1.5" aria-hidden />
            </label>
          )}
          {cursor && (
            <label
              className={remoteViewerSelectBoxCls}
              title={t.cursorTitle}
            >
              <MousePointer2 size={12} className="pointer-events-none absolute left-2" aria-hidden />
              <select
                data-gpv="remote-viewer-cursor-select"
                aria-label={t.cursorLabel}
                value={cursor.value}
                onChange={(e) => cursor.onChange(parseRemoteViewerCursorShape(e.target.value))}
                className={remoteViewerSelectCls}
              >
                {REMOTE_VIEWER_CURSOR_SHAPES.map((shape) => (
                  <option key={shape} value={shape} className={remoteViewerOptionCls}>
                    {({ remote: t.cursorRemote, arrow: t.cursorArrow, dot: t.cursorDot } satisfies Record<RemoteViewerCursorShape, string>)[shape]}
                  </option>
                ))}
              </select>
              <ChevronDown size={12} className="pointer-events-none absolute right-1.5" aria-hidden />
            </label>
          )}
          {snapshot && (
            <>
              <button
                data-gpv="remote-viewer-snapshot"
                data-result={snapshot.result === "copied" || snapshot.result === "failed" ? snapshot.result : ""}
                title={
                  snapshot.result === "copied"
                    ? t.snapshotCopiedTitle
                    : snapshot.result === "failed"
                      ? t.snapshotFailedTitle
                      : t.snapshotTitle
                }
                aria-label={t.snapshotTitle}
                // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
                onMouseDown={(e) => e.preventDefault()}
                onClick={snapshot.onCopy}
                className={
                  snapshot.result === "copied"
                    ? `${remoteViewerToolBtnBaseCls} text-ok hover:bg-raised`
                    : snapshot.result === "failed"
                      ? `${remoteViewerToolBtnBaseCls} text-danger hover:bg-raised`
                      : remoteViewerToolBtnCls
                }
              >
                <Camera size={12} aria-hidden />
              </button>
              <button
                data-gpv="remote-viewer-snapshot-save"
                data-result={snapshot.result === "saved" || snapshot.result === "saveFailed" ? snapshot.result : ""}
                title={
                  snapshot.result === "saved"
                    ? t.snapshotSavedTitle
                    : snapshot.result === "saveFailed"
                      ? t.snapshotSaveFailedTitle
                      : t.snapshotSaveTitle
                }
                aria-label={t.snapshotSaveTitle}
                onMouseDown={(e) => e.preventDefault()}
                onClick={snapshot.onSave}
                className={
                  snapshot.result === "saved"
                    ? `${remoteViewerToolBtnBaseCls} text-ok hover:bg-raised`
                    : snapshot.result === "saveFailed"
                      ? `${remoteViewerToolBtnBaseCls} text-danger hover:bg-raised`
                      : remoteViewerToolBtnCls
                }
              >
                <Download size={12} aria-hidden />
              </button>
            </>
          )}
          {clipboardSync && (
            <button
              data-gpv="remote-viewer-clipboard"
              aria-pressed={clipboardSync.enabled}
              title={clipboardSync.enabled ? t.clipboardSyncOnTitle : t.clipboardSyncOffTitle}
              aria-label={t.clipboardSync}
              // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
              onMouseDown={(e) => e.preventDefault()}
              onClick={clipboardSync.onToggle}
              className={clipboardSync.enabled ? remoteViewerToolBtnCls : `${remoteViewerToolBtnBaseCls} text-fg-dim hover:bg-raised hover:text-fg`}
            >
              {clipboardSync.enabled ? <ClipboardCheck size={12} aria-hidden /> : <ClipboardX size={12} aria-hidden />}
            </button>
          )}
          {files && (
            <button
              data-gpv="remote-viewer-files"
              data-availability={files.availability}
              disabled={files.availability !== "ready"}
              title={t.filesTitle(files.availability)}
              aria-label={t.files}
              // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
              onMouseDown={(e) => e.preventDefault()}
              onClick={files.onOpen}
              className={`${remoteViewerToolBtnCls} disabled:cursor-default disabled:opacity-50 disabled:hover:bg-transparent disabled:hover:text-fg-muted`}
            >
              <FolderOpen size={12} aria-hidden />
            </button>
          )}
          {onSecureAttention && (
            <button
              data-gpv="remote-viewer-secure-attention"
              title={t.secureAttentionTitle}
              aria-label={t.secureAttention}
              // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
              onMouseDown={(e) => e.preventDefault()}
              onClick={onSecureAttention}
              className={remoteViewerToolBtnCls}
            >
              <Keyboard size={12} aria-hidden />
            </button>
          )}
          {lock && (
            <>
              <button
                data-gpv="remote-viewer-lock-now"
                title={t.lockNowTitle}
                aria-label={t.lockNow}
                // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
                onMouseDown={(e) => e.preventDefault()}
                onClick={lock.onLockNow}
                className={remoteViewerToolBtnCls}
              >
                <Lock size={12} aria-hidden />
              </button>
              <button
                data-gpv="remote-viewer-lock-on-end"
                aria-pressed={lock.lockOnEnd}
                title={lock.lockOnEnd ? t.lockOnEndOnTitle : t.lockOnEndOffTitle}
                aria-label={t.lockOnEnd}
                onMouseDown={(e) => e.preventDefault()}
                onClick={lock.onToggleLockOnEnd}
                className={lock.lockOnEnd ? `${remoteViewerToolBtnBaseCls} bg-accent/15 text-accent hover:bg-accent/25` : remoteViewerToolBtnCls}
              >
                {/* 켜져 있을 때만 이름을 보인다 — 켜 둔 것을 잊으면 안 되는 상태다 */}
                {lock.lockOnEnd ? <Lock size={12} aria-hidden /> : <TimerReset size={12} aria-hidden />}
                {lock.lockOnEnd && <span className={remoteViewerNarrowHiddenCls}>{t.lockOnEnd}</span>}
              </button>
            </>
          )}
          {onToggleHangul && (
            <button
              data-gpv="remote-viewer-hangul"
              title={t.hangulToggleTitle}
              aria-label={t.hangulToggle}
              // 포커스를 canvas 에 둔다 — 버튼이 가져가면 canvas blur 가 눌린 키를 전부 떼고, 다음 타자가 원격으로 안 간다
              onMouseDown={(e) => e.preventDefault()}
              onClick={onToggleHangul}
              className={remoteViewerToolBtnCls}
            >
              <Languages size={12} aria-hidden />
            </button>
          )}
          {onScreenRefresh && (
            <button
              data-gpv="remote-viewer-screen-refresh"
              title={t.screenRefreshTitle}
              aria-label={t.screenRefresh}
              // 포커스를 canvas 에 둔다 — 한/영 버튼과 같은 이유
              onMouseDown={(e) => e.preventDefault()}
              onClick={onScreenRefresh}
              className={remoteViewerToolBtnCls}
            >
              <RefreshCw size={12} aria-hidden />
            </button>
          )}
          {screenProfile && (
            <label
              className={screenProfile.value === "textFirst" && !screenProfile.h264Fallback ? remoteViewerSelectBoxCls : remoteViewerSelectBoxAccentCls}
              title={screenProfile.h264Fallback ? t.screenProfileH264FallbackTitle : t.screenProfileTitle(screenProfile.value, screenProfile.now)}
            >
              <Film size={12} className="pointer-events-none absolute left-2" aria-hidden />
              <select
                data-gpv="remote-viewer-screen-profile"
                data-h264-fallback={screenProfile.h264Fallback ? "true" : "false"}
                aria-label={t.screenProfileLabel}
                value={screenProfile.h264Fallback ? REMOTE_SCREEN_PROFILE_H264_FALLBACK_VALUE : screenProfile.value}
                onChange={(e) => screenProfile.onChange(parseRemoteScreenProfile(e.target.value))}
                className={remoteViewerSelectCls}
              >
                {screenProfile.h264Fallback && (
                  <option value={REMOTE_SCREEN_PROFILE_H264_FALLBACK_VALUE} disabled className={remoteViewerOptionCls}>
                    {t.screenProfileH264Fallback}
                  </option>
                )}
                {screenProfile.choices.map((profile) => (
                  <option key={profile} value={profile} className={remoteViewerOptionCls}>
                    {
                      ({
                        textFirst: t.screenProfileTextFirst,
                        videoSharp: t.screenProfileVideoSharp,
                        videoSmooth: t.screenProfileVideoSmooth,
                        slowLink: t.screenProfileSlowLink,
                      } satisfies Record<RemoteScreenProfile, string>)[profile]
                    }
                  </option>
                ))}
              </select>
              <ChevronDown size={12} className="pointer-events-none absolute right-1.5" aria-hidden />
            </label>
          )}
          <button
            data-gpv="remote-viewer-pause"
            aria-pressed={userPaused}
            title={userPaused ? t.resumeTitle : t.pauseTitle}
            aria-label={userPaused ? t.resume : t.pause}
            onClick={onTogglePause}
            className={userPaused ? `${remoteViewerToolBtnBaseCls} bg-accent/15 text-accent hover:bg-accent/25` : remoteViewerToolBtnCls}
          >
            {userPaused ? <Play size={12} aria-hidden /> : <Pause size={12} aria-hidden />}
            {userPaused && <span className={remoteViewerNarrowHiddenCls}>{t.resume}</span>}
          </button>
        </>
      )}
      {remoteViewerDisconnectShown(link, reconnectPending) && (
        <>
          {link.phase === "connected" && <span className={`mx-1 ${remoteViewerDividerCls}`} aria-hidden />}
          <button
            data-gpv="remote-viewer-disconnect"
            title={t.disconnect}
            aria-label={t.disconnect}
            onClick={onDisconnect}
            className={`flex h-6 shrink-0 items-center gap-1.5 rounded-md bg-danger/10 px-2.5 text-[11px] font-medium text-danger transition-colors hover:bg-danger/20 ${remoteViewerFocusCls} focus-visible:ring-danger`}
          >
            <Unplug size={12} aria-hidden />
            <span className={remoteViewerNarrowHiddenCls}>{t.disconnect}</span>
          </button>
        </>
      )}
    </>
  );
}
