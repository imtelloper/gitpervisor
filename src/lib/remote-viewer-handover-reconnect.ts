// 로그온 화면 세션이 로그온한 사용자의 앱으로 넘어갈 때(`hostHandover`), 그리고 로그온 화면 서비스가 멈추며 세션을 끝낼 때
// (`hostShutdown` — 원격 PC 가 꺼지거나 다시 시작한다) 스스로 다시 붙을지(DOCS/remote-logon-screen-design.md §4.5 (1) 3 · (2) · §11 H3) — 순수 함수.
//
// "같은 주소로만"은 여기서 따로 재지 않는다: 다시 걸기는 같은 탭에서만 하고, 탭은 Rust 쪽에서 호스트 키(`ViewerTab.host_id`)에 묶여
// 있어 다른 호스트로 갈 길이 없다. 인계 공백(서비스 net 이 Bye 를 보내고 사용자 net 이 뜨기까지)에는 아무도 그 키로 받지 않아
// 시도가 connectionLost 로 끝나고, 서비스가 아직 인계 대기 중이면 Busy 로 거절된다 — 둘 다 계속할 사유다. 시간당 상한 초과
// (`denied:rejected`)를 비롯한 나머지는 다시 걸어도 같으므로 멈춘다.
import type { RemoteViewerEndReason, RemoteViewerLinkView } from "./remote-viewer-session";

// 사용자 net 은 Bye 뒤 0.5~2.2초에 선다(0.95.12 VM 실측). 그 안에 끝나는 시도는 Busy(서비스가 아직 키를 쥠)뿐이라 초반을 촘촘히 둔다 —
// 아무도 키를 안 쥔 공백의 시도는 끝나지 않고 뷰어 net 기한(`VIEWER_CONNECT_TIMEOUT_MS` 20초)까지 버틴다. 그 안에서 QUIC Initial
// 재전송이 PTO 지수 백오프로 벌어져 사용자 net 이 선 뒤에도 수 초를 기다렸으므로(0.95.13 VM: 첫 화면 13초), 이 묶음의 시도는
// `handover` 로 걸어 뷰어 net 이 같은 엔드포인트에서 다이얼을 짧게 끊어 다시 건다(`viewer_handover_dial_attempt_ms` — 새 net 을
// 띄우는 아래 간격보다 싸다: 릴레이 연결을 다시 하지 않는다). 실패한 시도는 원격 PC 의 어느 상한에도 들어가지 않는다(로그온 화면
// 시간당 6세션은 시작한 세션만, 거절 대기는 승인 거절 · 철회만).
export const REMOTE_VIEWER_HANDOVER_INTERVALS_MS = [500, 1_000, 1_000, 2_000, 4_000, 8_000] as const;
/** 인계로 끊긴 때부터 이만큼 지난 뒤에는 새 시도를 시작하지 않는다 — 서비스의 인계 대기 기한(120초)과 같다. */
export const REMOTE_VIEWER_HANDOVER_LIMIT_MS = 120_000;

/** 이 묶음이 무엇을 기다리는가 — 문구만 가른다(간격 · 기한 · 짧은 다이얼은 같다). */
export type RemoteViewerHandoverFollow = "userApp" | "hostRestart";

/**
 * 끊긴 세션이 스스로 따라갈 끝인가. `logonScreen` = 끊긴 세션이 로그온 화면 세션이었다(`RemoteViewerLinkView` 의 disconnected.logonScreen).
 * `hostShutdown` 은 로그온 화면 세션일 때만 따라간다 — 그 세션에 이 사유를 보내는 것은 멈추는 서비스뿐이고(시스템 종료 · 다시 시작 ·
 * 업데이트), 켜지면 같은 키로 다시 받는다. 사용자 앱의 `hostShutdown`(앱을 껐다 · 서비스 없는 PC 의 로그오프)은 받을 쪽이 다시 서지 않는다.
 * 0.96.7 VM: 다시 시작 2회 중 1회, 뷰어가 끝나는 서비스 세션에 붙어 있다가 이 Bye 를 받고 [다시 접속]에서 멈췄다.
 */
export function remoteViewerHandoverFollowOf(reason: RemoteViewerEndReason, logonScreen: boolean): RemoteViewerHandoverFollow | null {
  if (reason.kind !== "bye") return null;
  if (reason.reason === "hostHandover") return "userApp";
  if (reason.reason === "hostShutdown" && logonScreen) return "hostRestart";
  return null;
}

