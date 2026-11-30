// 이 PC 의 원격 받기 상태 한 단어 — 설정 › 원격과 타이틀바 원격 패널이 같이 본다(DOCS/remote-desktop-design.md §9.4).
// check-remote-frontend.mjs 가 Node 로 직접 import 하므로 실행 시점 import 를 두지 않는다(`import type` 만).
import type { RemoteHostStatus } from "./ipc";

export type RemoteHostReceiveState = "off" | "listening" | "notListening" | "unavailable";

/**
 * "받을 수 없음"이 먼저다 — 그 실행에서는 host.json 이 켜져 있어도 받지 않으므로 "켜져 있지만 못 받음"(재시도하면 나을 수
 * 있는 실패)과 갈라 보인다. 켬은 `enabled || listening` 이다: 실제 수신만 보면 켜져 있는데 못 받는 상태를 끌 수 없다.
 */
export function remoteHostReceiveState(
  status: Pick<RemoteHostStatus, "enabled" | "listening" | "unavailableReason">,
): RemoteHostReceiveState {
  if (status.unavailableReason !== null) return "unavailable";
  if (!status.enabled && !status.listening) return "off";
  return status.listening ? "listening" : "notListening";
}
