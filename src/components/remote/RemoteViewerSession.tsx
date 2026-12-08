// 원격 뷰어 창의 탭 하나 = 접속 하나(DOCS/remote-desktop-design.md §9.3 D-U5) — 디코더 · 입력 수집 · 끝난 화면.
//
// 보이지 않는 탭은 입력을 보내지 않는다(키가 엉뚱한 PC 로 가면 안 된다): 입력 수집은 보이는 탭에만 걸리고, 숨은 탭의 canvas 는
// display:none 이라 포커스도 받지 못한다. 숨은 탭은 호스트에 일시정지를 건다 — 그리지 않을 화면을 상대 PC 가 캡쳐 · 인코딩하지
// 않게. 다시 보이면 resume 이 새 캡쳐 run 을 키프레임부터 연다.
import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type RemoteHostNoticeKind, type RemoteViewerBootstrap, type RemoteViewerTab } from "../../lib/ipc";
import { attachRemoteInputCapture } from "../../lib/remote-input-capture";
import {
  parseRemoteViewerLinkMessage,
  planRemoteVideoRecovery,
  probeRemoteVideoDecoder,
  RemoteVideoCanvasDecoder,
  type RemoteVideoStats,
} from "../../lib/remote-video-decoder";
import {
  applyRemoteViewerLinkMessage,
  dismissRemoteHostNotice,
  endRemoteViewerSession,
  REMOTE_VIEWER_SESSION_START,
  remoteViewerEndReasonCode,
  remoteViewerFilesAvailability,
  type RemoteViewerEndReason,
  type RemoteViewerSessionView,
} from "../../lib/remote-viewer-session";
import { remoteViewerTabPaused } from "../../lib/remote-viewer-tabs";
import { enqueueRemoteViewerCommand, warnRemoteViewerHotPathFailure } from "./remote-viewer-commands";
import { RemoteViewerSessionControls, type RemoteViewerTabSummary } from "./RemoteViewerToolbar";

const remoteViewerCardBtnCls = "shrink-0 rounded border border-edge px-3 py-1.5 text-[12px] hover:bg-raised";

