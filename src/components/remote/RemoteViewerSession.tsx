// 원격 뷰어 창의 탭 하나 = 접속 하나(DOCS/remote-desktop-design.md §9.3 D-U5) — 디코더 · 입력 수집 · 끝난 화면.
//
// 보이지 않는 탭은 입력을 보내지 않는다(키가 엉뚱한 PC 로 가면 안 된다): 입력 수집은 보이는 탭에만 걸리고, 숨은 탭의 canvas 는
// display:none 이라 포커스도 받지 못한다. 숨은 탭은 호스트에 일시정지를 건다 — 그리지 않을 화면을 상대 PC 가 캡쳐 · 인코딩하지
// 않게. 다시 보이면 resume 이 새 캡쳐 run 을 키프레임부터 연다.
import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { useMessages } from "../../i18n/ui-language";
import {
  errorMessage,
  ipc,
  type RemoteCursorImage,
  type RemoteHostNoticeKind,
  type RemoteScreenProfile,
  type RemoteViewerBootstrap,
  type RemoteViewerTab,
} from "../../lib/ipc";
import {
  decodeRemoteDisplayThumbnail,
  remoteDisplayThumbnailsGiveUp,
  remoteDisplayThumbnailsOnOpen,
  shrinkRemoteVideoFrame,
  type RemoteDisplayThumbnailState,
} from "../../lib/remote-display-thumbnail";
import { attachRemoteInputCapture } from "../../lib/remote-input-capture";
import {
  decodeRemoteCursorImage,
  loadRemoteViewerCursorShape,
  RemoteCursorCssCache,
  remoteCursorBlobUrl,
  remoteViewerCursorCss,
  remoteViewerWantsVideoCursor,
  saveRemoteViewerCursorShape,
  type RemoteViewerCursorShape,
} from "../../lib/remote-viewer-cursor";
import {
  parseRemoteViewerLinkMessage,
  planRemoteVideoRecovery,
  probeRemoteVideoDecoder,
  RemoteVideoCanvasDecoder,
  type RemoteVideoStats,
  type RemoteViewerScale,
} from "../../lib/remote-video-decoder";
import {
  planRemoteViewerHandoverReconnect,
  remoteViewerApprovalWaitIsReconnect,
  remoteViewerHandoverFollowOf,
  type RemoteViewerHandoverFollow,
  type RemoteViewerHandoverReconnectPlan,
} from "../../lib/remote-viewer-handover-reconnect";
import { isRemoteScreenCodecName, remoteScreenCodecAvailable } from "../../lib/screen-codec-client";
import { planRemoteViewerReconnect, type RemoteViewerReconnectPlan } from "../../lib/remote-viewer-reconnect";
import {
  applyRemoteViewerLinkMessage,
  dismissRemoteHostNotice,
  endRemoteViewerSession,
  REMOTE_VIEWER_SESSION_START,
  remoteViewerDisplayModeChoice,
  remoteViewerEndReasonCode,
  remoteViewerFilesAvailability,
  type RemoteViewerEndReason,
  type RemoteViewerSessionView,
} from "../../lib/remote-viewer-session";
import { remoteViewerTabPaused } from "../../lib/remote-viewer-tabs";
import { remoteScreenProfileChoices, RemoteViewerScreenProfileSync } from "../../lib/remote-screen-profile";
import { enqueueRemoteViewerCommand, sendRemoteViewerScreenEvent, warnRemoteViewerHotPathFailure } from "./remote-viewer-commands";
import { RemoteViewerSessionControls, type RemoteViewerSnapshotResult, type RemoteViewerTabSummary } from "./RemoteViewerToolbar";

