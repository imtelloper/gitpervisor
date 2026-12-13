import { MonitorOff } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc } from "../../lib/ipc";
import { useUi } from "../../stores/ui";

/** 기능 모음 [화면 끄기] — macOS 전용. `pmset displaysleepnow` 와 같다: 화면만 잠들고 Mac 은 깨어 있다. */
export function DisplaySleepButton({ className }: { className?: string }) {
  const t = useMessages().app.titleBar;
  const sleepDisplay = () => {
    ipc.displaySleepNow().catch((e: unknown) => useUi.getState().pushToast("error", errorMessage(e)));
  };
  return (
    <button
      onClick={sleepDisplay}
      data-gpv="display-sleep-button"
      title={t.displaySleepTitle}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg ${
        className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"
      }`}
    >
      <MonitorOff size={11} /> {t.displaySleepButton}
    </button>
  );
}
