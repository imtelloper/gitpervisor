// 원격 데스크톱(DOCS/remote-desktop-design.md) — 원격 패널·설정 "원격" 범주·호스트 승인 모달이 같이 쓰는 상태.
//
// 서버 상태(수신 상태·기기 목록·저장된 PC)는 react-query 캐시가 정본이고 여기에는 **키**만 둔다. 스토어에
// 담는 것은 캐시에 둘 수 없는 것 하나 — 호스트 net 이 밀어 보낸 미결 승인 요청이다.
import type { QueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";

import {
  ipc,
  type RemoteHostApprovalRequest,
  type RemoteHostSession,
  type RemoteHostStatus,
} from "../lib/ipc";

export const REMOTE_QUERY_KEYS = {
  hostStatus: ["remote-host-status"],
  hostConfig: ["remote-host-config"],
  hostAddress: ["remote-host-address"],
  hostPeers: ["remote-host-peers"],
  hostAudit: ["remote-host-audit"],
  openh264Status: ["remote-openh264-status"],
  logonAccess: ["remote-logon-access"],
  logonLease: ["remote-logon-lease"],
  viewerIdentity: ["remote-viewer-identity"],
  viewerHosts: ["remote-viewer-hosts"],
} as const;

interface RemoteDesktopState {
  /** 호스트 쪽: 이 PC 에서 승인을 기다리는 접속 요청 — 메인 창의 승인 모달이 보인다. */
  hostApproval: RemoteHostApprovalRequest | null;
}

export const useRemoteDesktop = create<RemoteDesktopState>(() => ({ hostApproval: null }));

// 미결 승인 요청이 이벤트·응답으로 바뀔 때마다 오른다. 상태 조회가 떠 있는 사이에 올랐으면 그 조회에 실린
// pendingApproval 이 더 낡은 값이다 — 그대로 덮으면 방금 뜬 승인 창이 닫히거나 방금 응답한 창이 다시 뜬다.
let remoteHostApprovalRevision = 0;

function setRemoteHostApproval(request: RemoteHostApprovalRequest | null): void {
  remoteHostApprovalRevision += 1;
  useRemoteDesktop.setState({ hostApproval: request });
}

/** 이 요청이 아직 떠 있으면 내린다 — 늦게 끝난 응답이 그 사이 새로 온 요청을 지우지 않게 id 를 대조한다. */
export function dismissRemoteHostApproval(requestId: string): void {
  if (useRemoteDesktop.getState().hostApproval?.requestId === requestId) setRemoteHostApproval(null);
}

/**
 * `remote_host_status` 조회 — 거기 실린 미결 승인 요청으로 승인 창도 맞춘다. `remote://host-approval` 은 그 순간
 * 떠 있는 창에만 닿아서, 메인 창이 리로드되면 진행 중이던 승인 창이 사라지고 요청은 60초 뒤 자동 거절된다.
 */
export async function fetchRemoteHostStatus(): Promise<RemoteHostStatus> {
  const revisionAtRequest = remoteHostApprovalRevision;
  const status = await ipc.remoteHostStatus();
  if (revisionAtRequest === remoteHostApprovalRevision) {
    useRemoteDesktop.setState({ hostApproval: status.pendingApproval });
  }
  return status;
}

const remoteEventClients = new WeakSet<QueryClient>();

/**
 * 호스트 net 이 올리는 이벤트를 캐시·스토어에 반영한다. 창 수명 동안 살아 있어야 하므로 해제하지 않는다
 * (`attachRepoEvents` 와 같다) — 버튼과 승인 모달이 둘 다 부르고, 같은 QueryClient 에는 한 번만 붙는다.
 */
export function attachRemoteHostEvents(qc: QueryClient): void {
  if (remoteEventClients.has(qc)) return;
  remoteEventClients.add(qc);
  void listen<RemoteHostApprovalRequest | null>("remote://host-approval", (e) => {
    setRemoteHostApproval(e.payload);
  });
  void listen<RemoteHostSession | null>("remote://host-session", (e) => {
    qc.setQueryData<RemoteHostStatus>(REMOTE_QUERY_KEYS.hostStatus, (old) =>
      old ? { ...old, session: e.payload } : old,
    );
    // 상태를 아직 한 번도 못 읽은 창은 위에서 덮을 캐시가 없다 — 다시 읽게 한다.
    void qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.hostStatus });
    // 세션이 열리고 닫히면 기기의 마지막 접속 시각과 접속 기록이 바뀐다.
    void qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.hostPeers });
    void qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.hostAudit });
  });
  void listen<RemoteHostStatus>("remote://host-status", (e) => {
    qc.setQueryData<RemoteHostStatus>(REMOTE_QUERY_KEYS.hostStatus, e.payload);
    setRemoteHostApproval(e.payload.pendingApproval);
  });
}
