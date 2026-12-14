import { MapIcon } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { openCodeMapWindow } from "../../lib/floating";
import { useProjects } from "../../queries";
import { useUi } from "../../stores/ui";

/** 기능 모음 [코드 지도] — 다른 도구와 달리 프로젝트 단위라, 고른 프로젝트가 없으면 끈다(code-map-design §7). */
export function CodeMapButton({ className }: { className?: string }) {
  const t = useMessages().codeMap;
  const selectedProjectId = useUi((s) => s.selectedProjectId);
  const { data: projects } = useProjects();
  const project = projects?.find((p) => p.id === selectedProjectId) ?? null;
  return (
    <button
      onClick={() => project && openCodeMapWindow(project.id, project.name)}
      disabled={!project}
      data-gpv="code-map-button"
      title={project ? t.buttonTitle : t.buttonNoProject}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg disabled:cursor-not-allowed disabled:opacity-50 disabled:hover:bg-transparent ${
        className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"
      }`}
    >
      <MapIcon size={11} /> {t.name}
    </button>
  );
}