/**
 * "승인을 기다리는 중" 대신 다시 접속 중 카드를 그리는가. `follow` = 지금 묶음이 따라가는 것(묶음이 없거나 바로 접속 재접속이면 null).
 * 로그온 화면 서비스는 끝나는 콘솔(로그오프 중) · 전환 중인 콘솔에서 접속을 받은 채 새 로그온 화면이 설 때까지 쥔다
 * (DOCS/remote-logon-screen-design.md §4.3 끝나는 콘솔) — 그동안 뷰어 net 의 상태는 승인 대기에 머문다(`Granted` 뒤 `HelloAck` 전).
 * 그때 "원격 PC 에 승인 창이 떠 있다"는 틀린 안내다. 따라가는 묶음은 로그온 접속을 켠 기기에서만 열리고 그 기기는 바로 접속 기기라
 * 승인 창을 기다릴 일이 없다.
 */
export function remoteViewerApprovalWaitIsReconnect(phase: RemoteViewerLinkView["phase"], follow: RemoteViewerHandoverFollow | null): boolean {
  return phase === "awaitingApproval" && follow !== null;
}

export type RemoteViewerHandoverReconnectPlan =
  /** 인계로 끊긴 것이 아니다 — 바로 접속 재접속(`remote-viewer-reconnect.ts`)이나 [다시 접속] 버튼에 맡긴다. */
  | { kind: "none" }
  | { kind: "retry"; retryInMs: number }
  /** 인계를 기다리다 멈췄다 — [다시 접속] 버튼. */
  | { kind: "giveUp" };

/** 인계 재시도 중에 받은 끝 사유가 "사용자 net 이 아직 안 섰다"는 뜻인가. */
function remoteViewerHandoverGapReason(reason: RemoteViewerEndReason): boolean {
  switch (reason.kind) {
    case "connectionLost":
      return true;
    case "denied":
      return reason.reason === "busy";
    // 서비스가 인계 대기 중에 다시 선 세션을 또 인계로 끝냈다 · 멈추는 서비스가 막 받은 접속을 `hostShutdown` 으로 끝냈다
    case "bye":
      return reason.reason === "hostHandover" || reason.reason === "hostShutdown";
    // 원격 PC 를 다시 시작하면 멈추는 서비스 net 이 막 붙은 연결을 말없이 닫는다. 뷰어 net 은 그것을 "이 기기를 모름"으로 읽는다
    // (닫는 코드가 같다) — 방금까지 세션을 주던 호스트라 인계를 따라가는 중에는 공백으로 본다(0.96.4 VM: 여기서 멈췄다).
    // 정말 페어가 지워졌으면 기한(`REMOTE_VIEWER_HANDOVER_LIMIT_MS`)에서 멈춘다
    case "unknownToHost":
      return true;
    case "stopped":
    case "relayRefused":
    case "protocolViolation":
    case "decoderUnsupported":
    case "decoderFailed":
    case "pinUnsupported":
    case "commandFailed":
      return false;
    default: {
      const never: never = reason;
      return never;
    }
  }
}

/**
 * `attempts` = 이 인계로 이미 다시 건 횟수(인계 Bye 를 막 받았으면 0). `sinceHandoverMs` = 인계 Bye 를 받은 때부터 지난 시간.
 * `logonScreen` = 끊긴 세션이 로그온 화면 세션이었다 — 묶음을 시작할지 정할 때만 본다(`remoteViewerHandoverFollowOf`).
 * 간격은 `REMOTE_VIEWER_HANDOVER_INTERVALS_MS` 차례, 그 뒤로 마지막 값.
 * 다시 시작을 따라가는 묶음도 기한이 같다 — VM 의 다시 시작은 11 ~ 57초였고(0.96.8) 실제 PC 는 재지 않았다. 2분을 넘기면 [다시 접속] 버튼이다.
 */
export function planRemoteViewerHandoverReconnect(input: {
  reason: RemoteViewerEndReason;
  logonScreen: boolean;
  attempts: number;
  sinceHandoverMs: number;
}): RemoteViewerHandoverReconnectPlan {
  if (input.attempts === 0) {
    if (remoteViewerHandoverFollowOf(input.reason, input.logonScreen) === null) return { kind: "none" };
  } else if (!remoteViewerHandoverGapReason(input.reason)) {
    return { kind: "giveUp" };
  }
  const intervals = REMOTE_VIEWER_HANDOVER_INTERVALS_MS;
  const retryInMs = intervals[Math.min(input.attempts, intervals.length - 1)];
  if (input.sinceHandoverMs + retryInMs > REMOTE_VIEWER_HANDOVER_LIMIT_MS) return { kind: "giveUp" };
  return { kind: "retry", retryInMs };
}
