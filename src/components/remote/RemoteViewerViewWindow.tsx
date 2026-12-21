// 보조 화면 창 — 원격 PC 의 다른 모니터를 같은 접속 안에서 따로 보는 창(주 창의 모니터 카드 [새 창]). 라벨은 다른 뷰어 창과 같은
// `remote-viewer-<n>` 이라 같은 커맨드 허용 목록 아래에 있다. 무엇을 볼지(세션 · 화면 번호 · 모니터)는 붙을 때 Rust 가 라벨로 정한다.
// 접속이 끝나면 스스로 닫는다 — 승인 · 끊기 · 다시 접속은 주 창의 몫이다.
import { useEffect, useRef, useState } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type RemoteOs, type RemotePermission, type RemoteViewerBootstrap } from "../../lib/ipc";
import { attachRemoteInputCapture } from "../../lib/remote-input-capture";
import { isRemoteScreenCodecName, type RemoteScreenGiveUp } from "../../lib/screen-codec-client";
import {
  parseRemoteViewerLinkMessage,
  planRemoteVideoRecovery,
  probeRemoteVideoDecoder,
  RemoteScreenLadderMemory,
  RemoteVideoCanvasDecoder,
  type RemoteVideoCodecName,
} from "../../lib/remote-video-decoder";
import { WindowControls } from "../WindowControls";
import { closeRemoteViewerWindow, sendRemoteViewerScreenEvent, warnRemoteViewerHotPathFailure } from "./remote-viewer-commands";

