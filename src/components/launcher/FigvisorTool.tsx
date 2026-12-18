import { useQuery } from "@tanstack/react-query";
import { PenTool } from "lucide-react";
import { useRef } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc } from "../../lib/ipc";
import { useUi } from "../../stores/ui";

const TOOL_CLASS = "mr-2.5 px-1.5 py-0.5 text-[10px]";

/** 함께 실린(디버그 빌드는 GPV_FIGVISOR_EXE 나 src-tauri/binaries 에 스테이징된) figvisor 실행 파일이 있을 때만 true — 없으면 기능 모음이 칸을 숨긴다. */
export function useFigvisorAvailable(): boolean {
  const { data } = useQuery({
    queryKey: ["figvisor-available"],
    queryFn: ipc.figvisorAvailable,
    staleTime: Infinity,
  });
  return data === true;
}

/** 기능 모음 [Figvisor] — 자기 창을 가진 별도 프로그램을 띄운다. 지난 문서 복원은 Figvisor 가 스스로 한다. */
export function FigvisorToolButton({ className }: { className?: string }) {
  const msg = useMessages();
  // Figvisor 에는 단일 인스턴스가 없어 연타하면 프로세스가 여럿 뜨고 저마다 지난 세션을 복원한다. 띄우기는 곧바로
  // 돌아오지만 창이 보이기까지 몇 초 걸리므로 그동안 다시 누른 것은 버린다.
  const launching = useRef(false);
  const launch = () => {
    if (launching.current) return;
    launching.current = true;
    window.setTimeout(() => (launching.current = false), 3000);
    ipc.figvisorLaunch().catch((e: unknown) => useUi.getState().pushToast("error", msg.figvisor.launchFailed(errorMessage(e))));
  };
  return (
    <button
      onClick={launch}
      data-gpv="figvisor-tool-button"
      title={msg.figvisor.buttonTitle}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg ${className ?? TOOL_CLASS}`}
    >
      <PenTool size={11} /> {msg.figvisor.name}
    </button>
  );
}
