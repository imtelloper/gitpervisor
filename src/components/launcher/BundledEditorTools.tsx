import { useQuery } from "@tanstack/react-query";
import { Clapperboard, FilePenLine, PenTool, type LucideIcon } from "lucide-react";
import { useRef } from "react";

import { useMessages } from "../../i18n/ui-language";
import { offerFfmpegForFilmvisor } from "../../lib/filmvisor-ffmpeg-offer";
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

/** `useFigvisorAvailable` 과 같은 규칙의 filmvisor 실행 파일(디버그는 GPV_FILMVISOR_EXE). */
export function useFilmvisorAvailable(): boolean {
  const { data } = useQuery({
    queryKey: ["filmvisor-available"],
    queryFn: ipc.filmvisorAvailable,
    staleTime: Infinity,
  });
  return data === true;
}

/** `useFigvisorAvailable` 과 같은 규칙의 pdfvisor 실행 파일(디버그는 GPV_PDFVISOR_EXE). */
export function usePdfvisorAvailable(): boolean {
  const { data } = useQuery({
    queryKey: ["pdfvisor-available"],
    queryFn: ipc.pdfvisorAvailable,
    staleTime: Infinity,
  });
  return data === true;
}

/** 자기 창을 가진 별도 프로그램을 띄우는 버튼. 지난 문서 복원 · 시작 화면은 그 프로그램이 스스로 한다. */
function BundledEditorButton({
  dataGpv,
  Icon,
  name,
  title,
  launch,
  launchFailed,
  className,
}: {
  dataGpv: string;
  Icon: LucideIcon;
  name: string;
  title: string;
  launch: () => Promise<void>;
  launchFailed: (reason: string) => string;
  className?: string;
}) {
  // 띄우기는 곧바로 돌아오지만 창이 보이기까지 몇 초 걸린다 — 그동안 다시 누르면 프로세스가 또 떠서 첫 프로세스에 넘기느라
  // 기다린다. 그 사이의 클릭은 버린다.
  const launching = useRef(false);
  const onClick = () => {
    if (launching.current) return;
    launching.current = true;
    window.setTimeout(() => (launching.current = false), 3000);
    launch().catch((e: unknown) => useUi.getState().pushToast("error", launchFailed(errorMessage(e))));
  };
  return (
    <button
      onClick={onClick}
      data-gpv={dataGpv}
      title={title}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg ${className ?? TOOL_CLASS}`}
    >
      <Icon size={11} /> {name}
    </button>
  );
}

export function FigvisorToolButton({ className }: { className?: string }) {
  const { figvisor } = useMessages();
  return (
    <BundledEditorButton
      dataGpv="figvisor-tool-button"
      Icon={PenTool}
      name={figvisor.name}
      title={figvisor.buttonTitle}
      launch={ipc.figvisorLaunch}
      launchFailed={figvisor.launchFailed}
      className={className}
    />
  );
}

export function FilmvisorToolButton({ className }: { className?: string }) {
  const { filmvisor } = useMessages();
  return (
    <BundledEditorButton
      dataGpv="filmvisor-tool-button"
      Icon={Clapperboard}
      name={filmvisor.name}
      title={filmvisor.buttonTitle}
      launch={() => ipc.filmvisorLaunch().then(() => void offerFfmpegForFilmvisor())}
      launchFailed={filmvisor.launchFailed}
      className={className}
    />
  );
}

export function PdfvisorToolButton({ className }: { className?: string }) {
  const { pdfvisor } = useMessages();
  return (
    <BundledEditorButton
      dataGpv="pdfvisor-tool-button"
      Icon={FilePenLine}
      name={pdfvisor.name}
      title={pdfvisor.buttonTitle}
      launch={ipc.pdfvisorLaunch}
      launchFailed={pdfvisor.launchFailed}
      className={className}
    />
  );
}