const remoteViewerCardBtnCls = "shrink-0 rounded border border-edge px-3 py-1.5 text-[12px] hover:bg-raised";
// 원격 PC 는 모니터마다 캡쳐 자식을 차례로 띄운다(한 장에 첫 장 기다림 3초까지) — 모니터 셋이 다 늦어도 들어오는 기한.
const REMOTE_DISPLAY_THUMBNAILS_WAIT_MS = 12_000;
// 도우미의 stc 인코더 이름(`NativeCaptureEncoder::ScreenCodec.name()`) — `encoderFallback` 알림의 detail 로 온다.
const REMOTE_HOST_SCREEN_CODEC_ENCODER = "stc";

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
  // H.264 안전망을 청해도 원격 PC 가 stc 로 보낸다(H.264 인코더가 없는 Linux 호스트 · H.264 후보가 다 실패한 Windows) — stc 를 포기하면 내려갈 곳이 없다.
  const hostVideoModeIsScreenCodec = view.encoderFallback === REMOTE_HOST_SCREEN_CODEC_ENCODER;
  const hostVideoModeIsScreenCodecRef = useRef(hostVideoModeIsScreenCodec);
  useEffect(() => {
    hostVideoModeIsScreenCodecRef.current = hostVideoModeIsScreenCodec;
    // 포기하고 H.264 안전망을 청했는데 다시 stc 가 온다 — 디코더는 그 장을 버리므로 화면이 아무 말 없이 멎는다. 끝내고 까닭을 보인다.
    const gaveUp = decoderRef.current?.screenCodecGaveUp() ?? null;
    if (hostVideoModeIsScreenCodec && gaveUp) endSessionRef.current?.({ kind: "decoderFailed", screen: gaveUp });
  }, [hostVideoModeIsScreenCodec]);
  const [userPaused, setUserPaused] = useState(false);
  const [videoStats, setVideoStats] = useState<RemoteVideoStats | null>(null);
  // 클립보드 공유(§7.7) — 기본 켜짐, 이 탭이 사는 동안만(저장하지 않는다). 다시 접속해도 그대로다.
  const [clipboardSync, setClipboardSync] = useState(true);
  const [windowHidden, setWindowHidden] = useState(() => document.visibilityState === "hidden");
  // 화면 배율 — 이 탭이 사는 동안만(저장하지 않는다). 다시 접속해도 그대로다.
  const [scale, setScale] = useState<RemoteViewerScale>("fit");
  // [화면] 단계와 H.264 안전망(화면 코덱이 거듭 실패했다) — 이 탭이 사는 동안만(저장하지 않는다) · 다시 접속해도 · 새 창으로 옮겨도
  // 그대로다(Rust 가 탭과 함께 들고 있다가 새 창에 준다). 접속 effect 는 ref 로 읽는다.
  const [screenProfile, setScreenProfile] = useState<RemoteScreenProfile>(tab.screenProfile);
  const [h264Fallback, setH264Fallback] = useState(tab.h264Fallback);
  const screenProfileRef = useRef(screenProfile);
  const h264FallbackRef = useRef(h264Fallback);
  // 이 탭에서 화면 코덱이 SIMD 판을 버렸다(사다리 2번째) — 다시 접속(자동 재접속 포함)해도 스칼라 판으로 시작한다. 메모리만이고 이 창에
  // 사는 동안만이다: 탭을 새 창으로 옮기면 SIMD 부터 다시 해 보고, 또 깨지면 사다리가 다시 스칼라로 내린다.
  const screenScalarRef = useRef(false);
  // 실패 뒤 초기화 장을 1초 넘게 기다린다 — 창 위에 "화면을 다시 받는 중…"
  const [screenRecovering, setScreenRecovering] = useState(false);
  useEffect(() => {
    screenProfileRef.current = screenProfile;
    h264FallbackRef.current = h264Fallback;
  });
  const [snapshotResult, setSnapshotResult] = useState<RemoteViewerSnapshotResult | null>(null);
  // 내 커서 모양 — 이 창의 웹 저장소에서 읽는다(창을 닫으면 사라진다, remote-viewer-cursor.ts). 제어 세션에서만 canvas 에 건다.
  const [cursorShape, setCursorShape] = useState<RemoteViewerCursorShape>(loadRemoteViewerCursorShape);
  // 원격 PC 가 보낸 지금 커서 모양의 CSS — 접속 시도마다 비우고, 한 번도 안 왔으면 null(화살표)이다.
  const [remoteCursorCss, setRemoteCursorCss] = useState<string | null>(null);
  // 원격 커서가 숨었다(§10-P) — 다음 모양이 오면 풀린다. 접속 시도마다 비운다.
  const [remoteCursorHidden, setRemoteCursorHidden] = useState(false);
  // 접속 effect 가 읽는 지금 선택 — 선택이 바뀌어도 접속을 다시 걸지 않는다(도중 변경은 remote_viewer_video_cursor 로 간다)
  const cursorShapeRef = useRef(cursorShape);
  useEffect(() => {
    cursorShapeRef.current = cursorShape;
  });
  // 모니터 고르기 카드의 그림(remote-display-thumbnail.ts) — 카드를 열 때 새로 청한다
  const [displayThumbnails, setDisplayThumbnails] = useState<ReadonlyMap<number, RemoteDisplayThumbnailState>>(() => new Map());
  const displayThumbnailsGiveUpRef = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (displayThumbnailsGiveUpRef.current !== null) window.clearTimeout(displayThumbnailsGiveUpRef.current);
    },
    [],
  );

  const link = view.link;
  const connected = link.phase === "connected";
  const paused = remoteViewerTabPaused({ userPaused, windowHidden, selected });
  const controlActive = link.phase === "connected" && link.permission === "control" && !paused;
  const controlConnected = link.phase === "connected" && link.permission === "control";
  const hostOs = link.phase === "connected" ? link.hostOs : null;
  const clipboardVisible = selected && !windowHidden;
  const filesAvailability = remoteViewerFilesAvailability(link);
  const canLock = controlConnected && link.canLock;
  // 로그온 화면 세션에는 클립보드가 없다(net 이 버린다) — 토글을 숨기고 내 클립보드를 보내지도 않는다
  const logonScreen = link.phase === "connected" && link.logonScreen;
  const handingOver = connected && view.notices.some((n) => n.kind === "handingOver");
  const displayModeChoice = remoteViewerDisplayModeChoice(link, view.displayId);

  const linkPhaseRef = useRef(link.phase);
  useEffect(() => {
    linkPhaseRef.current = link.phase;
  });

  // 단계는 접속해 있을 때만 보낸다. 단계를 모르는 옛 원격 PC 도 받는다 — 단계는 버리고 안전망(H.264)만 따른다
  const screenProfileSyncRef = useRef<RemoteViewerScreenProfileSync | null>(null);
  useEffect(() => {
    const sync = new RemoteViewerScreenProfileSync(
      ({ profile, h264Fallback: fallback }) =>
        enqueueRemoteViewerCommand("screen_profile", () => ipc.remoteViewerScreenProfile(sessionId, profile, fallback)),
      () => (linkPhaseRef.current === "connected" ? { profile: screenProfileRef.current, h264Fallback: h264FallbackRef.current } : null),
    );
    screenProfileSyncRef.current = sync;
    return () => sync.dispose();
  }, [sessionId]);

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

  // 자동 재접속(session-2) — 바로 접속 기기가 망 단절로 끊기면 같은 탭에서 다시 건다. 다시 걸기는 [다시 접속]과 같은 길(attempt)이라
  // Rust 가 앞 뷰어 net 을 끝낸 뒤에만 새로 띄운다(기기당 연결 한도). 타이머는 탭 닫기(언마운트) · [취소] · 다른 길의 다시 접속이
  // 지운다 — 닫은 탭이 되살아나면 안 된다.
  const frozenCanvasRef = useRef<HTMLCanvasElement>(null);
  const autoApprovedRef = useRef(false);
  // `follow` = 로그온 화면 세션의 인계 · 원격 PC 다시 시작(`remote-viewer-handover-reconnect.ts`)을 따라가는 묶음 — 바로 접속 재접속(null)과
  // 정책 · 문구가 다르다.
  const reconnectSeriesRef = useRef<{ attempts: number; firstDropAtMs: number; follow: RemoteViewerHandoverFollow | null } | null>(null);
  const reconnectTimerRef = useRef<number | null>(null);
  const [reconnect, setReconnect] = useState<{ attempt: number; retryAtMs: number; follow: RemoteViewerHandoverFollow | null } | null>(null);
  const [handoverGaveUp, setHandoverGaveUp] = useState<RemoteViewerHandoverFollow | null>(null);
  const [reconnectNowMs, setReconnectNowMs] = useState(0);

  const clearReconnectTimer = () => {
    if (reconnectTimerRef.current === null) return;
    window.clearTimeout(reconnectTimerRef.current);
    reconnectTimerRef.current = null;
  };

  // 기다리는 동안 마지막 화면을 흐리게 남긴다 — 새 시도의 디코더가 canvas 를 비우므로 그 전에 옮겨 둔다(WebGL 도 preserveDrawingBuffer 라 읽힌다).
  const freezeLastFrame = () => {
    const from = canvasRef.current;
    const to = frozenCanvasRef.current;
    if (!from || !to) return;
    to.width = from.width;
    to.height = from.height;
    if (from.width > 0 && from.height > 0) to.getContext("2d")?.drawImage(from, 0, 0);
  };

  useEffect(() => {
    if (link.phase === "connected") {
      autoApprovedRef.current = link.autoApproved;
      reconnectSeriesRef.current = null;
      setReconnect(null);
      setHandoverGaveUp(null);
      return;
    }
    if (link.phase !== "disconnected") return;
    const nowMs = performance.now();
    const previous = reconnectSeriesRef.current;
    const handoverPlan: RemoteViewerHandoverReconnectPlan =
      previous === null || previous.follow !== null
        ? planRemoteViewerHandoverReconnect({
            reason: link.reason,
            logonScreen: link.logonScreen,
            attempts: previous?.attempts ?? 0,
            sinceHandoverMs: previous === null ? 0 : nowMs - previous.firstDropAtMs,
          })
        : { kind: "none" };
    const series = previous ?? {
      attempts: 0,
      firstDropAtMs: nowMs,
      follow: handoverPlan.kind === "retry" ? remoteViewerHandoverFollowOf(link.reason, link.logonScreen) : null,
    };
    const plan: RemoteViewerReconnectPlan =
      handoverPlan.kind === "none"
        ? planRemoteViewerReconnect({
            reason: link.reason,
            autoApproved: autoApprovedRef.current,
            attempts: series.attempts,
            sinceFirstDropMs: nowMs - series.firstDropAtMs,
          })
        : handoverPlan.kind === "retry"
          ? handoverPlan
          : { kind: "stop" };
    setHandoverGaveUp(handoverPlan.kind === "giveUp" ? series.follow : null);
    if (plan.kind === "stop") {
      reconnectSeriesRef.current = null;
      setReconnect(null);
      return;
    }
    if (series.attempts === 0) freezeLastFrame();
    reconnectSeriesRef.current = series;
    setReconnect({ attempt: series.attempts + 1, retryAtMs: nowMs + plan.retryInMs, follow: series.follow });
    reconnectTimerRef.current = window.setTimeout(() => {
      reconnectTimerRef.current = null;
      series.attempts += 1;
      setAttempt((n) => n + 1);
    }, plan.retryInMs);
    return clearReconnectTimer;
  }, [link]);

  const approvalWaitIsReconnect = remoteViewerApprovalWaitIsReconnect(link.phase, reconnect?.follow ?? null);
  const reconnectWaiting = reconnect !== null && link.phase === "disconnected";
  useEffect(() => {
    if (!reconnectWaiting) return;
    setReconnectNowMs(performance.now());
    const timer = window.setInterval(() => setReconnectNowMs(performance.now()), 250);
    return () => window.clearInterval(timer);
  }, [reconnectWaiting]);

  const cancelReconnect = () => {
    clearReconnectTimer();
    reconnectSeriesRef.current = null;
    setReconnect(null);
    // 다시 거는 중이면 그 시도도 끊는다 — 끊긴 사유 "stopped" 는 다시 걸지 않는 사유다
    if (linkPhaseRef.current !== "disconnected") endSessionRef.current?.({ kind: "stopped" });
  };

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    // 이 시도가 아직 살아 있는 접속인가. 끊겼거나 다음 시도로 넘어가면 false — 그 뒤에 온 Channel 메시지는 버린다.
    let live = true;
    let recoveryAtMs: number[] = [];
    // 이 시도에서 잰 "H.264 를 푸는가" — 화면 코덱이 포기했을 때 내려갈 곳이 있는지 본다(접속 전 probe 가 채운다).
    let h264 = false;
    setView(REMOTE_VIEWER_SESSION_START);
    setVideoStats(null);
    setUserPaused(false);
    setScreenRecovering(false);
    // 앱 로그에도 10초마다 한 줄 — 사용자가 "느리다"고 할 때 숫자를 로그로 본다(이 창에는 로그 플러그인 권한이 없어 전용 커맨드로).
    let statsLoggedAtMs = 0;
    pauseSentRef.current = false;
    setRemoteCursorCss(null);
    setRemoteCursorHidden(false);
    const cursorCss = new RemoteCursorCssCache((url) => URL.revokeObjectURL(url));
    // 가장 나중에 온 커서 id — 늦게 끝난 인코딩이 그 뒤에 온 모양을 덮지 않게
    let latestCursorId: number | null = null;
    const showRemoteCursor = (id: number, image: RemoteCursorImage | undefined, hidden: boolean) => {
      setRemoteCursorHidden(hidden);
      if (hidden) return;
      latestCursorId = id;
      const cached = cursorCss.use(id);
      if (cached !== null) {
        setRemoteCursorCss(cached);
        return;
      }
      // 캐시에 없는 id 만 온 것(창을 옮긴 뒤 등) — 지금 모양을 그대로 둔다
      if (!image) return;
      const decoded = decodeRemoteCursorImage(image);
      if (!decoded) {
        console.warn(`[remote-viewer] session #${sessionId}: dropped a cursor shape ${image.w}x${image.h} that does not check out`);
        return;
      }
      remoteCursorBlobUrl(decoded).then(
        (url) => {
          const css = cursorCss.put(id, url, decoded.hotX, decoded.hotY);
          if (css !== null && live && latestCursorId === id) setRemoteCursorCss(css);
        },
        (e: unknown) => console.warn(`[remote-viewer] session #${sessionId}: cursor shape not drawn: ${errorMessage(e)}`),
      );
    };

    const endSession = (reason: RemoteViewerEndReason, tellRust: boolean) => {
      if (!live) return;
      live = false;
      decoder.stop();
      setView((v) => endRemoteViewerSession(v, reason));
      if (tellRust) void enqueueRemoteViewerCommand("disconnect", () => ipc.remoteViewerDisconnect(sessionId));
    };

    // 초기화 요청은 앞서 보낸 장 요청(그린 장 수)이 뷰어 net 에 들어간 뒤에 보낸다 — 두 커맨드는 앱의 다른 스레드에서 돌아 순서가 보장되지 않는다.
    // 호스트는 보낸 초기화 장을 아직 안 그렸으면 초기화 요청을 거르므로(DOCS/remote-screen-codec-design.md §5.2-3), 그 장 자체를 못 푼 뒤의 초기화가
    // 그린 수보다 먼저 닿으면 걸러져 5초 재청구까지 화면이 멎는다.
    let screenRequestSent: Promise<void> = Promise.resolve();
    const decoder = new RemoteVideoCanvasDecoder(
      canvas,
      { maxWidth: bootstrap.maxWidth, maxHeight: bootstrap.maxHeight },
      {
        onFramesDone: (bytes, lastDrawn, decodeQueue) => {
          ipc
            .remoteViewerFramesDone(sessionId, bytes, lastDrawn, decodeQueue)
            .catch((e: unknown) => warnRemoteViewerHotPathFailure("frames_done", e));
        },
        onNeedsNewRun: (why, catchUp) => {
          console.warn(`[remote-viewer] session #${sessionId}: decoder needs a new capture run: ${why}`);
          // 따라잡기는 오류가 아니다 — 디코더가 자기 한도로 이미 걸렀다
          if (!catchUp) {
            const plan = planRemoteVideoRecovery(recoveryAtMs, performance.now());
            recoveryAtMs = plan.recentAtMs;
            if (!plan.allowed) {
              endSession({ kind: "decoderFailed" }, true);
              return;
            }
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
            const screenTotals = decoder.screenCodecTotals();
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
                codec: stats.codec,
                screenSimd: screenTotals.simd,
                screenFailures: screenTotals.failures,
                screenStalls: screenTotals.stalls,
              })
              .catch((e: unknown) => warnRemoteViewerHotPathFailure("video_stats", e));
          }
        },
        onScreenRequest: (runId, drawn, upTo, viewerMs) => {
          screenRequestSent = ipc
            .remoteViewerScreenRequest(sessionId, runId, drawn, upTo, viewerMs)
            .catch((e: unknown) => warnRemoteViewerHotPathFailure("screen_request", e));
        },
        onScreenReset: (runId) => {
          const requestSent = screenRequestSent;
          void enqueueRemoteViewerCommand("screen_reset", () => requestSent.then(() => ipc.remoteViewerScreenReset(sessionId, runId)));
        },
        onScreenCodecEvent: (event) => sendRemoteViewerScreenEvent(sessionId, "main", event),
        onScreenScalarChosen: () => {
          screenScalarRef.current = true;
        },
        onScreenRecovering: (recovering) => {
          if (live) setScreenRecovering(recovering);
        },
        // 사다리의 끝. H.264 안전망은 아직 남긴다 — 원격 PC 가 H.264 를 내고 이 창이 풀 수 있으면 거기로, 아니면 요약을 보이고 끝낸다
        onScreenCodecGaveUp: (giveUp) => {
          console.warn(`[remote-viewer] session #${sessionId}: the screen codec gave up: ${JSON.stringify(giveUp)}`);
          const count = decoder.screenCodecTotals().failures;
          if (!h264 || hostVideoModeIsScreenCodecRef.current) {
            sendRemoteViewerScreenEvent(sessionId, "main", { kind: "gaveUp", count, then: "endSession" });
            endSession({ kind: "decoderFailed", screen: giveUp }, true);
            return;
          }
          sendRemoteViewerScreenEvent(sessionId, "main", { kind: "gaveUp", count, then: "h264" });
          setH264Fallback(true);
          h264FallbackRef.current = true;
          screenProfileSyncRef.current?.sync();
        },
        onFatal: (reason, detail) => {
          console.warn(`[remote-viewer] session #${sessionId}: video cannot continue (${reason}): ${detail}`);
          endSession(
            reason === "protocolViolation" ? { kind: "protocolViolation" } : { kind: "decoderUnsupported", detail },
            true,
          );
        },
      },
      { screenScalar: screenScalarRef.current },
    );
    decoderRef.current = decoder;
    endSessionRef.current = (reason) => endSession(reason, true);

    const onLinkMessage = (raw: ArrayBuffer) => {
      if (!live) return;
      const parsed = parseRemoteViewerLinkMessage(new Uint8Array(raw));
      if (parsed.kind === "video") {
        // 새 창으로 옮겨 온 직후에는 옛 run 의 프레임이 머리보다 먼저 올 수 있다 — 디코더가 버리고 바이트만 돌려준다
        decoder.submitVideoFrame(parsed.keyframe, parsed.tsMs, parsed.payload, raw.byteLength);
        return;
      }
      // 영상 프레임만 디코드를 기다린다 — 나머지는 지금 받은 것으로 끝났다고 센다(종류 바이트까지, Rust 가 센 것과 같은 단위).
      decoder.finishLinkMessage(raw.byteLength);
      if (parsed.kind === "invalid") {
        console.warn(`[remote-viewer] session #${sessionId}: dropped a link message: ${parsed.why}`);
        return;
      }
      const message = parsed.message;
      if (message.type === "CursorShape") {
        showRemoteCursor(message.id, message.image, message.hidden === true);
        return;
      }
      if (message.type === "DisplayThumbnail") {
        const image = message.image ? decodeRemoteDisplayThumbnail(message.image) : null;
        if (message.image && !image) console.warn(`[remote-viewer] session #${sessionId}: dropped a malformed thumbnail of display ${message.displayId}`);
        setDisplayThumbnails((states) => new Map(states).set(message.displayId, image ? { kind: "image", image } : { kind: "none" }));
        return;
      }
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

    // H.264 디코더가 없는 PC(Windows N 등)도 화면 코덱을 풀 수 있으면 접속한다 — 그때는 화면 코덱이 실패했을 때의 안전망만 없다.
    void probeRemoteVideoDecoder().then((unsupported) => {
      if (!live) return;
      const screenCodec = remoteScreenCodecAvailable();
      h264 = unsupported === null;
      if (!h264 && !screenCodec) {
        endSession({ kind: "decoderUnsupported", detail: unsupported ?? "" }, false);
        return;
      }
      // 인계 묶음의 시도만 짧은 다이얼로 건다 — 첫 접속 · [다시 접속] · 바로 접속 재접속은 느린 중계를 위해 기한 20초를 그대로 쓴다
      const handover = (reconnectSeriesRef.current?.follow ?? null) !== null;
      const videoCursor = remoteViewerWantsVideoCursor(cursorShapeRef.current);
      const h264Fallback = h264 && h264FallbackRef.current;
      enqueueRemoteViewerCommand("connect", () =>
        ipc.remoteViewerConnect(sessionId, onLinkMessage, handover, videoCursor, screenCodec, h264Fallback, screenProfileRef.current),
      ).catch((e: unknown) => endSession({ kind: "commandFailed", message: errorMessage(e) }, false));
    });

    // 정리에서 끊지 않는다 — 이 컴포넌트가 내려가는 것은 탭 닫기(닫기 커맨드가 끊는다) · 새 창으로 옮기기(접속이 살아 옮겨 가야 한다) ·
    // 창 닫기(Rust 의 Destroyed 훅이 끊는다)이고, StrictMode 의 두 번째 마운트가 옮겨 온 접속을 끊으면 안 된다.
    return () => {
      live = false;
      decoder.stop();
      // 이 시도의 blob URL 을 놓는다 — 아직 인코딩 중인 것은 끝나는 대로 캐시가 놓는다
      cursorCss.dispose();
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

  // 디코더는 접속마다 새로 만든다 — 다시 접속해도 고른 배율을 다시 건다(위 effect 가 같은 커밋에서 먼저 돈다).
  useEffect(() => {
    decoderRef.current?.setViewScale(scale);
  }, [scale, attempt, sessionId]);

  // stc 의 요청 창은 왕복 시간으로 정한다 — 앱 수준 왕복(Ping)이 있으면 그것, 없으면 경로의 RTT.
  const rttMs = view.linkHealth?.rttMs ?? view.path?.rttMs ?? null;
  useEffect(() => {
    decoderRef.current?.setRttMs(rttMs);
  }, [rttMs, attempt, sessionId]);

  // 접속이 서면 단계를 한 번 더 맞춘다 — 새 창으로 옮겨 온 탭은 Hello 를 다시 보내지 않는다(살아 있는 세션에 갈아 탄다). 고르기는
  // 옮기기 전 값(tab.screenProfile)이라 같은 값이 가고, 호스트는 아무것도 하지 않는다.
  useEffect(() => {
    if (!connected) return;
    screenProfileSyncRef.current?.sync();
  }, [connected, attempt, sessionId]);

  const pickScreenProfile = (profile: RemoteScreenProfile) => {
    // 실패로 H.264 에 내려왔던 탭도 사용자가 단계를 고르면 화면 코덱을 처음부터 다시 쓴다 — 안전망 중 고르기는 H.264 자리를 보이므로
    // 전에 쓰던 단계를 골라도 change 가 난다.
    if (h264FallbackRef.current) decoderRef.current?.retryScreenCodec();
    setScreenProfile(profile);
    setH264Fallback(false);
    screenProfileRef.current = profile;
    h264FallbackRef.current = false;
    screenProfileSyncRef.current?.sync();
  };

  useEffect(() => {
    if (snapshotResult === null) return;
    const timer = window.setTimeout(() => setSnapshotResult(null), 2_000);
    return () => window.clearTimeout(timer);
  }, [snapshotResult]);

  // 스냅샷은 canvas 에 지금 그려진 그대로다 — 창에 맞춤(WebGL)이면 보이는 크기, 100% 면 받은 영상 크기. 그림은 클립보드로만 가고
  // 로그에는 실패 사유만 남긴다. 파일 저장은 PNG 바이트를 Rust 에 넘기는 것까지가 이 창의 몫이다 — 대화상자 · 쓰기는 Rust 가 한다
  // (이 창은 저장 대화상자 · 파일 쓰기 권한을 받지 않는다, T11).
  const snapshotPngOf = (canvas: HTMLCanvasElement) =>
    new Promise<Blob>((resolve, reject) =>
      canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error("the canvas has no picture"))), "image/png"),
    );

  const openDisplayPicker = () => {
    if (link.phase !== "connected") return;
    const showingId = view.displayId ?? link.displays.find((display) => display.primary)?.id ?? link.displays[0]?.id ?? 0;
    const canvas = canvasRef.current;
    const showingFrame = canvas ? shrinkRemoteVideoFrame(canvas) : null;
    setDisplayThumbnails((states) => remoteDisplayThumbnailsOnOpen(states, link.displays.map((display) => display.id), showingId, showingFrame));
    void enqueueRemoteViewerCommand("display_thumbnails", () => ipc.remoteViewerDisplayThumbnails(sessionId));
    // 옛 원격 PC 는 답하지 않고, 잡을 수 없는 모니터(Wayland 의 고르지 않은 것)는 답이 오지 않는다 — 기다림을 끝낸다
    if (displayThumbnailsGiveUpRef.current !== null) window.clearTimeout(displayThumbnailsGiveUpRef.current);
    displayThumbnailsGiveUpRef.current = window.setTimeout(() => {
      displayThumbnailsGiveUpRef.current = null;
      setDisplayThumbnails(remoteDisplayThumbnailsGiveUp);
    }, REMOTE_DISPLAY_THUMBNAILS_WAIT_MS);
  };

  const saveSnapshot = () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    snapshotPngOf(canvas)
      .then((blob) => blob.arrayBuffer())
      .then((buffer) => ipc.remoteViewerSaveSnapshot(new Uint8Array(buffer)))
      .then(
        // 사용자가 저장 창을 닫았으면 null — 조용히 끝난다
        (savedPath) => {
          if (savedPath !== null) setSnapshotResult("saved");
        },
        (e: unknown) => {
          console.warn(`[remote-viewer] session #${sessionId}: snapshot save failed: ${errorMessage(e)}`);
          setSnapshotResult("saveFailed");
        },
      );
  };

  const copySnapshot = () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    let copied: Promise<void>;
    try {
      // ClipboardItem 에 Promise 를 넘긴다 — WebKit 은 누른 그 순간(사용자 동작 안)에 쓰기를 시작해야 허락한다.
      copied = navigator.clipboard.write([new ClipboardItem({ "image/png": snapshotPngOf(canvas) })]);
    } catch (e) {
      copied = Promise.reject(e);
    }
    copied.then(
      () => setSnapshotResult("copied"),
      (e: unknown) => {
        console.warn(`[remote-viewer] session #${sessionId}: snapshot copy failed: ${errorMessage(e)}`);
        setSnapshotResult("failed");
      },
    );
  };

  // 커서는 제어 세션에서만 건다 — 보기 전용 세션은 지금 그대로(브라우저 기본 커서). 화살표 · 아직 안 온 원격 모양은 빈 값이라 기본으로 돌아간다.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    canvas.style.cursor = controlConnected ? remoteViewerCursorCss(cursorShape, remoteCursorCss, remoteCursorHidden) : "";
  }, [controlConnected, cursorShape, remoteCursorCss, remoteCursorHidden]);

  // 입력 수집은 제어 권한 · 접속 중 · 일시정지 아님(= 보이는 탭)일 때만 건다 — 보기 전용 · 숨은 탭에서 입력이 나가지 않는 것은 이 조건 하나다.
  // 탭을 고르면 이 조건이 서면서 그 탭의 canvas 가 포커스를 받는다.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!controlActive || !hostOs || !canvas) return;
    canvas.focus();
    return attachRemoteInputCapture(canvas, {
      hostOs,
      videoSize: () => decoderRef.current?.drawnVideoSize() ?? null,
      sendInputBatch: (events) => ipc.remoteViewerInput(sessionId, events),
      releaseAll: () => ipc.remoteViewerReleaseAll(sessionId),
      onSendFailure: warnRemoteViewerHotPathFailure,
      onUserInput: (nowMs) => decoderRef.current?.noteUserInput(nowMs),
    });
  }, [controlActive, hostOs, attempt, sessionId]);

  // 클립보드 공유의 대상 판정은 Rust 가 한다(창 포커스 · 제어 접속은 Rust 가 안다) — 이 탭은 보이는가 · 토글만 알린다. 일시정지는
  // 조건이 아니다(화면을 멈춰도 복사 · 붙여넣기는 된다).
  useEffect(() => {
    void enqueueRemoteViewerCommand("clipboard_sync", () =>
      ipc.remoteViewerClipboardSync(sessionId, clipboardVisible, clipboardSync && !logonScreen),
    );
  }, [sessionId, clipboardVisible, clipboardSync, logonScreen]);

  const dismissNotice = (kind: RemoteHostNoticeKind) => setView((v) => dismissRemoteHostNotice(v, kind));
  const screenProfileChoices = link.phase === "connected" ? remoteScreenProfileChoices(link.minor, h264Fallback) : null;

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
            screenProfile={
              screenProfileChoices
                ? {
                    value: screenProfile,
                    choices: screenProfileChoices,
                    h264Fallback,
                    now: videoStats?.size ?? null,
                    onChange: pickScreenProfile,
                  }
                : undefined
            }
            onScreenRefresh={connected && isRemoteScreenCodecName(videoStats?.codec) ? () => decoderRef.current?.requestScreenRefresh() : undefined}
            onSecureAttention={
              controlActive && link.hostOs === "windows"
                ? () =>
                    void ipc
                      .remoteViewerInput(sessionId, [{ t: "secureAttention" }])
                      .catch((e: unknown) => warnRemoteViewerHotPathFailure("input", e))
                : undefined
            }
            onToggleHangul={
              controlActive
                ? () =>
                    void ipc
                      .remoteViewerInput(sessionId, [{ t: "hangulToggle" }])
                      .catch((e: unknown) => warnRemoteViewerHotPathFailure("input", e))
                : undefined
            }
            scale={connected ? { value: scale, onChange: setScale } : undefined}
            snapshot={connected && videoStats?.size ? { result: snapshotResult, onCopy: copySnapshot, onSave: saveSnapshot } : undefined}
            cursor={
              controlConnected
                ? {
                    value: cursorShape,
                    onChange: (shape) => {
                      // 화살표 ↔ 점은 영상 속 커서가 그대로라 보내지 않는다 — 원격 PC 는 바뀔 때마다 캡처를 다시 띄운다
                      const on = remoteViewerWantsVideoCursor(shape);
                      if (on !== remoteViewerWantsVideoCursor(cursorShape)) {
                        void enqueueRemoteViewerCommand("video_cursor", () => ipc.remoteViewerVideoCursor(sessionId, on));
                      }
                      setCursorShape(shape);
                      saveRemoteViewerCursorShape(shape);
                    },
                  }
                : undefined
            }
            clipboardSync={
              controlConnected && !logonScreen ? { enabled: clipboardSync, onToggle: () => setClipboardSync((on) => !on) } : undefined
            }
            files={
              filesAvailability
                ? {
                    availability: filesAvailability,
                    onOpen: () => void enqueueRemoteViewerCommand("open_files", () => ipc.remoteViewerOpenFiles(sessionId)),
                  }
                : undefined
            }
            lock={
              canLock
                ? {
                    lockOnEnd: view.lockOnEnd,
                    onLockNow: () => void enqueueRemoteViewerCommand("lock_host", () => ipc.remoteViewerLockHost(sessionId)),
                    onToggleLockOnEnd: () => {
                      const on = !view.lockOnEnd;
                      // 먼저 그린다. 켜기를 보내지 못하면 끈다 — 켜졌다고 보이는데 원격 PC 는 모르는 일이 없게. 끄기가 실패하면 원격 PC 가
                      // 그래도 잠근다(더 안전한 쪽)라 두고, 그 사이 다시 접속했어도 새 상태를 켜 버리지 않는다
                      setView((v) => ({ ...v, lockOnEnd: on }));
                      void enqueueRemoteViewerCommand("lock_on_end", () =>
                        ipc.remoteViewerLockOnEnd(sessionId, on).catch((e: unknown) => {
                          if (on) setView((v) => ({ ...v, lockOnEnd: false }));
                          throw e;
                        }),
                      );
                    },
                  }
                : undefined
            }
            displayMode={
              displayModeChoice
                ? {
                    choice: displayModeChoice,
                    // 메뉴는 바뀐 목록(Displays)이 와야 새 값을 보인다 — 실패하면 displayModeFailed 알림이 오고 메뉴는 지금 값 그대로다
                    onChange: (displayId, width, height) =>
                      void enqueueRemoteViewerCommand("set_display_mode", () =>
                        ipc.remoteViewerSetDisplayMode(sessionId, displayId, width, height),
                      ),
                  }
                : undefined
            }
            onSelectDisplay={(displayId) =>
              void enqueueRemoteViewerCommand("select_display", () => ipc.remoteViewerSelectDisplay(sessionId, displayId))
            }
            displayThumbnails={{ states: displayThumbnails, onOpen: openDisplayPicker }}
            onOpenDisplayWindow={(displayId, displayNumber) =>
              void enqueueRemoteViewerCommand("open_display_window", () => ipc.remoteViewerOpenDisplayWindow(sessionId, displayId, displayNumber))
            }
            reconnectPending={reconnect !== null}
            // 재접속 대기 중이면 그 타이머를 멈추고, 접속(또는 다시 거는 시도)이 살아 있으면 "stopped" 로 끊는다
            onDisconnect={cancelReconnect}
          />,
          controlsSlot,
        )}
      {connected &&
        // "넘겨받는 중"은 줄이 아니라 멈춘 화면 위에 그린다(아래) — 영상이 다시 오면 저절로 내려간다
        view.notices.filter((notice) => notice.kind !== "handingOver").map((notice) => (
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
      {connected && view.loweredToViewNotice && (
        <div
          data-gpv="remote-viewer-lowered-to-view"
          className="flex shrink-0 items-center gap-2 border-b border-warn/40 bg-warn/10 px-3 py-1 text-[11px] text-warn"
        >
          <span className="min-w-0 flex-1 break-words">{t.loweredToView}</span>
          <button
            title={t.noticeDismiss}
            aria-label={t.noticeDismiss}
            onClick={() => setView((v) => ({ ...v, loweredToViewNotice: false }))}
            className="shrink-0 rounded p-0.5 hover:bg-warn/20"
          >
            <X size={12} aria-hidden />
          </button>
        </div>
      )}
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
        {/* 배율이면 창보다 큰 화면을 스크롤바로 옮겨 본다 — 휠은 원격으로 가므로 스크롤은 스크롤바로만. 화가(WebGL · 2D)는 이 div 를
            상자로 재고 canvas 를 그 안에 놓는다. 창에 맞춤에서는 넘칠 일이 없다. */}
        <div data-gpv="remote-viewer-scroll" className={`absolute inset-0 ${scale === "fit" ? "overflow-hidden" : "overflow-auto"}`}>
          {/* 접속마다 같은 canvas 를 쓴다 — 디코더와 입력 수집이 이 요소를 쥔다. 접속 중이 아닐 때는 가리기만 한다. */}
          <canvas
            ref={canvasRef}
            data-gpv="remote-viewer-canvas"
            // 마지막으로 그린 장의 코덱(1초 묶음 측정) — e2e 가 훅 없이 "stc1 로 그려졌다"를 읽는다.
            data-codec={videoStats?.codec ?? ""}
            // 지금 받는 영상의 크기(1초 묶음 측정) — e2e 가 훅 없이 "[화면] 단계가 줄여 보냈다"를 읽는다.
            data-video-size={videoStats?.size ? `${videoStats.size.width}x${videoStats.size.height}` : ""}
            // stc 요청 창과 그 창을 정한 왕복 바닥(1초 묶음) — 원격 장 수 벤치가 "요청 창이 막는가"를 훅 없이 읽는다.
            data-screen-window={videoStats?.screenRequestWindow ?? ""}
            data-rtt-floor={videoStats?.rttFloorMs ?? ""}
            tabIndex={0}
            className={`h-full w-full object-contain outline-none ${connected ? "" : "invisible"}`}
          />
        </div>
        <canvas
          ref={frozenCanvasRef}
          aria-hidden
          className={`pointer-events-none absolute inset-0 h-full w-full object-contain opacity-50 blur-sm ${reconnect !== null && !connected ? "" : "hidden"}`}
        />
        {reconnect !== null && (link.phase === "disconnected" || link.phase === "connecting" || approvalWaitIsReconnect) && (
          <div
            data-gpv="remote-viewer-reconnecting"
            data-attempt={reconnect.attempt}
            className="absolute inset-0 flex flex-col items-center justify-center gap-2 p-6 text-center"
          >
            <span className="rounded bg-black/70 px-3 py-1.5 text-[12px] text-white">
              {reconnect.follow === "userApp"
                ? t.handoverReconnecting(reconnect.attempt)
                : reconnect.follow === "hostRestart"
                ? t.hostRestartReconnecting(reconnect.attempt)
                : link.phase === "disconnected"
                ? t.autoReconnectIn(Math.max(0, Math.ceil((reconnect.retryAtMs - reconnectNowMs) / 1000)), reconnect.attempt)
                : t.autoReconnectNow(reconnect.attempt)}
            </span>
            {/* 포커스를 주지 않는다 — 원격 PC 에 글을 치던 중에 끊기면 다음 Space·Enter 가 [취소]를 누른다. */}
            <button data-gpv="remote-viewer-reconnect-cancel" onClick={cancelReconnect} className={`${remoteViewerCardBtnCls} bg-panel`}>
              {t.autoReconnectCancel}
            </button>
          </div>
        )}
        {((link.phase === "awaitingApproval" && !approvalWaitIsReconnect) || (link.phase === "connecting" && reconnect === null)) && (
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
        {handingOver && (
          <div data-gpv="remote-viewer-handing-over" className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <span className="rounded bg-black/70 px-3 py-1.5 text-[12px] text-white">{t.handingOverOverlay}</span>
          </div>
        )}
        {connected && screenRecovering && !userPaused && !handingOver && (
          <div data-gpv="remote-viewer-screen-recovering" className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <span role="status" aria-live="polite" className="rounded bg-black/70 px-3 py-1.5 text-[12px] text-white">
              {t.screenRecovering}
            </span>
          </div>
        )}
        {link.phase === "connected" && userPaused && !handingOver && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
            <span className="rounded bg-black/70 px-3 py-1.5 text-[12px] text-white">{t.pausedOverlay}</span>
          </div>
        )}
        {link.phase === "disconnected" && reconnect === null && (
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
              {handoverGaveUp !== null && (
                <div data-gpv="remote-viewer-handover-gave-up" data-follow={handoverGaveUp} className="break-words text-fg-muted">
                  {handoverGaveUp === "userApp" ? t.handoverGaveUp : t.hostRestartGaveUp}
                </div>
              )}
              {!link.logonScreen && <div className="text-[11px] text-fg-dim">{t.reconnectHint}</div>}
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
