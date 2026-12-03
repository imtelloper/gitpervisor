// ~/.ssh/config 가져오기 모달(DOCS/ssh-manager-design.md §4·S-K6) — 후보를 체크박스로 보이고 고른 것만 저장한다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type SshConfigCandidate, type SshHost } from "../../lib/ipc";
import { SSH_HOSTS_KEY } from "../../queries";
import { RemoteErrorLine, useRemoteAction } from "../remote/remote-panel-parts";

const sshImportKey = (c: SshConfigCandidate) => `${c.alias}\u0000${c.host}\u0000${c.user ?? ""}\u0000${c.port ?? 22}`;

/** 같은 주소·사용자·포트의 저장 호스트가 있으면 이미 가져온 것으로 본다. */
const sshAlreadySaved = (c: SshConfigCandidate, saved: SshHost[]) =>
  saved.some((h) => h.host === c.host && (h.user ?? "") === (c.user ?? "") && (h.port ?? 22) === (c.port ?? 22));

export function SshConfigImportDialog({ saved, onClose }: { saved: SshHost[]; onClose: () => void }) {
  const t = useMessages().ssh.importDialog;
  const qc = useQueryClient();
  const run = useRemoteAction();
  const candidates = useQuery({
    queryKey: ["ssh-config-candidates"],
    queryFn: ipc.sshConfigImportCandidates,
    gcTime: 0,
  });
  // 사용자가 직접 바꾼 체크만 담는다 — 나머지는 기본값(이미 있음·지원 안 함 = 해제).
  const [overrides, setOverrides] = useState<Record<string, boolean>>({});

  const list = candidates.data ?? [];
  const isChecked = (c: SshConfigCandidate) =>
    c.unsupported === null && (overrides[sshImportKey(c)] ?? !sshAlreadySaved(c, saved));
  const chosen = list.filter(isChecked);

  const doImport = () =>
    void run.run(async () => {
      try {
        for (const c of chosen) {
          try {
            await ipc.sshHostSave({
              id: "",
              label: c.alias,
              group: null,
              host: c.host,
              port: c.port,
              user: c.user,
              identityFile: c.identityFile,
              lastConnectedAtMs: null,
            });
          } catch (e) {
            throw new Error(t.importFailed(c.alias, errorMessage(e)));
          }
        }
        onClose();
      } finally {
        // 중간에 실패해도 앞서 저장된 호스트는 목록에 보여야 한다.
        await qc.invalidateQueries({ queryKey: SSH_HOSTS_KEY });
      }
    });

  return (
    <div className="fixed inset-0 z-[52] flex cursor-auto items-center justify-center bg-black/50 select-text" onClick={onClose}>
      <div
        data-gpv="ssh-import-dialog"
        tabIndex={-1}
        className="flex max-h-[80vh] w-[480px] max-w-[95vw] flex-col gap-3 rounded-lg border border-edge bg-panel p-4 text-[13px] font-normal text-fg shadow-xl outline-none"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.stopPropagation();
            onClose();
          }
        }}
      >
        <div className="font-semibold">{t.title}</div>
        <div className="text-[12px] text-fg-muted">{t.intro}</div>

        <div className="min-h-0 flex-1 overflow-y-auto rounded border border-edge">
          {candidates.isPending && <div className="px-3 py-2 text-fg-dim">{t.loading}</div>}
          {candidates.isError && (
            <div className="p-2">
              <RemoteErrorLine text={t.loadFailed(errorMessage(candidates.error))} />
            </div>
          )}
          {candidates.isSuccess && list.length === 0 && <div className="px-3 py-2 text-fg-dim">{t.empty}</div>}
          {list.map((c) => {
            const key = sshImportKey(c);
            const exists = sshAlreadySaved(c, saved);
            return (
              <label
                key={key}
                className={`flex items-start gap-2 border-b border-edge px-3 py-1.5 last:border-b-0 ${
                  c.unsupported ? "opacity-60" : "cursor-pointer hover:bg-raised"
                }`}
              >
                <input
                  type="checkbox"
                  disabled={c.unsupported !== null}
                  checked={isChecked(c)}
                  onChange={(e) => setOverrides((o) => ({ ...o, [key]: e.target.checked }))}
                  className="mt-0.5 accent-accent"
                />
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-medium">{c.alias}</span>
                  <span className="block truncate font-mono text-[11px] text-fg-dim">
                    {c.user ? `${c.user}@` : ""}
                    {c.host}
                    {c.port ? `:${c.port}` : ""}
                  </span>
                  {c.unsupported && <span className="block text-[11px] text-warn">{t.unsupported(c.unsupported)}</span>}
                </span>
                {exists && c.unsupported === null && (
                  <span className="shrink-0 rounded bg-raised px-1.5 py-0.5 text-[10px] text-fg-muted">{t.exists}</span>
                )}
              </label>
            );
          })}
        </div>

        {run.error && <RemoteErrorLine text={run.error} />}

        <div className="flex justify-end gap-2">
          <button onClick={onClose} className="rounded px-3 py-1.5 text-fg-muted hover:bg-raised">
            {t.cancel}
          </button>
          <button
            data-gpv="ssh-import-submit"
            disabled={chosen.length === 0 || run.busy}
            onClick={doImport}
            className="rounded bg-accent px-3 py-1.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {t.importSelected(chosen.length)}
          </button>
        </div>
      </div>
    </div>
  );
}
