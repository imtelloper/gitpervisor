// 보조 화면 창 — 원격 PC 의 다른 모니터를 같은 접속 안에서 따로 보는 창(주 창의 모니터 카드 [새 창]). 라벨은 다른 뷰어 창과 같은
// `remote-viewer-<n>` 이라 같은 커맨드 허용 목록 아래에 있다. 무엇을 볼지(세션 · 화면 번호 · 모니터)는 붙을 때 Rust 가 라벨로 정한다.
// 접속이 끝나면 스스로 닫는다 — 승인 · 끊기 · 다시 접속은 주 창의 몫이다.
import { useEffect, useRef, useState } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type RemoteOs, type RemotePermission, type RemoteViewerBootstrap } from "../../lib/ipc";
import { attachRemoteInputCapture } from "../../lib/remote-input-capture";
import { parseRemoteViewerLinkMessage, planRemoteVideoRecovery, RemoteVideoCanvasDecoder } from "../../lib/remote-video-decoder";
import { WindowControls } from "../WindowControls";
import { closeRemoteViewerWindow, warnRemoteViewerHotPathFailure } from "./remote-viewer-commands";

// "silent" = 기다린 지 오래인데 영상 머리도 ViewEnded 도 없다. v0.28.0 이하 호스트는 OpenView 를 모르는 메시지로 조용히 버리고,
// HelloAck 에 보조 화면 능력 표시가 없어 미리 알 수 없다. 표시만 바꾸고 수신은 그대로라 늦게라도 영상이 오면 "showing" 이 된다.
type RemoteViewWindowPhase =
  | { kind: "waiting" }
  | { kind: "silent" }
  | { kind: "showing" }
  | { kind: "ended" }
  | { kind: "failed"; error: string };

// 주 창의 축소 화면 대기(REMOTE_DISPLAY_THUMBNAILS_WAIT_MS 12초)보다 조금 길게 — 새 캡쳐 실행은 축소 화면보다 첫 키프레임이 늦다
const REMOTE_VIEW_WINDOW_SILENT_AFTER_MS = 15_000;

function remoteViewWindowNotice(phase: Exclude<RemoteViewWindowPhase, { kind: "showing" }>, t: Messages["remote"]["viewer"]): string {
  switch (phase.kind) {
    case "waiting":
      return t.viewWindowWaiting;
    case "silent":
      return t.viewWindowSilent;
    case "ended":
      return t.viewWindowEnded;
    case "failed":
      return t.viewWindowAttachFailed(phase.error);
    default: {
      const unreachable: never = phase;
      return unreachable;
    }
  }
}

