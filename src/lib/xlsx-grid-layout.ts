// xlsx 보기의 화면 계산 — 순수 함수(DOCS/office-viewer-design.md「화면」). React·tauri·i18n import 금지:
// `node --test`(tests/unit/xlsx-grid-layout.test.ts)가 이 파일을 그대로 실행한다.

import type { XlsxCell, XlsxCellStyle, XlsxMerge, XlsxSheetView } from "./ipc";
import { officeFindHits } from "./office-find.ts";

/** 크기 목록 → 누적합(길이 n+1, [0]=0). i 번째 칸은 [off[i], off[i+1]). 크기 0(숨김)은 폭 없는 칸이 된다. */
export function xlsxOffsets(sizes: ArrayLike<number>): Float64Array {
  const off = new Float64Array(sizes.length + 1);
  for (let i = 0; i < sizes.length; i++) off[i + 1] = off[i] + Math.max(0, sizes[i]);
  return off;
}

/** 행 높이 목록 — 기본 높이에 `rowHeights` 예외를 덮는다(h=0 = 숨김). */
export function xlsxRowSizes(
  view: Pick<XlsxSheetView, "rowCount" | "defaultRowHeight" | "rowHeights">,
): Float64Array {
  const sizes = new Float64Array(view.rowCount).fill(view.defaultRowHeight);
  for (const { r, h } of view.rowHeights) if (r >= 0 && r < view.rowCount) sizes[r] = h;
  return sizes;
}

