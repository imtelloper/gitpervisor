// 코드 지도의 프런트 계산 — "바뀐 곳만" 거르기 · 폴더 찾기 · 바뀐 파일 모으기. UI·IPC 와 떼어 둔다.
// 합계 · 단계 · 트리 정렬은 Rust 가 해서 온다(code-map-design §5) — 여기서 다시 계산하지 않는다.

import type { CodeMapMetric, CodeMapNode } from "../../lib/ipc";

export function joinPath(base: string, name: string): string {
  return base ? `${base}/${name}` : name;
}

/** 바뀐 양 — "바뀐 곳만"의 넓이이자 목록의 정렬 키. 이진 변경은 줄 수가 0이라 최소 1. */
export function changeAmount(n: CodeMapNode, metric: CodeMapMetric): number {
  switch (metric) {
    case "lines":
      return Math.max(1, n.added + n.deleted);
    case "touches":
      return Math.max(1, n.touches);
    default: {
      const never: never = metric;
      return never;
    }
  }
}

/** 바뀐 파일만 남긴 트리 — 넓이만 바뀐 양으로 갈고 나머지 값(합계 · 단계)은 Rust 것 그대로다. 바뀐 게 없으면 null. */
export function changedOnly(n: CodeMapNode, metric: CodeMapMetric): CodeMapNode | null {
  if (n.changedFiles <= 0) return null;
  if (!n.isDir) return { ...n, weight: changeAmount(n, metric) };
  const children = n.children
    .map((c) => changedOnly(c, metric))
    .filter((c): c is CodeMapNode => c !== null)
    .sort((a, b) => b.weight - a.weight); // squarify 는 내림차순을 받는다
  return { ...n, children, weight: children.reduce((a, c) => a + c.weight, 0) };
}

/** 이름 경로로 폴더를 찾는다. 없어진 성분(새로 고침 · 보기 전환)에서는 거기까지 찾은 폴더에 멈춘다. */
export function nodeAt(root: CodeMapNode, parts: readonly string[]): { node: CodeMapNode; parts: string[] } {
  let node = root;
  const found: string[] = [];
  for (const p of parts) {
    const next = node.children.find((c) => c.isDir && c.name === p);
    if (!next) break;
    node = next;
    found.push(p);
  }
  return { node, parts: found };
}

export interface ChangedFile {
  /** 저장소 상대경로(`/` 구분). */
  path: string;
  node: CodeMapNode;
}

/** 폴더 아래 바뀐 파일 전부 — 많이 바뀐 순(같으면 경로순). */
export function changedFilesUnder(n: CodeMapNode, basePath: string, metric: CodeMapMetric): ChangedFile[] {
  const out: ChangedFile[] = [];
  const walk = (node: CodeMapNode, path: string) => {
    if (node.changedFiles <= 0) return;
    if (!node.isDir) {
      out.push({ path, node });
      return;
    }
    for (const c of node.children) walk(c, joinPath(path, c.name));
  };
  for (const c of n.children) walk(c, joinPath(basePath, c.name));
  return out.sort(
    (a, b) => changeAmount(b.node, metric) - changeAmount(a.node, metric) || a.path.localeCompare(b.path),
  );
}
