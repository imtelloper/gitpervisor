// 설정 › 원격 (DOCS/remote-desktop-design.md §9.4 — M1 유인 접속). 폼이 아닌 즉시 액션 섹션이다: 켬/끔·릴레이·
// 기기 목록의 정본은 settings.json 이 아니라 호스트 net 의 host.json 이라(§9.4) 설정 모달의 저장/취소를 타지 않는다.
// "내가 접속하는 PC"는 여기가 아니라 타이틀바 원격 패널에 있다 — 여기는 한 번 정하는 보안 설정만.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { Pencil, Trash2 } from "lucide-react";
import { useState } from "react";

import { fmtDateTime } from "../../../i18n/format-locale";
import type { Messages } from "../../../i18n/messages";
import { useMessages } from "../../../i18n/ui-language";
import { ipc, type RemoteHostPeer, type RemoteOpenh264Status } from "../../../lib/ipc";
import { isMac, isWindows } from "../../../lib/platform";
import { remoteHostReceiveState, type RemoteHostReceiveState } from "../../../lib/remote-host-receive-state";
import { parseRemoteRelayUrls, remoteIdTail } from "../../../lib/remote-pairing-ids";
import { useSettings } from "../../../queries";
import { REMOTE_QUERY_KEYS } from "../../../stores/remote";
import { useUi } from "../../../stores/ui";
import { RemoteAddDeviceDialog } from "../../remote/RemoteAddDeviceDialog";
import { offerRemoteLogonDisableWhenNoneLeft, RemoteLogonAccessSwitch, RemoteLogonServiceLine } from "./RemoteLogonAccess";
import {
  RemoteCopyField,
  RemoteErrorLine,
  remoteHeadingCls,
  RemoteHostSessionLine,
  RemoteQueryGate,
  useRemoteAction,
  useRemoteHostStatus,
} from "../../remote/remote-panel-parts";
import { Field, Hl, inputCls, type SectionProps } from "./shared";

const REMOTE_AUDIT_TAIL_LIMIT = 50;
// Rust `IDLE_DISCONNECT_MINUTES_MAX`(remote/core host_control_messages.rs) — net 도 이 값으로 자른다.
const REMOTE_IDLE_DISCONNECT_MINUTES_MAX = 24 * 60;
const remoteSectionBtnCls =
  "shrink-0 rounded border border-edge px-2 py-1 text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50";
const remotePeerIconBtnCls = "shrink-0 rounded p-1 text-fg-dim hover:bg-raised hover:text-fg";

function parseRemoteIdleMinutes(text: string): number | null {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const minutes = Number(trimmed);
  return minutes <= REMOTE_IDLE_DISCONNECT_MINUTES_MAX ? minutes : null;
}

function remoteSettingsStateText(t: Messages["remote"]["settings"], state: RemoteHostReceiveState): string {
  switch (state) {
    case "off":
      return t.statusOff;
    case "listening":
      return t.statusListening;
    case "notListening":
      return t.statusNotListening;
    case "unavailable":
      return t.statusUnavailable;
    default: {
      const never: never = state;
      return never;
    }
  }
}

function remoteOpenh264StateText(t: Messages["remote"]["settings"], status: RemoteOpenh264Status): string {
  switch (status.state) {
    case "missing":
      return t.openh264StateMissing;
    case "downloading":
      return t.openh264StateDownloading;
    case "ready":
      return t.openh264StateReady(status.version);
    case "failed":
      return t.openh264StateFailed(status.reason);
    default: {
      const never: never = status;
      return never;
    }
  }
}

