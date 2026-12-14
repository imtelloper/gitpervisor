import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import type { CodeMapMetric, CodeMapNode } from "../../lib/ipc";
import { squarify, type Rect } from "../../lib/treemap-squarify";
import { cellColor } from "../report/Heatmap";
import { joinPath } from "./code-map-tree";

const PAD = 2;
const HEADER = 15;
/** 이보다 작은 칸은 그리지 않는다(보이지도 않는 DOM 방지) — 바뀐 칸은 예외(아래 MIN_CHANGED_PX). */
const MIN_PX = 3;
/** 바뀐 칸의 최소 크기 — 1,500개 파일 지도에서 작은 파일은 3px 아래로 내려가 안 보인다(code-map-design §3). */
const MIN_CHANGED_PX = 6;
/**
 * 폴더 칸이 이만하면 안을 한 번 더 배치한다. 깊이 상한은 무한 재귀 방지용일 뿐이다 — 3 이었을 때 `src-tauri/src/commands/` 같은
 * 큰 폴더가 한 칸으로 접혀, 파일 하나만 바뀌어도 360×180px 가 통째로 칠해졌다(접힌 폴더의 색은 자식 중 최대다).
 */
const NEST_W = 60;
const NEST_H = 40;
const MAX_DEPTH = 12;

const HATCH =
  "repeating-linear-gradient(135deg, color-mix(in oklch, var(--color-fg-dim) 60%, transparent) 0 1px, transparent 1px 5px)";

/**
 * 바뀐 칸을 넓이로 키운 뒤 배치한다 — 그린 뒤에 6px 로 늘리면 이웃 칸과 겹친다. 넓이를 6×6 상당으로 올리므로
 * 아주 가는 칸은 한 변이 6px 아래일 수 있지만, 그래도 MIN_PX 로 걸러지지는 않는다.
 */
function layoutChildren(children: readonly CodeMapNode[], rect: Rect): Rect[] {
  const total = children.reduce((a, c) => a + c.weight, 0);
  const area = rect.w * rect.h;
  if (total <= 0 || area <= 0) return children.map(() => ({ x: rect.x, y: rect.y, w: 0, h: 0 }));
  const floor = (MIN_CHANGED_PX * MIN_CHANGED_PX * total) / area;
  const values = children.map((c) => (c.changedFiles > 0 ? Math.max(c.weight, floor) : c.weight));
  const order = values.map((_, i) => i).sort((a, b) => values[b] - values[a]);
  const placed = squarify(
    order.map((i) => values[i]),
    rect,
  );
  const out: Rect[] = new Array(children.length);
  order.forEach((i, k) => {
    out[i] = placed[k];
  });
  return out;
}

function cellTitle(msg: Messages, n: CodeMapNode, path: string, metric: CodeMapMetric, cannotOpen: boolean): string {
  const t = msg.codeMap;
  if (n.isDir) return t.cellDir(path, n.changedFiles);
  const lines: string[] = [
    n.changedFiles <= 0
      ? path
      : metric === "lines"
        ? t.cellLines(path, n.added, n.deleted, n.level)
        : t.cellTouches(path, n.touches, n.level),
  ];
  if (n.binary) lines.push(t.cellBinary);
  if (n.missing) lines.push(cannotOpen ? t.missingCannotOpen : t.cellMissing);
  return lines.join("\n");
}

function cellBackground(n: CodeMapNode): CSSProperties {
  return n.missing
    ? { backgroundColor: cellColor(n.level), backgroundImage: HATCH }
    : { backgroundColor: cellColor(n.level) };
}

/**
 * 코드 지도 트리맵 — 절대 위치 div(디스크 트리맵과 같은 방식). 지금 폴더(`node`)의 자식을 배치하고, 넉넉한 폴더 칸은
 * 그 안을 한 번 더 배치한다. 폴더 칸 = 들어가기, 파일 칸 = 열기. 칸 색은 Rust 가 준 단계(폴더는 안에서 가장 진한 파일).
 */
