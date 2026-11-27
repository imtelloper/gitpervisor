// 호스트 쪽 [기기 추가] 모달(DOCS/remote-desktop-design.md §5.1 3단계) — 상대의 뷰어 ID 를 붙여 넣고 이름을 직접
// 붙인다. 이름을 상대에게서 받지 않는 것이 요점이다: 승인 창·접속 기록에 뜨는 이름을 상대가 고를 수 없어야 한다.
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { ipc } from "../../lib/ipc";
import { remoteIdTail, remotePairingStringKind } from "../../lib/remote-pairing-ids";
import { REMOTE_QUERY_KEYS } from "../../stores/remote";
import { RemoteErrorLine, useRemoteAction } from "./remote-panel-parts";

const remoteAddDeviceInputCls =
  "w-full rounded border border-edge bg-base px-2 py-1 outline-none focus:border-accent";

export function RemoteAddDeviceDialog({ onClose }: { onClose: () => void }) {
  const msg = useMessages();
  const t = msg.remote.addDevice;
  const qc = useQueryClient();
  const add = useRemoteAction();
  const [viewerId, setViewerId] = useState("");
  const [name, setName] = useState("");
  // 제어는 켜 둬도 접속할 때마다 승인 창에서 따로 골라야 한다(§5.3) — 여기서는 "고를 수 있게"만 정한다.
  const [allowControl, setAllowControl] = useState(true);

  const idKind = remotePairingStringKind(viewerId);
  const idProblem =
    viewerId.trim() === "" || idKind === "viewerId"
      ? null
      : idKind === "hostAddress"
        ? t.viewerIdIsHostAddress
        : t.viewerIdBadPrefix;
  const canAdd = idKind === "viewerId" && name.trim() !== "" && !add.busy;

  const submit = () => {
    if (!canAdd) return;
    void add.run(async () => {
      await ipc.remoteHostPeerAdd(viewerId.trim(), name.trim(), allowControl);
      // allowlist 줄에는 방금 넣은 ID 가 들어가고(§5.1 4단계), 추가는 접속 기록에도 남는다.
      void qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.hostPeers });
      void qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.hostAddress });
      void qc.invalidateQueries({ queryKey: REMOTE_QUERY_KEYS.hostAudit });
      onClose();
    });
  };
  const submitOnEnter = (e: React.KeyboardEvent) => {
    // 한글 조합을 확정하는 Enter(WebKit 은 key 가 "Enter"로 온다)로 제출되지 않게.
    if (e.key === "Enter" && !e.nativeEvent.isComposing) submit();
  };

  return (
    // z-[52]: 설정 모달(z-50) 안에서 그 위에 선다. 확인 대화상자(z-[60])와 같은 값은 쓰지 않는다 — e2e 34 가
    // 그 클래스로 확인창을 판별한다.
    <div
      className="fixed inset-0 z-[52] flex items-center justify-center bg-black/50"
      onClick={onClose}
    >
      <div
        data-gpv="remote-add-device"
        tabIndex={-1}
        className="w-[460px] max-w-[95vw] space-y-3 rounded-lg border border-edge bg-panel p-4 text-[13px] shadow-xl outline-none"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          // 설정 모달의 전역 Esc 로 새면 설정까지 통째로 닫힌다.
          if (e.key === "Escape") {
            e.stopPropagation();
            onClose();
          }
        }}
      >
        <div className="font-semibold">{t.title}</div>
        <div className="text-[12px] text-fg-muted">{t.intro}</div>

        <div>
          <div className="mb-1 font-medium">{t.viewerIdLabel}</div>
          <input
            autoFocus
            data-gpv="remote-add-device-id"
            value={viewerId}
            onChange={(e) => setViewerId(e.target.value)}
            onKeyDown={submitOnEnter}
            placeholder={t.viewerIdPlaceholder}
            spellCheck={false}
            className={`${remoteAddDeviceInputCls} font-mono text-[11px]`}
          />
          {idProblem && <div className="mt-1 text-[11px] text-warn">{idProblem}</div>}
          {idKind === "viewerId" && (
            // 끝 12자를 크게 — 옮기는 경로가 ID 를 바꿔치기했는지 사람이 가려내는 유일한 방어선이다.
            <div className="mt-2 rounded border border-edge bg-raised px-2.5 py-2">
              <div className="text-[11px] text-fg-dim">{t.tailLabel}</div>
              <div
                data-gpv="remote-add-device-tail"
                className="font-mono text-[18px] font-semibold tracking-wider text-fg"
              >
                {remoteIdTail(viewerId)}
              </div>
              <div className="text-[11px] text-fg-muted">{t.tailHint}</div>
            </div>
          )}
        </div>

        <div>
          <div className="mb-1 font-medium">{t.nameLabel}</div>
          <input
            data-gpv="remote-add-device-name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={submitOnEnter}
            placeholder={t.namePlaceholder}
            className={remoteAddDeviceInputCls}
          />
          <div className="mt-1 text-[11px] text-fg-dim">{t.nameHint}</div>
        </div>

        <div>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              data-gpv="remote-add-device-allow-control"
              checked={allowControl}
              onChange={(e) => setAllowControl(e.target.checked)}
              className="accent-accent"
            />
            <span>{t.allowControl}</span>
          </label>
          <div className="mt-1 text-[11px] text-fg-dim">{t.allowControlHint}</div>
          {allowControl && (
            <div className="mt-1 text-[11px] text-warn">{msg.remote.controlWeight}</div>
          )}
        </div>

        <div className="space-y-1 rounded border border-warn/40 bg-warn/10 px-2.5 py-2 text-[11px] text-fg-muted">
          <div>{t.sameWeight}</div>
          <div className="font-medium text-warn">{t.scamWarning}</div>
        </div>

        {add.error && <RemoteErrorLine text={msg.remote.actionFailed(add.error)} />}

        <div className="flex justify-end gap-2">
          <button onClick={onClose} className="rounded px-3 py-1.5 text-fg-muted hover:bg-raised">
            {t.cancel}
          </button>
          <button
            data-gpv="remote-add-device-submit"
            disabled={!canAdd}
            onClick={submit}
            className="rounded bg-accent px-3 py-1.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {t.add}
          </button>
        </div>
      </div>
    </div>
  );
}
