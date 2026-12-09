// 원격 패널 "이 PC"의 파일 기록(DOCS/remote-rustdesk-adoption-design.md §2 D · session-8) — 다른 PC 가 원격 파일 창으로 이 PC 에서
// 가져가고 넣고 바꾼 것(file-audit.log 최근 줄)을 읽기만 한다. 접기가 기본이다: 경로가 그대로 보이는 목록이라 펼칠 때만 읽는다.
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";

import { fmtDateTime } from "../../i18n/format-locale";
import { useMessages } from "../../i18n/ui-language";
import { formatBytes } from "../../lib/format";
import { ipc } from "../../lib/ipc";
import { remoteIdTail } from "../../lib/remote-pairing-ids";
import { REMOTE_QUERY_KEYS } from "../../stores/remote";
import { RemoteQueryGate } from "./remote-panel-parts";

const REMOTE_FILE_AUDIT_TAIL_LIMIT = 50;
const REMOTE_FILE_AUDIT_QUERY_KEY = ["remote-host-file-audit"] as const;

export function RemoteFileAuditList() {
  const t = useMessages().remote.panel;
  const [open, setOpen] = useState(false);
  const audit = useQuery({
    queryKey: REMOTE_FILE_AUDIT_QUERY_KEY,
    queryFn: () => ipc.remoteHostFileAuditTail(REMOTE_FILE_AUDIT_TAIL_LIMIT),
    enabled: open,
    // 펼쳐 둔 채 진행 중인 전송의 줄이 쌓이는 것을 본다 — 상태 폴더의 파일 하나를 읽을 뿐이다
    refetchInterval: open ? 5_000 : false,
  });
  // 기기 이름은 덤이다 — 못 읽으면 뷰어 ID 끝자리로 보인다(목록 자체를 막지 않는다)
  const peers = useQuery({
    queryKey: REMOTE_QUERY_KEYS.hostPeers,
    queryFn: () => ipc.remoteHostPeers(),
    enabled: open,
  });
  const peerName = (viewerId: string) =>
    peers.data?.find((p) => p.viewerId === viewerId)?.name ?? remoteIdTail(viewerId);

  return (
    <div data-gpv="remote-file-audit" className="pt-1">
      <button
        data-gpv="remote-file-audit-toggle"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        className="text-[11px] text-fg-muted underline-offset-2 hover:text-fg hover:underline"
      >
        {open ? t.fileAuditHide : t.fileAuditShow}
      </button>
      {open && (
        <div className="mt-1 space-y-1">
          <div className="text-[11px] font-medium text-fg-muted">{t.fileAuditHeading}</div>
          <div className="text-[10px] text-fg-dim">{t.fileAuditHint}</div>
          <RemoteQueryGate query={audit}>
            {(entries) =>
              entries.length === 0 ? (
                <div className="text-[11px] text-fg-dim">{t.fileAuditEmpty}</div>
              ) : (
                <ul className="max-h-48 space-y-1 overflow-y-auto">
                  {entries.map((e, i) => (
                    <li key={`${e.atUtcMs}-${i}`} data-gpv="remote-file-audit-row" className="rounded bg-base px-1.5 py-1">
                      <div className="flex gap-1.5 text-[10px] text-fg-dim">
                        <span className="shrink-0">{fmtDateTime(new Date(e.atUtcMs))}</span>
                        <span className="min-w-0 truncate">{peerName(e.viewerId)}</span>
                      </div>
                      <div className="flex items-baseline gap-1.5 text-[11px]">
                        <span className={`shrink-0 ${e.ok ? "text-fg-muted" : "text-danger"}`}>
                          {t.fileAuditOps[e.op]}
                          {!e.ok && ` · ${t.fileAuditFailed}`}
                        </span>
                        <span className="min-w-0 flex-1 truncate font-mono" title={e.path}>
                          {e.path}
                        </span>
                        {e.bytes !== null && <span className="shrink-0 text-fg-dim">{formatBytes(e.bytes)}</span>}
                      </div>
                    </li>
                  ))}
                </ul>
              )
            }
          </RemoteQueryGate>
        </div>
      )}
    </div>
  );
}
