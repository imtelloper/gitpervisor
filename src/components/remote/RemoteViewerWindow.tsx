// 원격 제어 화면 — 접속하면 뜨는 새 창(라벨 "remote-viewer", DOCS/remote-desktop-design.md §9.3).
//
// **이 창은 `remote_viewer_` 로 시작하는 커맨드만 부를 수 있다**(그 밖은 Rust 가 거절한다 — 디코더 결함으로 이 창의
// 스크립트 실행을 얻은 호스트가 앱 전체를 쓰지 못하게). 그래서 이 파일과 여기서 import 하는 것은 일반 커맨드 ·
// 플러그인 API · 쿼리 캐시 · 다른 스토어를 하나도 쓰지 않는다. 언어와 테마도 `remote_viewer_bootstrap` 한 번으로 받는다.
import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { applyLocale, useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type RemoteHostNoticeKind, type RemoteViewerBootstrap } from "../../lib/ipc";
import { attachRemoteInputCapture } from "../../lib/remote-input-capture";
import {
  parseRemoteViewerLinkMessage,
  planRemoteVideoRecovery,
  probeRemoteVideoDecoder,
  RemoteVideoCanvasDecoder,
} from "../../lib/remote-video-decoder";
import {
  applyRemoteViewerLinkMessage,
  dismissRemoteHostNotice,
  endRemoteViewerSession,
  REMOTE_VIEWER_SESSION_START,
  remoteViewerEndReasonCode,
  type RemoteViewerEndReason,
  type RemoteViewerSessionView,
} from "../../lib/remote-viewer-session";
import { WindowControls } from "../WindowControls";
import { RemoteViewerToolbar } from "./RemoteViewerToolbar";

export type RemoteViewerBoot =
  | { ok: true; bootstrap: RemoteViewerBootstrap }
  | { ok: false; error: string };

/** 첫 화면 **전에** 한 번 — 언어와 테마를 먼저 맞춰야 영어 사용자가 한국어 화면을 한 프레임 보지 않는다. 던지지 않는다. */
export async function loadRemoteViewerBootstrap(): Promise<RemoteViewerBoot> {
  try {
    const bootstrap = await ipc.remoteViewerBootstrap();
    applyLocale(bootstrap.uiLanguage);
    document.documentElement.dataset.theme = bootstrap.theme;
    return { ok: true, bootstrap };
  } catch (e) {
    return { ok: false, error: errorMessage(e) };
  }
}

// 이 창이 보내는 제어 커맨드(접속 · 끊기 · 일시정지 · 다시 보기 · 모니터 선택)는 한 줄로 세워 앞의 것이 끝난 뒤에 부른다.
// Rust 의 async 커맨드는 부른 순서대로 돈다는 보장이 없다 — [다시 접속]의 끊기 → 접속이 뒤집히면 새 접속이 바로 끊긴다.
let remoteViewerCommandTail: Promise<void> = Promise.resolve();

function enqueueRemoteViewerCommand(name: string, run: () => Promise<void>): Promise<void> {
  const done = remoteViewerCommandTail.then(run);
  remoteViewerCommandTail = done.catch((e: unknown) => {
    console.warn(`[remote-viewer] ${name} failed: ${errorMessage(e)}`);
  });
  return done;
}

// 입력 묶음과 소화 바이트 보고는 초당 수십 번 나간다 — 접속이 죽으면 그만큼 실패하므로 5초에 한 줄만 남긴다.
let remoteViewerHotPathWarnedAtMs = Number.NEGATIVE_INFINITY;

function warnRemoteViewerHotPathFailure(command: string, e: unknown): void {
  const now = performance.now();
  if (now - remoteViewerHotPathWarnedAtMs < 5_000) return;
  remoteViewerHotPathWarnedAtMs = now;
  console.warn(`[remote-viewer] ${command} failed: ${errorMessage(e)}`);
}

const remoteViewerCardBtnCls = "shrink-0 rounded border border-edge px-3 py-1.5 text-[12px] hover:bg-raised";

