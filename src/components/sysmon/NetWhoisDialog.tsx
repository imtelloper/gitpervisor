import { useQuery } from "@tanstack/react-query";
import { Copy, Globe, X } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { copyWithToast } from "../../lib/clipboard";
import { errorMessage, ipc } from "../../lib/ipc";

/** 리소스 모니터 [네트워크] 탭 행 메뉴의 Whois — 백엔드 net_names.rs 가 IANA → 지역 등록 기관 순서로 묻는다. */
export function NetWhoisDialog({ addr, onClose }: { addr: string; onClose: () => void }) {
  const t = useMessages().pccareNetwork;
  const { data, error, isPending } = useQuery({
    queryKey: ["net-whois", addr],
    queryFn: () => ipc.netWhois(addr),
    staleTime: Infinity,
    retry: false,
  });
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50" onClick={onClose}>
      <div
        data-gpv="net-whois"
        role="dialog"
        aria-label={t.whoisTitle(addr)}
        className="flex max-h-[80vh] w-[min(760px,92vw)] flex-col overflow-hidden rounded-lg border border-edge bg-panel shadow-xl"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => e.key === "Escape" && onClose()}
      >
        <div className="flex shrink-0 items-center gap-2 border-b border-edge px-3 py-2">
          <Globe size={13} className="text-fg-dim" />
          <span className="text-[12px] font-medium text-fg">{t.whoisTitle(addr)}</span>
          {data ? <span className="text-[11px] text-fg-dim">{t.whoisServer(data.server)}</span> : null}
          <div className="flex-1" />
          {data ? (
            <button
              type="button"
              onClick={() => copyWithToast(data.text, t.copied)}
              className="flex items-center gap-1 rounded border border-edge px-2 py-0.5 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
            >
              <Copy size={11} />
              {t.whoisCopy}
            </button>
          ) : null}
          <button type="button" autoFocus onClick={onClose} title={t.close} className="rounded p-1 text-fg-dim hover:bg-hover hover:text-fg">
            <X size={13} />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-auto px-3 py-2">
          {isPending ? <div className="text-[11px] text-fg-dim">{t.whoisLoading}</div> : null}
          {error ? <div className="text-[11px] break-words text-danger">{errorMessage(error)}</div> : null}
          {data ? (
            <pre data-gpv="net-whois-text" className="font-mono text-[11px] leading-snug whitespace-pre-wrap text-fg">
              {data.text}
            </pre>
          ) : null}
        </div>
      </div>
    </div>
  );
}
