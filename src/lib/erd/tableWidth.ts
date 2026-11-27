// 테이블 노드의 렌더 지오메트리(폭·높이) 공유 모델 — erdway
// WEBAPP/src/utils/erdTableWidth.ts 포팅 + 높이 모델 통합.
// 에디터(노드 width/height), 엣지 라우팅 수학, 자동 정렬 버튼, DDL 임포트 레이아웃이
// 전부 이 파일을 공유하므로 모든 소비자가 테이블이 얼마나 크게 그려질지에 합의한다.
//
// The editor pins each node's width to this estimate and the column grid sizes
// its tracks to content, so the estimate MUST be an upper bound of the true
// rendered width: leftover slack is absorbed by the flexible comment track,
// while an UNDERestimate would let rows overflow the node box and park the
// relation-edge anchors outside the visible table. Hence the deliberately
// generous per-character width model below.

import type { ErdTable } from '../erd-types';

export type WidthColumn = {
  name: string;
  type: string;
  domain?: string | null;
  defaultValue?: string | null;
  comment?: string | null;
};

export type WidthDisplay = {
  displayType: boolean;
  displayDomain: boolean;
  displayNull: boolean;
  displayDefault: boolean;
  displayComment: boolean;
};

export const MIN_TABLE_W = 420;
export const MAX_TABLE_W = 1600;
export const DEFAULT_TABLE_W = 640;

// ─── 렌더 높이 모델 ──────────────────────────────────────────
// editor.scss 가 헤더 44px · 행 29px 을 height 로 못박았으므로(box-sizing: border-box)
// 이 값들은 추정이 아니라 정확하다. 액션 버튼은 플로팅 툴바(NodeToolbar)로 빠져
// 헤더/푸터 높이에 기여하지 않는다.
//
// 노드 래퍼 높이 · 엣지 라우팅 수학(columnYOf/centerY) · 자동 정렬이 전부 이 값을
// 공유해야 상/하 변 핸들이 테이블에 붙고, 행 중심 계산이 실제 핸들 위치와 맞아
// straighten/band 판정이 정확해진다. editor.scss 를 고치면 여기도 같이 고칠 것.

/** 노드 상단 → 첫 행 상단 오프셋 (테이블 상단 보더 1 + 헤더 44). */
export const TABLE_HEADER_PX = 45;
/** 행 높이 (각 행의 border-top 1px 포함). */
export const TABLE_ROW_PX = 29;
/** 마지막 행 아래 테이블 하단 보더. */
const TABLE_BOTTOM_BORDER_PX = 1;

export const tableHeight = (columnCount: number): number =>
  TABLE_HEADER_PX + Math.max(columnCount, 1) * TABLE_ROW_PX + TABLE_BOTTOM_BORDER_PX;

// Generous character widths: CJK ≈ 1.05em, everything else ≈ 0.66em.
const textW = (s: string, fontPx: number, factor = 1): number => {
  let w = 0;
  for (const ch of s) {
    const code = ch.codePointAt(0) ?? 0;
    w += code > 0x2e7f ? fontPx * 1.05 : fontPx * 0.66;
  }
  return w * factor;
};

// Fixed parts — mirror editor.scss (.erdTableCol / .erdTableCols):
const BORDERS = 2;
const PAD = 30; // 18 left (drag-handle slot) + 12 right
const GAPS = 60; // 6 × 10px column-gap (all 7 tracks, even collapsed ones)
const KEY_W = 16;
const ACTIONS_W = 56; // ↑ ↓ × hover cluster (occupies its track even at opacity 0)
const NULL_W = 62; // "NOT NULL" at 10px bold
const DEFAULT_CAP = 80; // grid track is fit-content(80px)
const SAFETY = 16;

/** 원본 erdway estimateTableWidth(columns, display, canWrite) — 컬럼 배열 기반 코어. */
export function estimateColumnsWidth(
  columns: WidthColumn[],
  display: WidthDisplay,
  canWrite: boolean,
): number {
  let name = 0;
  let type = 0;
  let def = 0;
  let comment = canWrite && display.displayComment ? textW('+ comment', 10) : 0;
  for (const c of columns) {
    name = Math.max(name, textW(c.name, 12, 1.02));
    if (display.displayType || display.displayDomain) {
      const domainText = display.displayDomain && c.domain ? c.domain : '';
      const base = domainText || (display.displayType ? c.type : '');
      const sep =
        display.displayType && display.displayDomain && c.domain && c.type && c.domain !== c.type
          ? ` · ${c.type}`
          : '';
      type = Math.max(type, textW(base + sep, 11));
    }
    if (display.displayDefault) {
      def = Math.max(def, Math.min(textW(c.defaultValue ?? '+ default', 10, 1.05), DEFAULT_CAP));
    }
    if (display.displayComment && c.comment) {
      comment = Math.max(comment, textW(c.comment, 11, 1.05));
    }
  }
  const nul = display.displayNull ? NULL_W : 0;
  const actions = canWrite ? ACTIONS_W : 0;
  const w =
    BORDERS + PAD + GAPS + KEY_W + name + type + nul + def + comment + actions + SAFETY;
  return Math.round(Math.min(Math.max(w, MIN_TABLE_W), MAX_TABLE_W));
}

/**
 * ErdTable 어댑터. canWrite는 상한 추정(에디터 편집 가능 상태) 기준인 true로 고정 —
 * 과대 추정은 comment 트랙이 흡수하지만 과소 추정은 행 오버플로를 일으키기 때문.
 */
export function estimateTableWidth(
  table: ErdTable,
  opts: {
    displayType: boolean;
    displayNull: boolean;
    displayDefault: boolean;
    displayComment: boolean;
    displayDomain: boolean;
  },
): number {
  return estimateColumnsWidth(table.columns, opts, true);
}