export function CodeMapTreemap({
  node,
  basePath,
  metric,
  highlight,
  selected,
  canOpen,
  onEnterDir,
  onOpenFile,
}: {
  node: CodeMapNode;
  /** `node` 의 저장소 상대경로("" = 루트). */
  basePath: string;
  metric: CodeMapMetric;
  /** 목록 줄에 올린 파일 — 그 칸에 테두리. */
  highlight: string | null;
  selected: string | null;
  canOpen: (n: CodeMapNode) => boolean;
  onEnterDir: (path: string) => void;
  onOpenFile: (path: string) => void;
}) {
  const msg = useMessages();
  const ref = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ w: 0, h: 0 });
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setSize({ w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const ring = (path: string): CSSProperties =>
    path === highlight
      ? { outline: "2px solid var(--color-fg)", outlineOffset: -2, zIndex: 2 }
      : path === selected
        ? { outline: "2px solid var(--color-accent)", outlineOffset: -2, zIndex: 1 }
        : {};

  const tiles = (children: readonly CodeMapNode[], rect: Rect, depth: number, parentPath: string): ReactNode[] => {
    const rects = layoutChildren(children, rect);
    return children.map((c, i) => {
      const r = rects[i];
      if (r.w <= 0 || r.h <= 0) return null;
      if (c.changedFiles <= 0 && (r.w < MIN_PX || r.h < MIN_PX)) return null;
      const path = joinPath(parentPath, c.name);
      const openable = c.isDir || canOpen(c);
      const common = {
        "data-gpv": "codemap-cell",
        "data-path": path,
        "data-level": c.level,
        "data-dir": c.isDir ? "1" : "0",
        "data-missing": c.missing ? "1" : "0",
        "data-depth": depth,
        title: cellTitle(msg, c, path, metric, !openable),
        "aria-label": cellTitle(msg, c, path, metric, !openable),
      };
      const box: CSSProperties = { left: r.x, top: r.y, width: r.w, height: r.h };

      if (c.isDir && depth < MAX_DEPTH && r.w >= NEST_W && r.h >= NEST_H) {
        const inner: Rect = { x: PAD, y: HEADER, w: r.w - PAD * 2, h: r.h - HEADER - PAD };
        return (
          <div
            key={path}
            {...common}
            role="button"
            onClick={(e) => {
              e.stopPropagation();
              onEnterDir(path);
            }}
            className="absolute cursor-pointer overflow-hidden rounded-[2px] border border-edge bg-base/40 hover:border-fg-dim"
            style={{ ...box, ...ring(path) }}
          >
            <div className="flex items-baseline gap-1 truncate px-1 text-[10px] leading-[15px] text-fg-muted">
              <span className="truncate font-medium">{c.name}</span>
              {c.changedFiles > 0 && (
                <span className="shrink-0 font-mono text-[9px] text-fg-dim">{c.changedFiles}</span>
              )}
            </div>
            {tiles(c.children, inner, depth + 1, path)}
          </div>
        );
      }

      return (
        <div
          key={path}
          {...common}
          role="button"
          aria-disabled={openable ? undefined : true}
          onClick={(e) => {
            e.stopPropagation();
            if (c.isDir) onEnterDir(path);
            else if (openable) onOpenFile(path);
          }}
          className={`absolute overflow-hidden rounded-[1px] border border-edge/70 ${
            openable ? "cursor-pointer hover:brightness-125" : "cursor-not-allowed"
          }`}
          style={{ ...box, ...cellBackground(c), ...ring(path) }}
        >
          {r.w >= 44 && r.h >= 13 ? (
            <span
              className={`block truncate px-0.5 text-[9px] leading-[12px] ${
                c.level >= 3 ? "text-on-accent" : "text-fg-muted"
              }`}
            >
              {c.isDir ? `${c.name}/` : c.name}
            </span>
          ) : null}
        </div>
      );
    });
  };

  return (
    <div ref={ref} data-gpv="codemap-map" className="relative min-h-0 flex-1 overflow-hidden">
      {size.w > 20 && size.h > 20 ? tiles(node.children, { x: 0, y: 0, w: size.w, h: size.h }, 1, basePath) : null}
    </div>
  );
}
