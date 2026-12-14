import { ChevronRight } from "lucide-react";
import { useEffect, useRef } from "react";

import { useMessages } from "../../i18n/ui-language";
import { splitPath } from "../../lib/format";
import type { CodeMapMetric, CodeMapNode } from "../../lib/ipc";
import type { ChangedFile } from "./code-map-tree";

/**
 * 바뀐 파일 목록 — 지도의 빠짐없는 색인이다(작은 칸은 지도에서 안 보일 수 있다). 줄에 올리면 지도의 그 칸에 테두리,
 * 누르면 아래에 diff. 저장소 밖 경로(세션이 루트 밖에서 고친 파일)는 지도에 못 넣으므로 맨 아래에 접어 둔다.
 */
export function CodeMapChangedFiles({
  files,
  metric,
  selected,
  canOpen,
  onOpen,
  onHover,
  offMapPaths,
  offMapCount,
}: {
  files: ChangedFile[];
  metric: CodeMapMetric;
  selected: string | null;
  canOpen: (n: CodeMapNode) => boolean;
  onOpen: (path: string) => void;
  onHover: (path: string | null) => void;
  offMapPaths: string[];
  offMapCount: number;
}) {
  const t = useMessages().codeMap;
  const listRef = useRef<HTMLDivElement>(null);

  // 지도 칸을 눌러 고른 파일이 목록 밖에 있으면 보이게 — 목록이 곧 숫자를 읽는 곳이다.
  useEffect(() => {
    if (!selected) return;
    const row = listRef.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(selected)}"]`);
    row?.scrollIntoView({ block: "nearest" });
  }, [selected]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex shrink-0 items-baseline gap-2 border-b border-edge px-3 py-1.5">
        <span className="text-[12px] font-semibold text-fg-muted">{t.listHeading(files.length)}</span>
        <span className="text-[10px] text-fg-dim">{metric === "lines" ? t.listOrderLines : t.listOrderTouches}</span>
      </div>
      <div ref={listRef} className="min-h-0 flex-1 overflow-y-auto py-0.5" onMouseLeave={() => onHover(null)}>
        {files.length === 0 && <div className="px-3 py-2 text-[11px] text-fg-dim">{t.noChanges}</div>}
        {files.map(({ path, node }) => {
          const { dir, base } = splitPath(path);
          const openable = canOpen(node);
          return (
            <button
              key={path}
              type="button"
              data-gpv="codemap-file"
              data-path={path}
              aria-disabled={openable ? undefined : true}
              onClick={() => openable && onOpen(path)}
              onMouseEnter={() => onHover(path)}
              onFocus={() => onHover(path)}
              title={openable ? path : `${path}\n${t.missingCannotOpen}`}
              className={`flex w-full items-center gap-2 px-3 py-[3px] text-left text-[12px] ${
                path === selected ? "bg-selection" : "hover:bg-raised"
              } ${openable ? "" : "cursor-not-allowed"}`}
            >
              <span className={`min-w-0 truncate ${node.missing ? "text-fg-dim line-through" : ""}`}>{base}</span>
              {dir && <span className="min-w-0 flex-1 truncate text-[11px] text-fg-dim">{dir}</span>}
              {!dir && <span className="flex-1" />}
              {node.missing && (
                <span className="shrink-0 rounded bg-edge px-1 text-[9px] text-fg-muted">{t.missingBadge}</span>
              )}
              {node.binary && (
                <span className="shrink-0 rounded bg-edge px-1 text-[9px] text-fg-muted">{t.binaryBadge}</span>
              )}
              <span className="shrink-0 font-mono text-[11px] tabular-nums">
                {metric === "lines" ? (
                  <>
                    <span className="text-add">+{node.added}</span>{" "}
                    <span className="text-del">−{node.deleted}</span>
                  </>
                ) : (
                  <span className="text-fg-muted">{t.touchesShort(node.touches)}</span>
                )}
              </span>
            </button>
          );
        })}
        {offMapCount > 0 && (
          <details data-gpv="codemap-offmap" className="group mt-1 border-t border-edge/60 px-3 py-1 text-[11px] text-fg-dim">
            <summary className="flex cursor-pointer list-none items-center gap-1 py-0.5 hover:text-fg">
              <ChevronRight size={11} className="transition-transform group-open:rotate-90" />
              {t.offMap(offMapCount)}
            </summary>
            {offMapPaths.map((p) => (
              <div key={p} className="truncate py-[1px] pl-4 font-mono text-[10px]" title={p}>
                {p}
              </div>
            ))}
            {offMapCount > offMapPaths.length && (
              <div className="pl-4">{t.offMapMore(offMapCount - offMapPaths.length)}</div>
            )}
          </details>
        )}
      </div>
    </div>
  );
}