function closeRemoteViewerWindow(): void {
  void enqueueRemoteViewerCommand("close_window", ipc.remoteViewerCloseWindow);
}

export function RemoteViewerWindow({ boot }: { boot: RemoteViewerBoot }) {
  const msg = useMessages();
  if (boot.ok) return <RemoteViewerSession bootstrap={boot.bootstrap} />;
  return (
    <div
      data-gpv="remote-viewer-root"
      data-state="bootFailed"
      className="flex h-screen w-screen flex-col bg-base text-[12px] text-fg"
    >
      {/* OS 제목줄이 없는 창이다 — 툴바가 없는 이 화면에도 끌기 · 창 버튼은 있어야 한다 */}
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

function RemoteViewerSession({ bootstrap }: { bootstrap: RemoteViewerBootstrap }) {
  const msg = useMessages();
  const t = msg.remote.viewer;
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const decoderRef = useRef<RemoteVideoCanvasDecoder | null>(null);
  const endSessionRef = useRef<((reason: RemoteViewerEndReason) => void) | null>(null);
  // 호스트에 지금 일시정지를 걸어 둔 상태인가 — 디코더 복구(pause → resume)가 사용자의 일시정지를 풀지 않게 한다.
  const pauseSentRef = useRef(false);
  // [다시 접속]이 올린다. 다시 접속은 처음부터다(§11.1) — 새 Channel · 새 디코더 · 호스트의 승인도 다시.
  const [attempt, setAttempt] = useState(0);
  const [view, setView] = useState<RemoteViewerSessionView>(REMOTE_VIEWER_SESSION_START);
  const [userPaused, setUserPaused] = useState(false);
  const [windowHidden, setWindowHidden] = useState(() => document.visibilityState === "hidden");

  const link = view.link;
  const connected = link.phase === "connected";
  // 창이 숨겨지거나 최소화되면 그릴 곳이 없다 — 호스트의 캡쳐를 멈춘다(§6.5).
  const paused = userPaused || windowHidden;
  const controlActive = link.phase === "connected" && link.permission === "control" && !paused;

  useEffect(() => {
    const onVisibility = () => setWindowHidden(document.visibilityState === "hidden");
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    // 이 시도가 아직 살아 있는 접속인가. 끊겼거나 다음 시도로 넘어가면 false — 그 뒤에 온 Channel 메시지는 버린다.
    let live = true;
    let recoveryAtMs: number[] = [];
    setView(REMOTE_VIEWER_SESSION_START);
    setUserPaused(false);
    pauseSentRef.current = false;

    const endSession = (reason: RemoteViewerEndReason, tellRust: boolean) => {
      if (!live) return;
      live = false;
      decoder.stop();
      setView((v) => endRemoteViewerSession(v, reason));
      if (tellRust) void enqueueRemoteViewerCommand("disconnect", ipc.remoteViewerDisconnect);
    };

    const decoder = new RemoteVideoCanvasDecoder(
      canvas,
      { maxWidth: bootstrap.maxWidth, maxHeight: bootstrap.maxHeight },
      {
        onFramesDone: (bytes, lastDrawn, decodeQueue) => {
          ipc
            .remoteViewerFramesDone(bytes, lastDrawn, decodeQueue)
            .catch((e: unknown) => warnRemoteViewerHotPathFailure("frames_done", e));
        },
        onNeedsNewRun: (why) => {
          console.warn(`[remote-viewer] decoder needs a new capture run: ${why}`);
          const plan = planRemoteVideoRecovery(recoveryAtMs, performance.now());
          recoveryAtMs = plan.recentAtMs;
          if (!plan.allowed) {
            endSession({ kind: "decoderFailed" }, true);
            return;
          }
          // 일시정지 중이면 다시 보기가 어차피 새 run 을 가져온다.
          if (pauseSentRef.current) return;
          void enqueueRemoteViewerCommand("pause", ipc.remoteViewerPause);
          void enqueueRemoteViewerCommand("resume", ipc.remoteViewerResume);
        },
        onFatal: (reason, detail) => {
          console.warn(`[remote-viewer] video cannot continue (${reason}): ${detail}`);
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
        decoder.submitVideoFrame(parsed.keyframe, parsed.tsMs, parsed.avcc, raw.byteLength);
        return;
      }
      // 영상 프레임만 디코드를 기다린다 — 나머지는 지금 받은 것으로 끝났다고 센다(종류 바이트까지, Rust 가 센 것과 같은 단위).
      decoder.finishLinkMessage(raw.byteLength);
      if (parsed.kind === "invalid") {
        console.warn(`[remote-viewer] dropped a link message: ${parsed.why}`);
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
      enqueueRemoteViewerCommand("connect", () => ipc.remoteViewerConnect(onLinkMessage)).catch((e: unknown) =>
        endSession({ kind: "commandFailed", message: errorMessage(e) }, false),
      );
    });

    return () => {
      const wasLive = live;
      live = false;
      decoder.stop();
      decoderRef.current = null;
      endSessionRef.current = null;
      // 이미 끊긴 접속(Rust 가 알렸거나 위에서 끊기를 보냈다)에는 다시 보내지 않는다.
      if (wasLive) void enqueueRemoteViewerCommand("disconnect", ipc.remoteViewerDisconnect);
    };
  }, [attempt, bootstrap.maxWidth, bootstrap.maxHeight]);

  useEffect(() => {
    if (!connected) {
      pauseSentRef.current = false;
      return;
    }
    if (paused === pauseSentRef.current) return;
    pauseSentRef.current = paused;
    void enqueueRemoteViewerCommand(
      paused ? "pause" : "resume",
      paused ? ipc.remoteViewerPause : ipc.remoteViewerResume,
    );
  }, [connected, paused]);

  // 입력 수집은 제어 권한 · 접속 중 · 일시정지 아님일 때만 건다 — 보기 전용에서 입력이 나가지 않는 것은 이 조건 하나다.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!controlActive || !canvas) return;
    canvas.focus();
    return attachRemoteInputCapture(canvas, {
      videoSize: () => decoderRef.current?.drawnVideoSize() ?? null,
      sendInputBatch: (events) => ipc.remoteViewerInput(events),
      releaseAll: () => ipc.remoteViewerReleaseAll(),
      onSendFailure: warnRemoteViewerHotPathFailure,
    });
  }, [controlActive, attempt]);

  const dismissNotice = (kind: RemoteHostNoticeKind) => setView((v) => dismissRemoteHostNotice(v, kind));

  return (
    <div
      data-gpv="remote-viewer-root"
      data-state={link.phase}
      className="flex h-screen w-screen flex-col bg-base text-fg"
    >
      <RemoteViewerToolbar
        hostName={bootstrap.hostName}
        view={view}
        userPaused={userPaused}
        onTogglePause={() => setUserPaused((p) => !p)}
        onToggleHangul={
          controlActive
            ? () => void ipc.remoteViewerInput([{ t: "hangulToggle" }]).catch((e: unknown) => warnRemoteViewerHotPathFailure("input", e))
            : undefined
        }
        onSelectDisplay={(displayId) =>
          void enqueueRemoteViewerCommand("select_display", () => ipc.remoteViewerSelectDisplay(displayId))
        }
        onDisconnect={() => endSessionRef.current?.({ kind: "stopped" })}
        onCloseWindow={closeRemoteViewerWindow}
      />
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
              {link.phase === "connecting"
                ? t.connecting(bootstrap.hostName)
                : t.awaitingApproval(bootstrap.hostName)}
            </div>
            <div className="text-[11px] text-fg-muted">{t.requestedPermission(bootstrap.want)}</div>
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
                <button onClick={closeRemoteViewerWindow} className={remoteViewerCardBtnCls}>
                  {t.close}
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