// "silent" = 기다린 지 오래인데 영상 머리도 ViewEnded 도 없다. v0.28.0 이하 호스트는 OpenView 를 모르는 메시지로 조용히 버리고,
// HelloAck 에 보조 화면 능력 표시가 없어 미리 알 수 없다. 표시만 바꾸고 수신은 그대로라 늦게라도 영상이 오면 "showing" 이 된다.
// "needsH264" = 옛 호스트(또는 gsc 를 못 띄운 호스트)가 이 모니터를 H.264 로 보내는데 이 PC 에 H.264 디코더가 없다.
// "failed" 의 `screen` = 화면 코덱 사다리의 끝(요약 · 적재 실패) — 없으면 붙기 · 디코더의 다른 실패다.
type RemoteViewWindowPhase =
  | { kind: "waiting" }
  | { kind: "silent" }
  | { kind: "showing" }
  | { kind: "ended" }
  | { kind: "needsH264" }
  | { kind: "failed"; error: string; screen?: RemoteScreenGiveUp };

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
    case "needsH264":
      return t.viewWindowNeedsH264;
    case "failed":
      return phase.screen ? t.viewWindowScreenCodecGaveUp(phase.screen) : t.viewWindowAttachFailed(phase.error);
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
  const [codec, setCodec] = useState<RemoteVideoCodecName | null>(null);
  // 지금 받는 영상의 크기("1280x720") — 주 창의 [화면] 단계가 이 화면도 줄여 보내는지 e2e 가 훅 없이 읽는다.
  const [videoSize, setVideoSize] = useState("");
  // 회복 예산(30초에 5번)은 다시 붙기를 건너 살아야 한다 — effect 안에 두면 붙을 때마다 비워져 실패하는 창이 끝없이 다시 붙는다.
  const recoveryAtMsRef = useRef<number[]>([]);
  // 결과가 아니라 Promise 를 둔다 — 옛 호스트의 H.264 머리가 탐침보다 먼저 와도 onFatal 이 답을 기다려 단계를 정한다.
  const h264ProbeRef = useRef<Promise<string | null> | null>(null);
  // 화면 코덱이 SIMD 판을 버렸다 — 다시 붙어도(새 실행 · [다시 보기]) 스칼라로 시작한다. 이 창이 사는 동안만.
  const screenScalarRef = useRef(false);
  // 사다리의 횟수 · 새 실행 시각 · 누계 — 사다리의 새 실행 단계가 다시 붙어 디코더를 새로 만들어도 이어진다. [다시 보기]가 처음부터로 돌린다.
  const screenLadderRef = useRef(new RemoteScreenLadderMemory());
  const [screenRecovering, setScreenRecovering] = useState(false);

  // 붙기 한 번 = 새 Channel 하나 · 호스트의 새 캡쳐 실행 하나(키프레임부터). H.264 디코더 복구 · [다시 보기]도 다시 붙는다.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let live = true;
    let sessionId: number | null = null;
    let permission: RemotePermission | null = null;
    let hostOs: RemoteOs | null = null;
    let runIsH264 = false;
    const h264Probe = (h264ProbeRef.current ??= probeRemoteVideoDecoder());
    // 초기화 요청은 앞서 보낸 장 요청이 들어간 뒤에 — 주 창(RemoteViewerSession)과 같은 이유다
    let screenRequestSent: Promise<void> = Promise.resolve();
    const recoveryAllowed = () => {
      const plan = planRemoteVideoRecovery(recoveryAtMsRef.current, performance.now());
      recoveryAtMsRef.current = plan.recentAtMs;
      return plan.allowed;
    };
    setPhase({ kind: "waiting" });
    setCodec(null);
    setVideoSize("");
    setScreenRecovering(false);
    // ponytail: 창마다 기둥 수(1 · 2 · 4)만큼 Worker 를 띄운다 — 4K 창 넷이면 16개. 잰 값이 문제를 보이면 Worker 하나가 기둥 여럿을 차례로 푼다.
    // 보조 창은 setRttMs 를 부르지 않는다(경로 · 링크 상태는 주 창에만 온다) — 요청 창이 늘 2 라 왕복 100ms 길에서 초당 약 20장이 천장이다.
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
          if (recoveryAllowed()) {
            setAttempt((n) => n + 1);
            return;
          }
          // 멈추지 않으면 디코더가 장을 계속 청해 [다시 보기]까지 호스트가 아무도 안 보는 화면을 인코딩해 보낸다
          decoder.stop();
          if (live) setPhase({ kind: "failed", error: why });
        },
        onStats: (stats) => {
          if (!live) return;
          setCodec(stats.codec);
          setVideoSize(stats.size ? `${stats.size.width}x${stats.size.height}` : "");
        },
        // 화면 번호는 Rust 가 이 창의 라벨로 정한다 — 이 창은 자기 번호를 모른다
        onScreenRequest: (runId, drawn, upTo, viewerMs) => {
          if (sessionId === null) return;
          screenRequestSent = ipc
            .remoteViewerScreenRequest(sessionId, runId, drawn, upTo, viewerMs)
            .catch((e: unknown) => warnRemoteViewerHotPathFailure("screen_request", e));
        },
        onScreenReset: (runId) => {
          if (sessionId === null) return;
          const id = sessionId;
          screenRequestSent
            .then(() => ipc.remoteViewerScreenReset(id, runId))
            .catch((e: unknown) => warnRemoteViewerHotPathFailure("screen_reset", e));
        },
        onScreenCodecEvent: (event) => sendRemoteViewerScreenEvent(sessionId, "extra", event),
        onScreenScalarChosen: () => {
          screenScalarRef.current = true;
        },
        onScreenRecovering: (recovering) => {
          if (live) setScreenRecovering(recovering);
        },
        // 사다리의 끝(새 Worker · 새 실행은 디코더 · onNeedsNewRun 이 이미 했다). 주 창처럼 세션을 H.264 안전망으로 내리면 주 화면까지
        // H.264 가 된다 — 이 창만 실패 단계로 두고 [다시 보기]를 기다린다.
        onScreenCodecGaveUp: (giveUp) => {
          console.warn(`[remote-viewer] extra view: the screen codec gave up: ${JSON.stringify(giveUp)}`);
          sendRemoteViewerScreenEvent(sessionId, "extra", { kind: "gaveUp", count: decoder.screenCodecTotals().failures, then: "viewFailed" });
          // 포기한 디코더는 오는 장을 버리며 곧바로 다음 장을 청한다 — 멈추지 않으면 [다시 보기]까지 호스트가 이 화면을 계속 인코딩해 보낸다.
          // 요청이 끊기면 호스트는 이미 보낸 장(요청 창 이하) 뒤로 쉰다. 그 몫은 [다시 보기]의 붙기 · 창 닫기가 셈에서 뺀다
          decoder.stop();
          if (live) setPhase({ kind: "failed", error: giveUp.loadDetail ?? "screen codec gave up", screen: giveUp });
        },
        onFatal: (reason, detail) => {
          console.warn(`[remote-viewer] extra view: video cannot continue (${reason}): ${detail}`);
          if (reason !== "decoderUnsupported" || !runIsH264) {
            if (live) setPhase({ kind: "failed", error: detail });
            return;
          }
          void h264Probe.then((unsupported) => {
            if (live) setPhase(unsupported === null ? { kind: "failed", error: detail } : { kind: "needsH264" });
          });
        },
      },
      { screenScalar: screenScalarRef.current, screenLadder: screenLadderRef.current },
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
          runIsH264 = message.screen === undefined;
          // 먼저 세운다 — startVideoRun 이 곧바로 onFatal 을 부르면 그 단계가 이것을 덮어야 한다
          setPhase({ kind: "showing" });
          decoder.startVideoRun(message);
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
        {showing && isRemoteScreenCodecName(codec) && (
          <button
            data-gpv="remote-viewer-view-refresh"
            title={t.screenRefreshTitle}
            onClick={() => decoderRef.current?.requestScreenRefresh()}
            className="mr-2 rounded px-2 py-0.5 text-[11px] text-fg-dim hover:bg-raised hover:text-fg"
          >
            {t.screenRefresh}
          </button>
        )}
        {showing && codec !== null && (
          <span data-gpv="remote-viewer-view-codec" data-tauri-drag-region className="mr-2 text-[11px] text-fg-dim">
            {codec}
          </span>
        )}
        <WindowControls onClose={closeRemoteViewerWindow} />
      </header>
      <div className="relative min-h-0 flex-1 bg-black">
        <canvas
          ref={canvasRef}
          data-gpv="remote-viewer-view-canvas"
          data-codec={codec ?? ""}
          data-video-size={videoSize}
          tabIndex={0}
          className={`h-full w-full object-contain outline-none ${showing || phase.kind === "ended" ? "" : "invisible"}`}
        />
        {showing && screenRecovering && (
          <div data-gpv="remote-viewer-view-screen-recovering" className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <span role="status" aria-live="polite" className="rounded bg-black/70 px-3 py-1.5 text-[12px] text-white">
              {t.screenRecovering}
            </span>
          </div>
        )}
        {phase.kind !== "showing" && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 p-6 text-center text-[12px]">
            <span className={`max-w-md rounded bg-black/70 px-3 py-1.5 text-white ${phase.kind === "failed" ? "text-danger" : ""}`}>
              {remoteViewWindowNotice(phase, t)}
            </span>
            {phase.kind !== "waiting" && (
              <div className="flex gap-2">
                <button
                  data-gpv="remote-viewer-view-reopen"
                  onClick={() => {
                    screenLadderRef.current.restart();
                    setAttempt((n) => n + 1);
                  }}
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
