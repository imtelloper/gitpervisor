// 설정 › 원격의 "로그아웃 상태에서도 접속" 판정(DOCS/remote-logon-screen-design.md §3.3 · §4.4 · §7.3).
// check-remote-frontend.mjs 가 Node 로 직접 import 하므로 실행 시점 import 를 두지 않는다(`import type` 만).
import type { RemoteHostPeer, RemoteLogonAccessAction, RemoteLogonAccessStatus, RemoteLogonLeaseForUi } from "./ipc";

export type RemoteLogonHostOs = "windows" | "macos" | "linux";

/** 기기 줄의 스위치를 켤 수 있는가 — 안 되면 그 이유(툴팁 문구를 고른다). macOS 는 이번 범위지만 로그인 창 서비스(L2~)가 아직 없다. */
export type RemoteLogonAccessAvailability = "available" | "needsAutoApprove" | "macosPending" | "linuxUnsupported";

export function remoteLogonAccessAvailability(
  os: RemoteLogonHostOs,
  peer: Pick<RemoteHostPeer, "allowControl" | "autoApprove">,
): RemoteLogonAccessAvailability {
  switch (os) {
    case "linux":
      return "linuxUnsupported";
    case "macos":
      return "macosPending";
    case "windows":
      return peer.allowControl && peer.autoApprove ? "available" : "needsAutoApprove";
    default: {
      const never: never = os;
      return never;
    }
  }
}

/** 기기를 켠 뒤의 승격 동작 — 서비스가 없으면 등록까지(enable), 있으면 사본만 다시 쓴다(refresh). 첫 기기냐가 아니라 서비스가 있느냐로 가른다. */
export function remoteLogonAccessActionForTurningOn(status: Pick<RemoteLogonAccessStatus, "serviceInstalled">): RemoteLogonAccessAction {
  return status.serviceInstalled ? "refresh" : "enable";
}

/** 기기를 끄거나 지운 뒤 서비스도 지울지 물을 때인가 — 켜 둔 기기가 하나도 안 남았는데 서비스가 있다. 묻기만 한다(자동으로 지우지 않는다). */
export function remoteLogonAccessOffersDisable(
  status: Pick<RemoteLogonAccessStatus, "serviceInstalled">,
  peersAfter: Pick<RemoteHostPeer, "logonAccess">[],
): boolean {
  return status.serviceInstalled && !peersAfter.some((peer) => peer.logonAccess);
}

/** 설정의 서비스 줄에 띄울 안내 하나(우선순위 순). none 밖의 것은 전부 승격 버튼 하나로 푼다. */
export type RemoteLogonServiceNotice = "none" | "serviceMissing" | "startDisabled" | "copyMissing" | "keyChanged" | "copyStale";

export function remoteLogonServiceNotice(
  status: Pick<RemoteLogonAccessStatus, "serviceInstalled" | "startDisabled" | "storePresent">,
  lease: Pick<RemoteLogonLeaseForUi, "copyDrift"> | null,
  anyLogonPeer: boolean,
): RemoteLogonServiceNotice {
  if (!status.serviceInstalled) return anyLogonPeer ? "serviceMissing" : "none";
  // 업데이트 설치가 끝까지 못 가 꺼진 채 남았다(설계서 §5.2) — 기기가 없어도 알린다: 서비스만 남아 있다
  if (status.startDisabled) return "startDisabled";
  if (!anyLogonPeer) return "none";
  if (!status.storePresent) return "copyMissing";
  const drift = lease?.copyDrift ?? null;
  // 저장소 폴더는 있는데 서비스가 쓸 사본이 없다 — 지워졌거나 서비스가 저장소를 거절했다
  if (drift?.copyMissing) return "copyMissing";
  if (drift?.endpointDiffers) return "keyChanged";
  if (drift && (drift.relayDiffers || drift.missingPeers.length > 0)) return "copyStale";
  return "none";
}

/** 안내를 푸는 승격 동작. 서비스가 없으면 등록부터 해야 한다. */
export function remoteLogonServiceNoticeAction(notice: Exclude<RemoteLogonServiceNotice, "none">): RemoteLogonAccessAction {
  return notice === "serviceMissing" ? "enable" : "refresh";
}