export function RemoteViewerSession({
  tab,
  bootstrap,
  selected,
  focusCount,
  controlsSlot,
  clipboardTooLargeBytes,
  onDismissClipboardTooLarge,
  onSummary,
  onCloseTab,
}: {
  tab: RemoteViewerTab;
  bootstrap: RemoteViewerBootstrap;
  selected: boolean;
  /** 메인 창의 [접속]이 이 탭을 다시 가리킨 횟수 — 바뀌었는데 끝난 접속이면 다시 접속한다. */
  focusCount: number;
  /** 보이는 탭이 자기 조작 버튼을 그릴 탭 줄의 자리. */
  controlsSlot: HTMLElement | null;
  /** 복사한 텍스트가 너무 커서 이 탭의 호스트로 보내지 않았다(Rust 의 알림) — 그 크기. 없으면 null. */
  clipboardTooLargeBytes: number | null;
  onDismissClipboardTooLarge: (sessionId: number) => void;
  onSummary: (sessionId: number, summary: RemoteViewerTabSummary) => void;
  onCloseTab: (sessionId: number) => void;
}) {
  const msg = useMessages();
  const t = msg.remote.viewer;
  const sessionId = tab.sessionId;
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const decoderRef = useRef<RemoteVideoCanvasDecoder | null>(null);
  const endSessionRef = useRef<((reason: RemoteViewerEndReason) => void) | null>(null);
  // 호스트에 지금 일시정지를 걸어 둔 상태인가 — 디코더 복구(pause → resume)가 사용자의 일시정지 · 숨은 탭의 일시정지를 풀지 않게 한다.
  const pauseSentRef = useRef(false);
  // [다시 접속]과 메인 창의 [접속](끝난 탭)이 올린다. 다시 접속은 처음부터다(§11.1) — 새 Channel · 새 디코더 · 호스트의 승인도 다시.
  const [attempt, setAttempt] = useState(0);
  const [view, setView] = useState<RemoteViewerSessionView>(REMOTE_VIEWER_SESSION_START);
  const [userPaused, setUserPaused] = useState(false);
  const [videoStats, setVideoStats] = useState<RemoteVideoStats | null>(null);
  // 클립보드 공유(§7.7) — 기본 켜짐, 이 탭이 사는 동안만(저장하지 않는다). 다시 접속해도 그대로다.
  const [clipboardSync, setClipboardSync] = useState(true);
  const [windowHidden, setWindowHidden] = useState(() => document.visibilityState === "hidden");

  const link = view.link;
  const connected = link.phase === "connected";
  const paused = remoteViewerTabPaused({ userPaused, windowHidden, selected });
  const controlActive = link.phase === "connected" && link.permission === "control" && !paused;
  const controlConnected = link.phase === "connected" && link.permission === "control";
  const clipboardVisible = selected && !windowHidden;
  const filesAvailability = remoteViewerFilesAvailability(link);

  const linkPhaseRef = useRef(link.phase);
  useEffect(() => {
    linkPhaseRef.current = link.phase;
  });

  useEffect(() => {
    const onVisibility = () => setWindowHidden(document.visibilityState === "hidden");
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  const pathKind = view.path?.path ?? null;
  useEffect(() => {
    onSummary(sessionId, { phase: link.phase, path: pathKind, files: filesAvailability });
  }, [onSummary, sessionId, link.phase, pathKind, filesAvailability]);

  // 메인 창이 이 탭을 다시 가리켰다 — 끝난 접속이면 거기서 다시 접속한다(살아 있으면 보이기만 한다).
  const seenFocusCountRef = useRef(focusCount);
  useEffect(() => {
    if (focusCount === seenFocusCountRef.current) return;
    seenFocusCountRef.current = focusCount;
    if (linkPhaseRef.current === "disconnected") setAttempt((n) => n + 1);
  }, [focusCount]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    // 이 시도가 아직 살아 있는 접속인가. 끊겼거나 다음 시도로 넘어가면 false — 그 뒤에 온 Channel 메시지는 버린다.
    let live = true;
    let recoveryAtMs: number[] = [];
    setView(REMOTE_VIEWER_SESSION_START);
    setVideoStats(null);
    setUserPaused(false);
    // 앱 로그에도 10초마다 한 줄 — 사용자가 "느리다"고 할 때 숫자를 로그로 본다(이 창에는 로그 플러그인 권한이 없어 전용 커맨드로).
    let statsLoggedAtMs = 0;
    pauseSentRef.current = false;

    const endSession = (reason: RemoteViewerEndReason, tellRust: boolean) => {
      if (!live) return;
      live = false;
      decoder.stop();
      setView((v) => endRemoteViewerSession(v, reason));
      if (tellRust) void enqueueRemoteViewerCommand("disconnect", () => ipc.remoteViewerDisconnect(sessionId));
    };

    const decoder = new RemoteVideoCanvasDecoder(
      canvas,
      { maxWidth: bootstrap.maxWidth, maxHeight: bootstrap.maxHeight },
      {
        onFramesDone: (bytes, lastDrawn, decodeQueue) => {
          ipc
            .remoteViewerFramesDone(sessionId, bytes, lastDrawn, decodeQueue)
            .catch((e: unknown) => warnRemoteViewerHotPathFailure("frames_done", e));
        },
        onNeedsNewRun: (why) => {
          console.warn(`[remote-viewer] session #${sessionId}: decoder needs a new capture run: ${why}`);
          const plan = planRemoteVideoRecovery(recoveryAtMs, performance.now());
          recoveryAtMs = plan.recentAtMs;
          if (!plan.allowed) {
            endSession({ kind: "decoderFailed" }, true);
            return;
          }
          // 일시정지 중이면 다시 보기가 어차피 새 run 을 가져온다.
          if (pauseSentRef.current) return;
          void enqueueRemoteViewerCommand("pause", () => ipc.remoteViewerPause(sessionId));
          void enqueueRemoteViewerCommand("resume", () => ipc.remoteViewerResume(sessionId));
        },
        onStats: (stats) => {
          setVideoStats(stats);
          const nowMs = performance.now();
          if (stats.fps > 0 && nowMs - statsLoggedAtMs >= 10_000) {
            statsLoggedAtMs = nowMs;
            ipc
              .remoteViewerVideoStats(sessionId, {
                fps: stats.fps,
                kbps: Math.round(stats.kbps),
                width: stats.size?.width ?? 0,
                height: stats.size?.height ?? 0,
                decodeMs: stats.decodeMs,
                lagMs: stats.lagMs === null ? null : Math.round(stats.lagMs),
                lagAvgMs: stats.lagAvgMs === null ? null : Math.round(stats.lagAvgMs),
                webgl: stats.painter === "webgl",
                inputEchoMs: stats.inputEchoMs === null ? null : Math.round(stats.inputEchoMs),
                inputEchoMaxMs: stats.inputEchoMaxMs === null ? null : Math.round(stats.inputEchoMaxMs),
                inputEchoCount: stats.inputEchoCount,
              })
              .catch((e: unknown) => warnRemoteViewerHotPathFailure("video_stats", e));
          }
        },
        onFatal: (reason, detail) => {
          console.warn(`[remote-viewer] session #${sessionId}: video cannot continue (${reason}): ${detail}`);
          endSession(
            reason === "protocolViolation" ? { kind: "protocolViolation" } : { kind: "decoderUnsupported", detail },
            true,
          );
        },
      },
    );
    decoderRef.current = decoder;
    endSessionRef.current = (reason) => endSession(reason, true);

    const onLinkMessage = (raw: ArrayBuffer) => {
      if (!live) return;
      const parsed = parseRemoteViewerLinkMessage(new Uint8Array(raw));
      if (parsed.kind === "video") {
        // 새 창으로 옮겨 온 직후에는 옛 run 의 프레임이 머리보다 먼저 올 수 있다 — 디코더가 버리고 바이트만 돌려준다
        decoder.submitVideoFrame(parsed.keyframe, parsed.tsMs, parsed.avcc, raw.byteLength);
        return;
      }
      // 영상 프레임만 디코드를 기다린다 — 나머지는 지금 받은 것으로 끝났다고 센다(종류 바이트까지, Rust 가 센 것과 같은 단위).
      decoder.finishLinkMessage(raw.byteLength);
      if (parsed.kind === "invalid") {
        console.warn(`[remote-viewer] session #${sessionId}: dropped a link message: ${parsed.why}`);
        return;
      }
      const message = parsed.message;
      if (message.type === "VideoHeader") decoder.startVideoRun(message);
      if (message.type === "State") {
        // PIN 입력 화면은 이 버전에 없다 — 호스트가 60초를 기다리게 두지 않고 바로 끊는다.
        if (message.state.phase === "pinRequired") {
          endSession({ kind: "pinUnsupported" }, true);
          return;
        }
        if (message.state.phase === "disconnected") {
          endSession(message.state.reason, false);
          return;
        }
      }
      setView((v) => applyRemoteViewerLinkMessage(v, message));
    };

    void probeRemoteVideoDecoder().then((unsupported) => {
      if (!live) return;
      if (unsupported !== null) {
        endSession({ kind: "decoderUnsupported", detail: unsupported }, false);
        return;
      }
      enqueueRemoteViewerCommand("connect", () => ipc.remoteViewerConnect(sessionId, onLinkMessage)).catch((e: unknown) =>
        endSession({ kind: "commandFailed", message: errorMessage(e) }, false),
      );
    });

    // 정리에서 끊지 않는다 — 이 컴포넌트가 내려가는 것은 탭 닫기(닫기 커맨드가 끊는다) · 새 창으로 옮기기(접속이 살아 옮겨 가야 한다) ·
    // 창 닫기(Rust 의 Destroyed 훅이 끊는다)이고, StrictMode 의 두 번째 마운트가 옮겨 온 접속을 끊으면 안 된다.
    return () => {
      live = false;
      decoder.stop();
      decoderRef.current = null;
      endSessionRef.current = null;
    };
  }, [attempt, sessionId, bootstrap.maxWidth, bootstrap.maxHeight]);

  useEffect(() => {
    if (!connected) {
      pauseSentRef.current = false;
      return;
    }
    if (paused === pauseSentRef.current) return;
    pauseSentRef.current = paused;
    void enqueueRemoteViewerCommand(paused ? "pause" : "resume", () =>
      paused ? ipc.remoteViewerPause(sessionId) : ipc.remoteViewerResume(sessionId),
    );
  }, [connected, paused, sessionId]);

  // 입력 수집은 제어 권한 · 접속 중 · 일시정지 아님(= 보이는 탭)일 때만 건다 — 보기 전용 · 숨은 탭에서 입력이 나가지 않는 것은 이 조건 하나다.
  // 탭을 고르면 이 조건이 서면서 그 탭의 canvas 가 포커스를 받는다.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!controlActive || !canvas) return;
    canvas.focus();
    return attachRemoteInputCapture(canvas, {
      videoSize: () => decoderRef.current?.drawnVideoSize() ?? null,
      sendInputBatch: (events) => ipc.remoteViewerInput(sessionId, events),
      releaseAll: () => ipc.remoteViewerReleaseAll(sessionId),
      onSendFailure: warnRemoteViewerHotPathFailure,
      onUserInput: (nowMs) => decoderRef.current?.noteUserInput(nowMs),
    });
  }, [controlActive, attempt, sessionId]);

  // 클립보드 공유의 대상 판정은 Rust 가 한다(창 포커스 · 제어 접속은 Rust 가 안다) — 이 탭은 보이는가 · 토글만 알린다. 일시정지는
  // 조건이 아니다(화면을 멈춰도 복사 · 붙여넣기는 된다).
  useEffect(() => {
    void enqueueRemoteViewerCommand("clipboard_sync", () =>
      ipc.remoteViewerClipboardSync(sessionId, clipboardVisible, clipboardSync),
    );
  }, [sessionId, clipboardVisible, clipboardSync]);

  const dismissNotice = (kind: RemoteHostNoticeKind) => setView((v) => dismissRemoteHostNotice(v, kind));

  return (
    <div
      data-gpv="remote-viewer-tab-panel"
      data-session-id={sessionId}
      data-state={link.phase}
      className={selected ? "flex min-h-0 flex-1 flex-col" : "hidden"}
    >
      {selected &&
        controlsSlot &&
        createPortal(
          <RemoteViewerSessionControls
            view={view}
            videoStats={connected ? videoStats : null}
            userPaused={userPaused}
            onTogglePause={() => setUserPaused((p) => !p)}
            onToggleHangul={
              controlActive
                ? () =>
                    void ipc
                      .remoteViewerInput(sessionId, [{ t: "hangulToggle" }])
                      .catch((e: unknown) => warnRemoteViewerHotPathFailure("input", e))
                : undefined
            }
            clipboardSync={
              controlConnected ? { enabled: clipboardSync, onToggle: () => setClipboardSync((on) => !on) } : undefined
            }
            files={
              filesAvailability
                ? {
                    availability: filesAvailability,
                    onOpen: () => void enqueueRemoteViewerCommand("open_files", () => ipc.remoteViewerOpenFiles(sessionId)),
                  }
                : undefined
            }
            onSelectDisplay={(displayId) =>
              void enqueueRemoteViewerCommand("select_display", () => ipc.remoteViewerSelectDisplay(sessionId, displayId))
            }
            onDisconnect={() => endSessionRef.current?.({ kind: "stopped" })}
          />,
          controlsSlot,
        )}
      {connected &&
        view.notices.map((notice) => (
          <div
            key={notice.kind}
            data-gpv="remote-viewer-notice"
            data-kind={notice.kind}
            className="flex shrink-0 items-center gap-2 border-b border-warn/40 bg-warn/10 px-3 py-1 text-[11px] text-warn"
          >
            <span className="min-w-0 flex-1 break-words">{t.hostNotice(notice)}</span>
            <button
              title={t.noticeDismiss}
              aria-label={t.noticeDismiss}
              onClick={() => dismissNotice(notice.kind)}
              className="shrink-0 rounded p-0.5 hover:bg-warn/20"
            >
              <X size={12} aria-hidden />
            </button>
          </div>
        ))}
      {controlConnected && clipboardTooLargeBytes !== null && (
        <div
          data-gpv="remote-viewer-clipboard-too-large"
          className="flex shrink-0 items-center gap-2 border-b border-warn/40 bg-warn/10 px-3 py-1 text-[11px] text-warn"
        >
          <span className="min-w-0 flex-1 break-words">{t.clipboardTooLarge(clipboardTooLargeBytes)}</span>
          <button
            title={t.noticeDismiss}
            aria-label={t.noticeDismiss}
            onClick={() => onDismissClipboardTooLarge(sessionId)}
            className="shrink-0 rounded p-0.5 hover:bg-warn/20"
          >
            <X size={12} aria-hidden />
          </button>
        </div>
      )}
      <div className={`relative min-h-0 flex-1 ${connected ? "bg-black" : "bg-base"}`}>
        {/* 접속마다 같은 canvas 를 쓴다 — 디코더와 입력 수집이 이 요소를 쥔다. 접속 중이 아닐 때는 가리기만 한다. */}
        <canvas
          ref={canvasRef}
          data-gpv="remote-viewer-canvas"
          tabIndex={0}
          className={`h-full w-full object-contain outline-none ${connected ? "" : "invisible"}`}
        />
        {(link.phase === "connecting" || link.phase === "awaitingApproval") && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-1.5 p-6 text-center text-[12px]">
            <div className="text-fg">
              {link.phase === "connecting" ? t.connecting(tab.hostName) : t.awaitingApproval(tab.hostName)}
            </div>
            <div className="text-[11px] text-fg-muted">{t.requestedPermission(tab.want)}</div>
            {link.phase === "awaitingApproval" && (
              <div className="max-w-md text-[11px] text-fg-dim">{t.awaitingApprovalHint}</div>
            )}
          </div>
        )}
        {link.phase === "connected" && view.displayId === null && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center text-[12px] text-white/70">
            {t.waitingForVideo}
          </div>
        )}
        {link.phase === "connected" && userPaused && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <span className="rounded bg-black/70 px-3 py-1.5 text-[12px] text-white">{t.pausedOverlay}</span>
          </div>
        )}
        {link.phase === "disconnected" && (
          <div className="absolute inset-0 flex items-center justify-center p-6">
            <div className="flex w-full max-w-md flex-col gap-3 rounded border border-edge bg-panel p-4 text-[12px]">
              <div className="font-semibold">{t.endedTitle}</div>
              <div
                data-gpv="remote-viewer-end-reason"
                data-reason={remoteViewerEndReasonCode(link.reason)}
                className="break-words text-fg-muted"
              >
                {t.endReason(link.reason)}
              </div>
              <div className="text-[11px] text-fg-dim">{t.reconnectHint}</div>
              <div className="flex justify-end gap-2">
                <button onClick={() => onCloseTab(sessionId)} className={remoteViewerCardBtnCls}>
                  {t.closeTab}
                </button>
                {/* 포커스를 주지 않는다 — 원격 PC 에 글을 치던 중에 끊기면 다음 Space·Enter 가 [다시 접속]을 누른다. */}
                <button
                  data-gpv="remote-viewer-reconnect"
                  onClick={() => setAttempt((n) => n + 1)}
                  className="shrink-0 rounded bg-accent px-3 py-1.5 text-[12px] font-medium text-on-accent hover:bg-accent-hover"
                >
                  {t.reconnect}
                </button>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
