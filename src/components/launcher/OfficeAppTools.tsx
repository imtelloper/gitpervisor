import { useQuery, useQueryClient } from "@tanstack/react-query";
import { FileSpreadsheet, FileText, Presentation, type LucideIcon } from "lucide-react";
import { useCallback } from "react";

import { currentMessages, useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type OfficeAppTool, type Settings } from "../../lib/ipc";
import { themeOf } from "../../lib/themes";
import { keys } from "../../queries";
import { useUi } from "../../stores/ui";

const OFFICE_APP_ICON: Record<OfficeAppTool, LucideIcon> = {
  sheetvisor: FileSpreadsheet,
  wordvisor: FileText,
  deckvisor: Presentation,
};
const NO_TOOLS: OfficeAppTool[] = [];

/** 함께 실린 오피스 도구 — 빌드에 없으면(scripts/office-apps/build.mjs 를 돌리지 않은 개발기) 빈 목록이라 칸이 숨는다. */
export function useOfficeApps(): OfficeAppTool[] {
  const { data } = useQuery({ queryKey: ["office-apps-available"], queryFn: ipc.officeAppsAvailable, staleTime: Infinity });
  return data ?? NO_TOOLS;
}

/** 도구 창 열기. `file` 이 없으면 떠 있는 그 도구의 창을 앞으로 가져오거나 빈 새 문서로 연다. 실패는 토스트로 알린다. */
export function useOpenOfficeApp(): (tool: OfficeAppTool, file?: { projectId: string; relPath: string }) => void {
  const qc = useQueryClient();
  return useCallback(
    (tool, file) => {
      // 도구 창은 앱 테마를 모른다 — 밝고 어두움만 넘긴다.
      const dark = themeOf(qc.getQueryData<Settings>(keys.settings)?.theme).kind === "dark";
      const opened = file ? ipc.officeAppOpenProjectFile(tool, dark, file.projectId, file.relPath) : ipc.officeAppLaunch(tool, dark);
      opened.catch((e: unknown) => {
        const t = currentMessages().officeApp;
        useUi.getState().pushToast("error", t.openFailed(t.names[tool], errorMessage(e)));
      });
    },
    [qc],
  );
}

/** 문서를 여는 도구 — 확장자는 Rust `OfficeAppTool::document_extensions` 의 대표 형식들이다(나머지는 도구 안의 [열기]로 연다). */
export function officeAppForFile(name: string): OfficeAppTool | null {
  const ext = name.slice(name.lastIndexOf(".") + 1).toLowerCase();
  if (["xlsx", "xlsm", "xls", "ods", "csv", "tsv"].includes(ext)) return "sheetvisor";
  if (["docx", "docm", "doc", "odt", "rtf"].includes(ext)) return "wordvisor";
  if (["pptx", "pptm", "ppsx", "ppt", "deckcraft"].includes(ext)) return "deckvisor";
  return null;
}

/** 기능 모음 [Sheetvisor] · [Wordvisor] · [Deckvisor]. */
export function OfficeAppButton({ tool, className }: { tool: OfficeAppTool; className?: string }) {
  const t = useMessages().officeApp;
  const open = useOpenOfficeApp();
  const Icon = OFFICE_APP_ICON[tool];
  return (
    <button
      onClick={() => open(tool)}
      data-gpv={`office-app-${tool}`}
      title={t.buttonTitles[tool]}
      className={`flex items-center gap-1 rounded text-fg-muted hover:bg-raised hover:text-fg ${className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"}`}
    >
      <Icon size={11} /> {t.names[tool]}
    </button>
  );
}
