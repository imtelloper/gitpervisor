// 호스트 승인 창의 두 [허용] 버튼이 언제 눌릴 수 있는가(DOCS/remote-desktop-design.md §5.4). DOM 을 모르는 순수 함수 —
// 쓰는 곳은 components/remote/RemoteHostApprovalDialog.tsx.
//
// 승인 창은 사용자가 다른 일을 하는 도중에 뜬다. 등록된 기기를 쥔 상대는 그 순간을 고를 수 있으므로, 터미널·편집기에
// 치던 키와 누르려던 클릭이 그대로 "허용"이 되면 안 된다(예: 셸 자동완성 `…<Tab><Tab>…<Enter>`).

/** 창이 뜬 뒤, 그리고 타자로 보이는 키가 닿은 뒤 이만큼 조용해야 [허용] 버튼이 눌린다. */
export const REMOTE_APPROVAL_ARM_DELAY_MS = 1_500;
/** 새로 추가한 기기의 첫 제어 승인은 [제어 허용]을 이만큼 묶는다 — 전화로 유도된 승인에 대한 마찰(§5.4, T1). */
const REMOTE_FIRST_CONTROL_WAIT_MS = 10_000;

/** `quietSinceMs` = 창이 뜬 시각, 또는 그 뒤 타자로 보이는 키가 마지막으로 닿은 시각. */
export function remoteApprovalAllowIsArmed(quietSinceMs: number, nowMs: number): boolean {
  return nowMs - quietSinceMs >= REMOTE_APPROVAL_ARM_DELAY_MS;
}

/**
 * 승인 창이 떠 있는 동안 눌린 키가 `quietSinceMs` 를 어떻게 바꾸는가.
 *
 * Enter · Space 로 [허용]을 누르는 길은 막지 않는다 — 키보드만 쓰는 사용자가 승인할 표준 경로다. 대신 타자가 이어지는
 * 동안에는 버튼이 풀리지 않게 한다: 풀리기 전의 모든 키와, 풀린 뒤의 Tab · Shift · Enter · Space 가 아닌 키는
 * 다른 곳에 치던 타자로 보고 기다림을 처음부터 다시 잰다.
 */
export function remoteApprovalQuietSinceAfterKey(quietSinceMs: number, nowMs: number, key: string): number {
  const usesTheDialog = key === "Tab" || key === "Shift" || key === "Enter" || key === " ";
  return remoteApprovalAllowIsArmed(quietSinceMs, nowMs) && usesTheDialog ? quietSinceMs : nowMs;
}

/** 첫 제어 승인의 묶음이 풀리기까지 남은 초(올림) — 묶음이 없거나 지났으면 0. */
export function remoteApprovalControlWaitSecs(
  firstControlApproval: boolean,
  shownAtMs: number,
  nowMs: number,
): number {
  if (!firstControlApproval) return 0;
  return Math.max(0, Math.ceil((shownAtMs + REMOTE_FIRST_CONTROL_WAIT_MS - nowMs) / 1000));
}
