// 설정 › 원격 기기 줄의 "로그아웃 상태에서도 접속"과 그 서비스 상태 줄(DOCS/remote-logon-screen-design.md §3.3 · §4.4 · §7.3).
// 켜기는 두 단계다 — host.json 에 적고(일반 권한), 이어서 승격 enable · refresh 가 서비스 사본에 넣는다. 승격이 실패하면 host.json 도
// 되돌린다(켜진 것처럼 보이는데 사본에 없는 상태를 남기지 않게). 끄기는 백엔드가 승격 없이 사본에서 뺀다.
import { useQuery } from "@tanstack/react-query";
import { useEffect } from "react";

import type { Messages } from "../../../i18n/messages";
import { currentMessages, useMessages } from "../../../i18n/ui-language";
import { ipc, type RemoteHostPeer, type RemoteLogonAccessAction } from "../../../lib/ipc";
import { isMac, isWindows } from "../../../lib/platform";
import {
  remoteLogonAccessActionForTurningOn,
  remoteLogonAccessAvailability,
  remoteLogonAccessOffersDisable,
  remoteLogonServiceNotice,
  remoteLogonServiceNoticeAction,
  type RemoteLogonAccessAvailability,
  type RemoteLogonHostOs,
} from "../../../lib/remote-logon-access";
import { REMOTE_QUERY_KEYS } from "../../../stores/remote";
import { useUi } from "../../../stores/ui";
import { remoteHeadingCls, useRemoteAction } from "../../remote/remote-panel-parts";

type RemoteSettingsText = Messages["remote"]["settings"];
type RemoteAction = ReturnType<typeof useRemoteAction>;

/** 업데이트 설치가 POSTINSTALL 전에 끝나 서비스가 DISABLED 로 남았으면(설계서 §5.2 · P8) 앱 시작 때 한 번 알린다 — 서비스 줄은 설정 ›
 *  원격을 열어야만 보여서, 안 열면 로그아웃 상태 접속이 말없이 꺼진 채 간다. dev 는 서비스를 등록하지 않는다(§5.3). */
export function useRemoteLogonStartupNotice() {
  useEffect(() => {
    if (!isWindows || import.meta.env.DEV) return;
    // 시작 직후의 IPC 몰림과 겹치지 않게 잠깐 미룬다
    const timer = setTimeout(() => {
      ipc
        .remoteLogonAccessStatus()
        .then((status) => {
          if (remoteLogonServiceNotice(status, null, false) !== "startDisabled") return;
          const msg = currentMessages().remote;
          useUi.getState().pushToast(
            "error",
            msg.settings.logonNotice.startDisabled,
            { label: msg.panel.openSettings, run: () => useUi.getState().openSettings("remote") },
            { durationMs: null },
          );
        })
        .catch((e: unknown) => console.warn("[remote-logon] service check at startup failed", e));
    }, 5000);
    return () => clearTimeout(timer);
  }, []);
}

const remoteLogonHostOs: RemoteLogonHostOs = isWindows ? "windows" : isMac ? "macos" : "linux";
const remoteLogonBtnCls =
  "shrink-0 rounded border border-edge px-2 py-0.5 text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50";

function remoteLogonAvailabilityTitle(t: RemoteSettingsText, availability: RemoteLogonAccessAvailability): string {
  switch (availability) {
    case "available":
      return t.logonAccessTitle;
    case "needsAutoApprove":
      return t.logonAccessNeedsAutoApprove;
    case "macosPending":
      return t.logonAccessMacPending;
    case "linuxUnsupported":
      return t.logonAccessLinux;
    default: {
      const never: never = availability;
      return never;
    }
  }
}

/** 켜 둔 기기가 하나도 안 남았는데 서비스가 있으면 지울지 묻는다 — 자동으로 지우지 않는다(설계서 §3.3). */
export async function offerRemoteLogonDisableWhenNoneLeft(
  t: RemoteSettingsText,
  action: RemoteAction,
  peersAfter: Pick<RemoteHostPeer, "logonAccess">[],
  reload: () => Promise<unknown>,
): Promise<void> {
  if (!isWindows) return;
  const status = await ipc.remoteLogonAccessStatus();
  if (!remoteLogonAccessOffersDisable(status, peersAfter)) return;
  useUi.getState().askConfirm({
    title: t.logonAccessDisableTitle,
    message: t.logonAccessDisableMessage,
    confirmLabel: t.logonAccessDisableConfirm,
    onConfirm: () =>
      void action.run(async () => {
        await ipc.remoteLogonAccessSet("disable");
        await reload();
      }),
  });
}

