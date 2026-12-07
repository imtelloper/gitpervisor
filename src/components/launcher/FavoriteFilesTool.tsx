import { FolderOpen, Play, Star, X } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, ipc, type FavoriteFile } from "../../lib/ipc";
import { useProjects, useSettings, useUpdateSettings } from "../../queries";
import { useUi } from "../../stores/ui";
import { ToolPopoverButton } from "./ToolPopoverButton";

export const sameFavoriteFile = (a: FavoriteFile, b: FavoriteFile) =>
  a.projectId === b.projectId && a.relPath === b.relPath;

/** 기능 모음 [즐겨찾는 파일] — 파일 트리 우클릭으로 등록한 파일을 프로젝트별로 모아 두고, 누르면 OS 로 실행한다. */
export function FavoriteFilesButton({ className }: { className?: string }) {
  const msg = useMessages();
  const t = msg.app.titleBar;
  return (
    <ToolPopoverButton
      icon={Star}
      label={t.favoriteFilesButton}
      title={t.favoriteFilesTitle}
      dataGpv="favorite-files-button"
      className={className}
    >
      {(close) => <FavoriteFilesPanel close={close} />}
    </ToolPopoverButton>
  );
}

function FavoriteFilesPanel({ close }: { close: () => void }) {
  const msg = useMessages();
  const t = msg.app.titleBar;
  const { data: settings } = useSettings();
  const { data: projects } = useProjects();
  const update = useUpdateSettings();
  const favs = settings?.favoriteFiles ?? [];
  const pushToast = useUi.getState().pushToast;

  // 프로젝트별로 묶되 프로젝트 목록 순서를 따른다. 등록이 풀린 프로젝트 것은 맨 끝에(지우기만 할 수 있다).
  const byProject = new Map<string, FavoriteFile[]>();
  for (const f of favs) byProject.set(f.projectId, [...(byProject.get(f.projectId) ?? []), f]);
  const order = [
    ...(projects ?? []).map((p) => p.id).filter((id) => byProject.has(id)),
    ...[...byProject.keys()].filter((id) => !projects?.some((p) => p.id === id)),
  ];

  // 탐색기 더블클릭과 같다 — exe 는 실행, 문서는 기본 앱. 확인 대화상자는 트리 더블클릭처럼 두지 않는다(누름 자체가 의도).
  const run = (f: FavoriteFile) => {
    const name = f.relPath.split("/").pop() ?? f.relPath;
    void ipc
      .runExecutable(f.projectId, f.relPath)
      .then(() => {
        pushToast("success", msg.tree.toast.executed(name));
        close();
      })
      .catch((e) => pushToast("error", errorMessage(e)));
  };
  const reveal = (f: FavoriteFile) =>
    void ipc.revealInRepo(f.projectId, f.relPath).catch((e) => pushToast("error", errorMessage(e)));
  const remove = (f: FavoriteFile) =>
    void update((cur) => ({ favoriteFiles: (cur.favoriteFiles ?? []).filter((x) => !sameFavoriteFile(x, f)) }));

  return (
    <>
      <div className="text-[12px] font-semibold">{t.favoriteFilesButton}</div>
      {favs.length === 0 && <div className="py-2 text-[11px] text-fg-dim">{t.favoriteFilesEmpty}</div>}
      {order.map((pid) => {
        const project = projects?.find((p) => p.id === pid);
        return (
          <div key={pid} className="flex flex-col">
            <div className="px-1 pb-0.5 text-[10px] font-semibold text-fg-dim">
              {project?.name ?? t.favoriteFilesMissingProject}
            </div>
            {byProject.get(pid)?.map((f) => {
              const slash = f.relPath.lastIndexOf("/");
              return (
                <div key={f.relPath} className="group/ff flex items-center rounded hover:bg-raised">
                  <button
                    data-gpv="favorite-file-run"
                    disabled={!project}
                    onClick={() => run(f)}
                    title={t.favoriteFilesRunTitle(f.relPath)}
                    className="flex min-w-0 flex-1 items-center gap-2 px-1.5 py-1 text-left disabled:opacity-50"
                  >
                    <Play size={12} className="shrink-0 text-accent" />
                    <span className="truncate">{f.relPath.slice(slash + 1)}</span>
                    {slash > 0 && (
                      <span className="min-w-0 truncate text-[10px] text-fg-dim">{f.relPath.slice(0, slash)}</span>
                    )}
                  </button>
                  {project && (
                    <button
                      onClick={() => reveal(f)}
                      title={t.favoriteFilesReveal}
                      className="rounded p-1 text-fg-dim opacity-0 hover:text-fg group-hover/ff:opacity-100"
                    >
                      <FolderOpen size={12} />
                    </button>
                  )}
                  <button
                    onClick={() => remove(f)}
                    title={t.favoriteFilesRemove}
                    className="mr-1 rounded p-1 text-fg-dim opacity-0 hover:text-danger group-hover/ff:opacity-100"
                  >
                    <X size={12} />
                  </button>
                </div>
              );
            })}
          </div>
        );
      })}
    </>
  );
}