// 원격 섹션에서 유일하게 Settings(settings.json)에 사는 항목이라 설정 폼의 저장/취소를 탄다 — 끄면 저장할 때 백엔드가 받아 둔 파일을 지운다.
// 고지 문장은 Cisco 배포 조건이라 한국어 화면에서도 영어 원문 그대로 둔다(번역하지 않는다).
function RemoteCiscoOpenh264Field({ form, update, hl }: SectionProps) {
  const msg = useMessages();
  const t = msg.remote.settings;
  const qc = useQueryClient();
  const saved = useSettings().data?.remoteCiscoOpenh264;
  const fetchAction = useRemoteAction();
  // 받기를 켜면 백엔드가 뒤에서 받는다 — 섹션이 보이는 동안만 짧게 다시 묻는다(로컬 조회).
  const status = useQuery({
    queryKey: REMOTE_QUERY_KEYS.openh264Status,
    queryFn: () => ipc.remoteOpenh264Status(),
    refetchInterval: 2_000,
  });
  const fetchNow = () =>
    void fetchAction.run(async () => {
      await ipc.remoteOpenh264Fetch();
      await qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.openh264Status });
    });
  // 인터넷이 안 되는 PC — 다른 PC 에서 Cisco 서버의 파일을 받아 옮겨 온다(우리가 재배포하지 않는다). 검증은 백엔드가 받기와 같게 한다.
  const importFromFile = () =>
    void fetchAction.run(async () => {
      const picked = await open({ multiple: false, directory: false, title: t.openh264ImportDialogTitle });
      if (typeof picked !== "string") return;
      await ipc.remoteOpenh264Import(picked);
      await qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.openh264Status });
    });
  const state = status.data?.state;
  const offlineUrl = status.data?.state === "missing" || status.data?.state === "failed" ? status.data.url : null;
  const canFetch = saved && form.remoteCiscoOpenh264 && offlineUrl !== null;
  return (
    <Hl id="remoteCiscoOpenh264" hl={hl}>
      <Field label={t.openh264} hint={t.openh264Hint}>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            data-gpv="remote-openh264-enable"
            checked={form.remoteCiscoOpenh264}
            onChange={(e) => update("remoteCiscoOpenh264", e.target.checked)}
            className="accent-accent"
          />
          <span data-gpv="remote-openh264-notice">OpenH264 Video Codec provided by Cisco Systems, Inc.</span>
        </label>
        <div className="mt-1 flex items-center gap-2 pl-6 text-[11px]">
          <span
            data-gpv="remote-openh264-state"
            data-state={state ?? ""}
            className={state === "failed" ? "text-warn" : "text-fg-dim"}
          >
            {status.data && remoteOpenh264StateText(t, status.data)}
            {saved !== undefined && saved !== form.remoteCiscoOpenh264 && ` · ${t.openh264SaveFirst}`}
          </span>
          {canFetch && (
            <>
              <button
                data-gpv="remote-openh264-fetch"
                disabled={fetchAction.busy}
                onClick={fetchNow}
                className={remoteSectionBtnCls}
              >
                {state === "failed" ? t.openh264Retry : t.openh264Fetch}
              </button>
              <button
                data-gpv="remote-openh264-import"
                disabled={fetchAction.busy}
                onClick={importFromFile}
                className={remoteSectionBtnCls}
              >
                {t.openh264Import}
              </button>
            </>
          )}
        </div>
        {canFetch && (
          <div className="mt-1 space-y-1 pl-6 text-[11px] text-fg-dim">
            <div>{t.openh264OfflineHint}</div>
            <RemoteCopyField value={offlineUrl} gpv="remote-openh264-url" />
          </div>
        )}
        {fetchAction.error && <RemoteErrorLine text={msg.remote.actionFailed(fetchAction.error)} />}
      </Field>
    </Hl>
  );
}

