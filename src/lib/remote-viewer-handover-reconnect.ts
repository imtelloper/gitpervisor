// 로그온 화면 세션이 로그온한 사용자의 앱으로 넘어갈 때(`hostHandover`) 스스로 다시 붙을지(DOCS/remote-logon-screen-design.md §4.5 (1) 3 ·
// §11 H3) — 순수 함수.
//
// "같은 주소로만"은 여기서 따로 재지 않는다: 다시 걸기는 같은 탭에서만 하고, 탭은 Rust 쪽에서 호스트 키(`ViewerTab.host_id`)에 묶여
// 있어 다른 호스트로 갈 길이 없다. 인계 공백(서비스 net 이 Bye 를 보내고 사용자 net 이 뜨기까지)에는 아무도 그 키로 받지 않아
// 시도가 connectionLost 로 끝나고, 서비스가 아직 인계 대기 중이면 Busy 로 거절된다 — 둘 다 계속할 사유다. 시간당 상한 초과
// (`denied:rejected`)를 비롯한 나머지는 다시 걸어도 같으므로 멈춘다.
import type { RemoteViewerEndReason } from "./remote-viewer-session";

export const REMOTE_VIEWER_HANDOVER_FIRST_MS = 1_000;
export const REMOTE_VIEWER_HANDOVER_MAX_INTERVAL_MS = 8_000;
/** 인계로 끊긴 때부터 이만큼 지난 뒤에는 새 시도를 시작하지 않는다 — 서비스의 인계 대기 기한(120초)과 같다. */
export const REMOTE_VIEWER_HANDOVER_LIMIT_MS = 120_000;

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
    // 서비스가 인계 대기 중에 다시 선 세션을 또 인계로 끝냈다
    case "bye":
      return reason.reason === "hostHandover";
    case "stopped":
    case "unknownToHost":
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
 * 간격은 1 → 2 → 4 → 8초, 그 뒤로 8초.
 */
export function planRemoteViewerHandoverReconnect(input: {
  reason: RemoteViewerEndReason;
  attempts: number;
  sinceHandoverMs: number;
}): RemoteViewerHandoverReconnectPlan {
  if (input.attempts === 0) {
    if (input.reason.kind !== "bye" || input.reason.reason !== "hostHandover") return { kind: "none" };
  } else if (!remoteViewerHandoverGapReason(input.reason)) {
    return { kind: "giveUp" };
  }
  const retryInMs = Math.min(REMOTE_VIEWER_HANDOVER_FIRST_MS * 2 ** input.attempts, REMOTE_VIEWER_HANDOVER_MAX_INTERVAL_MS);
  if (input.sinceHandoverMs + retryInMs > REMOTE_VIEWER_HANDOVER_LIMIT_MS) return { kind: "giveUp" };
  return { kind: "retry", retryInMs };
}
