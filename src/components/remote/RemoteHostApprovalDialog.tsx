// 호스트 쪽 승인 창(DOCS/remote-desktop-design.md §5.4) — 메인 창의 모달. 호스트 net 이 `remote://host-approval` 로
// 미결 요청을 올리면 뜨고, 응답·시간 초과·상대가 끊음으로 요청이 사라지면(payload null) 닫힌다.
// 배경 클릭·Esc 로는 닫히지 않는다 — 세 버튼 중 하나를 눌러야 한다(무심코 닫은 것이 허용도 거절도 아닌 채 남지 않게).
//
// 이 창은 사용자가 터미널에 타자하는 도중에 뜬다 — 치던 키와 누르려던 클릭이 "허용"이 되지 않게, 포커스는 버튼이 아닌
// 창 자체에 두고 두 [허용] 버튼은 조금 뒤에 풀린다(lib/remote-approval-arming.ts). [거절]은 바로 눌린다.
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { ipc, type RemoteApprovalDecision, type RemoteHostApprovalRequest } from "../../lib/ipc";
import {
  remoteApprovalAllowIsArmed,
  remoteApprovalControlWaitSecs,
  remoteApprovalQuietSinceAfterKey,
} from "../../lib/remote-approval-arming";
import { remoteIdTail } from "../../lib/remote-pairing-ids";
import { useOccludesWebview } from "../../stores/occlusion";
import {
  attachRemoteHostEvents,
  dismissRemoteHostApproval,
  useRemoteDesktop,
} from "../../stores/remote";
import { useReturnFocus } from "../common/PromptDialog";
import { RemoteErrorLine, useRemoteAction } from "./remote-panel-parts";

export function RemoteHostApprovalDialog() {
  const qc = useQueryClient();
  useEffect(() => attachRemoteHostEvents(qc), [qc]);
  const request = useRemoteDesktop((s) => s.hostApproval);
  // 창이 포커스를 가져가므로, 닫히면 치고 있던 터미널·편집기로 돌려준다.
  useReturnFocus(!!request);
  // key: 다른 요청으로 바뀌면 남은 시간과 허용 버튼의 묶음(1.5초 · 첫 제어 10초)이 처음부터 다시 돈다.
  return request ? <RemoteHostApprovalCard key={request.requestId} request={request} /> : null;
}

