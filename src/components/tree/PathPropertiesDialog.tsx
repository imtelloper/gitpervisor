import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import { fmtDateTime } from "../../i18n/format-locale";
import { useMessages } from "../../i18n/ui-language";
import { copyWithToast } from "../../lib/clipboard";
import { formatBytes } from "../../lib/format";
import { errorMessage, ipc, type DirStats, type PathProperties } from "../../lib/ipc";
import { useOccludesWebview } from "../../stores/occlusion";

export interface PropsTarget {
  path: string;
  name: string;
  isDir: boolean;
}

/** 메뉴의 파일 크기와 대화상자가 같은 결과를 나눠 쓴다 — 메뉴를 열 때 받은 것을 대화상자가 다시 묻지 않는다. */
export function usePathProperties(projectId: string, path: string | null) {
  return useQuery({
    queryKey: ["path-properties", projectId, path],
    queryFn: () => ipc.pathProperties(projectId, path ?? ""),
    enabled: !!path,
    staleTime: 2_000,
  });
}

type DirStatsState = { kind: "loading" } | { kind: "done"; stats: DirStats } | { kind: "error"; message: string };

/** 폴더 합계는 열린 뒤 뒤에서 걷고, 닫히면(언마운트) 백엔드 걷기를 멈춘다. */
function useDirStats(projectId: string, target: PropsTarget): DirStatsState | null {
  const [state, setState] = useState<DirStatsState | null>(null);
  useEffect(() => {
    if (!target.isDir) return;
    let live = true;
    const job = Math.floor(Math.random() * 2 ** 52) + 1;
    setState({ kind: "loading" });
    ipc.pathDirStats(projectId, target.path, job).then(
      (stats) => live && setState({ kind: "done", stats }),
      (e) => live && setState({ kind: "error", message: errorMessage(e) }),
    );
    return () => {
      live = false;
      ipc.pathDirStatsCancel(job).catch((e) => console.warn("[props] dir stats cancel failed", job, e));
    };
  }, [projectId, target.path, target.isDir]);
  return state;
}

function kindLabel(msg: ReturnType<typeof useMessages>, p: PathProperties, name: string, osType: string | null): string {
  if (p.isSymlink) return msg.tree.props.symlink;
  if (osType) return osType;
  if (p.isDir) return msg.tree.props.folder;
  const dot = name.lastIndexOf(".");
  return dot > 0 ? msg.tree.props.fileOfExt(name.slice(dot + 1).toUpperCase()) : msg.tree.props.file;
}

export function PathPropertiesDialog({
  projectId,
  target,
  onClose,
}: {
  projectId: string;
  target: PropsTarget;
  onClose: () => void;
}) {
  const msg = useMessages();
  const t = msg.tree.props;
  useOccludesWebview(true);
  const props = usePathProperties(projectId, target.path);
  const dirStats = useDirStats(projectId, target);
  const absPath = props.data?.absPath;
  const osType = useQuery({
    queryKey: ["path-os-type", absPath, target.isDir],
    queryFn: async () => {
      const [r] = await ipc.favOsFileTypes([{ path: absPath ?? "", kind: target.isDir ? "folder" : "ext" }], 32);
      return r?.typeName ?? null;
    },
    enabled: !!absPath,
    staleTime: Infinity,
  });

  const when = (ms: number | null) => (ms === null ? t.unavailable : fmtDateTime(new Date(ms)));
  const p = props.data;
  const rows: [string, string][] = p
    ? [
        [t.name, target.name],
        [t.path, p.absPath],
        [t.kind, kindLabel(msg, p, target.name, osType.data ?? null)],
        [
          t.size,
          !p.isDir
            ? `${formatBytes(p.size)} (${t.bytes(p.size)})`
            : dirStats?.kind === "done"
              ? `${formatBytes(dirStats.stats.bytes)} (${t.bytes(dirStats.stats.bytes)})`
              : dirStats?.kind === "error"
                ? dirStats.message
                : t.calculating,
        ],
        ...(p.isDir
          ? [[t.contains, dirStats?.kind === "done" ? t.contents(dirStats.stats.files, dirStats.stats.dirs) : t.calculating] as [string, string]]
          : []),
        [t.created, when(p.createdMs)],
        [t.modified, when(p.modifiedMs)],
        [t.accessed, when(p.accessedMs)],
      ]
    : [];

  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50"
      onClick={onClose}
      onKeyDown={(e) => {
        // 트리의 창 단축키(F2·Ctrl+C/V)가 대화상자 뒤에서 돌지 않게 여기서 끊는다.
        e.stopPropagation();
        if (e.key === "Escape") onClose();
      }}
      data-testid="path-properties"
    >
      <div
        className="w-[440px] max-w-[92vw] rounded-lg border border-edge bg-panel p-4 shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="truncate font-semibold">{t.title(target.name)}</div>
        {props.isError ? (
          <div className="mt-3 text-[13px] text-danger">{t.loadFailed(errorMessage(props.error))}</div>
        ) : (
          <dl className="mt-3 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-[13px]">
            {rows.map(([k, v]) => (
              <div key={k} className="contents">
                <dt className="text-fg-dim">{k}</dt>
                <dd className="min-w-0 select-text break-all text-fg">{v}</dd>
              </div>
            ))}
            {p && (
              <div className="contents">
                <dt className="text-fg-dim">{t.attributes}</dt>
                <dd className="flex gap-4 text-fg">
                  <label className="flex items-center gap-1.5">
                    <input type="checkbox" checked={p.readonly} disabled />
                    {t.readonly}
                  </label>
                  <label className="flex items-center gap-1.5">
                    <input type="checkbox" checked={p.hidden} disabled />
                    {t.hidden}
                  </label>
                </dd>
              </div>
            )}
          </dl>
        )}
        {dirStats?.kind === "done" && dirStats.stats.unreadable > 0 && (
          <div className="mt-2 text-[12px] text-warn">{t.unreadable(dirStats.stats.unreadable)}</div>
        )}
        <div className="mt-4 flex justify-end gap-2">
          {absPath && (
            <button
              onClick={() => copyWithToast(absPath, msg.tree.toast.copyPathDone)}
              className="rounded px-3 py-1.5 text-[13px] text-fg-muted hover:bg-raised"
            >
              {t.copyPath}
            </button>
          )}
          <button
            autoFocus
            onClick={onClose}
            className="rounded bg-accent px-3 py-1.5 text-[13px] font-medium text-on-accent hover:bg-accent-hover"
          >
            {t.close}
          </button>
        </div>
      </div>
    </div>
  );
}