export function RemoteLogonAccessSwitch({
  peer,
  peers,
  action,
  reload,
}: {
  peer: RemoteHostPeer;
  peers: RemoteHostPeer[];
  action: RemoteAction;
  reload: () => Promise<unknown>;
}) {
  const t = useMessages().remote.settings;
  const availability = remoteLogonAccessAvailability(remoteLogonHostOs, peer);
  const usable = availability === "available";

  const turnOn = () =>
    useUi.getState().askConfirm({
      title: t.logonAccessUacTitle,
      message: t.logonAccessEnableMessage(peer.name),
      confirmLabel: t.logonAccessContinue,
      onConfirm: () =>
        void action.run(async () => {
          await ipc.remoteHostPeerUpdate(peer.viewerId, peer.name, peer.allowControl, peer.autoApprove, true);
          try {
            const status = await ipc.remoteLogonAccessStatus();
            await ipc.remoteLogonAccessSet(remoteLogonAccessActionForTurningOn(status));
          } catch (e) {
            // UAC 거절 · 승격 단계 실패 — host.json 만 켜진 채 남기지 않는다. 되돌리기 실패는 원래 오류를 가리지 않게 로그로만
            await ipc.remoteHostPeerUpdate(peer.viewerId, peer.name, peer.allowControl, peer.autoApprove, false).catch(
              (revertError: unknown) => console.warn("[remote-logon] revert of logonAccess failed", peer.viewerId, revertError),
            );
            throw e;
          } finally {
            await reload();
          }
        }),
    });
  const turnOff = () =>
    void action.run(async () => {
      const updated = await ipc.remoteHostPeerUpdate(peer.viewerId, peer.name, peer.allowControl, peer.autoApprove, false);
      await reload();
      const after = peers.map((p) => (p.viewerId === updated.viewerId ? updated : p));
      await offerRemoteLogonDisableWhenNoneLeft(t, action, after, reload);
    });

  return (
    <label
      title={remoteLogonAvailabilityTitle(t, availability)}
      className={`flex shrink-0 items-center gap-1 text-[12px] ${usable ? "" : "opacity-50"}`}
    >
      <input
        type="checkbox"
        data-gpv="remote-peer-logon-access"
        data-availability={availability}
        checked={peer.logonAccess && usable}
        disabled={action.busy || !usable}
        onChange={(e) => (e.target.checked ? turnOn() : turnOff())}
        className="accent-accent"
      />
      {t.logonAccess}
    </label>
  );
}

/** 기기 목록 아래 한 줄 — 서비스 · 임대 상태와, 사본이 어긋났을 때 그것을 푸는 승격 버튼(설계서 §3.3 · §4.4). */
export function RemoteLogonServiceLine({
  peers,
  action,
  reload,
}: {
  peers: RemoteHostPeer[];
  action: RemoteAction;
  reload: () => Promise<unknown>;
}) {
  const t = useMessages().remote.settings;
  const status = useQuery({
    queryKey: REMOTE_QUERY_KEYS.logonAccess,
    queryFn: () => ipc.remoteLogonAccessStatus(),
    enabled: isWindows,
    refetchInterval: 10_000,
  });
  const lease = useQuery({
    queryKey: REMOTE_QUERY_KEYS.logonLease,
    queryFn: () => ipc.remoteHostLogonLease(),
    enabled: isWindows,
    refetchInterval: 2_000,
  });
  const anyLogonPeer = peers.some((p) => p.logonAccess);

  if (!isWindows) {
    return peers.length === 0 ? null : (
      <div data-gpv="remote-logon-unsupported" className="text-[11px] text-fg-dim">
        {isMac ? t.logonAccessMacPending : t.logonAccessLinux}
      </div>
    );
  }
  if (!status.data) return null;
  const notice = remoteLogonServiceNotice(status.data, lease.data ?? null, anyLogonPeer);
  const leaseText = anyLogonPeer && lease.data ? t.logonLeaseState(lease.data.state) : null;
  if (notice === "none" && leaseText === null) return null;

  const fix = (fixAction: RemoteLogonAccessAction) =>
    useUi.getState().askConfirm({
      title: t.logonAccessUacTitle,
      message: t.logonAccessRefreshMessage,
      confirmLabel: t.logonAccessContinue,
      onConfirm: () =>
        void action.run(async () => {
          try {
            await ipc.remoteLogonAccessSet(fixAction);
          } finally {
            await reload();
          }
        }),
    });

  return (
    <div data-gpv="remote-logon-service" data-notice={notice} className="space-y-1 text-[11px]">
      <div className={remoteHeadingCls}>{t.logonAccess}</div>
      {leaseText !== null && <div className="text-fg-dim">{leaseText}</div>}
      {notice !== "none" && (
        <div className="flex items-center gap-2 text-warn">
          <span className="min-w-0 flex-1">{t.logonNotice[notice]}</span>
          <button
            data-gpv="remote-logon-fix"
            disabled={action.busy}
            onClick={() => fix(remoteLogonServiceNoticeAction(notice))}
            className={remoteLogonBtnCls}
          >
            {t.logonNoticeAction[remoteLogonServiceNoticeAction(notice)]}
          </button>
        </div>
      )}
    </div>
  );
}
