// 타이틀바 "원격" 버튼의 팝오버(DOCS/remote-desktop-design.md §9.3) — AnyDesk 첫 화면과 같은 구성:
// ① 이 PC ② 원격 PC 에 접속 ③ 저장된 PC ④ 내 뷰어 ID ⑤ 원격 설정. 매일 쓰는 동선만 여기 두고, 한 번 정하는
// 보안 설정(받기 켜기·기기 등록)은 설정 "원격" 범주에 있다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link2, Pencil, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { fmtDateTime } from "../../i18n/format-locale";
import { useMessages } from "../../i18n/ui-language";
import type { Messages } from "../../i18n/messages";
import { ipc, type RemoteViewerHost } from "../../lib/ipc";
import { remoteHostReceiveState, type RemoteHostReceiveState } from "../../lib/remote-host-receive-state";
import {
  parseRemoteRelayUrls,
  remoteIdTail,
  remotePairingStringKind,
} from "../../lib/remote-pairing-ids";
import { useOccludesWebview } from "../../stores/occlusion";
import { REMOTE_QUERY_KEYS } from "../../stores/remote";
import { IS_AGGREGATE_WINDOW } from "../../stores/terminals";
import { useUi } from "../../stores/ui";
import {
  RemoteCopyField,
  RemoteErrorLine,
  remoteHeadingCls,
  RemoteHostSessionLine,
  RemoteQueryGate,
  useRemoteAction,
  useRemoteHostStatus,
} from "./remote-panel-parts";
import { RemoteFileAuditList } from "./RemoteFileAuditList";

const remotePanelInputCls =
  "w-full rounded border border-edge bg-base px-2 py-1 outline-none focus:border-accent";
const remotePanelSmallBtnCls =
  "shrink-0 rounded border border-edge px-2 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50";
const remoteHostRowBtnCls =
  "shrink-0 rounded p-1 text-fg-dim opacity-0 hover:bg-panel hover:text-fg focus-visible:opacity-100 group-hover/host:opacity-100";

function remotePanelReceiveText(t: Messages["remote"]["panel"], state: RemoteHostReceiveState): string {
  switch (state) {
    case "off":
      return t.receiveOff;
    case "listening":
      return t.receiveListening;
    case "notListening":
      return t.receiveNotListening;
    case "unavailable":
      return t.receiveUnavailable;
    default: {
      const never: never = state;
      return never;
    }
  }
}