export function RemoteViewerViewWindow({ bootstrap }: { bootstrap: RemoteViewerBootstrap }) {
  const t = useMessages().remote.viewer;
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const decoderRef = useRef<RemoteVideoCanvasDecoder | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [phase, setPhase] = useState<RemoteViewWindowPhase>({ kind: "waiting" });
  const [title, setTitle] = useState<string | null>(null);
  const [control, setControl] = useState<{ sessionId: number; hostOs: RemoteOs } | null>(null);

  // 붙기 한 번 = 새 Channel 하나 · 호스트의 새 캡쳐 실행 하나(키프레임부터). 디코더 복구 · [다시 보기]도 다시 붙는다.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let live = true;
    let sessionId: number | null = null;
    let permission: RemotePermission | null = null;
    let hostOs: RemoteOs | null = null;
    let recoveryAtMs: number[] = [];
    setPhase({ kind: "waiting" });
    const decoder = new RemoteVideoCanvasDecoder(
      canvas,
      { maxWidth: bootstrap.maxWidth, maxHeight: bootstrap.maxHeight },
      {
        onFramesDone: (bytes) => {
          if (sessionId === null) return;
          // 이 창이 그린 것은 호스트 사다리의 재료가 아니다(주 화면 것만) — 바이트만 돌려준다
          ipc.remoteViewerFramesDone(sessionId, bytes, null, 0).catch((e: unknown) => warnRemoteViewerHotPathFailure("frames_done", e));
        },
        onNeedsNewRun: (why) => {
          console.warn(`[remote-viewer] extra view: decoder needs a new capture run: ${why}`);
          const plan = planRemoteVideoRecovery(recoveryAtMs, performance.now());
          recoveryAtMs = plan.recentAtMs;
          if (plan.allowed) setAttempt((n) => n + 1);
          else setPhase({ kind: "failed", error: why });
        },
        onStats: () => {},
        // 보조 화면은 늘 H.264 다 — 호스트가 이 창에 자체 화면 코덱을 청하지 않고, 뷰어 net 은 그런 실행을 규약 위반으로 끊는다.
        // 그래서 아래 셋은 불리지 않는다(당김 요청 · 초기화는 주 화면 하나의 규약이다).
        onScreenRequest: () => {},
        onScreenReset: () => {},
        onScreenCodecGaveUp: (why) => {
          if (live) setPhase({ kind: "failed", error: why });
        },
        onFatal: (reason, detail) => {
          console.warn(`[remote-viewer] extra view: video cannot continue (${reason}): ${detail}`);
          if (live) setPhase({ kind: "failed", error: detail });
        },
      },
    );
    decoderRef.current = decoder;

    const onLinkMessage = (raw: ArrayBuffer) => {
      if (!live) return;
      const parsed = parseRemoteViewerLinkMessage(new Uint8Array(raw));
      if (parsed.kind === "video") {
        decoder.submitVideoFrame(parsed.keyframe, parsed.tsMs, parsed.payload, raw.byteLength);
        return;
      }
      decoder.finishLinkMessage(raw.byteLength);
      if (parsed.kind === "invalid") {
        console.warn(`[remote-viewer] extra view: dropped a link message: ${parsed.why}`);
        return;
      }
      const message = parsed.message;
      switch (message.type) {
        case "VideoHeader":
          decoder.startVideoRun(message);
          setPhase({ kind: "showing" });
          return;
        case "ViewEnded":
          setPhase({ kind: "ended" });
          return;
        case "State":
          if (message.state.phase === "disconnected") {
            live = false;
            closeRemoteViewerWindow();
          } else if (message.state.phase === "connected") {
            permission = message.state.permission;
            hostOs = message.state.hostOs;
            if (sessionId !== null && permission === "control") setControl({ sessionId, hostOs });
          }
          return;
        default:
          // 주 창의 몫(경로 · 알림 · 커서 모양 등)은 Rust 가 이 창으로 보내지 않는다
          return;
      }
    };

    ipc.remoteViewerViewAttach(onLinkMessage).then(
      (attached) => {
        if (!live) return;
        sessionId = attached.sessionId;
        setTitle(t.viewWindowTitle(attached.hostName, attached.displayNumber));
        // 붙기가 먼저 보낸 마지막 상태(Connected)는 이 답보다 먼저 온다
        if (permission === "control" && hostOs !== null) setControl({ sessionId, hostOs });
      },
      (e: unknown) => {
        if (live) setPhase({ kind: "failed", error: errorMessage(e) });
      },
    );

    return () => {
      live = false;
      decoder.stop();
      decoderRef.current = null;
      setControl(null);
    };
    // t 는 언어가 바뀔 때만 바뀐다 — 이 창은 부트스트랩 때 한 번 정한다
  }, [attempt, bootstrap.maxWidth, bootstrap.maxHeight]);

  const waiting = phase.kind === "waiting";
  useEffect(() => {
    if (!waiting) return;
    const timer = window.setTimeout(() => {
      setPhase((current) => (current.kind === "waiting" ? { kind: "silent" } : current));
    }, REMOTE_VIEW_WINDOW_SILENT_AFTER_MS);
    return () => window.clearTimeout(timer);
  }, [waiting, attempt]);

  // 입력은 제어 세션이고 화면이 살아 있을 때만 — 주 창의 수집과 같은 규칙이다. 좌표는 Rust 가 이 화면 기준(ViewInput)으로 보낸다.
  const showing = phase.kind === "showing";
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!control || !showing || !canvas) return;
    canvas.focus();
    return attachRemoteInputCapture(canvas, {
      hostOs: control.hostOs,
      videoSize: () => decoderRef.current?.drawnVideoSize() ?? null,
      sendInputBatch: (events) => ipc.remoteViewerInput(control.sessionId, events),
      releaseAll: () => ipc.remoteViewerReleaseAll(control.sessionId),
      onSendFailure: warnRemoteViewerHotPathFailure,
      onUserInput: (nowMs) => decoderRef.current?.noteUserInput(nowMs),
    });
  }, [control, showing]);

  return (
    <div data-gpv="remote-viewer-view-root" data-state={phase.kind} className="flex h-screen w-screen flex-col bg-base text-fg">
      {/* OS 제목줄이 없는 창이다 */}
      <header data-tauri-drag-region className="flex h-8 shrink-0 select-none items-center border-b border-edge bg-panel pl-3">
        <span data-tauri-drag-region className="min-w-0 flex-1 truncate text-[12px] text-fg-dim">
          {title ?? ""}
        </span>
        <WindowControls onClose={closeRemoteViewerWindow} />
      </header>
      <div className="relative min-h-0 flex-1 bg-black">
        <canvas
          ref={canvasRef}
          data-gpv="remote-viewer-view-canvas"
          tabIndex={0}
          className={`h-full w-full object-contain outline-none ${showing || phase.kind === "ended" ? "" : "invisible"}`}
        />
        {phase.kind !== "showing" && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 p-6 text-center text-[12px]">
            <span className={`max-w-md rounded bg-black/70 px-3 py-1.5 text-white ${phase.kind === "failed" ? "text-danger" : ""}`}>
              {remoteViewWindowNotice(phase, t)}
            </span>
            {phase.kind !== "waiting" && (
              <div className="flex gap-2">
                <button
                  data-gpv="remote-viewer-view-reopen"
                  onClick={() => setAttempt((n) => n + 1)}
                  className="rounded border border-edge bg-panel px-3 py-1.5 hover:bg-raised"
                >
                  {t.viewWindowReopen}
                </button>
                <button onClick={closeRemoteViewerWindow} className="rounded border border-edge bg-panel px-3 py-1.5 hover:bg-raised">
                  {t.close}
                </button>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
