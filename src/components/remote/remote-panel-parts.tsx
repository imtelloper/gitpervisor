// 원격 패널·설정 "원격" 범주·호스트 쪽 모달이 같이 쓰는 작은 조각(DOCS/remote-desktop-design.md §9.3·§9.4).
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";

import { useMessages } from "../../i18n/ui-language";
import { copyText } from "../../lib/clipboard";
import { errorMessage, ipc, type RemoteHostSession, type RemotePermission } from "../../lib/ipc";
import { fetchRemoteHostStatus, REMOTE_QUERY_KEYS } from "../../stores/remote";

/** 패널·설정의 구획 제목 — 설정 다른 범주의 소제목과 같은 모양. */
export const remoteHeadingCls = "text-[11px] font-semibold tracking-widest text-fg-dim";

/**
 * 이 PC 의 수신 상태. 호스트 net 이 이벤트로 캐시를 덮지만(`attachRemoteHostEvents`), 상태를 **보고 있는**
 * 화면(패널·설정)은 `pollMs` 로 다시 묻는다 — 이벤트를 놓쳤거나 net 이 죽었을 때 옛 "받는 중"이 남지 않게.
 */
export function useRemoteHostStatus(pollMs?: number) {
  return useQuery({
    queryKey: REMOTE_QUERY_KEYS.hostStatus,
    queryFn: fetchRemoteHostStatus,
    refetchInterval: pollMs,
  });
}

/**
 * 변경 커맨드 하나를 돌리고 실패 문구를 **그 자리에** 남긴다. 토스트로 보내지 않는 이유: 팝오버·모달 위에서
 * 일어난 실패가 화면 구석에 떴다 사라지면 무엇이 안 됐는지 연결되지 않는다.
 */
export function useRemoteAction() {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return { error, busy, run };
}

/** 실패 한 줄 — `onRetry`를 주면 [다시 시도]가 붙는다(조회 실패). 변경 실패는 사용자가 같은 버튼을 다시 누른다. */
export function RemoteErrorLine({ text, onRetry }: { text: string; onRetry?: () => void }) {
  const msg = useMessages();
  return (
    <div
      data-gpv="remote-error"
      className="flex items-start gap-2 rounded border border-danger/40 bg-danger/10 px-2 py-1.5 text-[11px] text-danger"
    >
      <span className="min-w-0 flex-1 break-words">{text}</span>
      {onRetry && (
        <button
          onClick={onRetry}
          className="shrink-0 rounded border border-danger/40 px-1.5 py-0.5 hover:bg-danger/20"
        >
          {msg.remote.retry}
        </button>
      )}
    </div>
  );
}

/**
 * 조회 하나의 세 상태 — 불러오는 중 / 실패(+다시 시도) / 값. 다시 읽기가 실패하면 캐시에 남은 옛 값을 보이지
 * 않고 실패를 보인다: 죽은 호스트 net 의 "받는 중"이 화면에 남는 쪽이 더 나쁘다.
 */
export function RemoteQueryGate<T>({
  query,
  children,
}: {
  query: UseQueryResult<T>;
  children: (data: T) => ReactNode;
}) {
  const msg = useMessages();
  if (query.isPending) return <div className="text-[11px] text-fg-dim">{msg.remote.loading}</div>;
  if (query.isError)
    return (
      <RemoteErrorLine
        text={msg.remote.loadFailed(errorMessage(query.error))}
        onRetry={() => void query.refetch()}
      />
    );
  return <>{children(query.data)}</>;
}

/**
 * 지금 이 PC 에 들어와 있는 접속 한 줄 + [끊기](§5.4) — 패널과 설정이 같이 쓴다. 끊긴 뒤의 화면 갱신은
 * `remote://host-session` 이벤트가 한다. 문구는 부르는 쪽이 준다(패널은 짧게, 설정은 경로까지).
 */
export function RemoteHostSessionLine({
  text,
  stopLabel,
  sessionId,
  permission,
  displayMode,
}: {
  text: string;
  stopLabel: string;
  sessionId: string;
  permission: RemotePermission;
  /** 이 접속이 이 PC 모니터의 해상도를 바꿨다(§8-N) — 호스트 배너가 없어 여기서 알린다. */
  displayMode?: RemoteHostSession["displayMode"];
}) {
  const msg = useMessages();
  const stop = useRemoteAction();
  return (
    <>
      <div
        data-gpv="remote-host-session"
        className="flex items-center gap-2 rounded border border-danger/40 bg-danger/10 px-2 py-1 text-[12px] text-danger"
      >
        <span className="min-w-0 flex-1 truncate">{text}</span>
        {/* 낮추기만 있다 — 다시 제어로 올리려면 끊고 새로 승인한다(session-7). 화면 갱신은 끊기와 같은 이벤트가 한다 */}
        {permission === "control" && (
          <button
            data-gpv="remote-session-downgrade"
            title={msg.remote.sessionDowngradeTitle}
            disabled={stop.busy}
            onClick={() => void stop.run(() => ipc.remoteHostSessionDowngrade(sessionId))}
            className="shrink-0 rounded border border-danger/40 px-1.5 py-0.5 text-[11px] hover:bg-danger/20 disabled:opacity-50"
          >
            {msg.remote.sessionDowngrade}
          </button>
        )}
        <button
          data-gpv="remote-session-stop"
          disabled={stop.busy}
          onClick={() => void stop.run(() => ipc.remoteHostSessionStop(sessionId))}
          className="shrink-0 rounded border border-danger/40 px-1.5 py-0.5 text-[11px] hover:bg-danger/20 disabled:opacity-50"
        >
          {stopLabel}
        </button>
      </div>
      {displayMode && (
        <div data-gpv="remote-host-display-mode" className="text-[11px] text-warn">
          {msg.remote.sessionDisplayModeChanged(displayMode.from, displayMode.to)}
        </div>
      )}
      {/* 긴급 끊기 단축키는 릴리스 빌드에만 등록된다(dev 앱과 설치본이 같은 조합을 두고 다툰다 — remote_host_panic_stop.rs). */}
      {!import.meta.env.DEV && (
        <div data-gpv="remote-panic-stop-hint" className="text-[11px] text-fg-dim">
          {msg.remote.panicStopHint}
        </div>
      )}
      {stop.error && <RemoteErrorLine text={msg.remote.actionFailed(stop.error)} />}
    </>
  );
}

/** 읽기 전용 값 + [복사] — 호스트 주소·뷰어 ID·allowlist 줄. `gpv`는 감싼 칸의 data-gpv 다. */
export function RemoteCopyField({ value, gpv }: { value: string; gpv: string }) {
  const msg = useMessages();
  const [copied, setCopied] = useState(false);
  return (
    <div data-gpv={gpv} className="flex gap-1.5">
      <input
        readOnly
        value={value}
        onFocus={(e) => e.target.select()}
        className="min-w-0 flex-1 rounded border border-edge bg-base px-2 py-1 font-mono text-[11px] outline-none focus:border-accent"
      />
      <button
        onClick={() =>
          void copyText(value).then((ok) => {
            setCopied(ok);
            if (ok) setTimeout(() => setCopied(false), 1500);
          })
        }
        className="shrink-0 rounded border border-edge px-2 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
      >
        {copied ? msg.remote.copied : msg.remote.copy}
      </button>
    </div>
  );
}
