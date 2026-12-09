import { Network } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc } from "../../lib/ipc";
import { useUi } from "../../stores/ui";
import { requestSysmonView } from "../sysmon/prefs";

/** 기능 모음 [네트워크 연결] — 리소스 모니터 창을 [네트워크] 탭으로 연다(이미 떠 있으면 그 탭으로 옮긴다).
 *  표가 넓어 팝오버(380px)에 담지 않는다. */
export function NetworkConnectionsButton({ className }: { className?: string }) {
  const t = useMessages().app.titleBar;
  const open = () => {
    requestSysmonView("net");
    ipc.openSysmonWindow().catch((e: unknown) => useUi.getState().pushToast("error", errorMessage(e)));
  };
  return (
    <button
      onClick={open}
      data-gpv="network-connections-button"
      title={t.networkTitle}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg ${
        className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"
      }`}
    >
      <Network size={11} /> {t.networkButton}
    </button>
  );
}