export function RemotePanel({
  anchor,
  onClose,
}: {
  /** 버튼 rect 에서 구한 자리 — 우측 모서리 정렬(GlobalMemoPopover 와 같다). */
  anchor: { right: number; top: number };
  onClose: () => void;
}) {
  const msg = useMessages();
  const t = msg.remote.panel;
  const qc = useQueryClient();
  // 네이티브 자식 webview(브라우저 탭)는 DOM 위에 그려진다 — 등록하지 않으면 패널이 그 뒤로 숨는다.
  useOccludesWebview(true);

  const status = useRemoteHostStatus(2_000);
  const hostAddress = useQuery({
    queryKey: REMOTE_QUERY_KEYS.hostAddress,
    queryFn: () => ipc.remoteHostAddress(),
  });
  const viewerId = useQuery({
    queryKey: REMOTE_QUERY_KEYS.viewerIdentity,
    queryFn: () => ipc.remoteViewerIdentity(),
  });
  const savedHosts = useQuery({
    queryKey: REMOTE_QUERY_KEYS.viewerHosts,
    queryFn: () => ipc.remoteViewerHosts(),
  });

  const viewerAction = useRemoteAction();
  const [address, setAddress] = useState("");
  const [name, setName] = useState("");

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // 이름 바꾸기·삭제 확인이 위에 떠 있으면 그쪽이 먼저 닫힌다.
      const ui = useUi.getState();
      if (ui.prompt || ui.confirm) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const reloadSavedHosts = () => qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.viewerHosts });

  // 뷰어는 늘 제어까지 요청한다 — 보기만 줄지 제어까지 줄지는 호스트의 승인 창이 고른다(§5.3).
  const connectTo = (hostId: string) =>
    void viewerAction.run(async () => {
      await ipc.openRemoteViewerWindow(hostId, "control");
      onClose();
    });

  const addressKind = remotePairingStringKind(address);
  const addressProblem =
    address.trim() === "" || addressKind === "hostAddress"
      ? null
      : addressKind === "viewerId"
        ? t.addressIsViewerId
        : t.addressBadPrefix;
  const canConnectNew = addressKind === "hostAddress" && name.trim() !== "" && !viewerAction.busy;
  const connectNew = () => {
    if (!canConnectNew) return;
    void viewerAction.run(async () => {
      const saved = await ipc.remoteViewerAddHost(address.trim(), name.trim());
      // 창 열기가 실패해도 저장은 된 것이다 — 목록에 바로 보여 다시 누를 수 있게 한다.
      void reloadSavedHosts();
      await ipc.openRemoteViewerWindow(saved.hostId, "control");
      onClose();
    });
  };
  const connectOnEnter = (e: React.KeyboardEvent) => {
    // 한글 조합을 확정하는 Enter(WebKit 은 key 가 "Enter"로 온다)로 접속되지 않게.
    if (e.key === "Enter" && !e.nativeEvent.isComposing) connectNew();
  };

  const renameHost = (h: RemoteViewerHost) =>
    useUi.getState().askPrompt({
      title: t.rename,
      defaultValue: h.name,
      confirmLabel: t.save,
      validate: (v) => (v.trim() ? null : t.renameEmpty),
      onConfirm: (v) =>
        void viewerAction.run(async () => {
          await ipc.remoteViewerEditHost(h.hostId, v, h.relayUrls);
          await reloadSavedHosts();
        }),
    });
  const editHostRelay = (h: RemoteViewerHost) =>
    useUi.getState().askPrompt({
      title: t.editRelay,
      label: t.editRelayLabel,
      defaultValue: h.relayUrls.join(" "),
      confirmLabel: t.save,
      validate: (v) => (parseRemoteRelayUrls(v)?.length ? null : t.relayInvalid),
      onConfirm: (v) => {
        const relayUrls = parseRemoteRelayUrls(v);
        if (!relayUrls) return;
        void viewerAction.run(async () => {
          await ipc.remoteViewerEditHost(h.hostId, h.name, relayUrls);
          await reloadSavedHosts();
        });
      },
    });
  const forgetHost = (h: RemoteViewerHost) =>
    useUi.getState().askConfirm({
      title: t.forgetTitle,
      message: t.forgetMessage(h.name),
      confirmLabel: t.forget,
      danger: true,
      onConfirm: () =>
        void viewerAction.run(async () => {
          await ipc.remoteViewerForgetHost(h.hostId);
          await reloadSavedHosts();
        }),
    });

  const openRemoteSettings = () => {
    useUi.getState().openSettings("remote");
    onClose();
  };

  return (
    <>
      <div className="fixed inset-0 z-40" onClick={onClose} />
      <div
        data-gpv="remote-panel"
        // cursor-auto·select-text: 타이틀바(<header> select-none cursor-default) 안에 DOM 으로 들어가 상속을 받는다.
        // 폭·높이 클램프는 앵커 오프셋을 뺀 값으로(GlobalMemoPopover 의 같은 줄 주석).
        className="fixed z-50 flex w-[360px] cursor-auto flex-col gap-3 overflow-y-auto rounded-lg border border-edge bg-panel p-3 text-[12px] font-normal text-fg shadow-xl select-text"
        style={{
          right: anchor.right,
          top: anchor.top,
          maxWidth: `calc(100vw - ${anchor.right}px - 12px)`,
          maxHeight: `calc(100vh - ${anchor.top}px - 12px)`,
        }}
      >
        {/* ① 이 PC */}
        <section className="space-y-1.5">
          <div className={remoteHeadingCls}>{t.thisPcHeading}</div>
          <RemoteQueryGate query={status}>
            {(hostStatus) => {
              const receiveState = remoteHostReceiveState(hostStatus);
              return (
              <>
                <div
                  data-gpv="remote-receive-state"
                  data-state={receiveState}
                  className="flex items-center gap-2"
                >
                  <span
                    className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                      receiveState === "off" ? "bg-fg-dim" : receiveState === "listening" ? "bg-ok" : "bg-warn"
                    }`}
                  />
                  <span className="min-w-0 flex-1">{remotePanelReceiveText(t, receiveState)}</span>
                  {/* 모아보기 별도 창에는 설정 화면이 없다 — 메인 창에서 켠다. 받을 수 없는 실행에서는 켜기가 거절되니 권하지 않는다. */}
                  {receiveState === "off" && !IS_AGGREGATE_WINDOW && (
                    <button
                      data-gpv="remote-enable-in-settings"
                      onClick={openRemoteSettings}
                      className={remotePanelSmallBtnCls}
                    >
                      {t.enableInSettings}
                    </button>
                  )}
                </div>
                {hostStatus.unavailableReason !== null && (
                  <div className="text-[11px] text-warn">{hostStatus.unavailableReason}</div>
                )}
                {hostStatus.error && (
                  <div className="text-[11px] text-warn">{hostStatus.error}</div>
                )}
                {hostStatus.session && (
                  <RemoteHostSessionLine
                    text={t.sessionActive(hostStatus.session.name, hostStatus.session.permission)}
                    stopLabel={t.sessionStop}
                    sessionId={hostStatus.session.sessionId}
                    permission={hostStatus.session.permission}
                    displayMode={hostStatus.session.displayMode}
                  />
                )}
              </>
              );
            }}
          </RemoteQueryGate>
          <div className="pt-1 text-[11px] text-fg-muted">{t.thisPcAddressLabel}</div>
          <RemoteQueryGate query={hostAddress}>
            {({ address: thisPcAddress }) =>
              thisPcAddress ? (
                <RemoteCopyField value={thisPcAddress} gpv="remote-this-pc-address" />
              ) : (
                <div className="text-[11px] text-fg-dim">{t.thisPcAddressMissing}</div>
              )
            }
          </RemoteQueryGate>
          <RemoteFileAuditList />
        </section>

        {/* ② 원격 PC 에 접속 */}
        <section className="space-y-1.5 border-t border-edge pt-3">
          <div className={remoteHeadingCls}>{t.connectHeading}</div>
          <input
            data-gpv="remote-address-input"
            value={address}
            onChange={(e) => setAddress(e.target.value)}
            onKeyDown={connectOnEnter}
            placeholder={t.addressPlaceholder}
            spellCheck={false}
            className={`${remotePanelInputCls} font-mono text-[11px]`}
          />
          {addressProblem && <div className="text-[11px] text-warn">{addressProblem}</div>}
          <div className="flex gap-1.5">
            <input
              data-gpv="remote-name-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              onKeyDown={connectOnEnter}
              placeholder={t.namePlaceholder}
              className={`${remotePanelInputCls} min-w-0 flex-1`}
            />
            <button
              data-gpv="remote-connect"
              disabled={!canConnectNew}
              onClick={connectNew}
              className="shrink-0 rounded bg-accent px-3 py-1 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
            >
              {t.connect}
            </button>
          </div>
          {viewerAction.error && (
            <RemoteErrorLine text={msg.remote.actionFailed(viewerAction.error)} />
          )}
        </section>

        {/* ③ 저장된 PC */}
        <section className="space-y-1 border-t border-edge pt-3">
          <div className={remoteHeadingCls}>{t.savedHeading}</div>
          <RemoteQueryGate query={savedHosts}>
            {(hosts) =>
              hosts.length === 0 ? (
                <div className="text-[11px] text-fg-dim">{t.savedEmpty}</div>
              ) : (
                hosts.map((h) => (
                  <div
                    key={h.hostId}
                    data-gpv="remote-host-row"
                    data-host-id={h.hostId}
                    className="group/host flex items-center rounded hover:bg-raised"
                  >
                    <button
                      data-gpv="remote-host-row-connect"
                      disabled={viewerAction.busy}
                      onClick={() => connectTo(h.hostId)}
                      title={t.savedConnectTitle(h.name)}
                      className="flex min-w-0 flex-1 flex-col px-2 py-1 text-left"
                    >
                      <span className="w-full truncate">{h.name}</span>
                      <span className="w-full truncate text-[10px] text-fg-dim">
                        {h.lastConnectedAtMs === null
                          ? msg.remote.neverConnected
                          : msg.remote.lastConnected(fmtDateTime(new Date(h.lastConnectedAtMs)))}
                      </span>
                    </button>
                    <button
                      data-gpv="remote-host-row-rename"
                      onClick={() => renameHost(h)}
                      title={t.rename}
                      className={remoteHostRowBtnCls}
                    >
                      <Pencil size={12} />
                    </button>
                    <button
                      data-gpv="remote-host-row-relay"
                      onClick={() => editHostRelay(h)}
                      title={t.editRelay}
                      className={remoteHostRowBtnCls}
                    >
                      <Link2 size={12} />
                    </button>
                    <button
                      data-gpv="remote-host-row-forget"
                      onClick={() => forgetHost(h)}
                      title={t.forget}
                      className={`${remoteHostRowBtnCls} mr-1 hover:text-danger`}
                    >
                      <Trash2 size={12} />
                    </button>
                  </div>
                ))
              )
            }
          </RemoteQueryGate>
        </section>

        {/* ④ 내 뷰어 ID */}
        <section className="space-y-1.5 border-t border-edge pt-3">
          <div className={remoteHeadingCls}>{t.viewerIdHeading}</div>
          <RemoteQueryGate query={viewerId}>
            {(myViewerId) => (
              <>
                <RemoteCopyField value={myViewerId} gpv="remote-viewer-id" />
                <div className="font-mono text-[11px] text-fg-muted">
                  {t.viewerIdTail(remoteIdTail(myViewerId))}
                </div>
              </>
            )}
          </RemoteQueryGate>
          <div className="text-[11px] text-fg-dim">{t.viewerIdHint}</div>
        </section>

        {/* ⑤ 원격 설정 */}
        {!IS_AGGREGATE_WINDOW && (
          <button
            data-gpv="remote-open-settings"
            onClick={openRemoteSettings}
            className="self-end rounded border border-edge px-2 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            {t.openSettings}
          </button>
        )}
      </div>
    </>
  );
}