/** pos 가 들어 있는 칸 번호(이분 탐색). 범위 밖은 양끝으로 붙인다. 크기 0 칸은 고르지 않는다(뒤의 보이는 칸이 이긴다). */
export function xlsxIndexAt(off: Float64Array, pos: number): number {
  const n = off.length - 1;
  if (n <= 0) return 0;
  // off[i] <= pos 인 가장 큰 i (0..n-1)
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (off[mid] <= pos) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** 스크롤 위치·보이는 길이 → 그릴 칸 범위 [first, last](양끝 포함, 여유 overscan 칸씩). 칸이 없으면 last < first. */
export function xlsxVisibleRange(
  off: Float64Array,
  start: number,
  extent: number,
  overscan: number,
): [number, number] {
  const n = off.length - 1;
  if (n <= 0) return [0, -1];
  const first = Math.max(0, xlsxIndexAt(off, start) - overscan);
  const last = Math.min(n - 1, xlsxIndexAt(off, start + Math.max(0, extent)) + overscan);
  return [first, last];
}

/** 0 → "A", 25 → "Z", 26 → "AA", 27 → "AB". */
export function xlsxColumnName(c: number): string {
  let s = "";
  for (let n = c + 1; n > 0; n = Math.floor((n - 1) / 26)) s = String.fromCharCode(65 + ((n - 1) % 26)) + s;
  return s;
}

export function xlsxCellAddress(r: number, c: number): string {
  return `${xlsxColumnName(c)}${r + 1}`;
}

/** (r,c) 를 덮는 병합(왼쪽 위 칸 포함). 없으면 null. */
export function xlsxMergeAt(merges: readonly XlsxMerge[], r: number, c: number): XlsxMerge | null {
  for (const m of merges) if (r >= m.r1 && r <= m.r2 && c >= m.c1 && c <= m.c2) return m;
  return null;
}

/** 보이는 범위와 겹치는 병합 — 왼쪽 위 칸이 화면 밖이어도 화면 안으로 뻗으면 포함한다. */
export function xlsxMergesInRange(
  merges: readonly XlsxMerge[],
  r0: number,
  r1: number,
  c0: number,
  c1: number,
): XlsxMerge[] {
  return merges.filter((m) => m.r1 <= r1 && m.r2 >= r0 && m.c1 <= c1 && m.c2 >= c0);
}

/** 병합 사각형(px) — 양끝 포함 칸 범위를 누적합으로. */
export function xlsxRect(
  colX: Float64Array,
  rowY: Float64Array,
  m: XlsxMerge,
): { x: number; y: number; w: number; h: number } {
  const c2 = Math.min(m.c2, colX.length - 2);
  const r2 = Math.min(m.r2, rowY.length - 2);
  return { x: colX[m.c1], y: rowY[m.r1], w: colX[c2 + 1] - colX[m.c1], h: rowY[r2 + 1] - rowY[m.r1] };
}

/** 셀 목록(c 오름차순)에서 c 이상인 첫 칸의 위치(lower bound). */
export function xlsxCellLowerBound(cells: readonly XlsxCell[], c: number): number {
  let lo = 0;
  let hi = cells.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (cells[mid].c < c) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export function xlsxFindCell(cells: readonly XlsxCell[] | undefined, c: number): XlsxCell | undefined {
  if (!cells) return undefined;
  const i = xlsxCellLowerBound(cells, c);
  return cells[i]?.c === c ? cells[i] : undefined;
}

/** 가로 정렬 — 지정이 없으면 숫자는 오른쪽, 참거짓·오류는 가운데, 글자는 왼쪽. */
export function xlsxHAlign(cell: XlsxCell, style: XlsxCellStyle | undefined): "left" | "center" | "right" {
  if (style?.hAlign) return style.hAlign;
  switch (cell.k) {
    case "n":
      return "right";
    case "b":
    case "e":
      return "center";
    case "s":
      return "left";
  }
}

/** 오른쪽 빈 칸으로 넘칠 수 있는 셀인가 — 줄바꿈 없는 왼쪽 정렬 글자만(숫자는 넘치지 않는다). */
export function xlsxOverflows(cell: XlsxCell, style: XlsxCellStyle | undefined): boolean {
  return cell.k === "s" && cell.v !== "" && !style?.wrap && xlsxHAlign(cell, style) === "left";
}

/**
 * 넘치는 글자가 닿을 수 있는 끝 열(배타) — 같은 행에서 값이 있는 다음 셀, 또는 그 행을 지나는 병합의 왼쪽 끝 앞까지.
 * 배경·테두리만 있는 빈 셀(`v: ""`)은 막지 않는다(엑셀도 그 위로 글자를 그린다).
 */
export function xlsxOverflowEnd(
  cells: readonly XlsxCell[],
  index: number,
  r: number,
  colCount: number,
  merges: readonly XlsxMerge[],
): number {
  const c = cells[index].c;
  let end = colCount;
  for (let i = index + 1; i < cells.length; i++) {
    if (cells[i].v !== "") {
      end = cells[i].c;
      break;
    }
  }
  for (const m of merges) if (m.r1 <= r && m.r2 >= r && m.c1 > c && m.c1 < end) end = m.c1;
  return Math.max(end, c + 1);
}

/**
 * 행 조각(rowStart 로 나눠 읽은 응답들)을 한 시트로 잇는다(DOCS/office-viewer-design.md「⑤ Excel」). 시트 모양(열 너비 · 행 높이 ·
 * 병합 · 그림 · 시트 이름)은 첫 조각에만 있다. `styles` 는 조각마다 0 부터 다시 매겨지므로 뒤에 밀어 붙이고 셀의 `s` 를 그만큼 옮긴다.
 */
export function xlsxMergeChunks(chunks: readonly XlsxSheetView[]): XlsxSheetView {
  const [first, ...rest] = chunks;
  if (rest.length === 0) return first;
  const styles = [...first.styles];
  const rows = [...first.rows];
  let truncated = first.truncated;
  for (const chunk of rest) {
    const shift = styles.length;
    styles.push(...chunk.styles);
    truncated ||= chunk.truncated;
    for (const row of chunk.rows) {
      rows.push({
        r: row.r,
        cells: shift === 0 ? row.cells : row.cells.map((cell) => (cell.s === undefined ? cell : { ...cell, s: cell.s + shift })),
      });
    }
  }
  return { ...first, styles, rows, truncated, nextRowStart: chunks[chunks.length - 1].nextRowStart };
}

/** 불러온 행의 끝(배타) — 다 왔으면 시트 전체 행 수. */
export function xlsxLoadedRowEnd(view: Pick<XlsxSheetView, "nextRowStart" | "rowCount">): number {
  return view.nextRowStart ?? view.rowCount;
}

/** 열 머리에서 x(시트 기준 px)가 어느 열의 오른쪽 경계 ±tol 안인가 — 그 열 번호, 아니면 null. 숨긴 열(폭 0)은 고르지 않는다. */
export function xlsxColumnEdgeAt(colX: Float64Array, x: number, tol: number): number | null {
  const n = colX.length - 1;
  if (n <= 0 || x < -tol) return null;
  const c = xlsxIndexAt(colX, x);
  // 가까운 경계부터: 이 열의 오른쪽 끝, 그다음 왼쪽 끝(= 앞의 보이는 열의 오른쪽 끝).
  if (Math.abs(colX[c + 1] - x) <= tol && colX[c + 1] > colX[c]) return c;
  for (let p = c - 1; p >= 0; p--) {
    if (colX[p + 1] === colX[p]) continue;
    return Math.abs(colX[p + 1] - x) <= tol ? p : null;
  }
  return null;
}

/** 찾기 — 불러온 셀의 값(v) · 수식(f)에 검색어가 있는 칸, 행 → 열 순서. 행 조각은 행 순서로 이어 붙어 있다. */
export function xlsxFindCells(rows: XlsxSheetView["rows"], query: string): { r: number; c: number }[] {
  if (!query.trim()) return [];
  const out: { r: number; c: number }[] = [];
  for (const row of rows)
    for (const cell of row.cells)
      if (officeFindHits(cell.v, query).length > 0 || (cell.f !== undefined && officeFindHits(cell.f, query).length > 0))
        out.push({ r: row.r, c: cell.c });
  return out;
}

/** from 다음(d 방향)의 보이는 칸 — 크기 0(숨김)은 건너뛴다. 끝을 넘으면 -1. */
function xlsxNextVisibleIndex(off: Float64Array, from: number, d: 1 | -1): number {
  const n = off.length - 1;
  for (let i = from + d; i >= 0 && i < n; i += d) if (off[i + 1] > off[i]) return i;
  return -1;
}

/**
 * 선택을 한 칸 옮긴다(방향키 · Enter · Tab). 병합은 한 칸으로 넘고 숨긴 행 · 열은 건너뛴다. 시트 끝이면 그 자리.
 * 들어간 칸이 병합 안이면 그 병합의 왼쪽 위 칸을 돌려준다(편집 · 선택은 늘 왼쪽 위 칸에 건다).
 */
export function xlsxStepSelection(
  p: { r: number; c: number },
  dr: -1 | 0 | 1,
  dc: -1 | 0 | 1,
  merges: readonly XlsxMerge[],
  rowY: Float64Array,
  colX: Float64Array,
): { r: number; c: number } {
  const m = xlsxMergeAt(merges, p.r, p.c) ?? { r1: p.r, c1: p.c, r2: p.r, c2: p.c };
  let r = p.r;
  let c = p.c;
  if (dr !== 0) r = xlsxNextVisibleIndex(rowY, dr > 0 ? m.r2 : m.r1, dr);
  if (dc !== 0) c = xlsxNextVisibleIndex(colX, dc > 0 ? m.c2 : m.c1, dc);
  if (r < 0 || c < 0) return p;
  const to = xlsxMergeAt(merges, r, c);
  return to ? { r: to.r1, c: to.c1 } : { r, c };
}

/**
 * 칸 하나가 보이게 하는 스크롤 위치(한 축). start · size 는 스크롤 내용 좌표, head 는 그 축 앞쪽에 붙은 머리(sticky) 폭.
 * 이미 머리 뒤가 아닌 곳에 다 보이면 그대로, 아니면 칸이 보이는 영역 가운데에 오게.
 */
export function xlsxRevealScroll(start: number, size: number, scroll: number, viewport: number, head: number): number {
  if (start - head >= scroll && start + size <= scroll + viewport) return scroll;
  return Math.max(0, start - head - (viewport - head - size) / 2);
}
