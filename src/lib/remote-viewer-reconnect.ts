// 바로 접속(autoApprove) 기기에 끊긴 뒤 스스로 다시 붙을지(DOCS/remote-rustdesk-adoption-design.md §6 F · session-2) — 순수 함수.
//
// 설계서 §11.1 "자동 재접속 없음"을 바로 접속 기기에 한해 바꾼다: 승인 창이 반복될 일이 없는 세션만 다시 붙는다. 망 단절만
// 다시 붙고, 호스트 · 사용자가 의도한 종료는 전부 멈춘다. 망 단절 뒤 호스트는 QUIC idle(30초)이 지나야 옛 세션을 놓으므로 그
// 사이의 재시도는 Busy 로 거절된다 — 재시도 중의 Busy 는 계속할 사유다.
import type { RemoteViewerEndReason } from "./remote-viewer-session";

export const REMOTE_VIEWER_RECONNECT_FIRST_MS = 1_000;
export const REMOTE_VIEWER_RECONNECT_MAX_INTERVAL_MS = 30_000;
/** 첫 끊김부터 이만큼 지난 뒤에는 새 시도를 시작하지 않는다 — 호스트가 꺼져 있으면 여기서 [다시 접속] 버튼으로 돌아간다. */
export const REMOTE_VIEWER_RECONNECT_LIMIT_MS = 120_000;

export type RemoteViewerReconnectPlan = { kind: "retry"; retryInMs: number } | { kind: "stop" };

/** `attempts` = 이 끊김 이후 이미 다시 건 횟수(첫 끊김이면 0). Busy 는 재시도가 받은 것일 때만(첫 접속의 Busy 는 진짜 사용 중이다). */
function remoteViewerReconnectReasonRetries(reason: RemoteViewerEndReason, attempts: number): boolean {
  switch (reason.kind) {
    case "connectionLost":
      return true;
    case "bye":
      return reason.reason === "connectionLost";
    case "denied":
      return reason.reason === "busy" && attempts > 0;
    // 의도한 종료 · 이 기기를 모름 · 릴레이 거절 · 규약 위반 · 이 PC 의 디코더 · 커맨드 실패 — 다시 걸어도 같다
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
 * `autoApproved` = 이 탭에서 마지막으로 선 세션의 `HelloAck.autoApproved`(재시도가 다시 선 세션이 false 면 다음 끊김부터 멈춘다).
 * `sinceFirstDropMs` = 이번 재시도 묶음의 첫 끊김부터 지난 시간. 간격은 1 → 2 → 4 → 8 → 16 → 30초(상한).
 */
export function planRemoteViewerReconnect(input: {
  reason: RemoteViewerEndReason;
  autoApproved: boolean;
  attempts: number;
  sinceFirstDropMs: number;
}): RemoteViewerReconnectPlan {
  if (!input.autoApproved || !remoteViewerReconnectReasonRetries(input.reason, input.attempts)) return { kind: "stop" };
  const retryInMs = Math.min(REMOTE_VIEWER_RECONNECT_FIRST_MS * 2 ** input.attempts, REMOTE_VIEWER_RECONNECT_MAX_INTERVAL_MS);
  if (input.sinceFirstDropMs + retryInMs > REMOTE_VIEWER_RECONNECT_LIMIT_MS) return { kind: "stop" };
  return { kind: "retry", retryInMs };
}