function RemoteHostApprovalCard({ request }: { request: RemoteHostApprovalRequest }) {
  const msg = useMessages();
  const t = msg.remote.approval;
  const decide = useRemoteAction();
  // 네이티브 자식 webview(브라우저 탭)는 DOM 위에 그려진다 — 등록하지 않으면 승인 창이 그 뒤에 숨는다.
  useOccludesWebview(true);
  const dialogRef = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const requestLineId = useId();
  const [shownAtMs] = useState(() => Date.now());
  const [nowMs, setNowMs] = useState(shownAtMs);
  // 창이 뜬 시각, 또는 그 뒤 타자로 보이는 키가 마지막으로 닿은 시각 — 두 [허용] 버튼은 여기서부터 잰 뒤에 풀린다.
  const [quietSinceMs, setQuietSinceMs] = useState(shownAtMs);

  const allowArmed = remoteApprovalAllowIsArmed(quietSinceMs, nowMs);

  // 포커스를 버튼에 주지 않는다 — [거절]에 주면 치던 Tab 이 [보기만 허용]으로 옮기고 이어진 Enter 가 그것을 누른다.
  // 창 자체가 받으면 치던 키는 아무것도 누르지 않고 터미널로도 가지 않는다. 뜰 때, 그리고 타자가 닿아 버튼이 다시
  // 묶일 때마다 본다: 포커스를 쥔 채 비활성이 된 버튼은 브라우저가 포커스를 body 로 돌려 뒤의 화면이 키를 받는다.
  useEffect(() => {
    const dialog = dialogRef.current;
    if (allowArmed || !dialog) return;
    const focused = document.activeElement;
    if (!dialog.contains(focused) || focused?.matches(":disabled")) dialog.focus({ preventScroll: true });
  }, [allowArmed]);

  useEffect(() => {
    // window 에서 듣는다 — 포커스가 이 창 밖(뒤의 화면)에 남아 있어도 치고 있는 중인 것은 같다.
    const onKeyDown = (e: KeyboardEvent) => {
      const now = Date.now();
      setQuietSinceMs((quietSince) => remoteApprovalQuietSinceAfterKey(quietSince, now, e.key));
      setNowMs(now);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);

  useEffect(() => {
    // 허용 버튼이 풀리는 것은 이 주기만큼 늦을 수 있다(이르지는 않다).
    const tick = window.setInterval(() => {
      const now = Date.now();
      setNowMs(now);
      // 이 시각에 호스트 net 이 스스로 거절하고 null 을 올린다. 그 이벤트를 놓쳐도 앱 전체를 덮는 창이 남지 않게 한다.
      if (now >= request.expiresAtMs) dismissRemoteHostApproval(request.requestId);
    }, 250);
    return () => window.clearInterval(tick);
  }, [request.requestId, request.expiresAtMs]);

  const remainingSecs = Math.max(0, Math.ceil((request.expiresAtMs - nowMs) / 1000));
  const controlWaitSecs = remoteApprovalControlWaitSecs(request.firstControlApproval, shownAtMs, nowMs);
  // 요청하지 않은 권한을 얹어 주지 않고, 설정에서 제어를 꺼 둔 기기에는 내놓지 않는다(백엔드도 거절한다).
  const controlOffered = request.want === "control" && request.allowControl;
  // [제어 허용]과 같은 요청으로 보낸다 — 세션이 서고 나서 따로 켜면 세션 잠금(busy)에 걸린다. 보기 승인에는 싣지 않는다.
  const [rememberControl, setRememberControl] = useState(false);

  const send = (decision: RemoteApprovalDecision) =>
    void decide.run(async () => {
      await ipc.remoteHostSessionDecide(request.requestId, decision, decision === "control" && rememberControl);
      dismissRemoteHostApproval(request.requestId);
    });

  return (
    // z-[70]: 확인 대화상자(z-[60])·설정 모달 위 — 시간 제한이 있는 보안 결정이라 다른 창에 가려지면 안 된다.
    <div className="fixed inset-0 z-[70] flex items-center justify-center bg-black/50">
      <div
        ref={dialogRef}
        tabIndex={-1}
        data-gpv="remote-approval"
        data-request-id={request.requestId}
        data-allow-armed={allowArmed}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={requestLineId}
        className="w-[460px] max-w-[95vw] space-y-3 rounded-lg border border-edge bg-panel p-4 text-[13px] shadow-xl outline-none"
      >
        <div id={titleId} className="font-semibold">
          {t.title}
        </div>
        <div
          id={requestLineId}
          data-gpv="remote-approval-request"
          data-want={request.want}
          className="leading-5"
        >
          {request.want === "control" ? t.requestControl(request.name) : t.requestView(request.name)}
        </div>
        <div className="font-mono text-[12px] text-fg-muted">
          {t.idTail(remoteIdTail(request.viewerId))}
        </div>
        <div className="space-y-1 rounded border border-warn/40 bg-warn/10 px-2.5 py-2 text-[12px] text-warn">
          <div>{msg.remote.controlWeight}</div>
          <div className="font-medium">{t.scamWarning}</div>
        </div>
        {request.want === "control" && !request.allowControl && (
          <div className="text-[11px] text-fg-dim">{t.controlNotAllowed}</div>
        )}
        {controlOffered && (
          <div data-gpv="remote-approval-control-includes" className="text-[12px] text-fg-muted">
            {t.controlIncludes}
          </div>
        )}
        {controlOffered && (
          <label title={t.rememberControlHint} className="flex items-center gap-1.5 text-[12px]">
            <input
              type="checkbox"
              data-gpv="remote-approval-remember"
              checked={rememberControl}
              disabled={decide.busy}
              onChange={(e) => setRememberControl(e.target.checked)}
              className="accent-accent"
            />
            {t.rememberControl}
          </label>
        )}
        {decide.error && <RemoteErrorLine text={msg.remote.actionFailed(decide.error)} />}
        <div className="flex items-center gap-2">
          <span data-gpv="remote-approval-remaining" className="min-w-0 flex-1 text-[11px] text-fg-dim">
            {t.remaining(remainingSecs)}
          </span>
          <button
            data-gpv="remote-approval-reject"
            disabled={decide.busy}
            onClick={() => send("reject")}
            className="shrink-0 rounded border border-edge px-3 py-1.5 hover:bg-raised disabled:opacity-50"
          >
            {t.reject}
          </button>
          <button
            data-gpv="remote-approval-view"
            disabled={decide.busy || !allowArmed}
            onClick={() => send("view")}
            className="shrink-0 rounded bg-accent px-3 py-1.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {t.allowView}
          </button>
          {controlOffered && (
            <button
              data-gpv="remote-approval-control"
              disabled={decide.busy || !allowArmed || controlWaitSecs > 0}
              onClick={() => send("control")}
              className="shrink-0 rounded bg-danger px-3 py-1.5 font-medium text-white hover:bg-danger/80 disabled:opacity-50"
            >
              {controlWaitSecs > 0 ? t.allowControlWait(controlWaitSecs) : t.allowControl}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