export function RemoteSection(props: SectionProps) {
  const msg = useMessages();
  const t = msg.remote.settings;
  const qc = useQueryClient();

  const status = useRemoteHostStatus(2_000);
  const config = useQuery({
    queryKey: REMOTE_QUERY_KEYS.hostConfig,
    queryFn: () => ipc.remoteHostConfigGet(),
  });
  const hostAddress = useQuery({
    queryKey: REMOTE_QUERY_KEYS.hostAddress,
    queryFn: () => ipc.remoteHostAddress(),
  });
  const peers = useQuery({
    queryKey: REMOTE_QUERY_KEYS.hostPeers,
    queryFn: () => ipc.remoteHostPeers(),
  });
  const audit = useQuery({
    queryKey: REMOTE_QUERY_KEYS.hostAudit,
    queryFn: () => ipc.remoteHostAuditTail(REMOTE_AUDIT_TAIL_LIMIT),
  });

  const hostAction = useRemoteAction();
  const peerAction = useRemoteAction();
  // null = 저장된 값을 그대로 보인다. 고치기 시작하면 2초 재조회가 입력을 덮지 않게 초안을 따로 쥔다.
  const [relayDraft, setRelayDraft] = useState<string | null>(null);
  const [idleDraft, setIdleDraft] = useState<string | null>(null);
  const [addDeviceOpen, setAddDeviceOpen] = useState(false);

  // 켬/끔·릴레이가 바뀌면 호스트 주소·allowlist 줄·접속 기록이 같이 바뀐다.
  const reloadHostSide = () =>
    Promise.all(
      [
        REMOTE_QUERY_KEYS.hostStatus,
        REMOTE_QUERY_KEYS.hostConfig,
        REMOTE_QUERY_KEYS.hostAddress,
        REMOTE_QUERY_KEYS.hostAudit,
      ].map((queryKey) => qc.invalidateQueries({ queryKey })),
    );
  const reloadPeers = () =>
    Promise.all(
      [
        REMOTE_QUERY_KEYS.hostPeers,
        REMOTE_QUERY_KEYS.hostAddress,
        REMOTE_QUERY_KEYS.hostAudit,
        REMOTE_QUERY_KEYS.logonAccess,
        REMOTE_QUERY_KEYS.logonLease,
      ].map((queryKey) => qc.invalidateQueries({ queryKey })),
    );

  const setReceiving = (enabled: boolean) =>
    void hostAction.run(async () => {
      await ipc.remoteHostConfigSet({ enabled });
      await reloadHostSide();
    });
  const applyRelayUrls = (relayUrls: string[]) =>
    void hostAction.run(async () => {
      await ipc.remoteHostConfigSet({ relayUrls });
      setRelayDraft(null);
      await reloadHostSide();
    });
  const setPortMapping = (portMapping: boolean) =>
    void hostAction.run(async () => {
      await ipc.remoteHostConfigSet({ portMapping });
      await reloadHostSide();
    });
  const applyIdleMinutes = (idleDisconnectMinutes: number) =>
    void hostAction.run(async () => {
      await ipc.remoteHostConfigSet({ idleDisconnectMinutes });
      setIdleDraft(null);
      await reloadHostSide();
    });

  // 제어를 끄면 바로 접속도 같이 꺼진다(백엔드도 그렇게 저장한다). 로그아웃 상태 접속도 그 둘에 묶여 꺼진다 — 마지막이었으면 서비스를 지울지 묻는다.
  const updatePeer = (p: RemoteHostPeer, name: string, allowControl: boolean, autoApprove: boolean) =>
    void peerAction.run(async () => {
      const updated = await ipc.remoteHostPeerUpdate(p.viewerId, name, allowControl, allowControl && autoApprove);
      await reloadPeers();
      if (p.logonAccess && !updated.logonAccess) {
        const after = (peers.data ?? []).map((other) => (other.viewerId === updated.viewerId ? updated : other));
        await offerRemoteLogonDisableWhenNoneLeft(t, peerAction, after, reloadPeers);
      }
    });
  const renamePeer = (p: RemoteHostPeer) =>
    useUi.getState().askPrompt({
      title: t.peerRename,
      defaultValue: p.name,
      validate: (v) => (v.trim() ? null : t.peerRenameEmpty),
      onConfirm: (v) => updatePeer(p, v, p.allowControl, p.autoApprove),
    });
  const removePeer = (p: RemoteHostPeer) =>
    useUi.getState().askConfirm({
      title: t.peerRemoveTitle,
      message: t.peerRemoveMessage(p.name),
      confirmLabel: t.peerRemove,
      danger: true,
      onConfirm: () =>
        void peerAction.run(async () => {
          await ipc.remoteHostPeerRemove(p.viewerId);
          await reloadPeers();
          if (p.logonAccess) {
            const after = (peers.data ?? []).filter((other) => other.viewerId !== p.viewerId);
            await offerRemoteLogonDisableWhenNoneLeft(t, peerAction, after, reloadPeers);
          }
        }),
    });

  return (
    <>
      <div className={remoteHeadingCls}>{t.heading}</div>
      <div className="text-[11px] text-fg-dim">{t.intro}</div>

      {/* ① 켜기 + 상태 */}
      <RemoteQueryGate query={status}>
        {(s) => {
          // 스위치는 "받게 돼 있거나 실제로 받고 있다"를 보인다 — 실제 수신(listening)만 보이면 켜져 있는데 못 받는
          // 상태에서 끌 방법이 없어진다. 실제로 받고 있는지는 바로 옆 상태 줄이 말한다(§9.4).
          // 받을 수 없는 실행(관리자 권한)에서도 스위치는 host.json 의 값이다 — 켜진 채 남은 것을 [끄기]로 내릴 수 있어야 한다.
          const on = s.enabled || s.listening;
          const state = remoteHostReceiveState(s);
          return (
            <>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  data-gpv="remote-host-enable"
                  checked={on}
                  disabled={hostAction.busy}
                  onChange={(e) => setReceiving(e.target.checked)}
                  className="accent-accent"
                />
                <span>{t.enabled}</span>
                <span
                  data-gpv="remote-host-state"
                  data-state={state}
                  className={`ml-2 text-[11px] ${state === "notListening" || state === "unavailable" ? "text-warn" : "text-fg-dim"}`}
                >
                  {remoteSettingsStateText(t, state)}
                </span>
              </label>
              {s.unavailableReason !== null && (
                <div data-gpv="remote-host-unavailable" className="text-[11px] text-warn">
                  {s.unavailableReason}
                </div>
              )}
              {state !== "unavailable" && on && (
                <ul className="space-y-0.5 pl-6 text-[11px] text-fg-muted">
                  <li className={s.relay === "connected" || s.relay === "connecting" ? "" : "text-warn"}>
                    {t.relayState(s.relay)}
                  </li>
                  <li>{s.publicAddressKnown ? t.publicAddressKnown : t.publicAddressUnknown}</li>
                </ul>
              )}
              {s.error && <div className="text-[11px] text-warn">{s.error}</div>}
              {s.session && (
                <RemoteHostSessionLine
                  text={t.sessionLine(s.session.name, s.session.permission, s.session.path)}
                  stopLabel={t.sessionStop}
                  sessionId={s.session.sessionId}
                  permission={s.session.permission}
                  displayMode={s.session.displayMode}
                />
              )}
            </>
          );
        }}
      </RemoteQueryGate>

      {/* ② 내 릴레이 URL · 이 PC 의 주소 · allowlist 줄 */}
      <RemoteQueryGate query={config}>
        {(c) => {
          const savedRelay = c.relayUrls.join(" ");
          const relayInput = relayDraft ?? savedRelay;
          const relayUrls = parseRemoteRelayUrls(relayInput);
          const idleInput = idleDraft ?? String(c.idleDisconnectMinutes);
          const idleMinutes = parseRemoteIdleMinutes(idleInput);
          return (
            <>
              <Field label={t.relayLabel} hint={t.relayHint}>
                <div className="flex gap-2">
                  <input
                    data-gpv="remote-relay-input"
                    value={relayInput}
                    onChange={(e) => setRelayDraft(e.target.value)}
                    placeholder="https://"
                    spellCheck={false}
                    className={`${inputCls} font-mono text-[11px]`}
                  />
                  <button
                    data-gpv="remote-relay-apply"
                    disabled={!relayUrls || relayUrls.join(" ") === savedRelay || hostAction.busy}
                    onClick={() => relayUrls && applyRelayUrls(relayUrls)}
                    className={remoteSectionBtnCls}
                  >
                    {t.relayApply}
                  </button>
                </div>
                {!relayUrls && <div className="mt-1 text-[11px] text-warn">{t.relayInvalid}</div>}
              </Field>
              <Field label={t.idleLabel} hint={t.idleHint}>
                <div className="flex gap-2">
                  <input
                    data-gpv="remote-idle-input"
                    inputMode="numeric"
                    value={idleInput}
                    onChange={(e) => setIdleDraft(e.target.value)}
                    className={`${inputCls} w-24`}
                  />
                  <button
                    data-gpv="remote-idle-apply"
                    disabled={idleMinutes === null || idleMinutes === c.idleDisconnectMinutes || hostAction.busy}
                    onClick={() => idleMinutes !== null && applyIdleMinutes(idleMinutes)}
                    className={remoteSectionBtnCls}
                  >
                    {t.relayApply}
                  </button>
                </div>
                {idleMinutes === null && (
                  <div className="mt-1 text-[11px] text-warn">{t.idleInvalid(REMOTE_IDLE_DISCONNECT_MINUTES_MAX)}</div>
                )}
              </Field>
              <Field label={t.portMapping} hint={t.portMappingHint}>
                <label className="flex items-center gap-2">
                  <input
                    type="checkbox"
                    data-gpv="remote-port-mapping"
                    checked={c.portMapping}
                    disabled={hostAction.busy}
                    onChange={(e) => setPortMapping(e.target.checked)}
                    className="accent-accent"
                  />
                  <span>{t.portMappingOn}</span>
                </label>
              </Field>
            </>
          );
        }}
      </RemoteQueryGate>
      {hostAction.error && <RemoteErrorLine text={msg.remote.actionFailed(hostAction.error)} />}
      <RemoteCiscoOpenh264Field {...props} />
      <RemoteQueryGate query={hostAddress}>
        {(a) => (
          <>
            <Field label={t.addressLabel} hint={a.address ? t.addressHint : undefined}>
              {a.address ? (
                <RemoteCopyField value={a.address} gpv="remote-host-address" />
              ) : (
                <div className="text-[11px] text-fg-dim">{t.addressMissing}</div>
              )}
            </Field>
            {a.allowlistLine && (
              <Field label={t.allowlistLabel} hint={t.allowlistHint}>
                <RemoteCopyField value={a.allowlistLine} gpv="remote-host-allowlist" />
              </Field>
            )}
          </>
        )}
      </RemoteQueryGate>

      {/* ③ 이 PC 에 접속할 수 있는 기기 */}
      <div className="flex items-center border-t border-edge pt-3">
        <span className={remoteHeadingCls}>{t.peersHeading}</span>
        <div className="flex-1" />
        <button
          data-gpv="remote-add-device-open"
          onClick={() => setAddDeviceOpen(true)}
          className={remoteSectionBtnCls}
        >
          {t.addDevice}
        </button>
      </div>
      <RemoteQueryGate query={peers}>
        {(list) =>
          list.length === 0 ? (
            <div className="text-[11px] text-fg-dim">{t.peersEmpty}</div>
          ) : (
            <div className="space-y-1.5">
              {list.map((p) => (
                <div
                  key={p.viewerId}
                  data-gpv="remote-peer-row"
                  data-viewer-id={p.viewerId}
                  className="flex items-center gap-2 rounded border border-edge px-2 py-1.5"
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate">{p.name}</div>
                    <div className="truncate text-[11px] text-fg-dim">
                      <span className="font-mono">{t.peerIdTail(remoteIdTail(p.viewerId))}</span>
                      {" · "}
                      {p.lastConnectedAtMs === null
                        ? msg.remote.neverConnected
                        : msg.remote.lastConnected(fmtDateTime(new Date(p.lastConnectedAtMs)))}
                    </div>
                  </div>
                  <label
                    title={t.peerAllowControlTitle}
                    className="flex shrink-0 items-center gap-1 text-[12px]"
                  >
                    <input
                      type="checkbox"
                      data-gpv="remote-peer-allow-control"
                      checked={p.allowControl}
                      disabled={peerAction.busy}
                      onChange={(e) => updatePeer(p, p.name, e.target.checked, p.autoApprove)}
                      className="accent-accent"
                    />
                    {t.peerAllowControl}
                  </label>
                  <label
                    title={t.peerAutoApproveTitle}
                    className={`flex shrink-0 items-center gap-1 text-[12px] ${p.allowControl ? "" : "opacity-50"}`}
                  >
                    <input
                      type="checkbox"
                      data-gpv="remote-peer-auto-approve"
                      checked={p.autoApprove}
                      disabled={peerAction.busy || !p.allowControl}
                      onChange={(e) => updatePeer(p, p.name, p.allowControl, e.target.checked)}
                      className="accent-accent"
                    />
                    {t.peerAutoApprove}
                  </label>
                  <RemoteLogonAccessSwitch peer={p} peers={list} action={peerAction} reload={reloadPeers} />
                  <button
                    data-gpv="remote-peer-rename"
                    onClick={() => renamePeer(p)}
                    title={t.peerRename}
                    className={remotePeerIconBtnCls}
                  >
                    <Pencil size={13} />
                  </button>
                  <button
                    data-gpv="remote-peer-remove"
                    onClick={() => removePeer(p)}
                    title={t.peerRemove}
                    className={`${remotePeerIconBtnCls} hover:text-danger`}
                  >
                    <Trash2 size={13} />
                  </button>
                </div>
              ))}
            </div>
          )
        }
      </RemoteQueryGate>
      {peers.data && <RemoteLogonServiceLine peers={peers.data} action={peerAction} reload={reloadPeers} />}
      {peerAction.error && <RemoteErrorLine text={msg.remote.actionFailed(peerAction.error)} />}

      {/* ⑤ 접속 기록 */}
      <div className={`border-t border-edge pt-3 ${remoteHeadingCls}`}>{t.auditHeading}</div>
      <RemoteQueryGate query={audit}>
        {(entries) =>
          entries.length === 0 ? (
            <div className="text-[11px] text-fg-dim">{t.auditEmpty}</div>
          ) : (
            <div
              data-gpv="remote-audit"
              className="max-h-48 space-y-0.5 overflow-y-auto rounded border border-edge bg-base px-2 py-1.5 text-[11px]"
            >
              {entries.map((entry, i) => (
                // 같은 ms 에 두 줄이 찍힐 수 있어 순번을 같이 쓴다(목록은 통째로 갈아 끼워질 뿐 재정렬되지 않는다).
                <div key={`${entry.atMs}-${i}`} className="flex gap-2">
                  <span className="shrink-0 font-mono text-fg-dim">
                    {fmtDateTime(new Date(entry.atMs))}
                  </span>
                  <span className="min-w-0 break-words text-fg-muted">
                    {msg.remote.auditLine(entry)}
                  </span>
                </div>
              ))}
            </div>
          )
        }
      </RemoteQueryGate>

      {/* 승인 창과 같은 문장을 그대로 보인다 — 한계를 설정 화면에서 먼저 알 수 있어야 한다(§10). */}
      <div className={`border-t border-edge pt-3 ${remoteHeadingCls}`}>{t.limitsHeading}</div>
      <ul data-gpv="remote-limits" className="list-disc space-y-1 pl-4 text-[11px] text-fg-muted">
        <li className="text-warn">{msg.remote.controlWeight}</li>
        <li>{t.limitViewLeaks}</li>
        <li>{t.limitTraces}</li>
        <li>{t.limitCommon}</li>
        <li>{isWindows ? t.limitWindows : isMac ? t.limitMac : t.limitLinux}</li>
      </ul>

      {addDeviceOpen && <RemoteAddDeviceDialog onClose={() => setAddDeviceOpen(false)} />}
    </>
  );
}
