// xlsx 보기의 저장 안 한 셀 편집(DOCS/office-viewer-design.md「④ 수정 · 저장 — Excel 셀」). 모듈 수준에 둔다 — 뷰어는 탭 ·
// 시트를 오갈 때마다 새로 마운트되는데, 친 글자는 저장하거나 되돌리기 전까지 남아야 한다.
// React·tauri·i18n import 금지: `node --test`(tests/unit/xlsx-pending-edits.test.ts)가 이 파일을 그대로 실행한다.

import type { XlsxCell, XlsxCellEdit } from "./ipc";

/** 시트 번호 → "r:c" → 친 글자. 바꿀 때마다 새 객체 — useSyncExternalStore 가 참조로 변화를 본다. */
export type XlsxPendingDoc = ReadonlyMap<number, ReadonlyMap<string, string>>;

const EMPTY_DOC: XlsxPendingDoc = new Map();

/** 칸의 원래 편집 글자 — 수식 → 편집 원문(e) → 표시 문자열(v). 칸이 없으면 "". */
export function xlsxCellOriginalText(cell: XlsxCell | undefined): string {
  if (!cell) return "";
  if (cell.f !== undefined) return `=${cell.f}`;
  return cell.e ?? cell.v;
}

/** 편집 상자의 첫 값 — 저장 안 한 편집이 있으면 그것, 아니면 원래 글자. */
export function xlsxEditorInitialText(pending: string | undefined, cell: XlsxCell | undefined): string {
  return pending ?? xlsxCellOriginalText(cell);
}

export function xlsxPendingCellKey(r: number, c: number): string {
  return `${r}:${c}`;
}

/** 편집 하나를 넣는다 — 원래 글자와 같으면 편집이 아니므로 그 칸의 편집을 지운다. */
export function xlsxPendingPut(
  doc: XlsxPendingDoc,
  sheet: number,
  r: number,
  c: number,
  text: string,
  original: string,
): XlsxPendingDoc {
  const key = xlsxPendingCellKey(r, c);
  const cells = doc.get(sheet);
  if (text === original) {
    if (!cells?.has(key)) return doc;
    const nextCells = new Map(cells);
    nextCells.delete(key);
    const next = new Map(doc);
    if (nextCells.size === 0) next.delete(sheet);
    else next.set(sheet, nextCells);
    return next;
  }
  if (cells?.get(key) === text) return doc;
  return new Map(doc).set(sheet, new Map(cells).set(key, text));
}

/** 편집 개수 — sheet 를 주면 그 시트만. */
export function xlsxPendingCount(doc: XlsxPendingDoc, sheet?: number): number {
  if (sheet !== undefined) return doc.get(sheet)?.size ?? 0;
  let n = 0;
  for (const cells of doc.values()) n += cells.size;
  return n;
}

/** 저장 IPC 로 보낼 목록 — 시트 → 행 → 열 순서. */
export function xlsxPendingToEdits(doc: XlsxPendingDoc): XlsxCellEdit[] {
  const out: XlsxCellEdit[] = [];
  for (const [sheet, cells] of doc) {
    for (const [key, text] of cells) {
      const [r, c] = key.split(":").map(Number);
      out.push({ sheet, r, c, text });
    }
  }
  return out.sort((a, b) => a.sheet - b.sheet || a.r - b.r || a.c - b.c);
}

// ── 모듈 수준 저장소: 프로젝트 id + 경로 → 문서의 편집 ──

const pendingDocs = new Map<string, XlsxPendingDoc>();
const pendingListeners = new Set<() => void>();

export function xlsxPendingDocKey(projectId: string, path: string): string {
  return `${projectId}\n${path}`;
}

export function xlsxPendingSubscribe(listener: () => void): () => void {
  pendingListeners.add(listener);
  return () => pendingListeners.delete(listener);
}

export function xlsxPendingGet(docKey: string): XlsxPendingDoc {
  return pendingDocs.get(docKey) ?? EMPTY_DOC;
}

function xlsxPendingReplace(docKey: string, next: XlsxPendingDoc): void {
  if (next === xlsxPendingGet(docKey)) return;
  if (next.size === 0) pendingDocs.delete(docKey);
  else pendingDocs.set(docKey, next);
  for (const l of pendingListeners) l();
}

export function xlsxPendingSet(
  docKey: string,
  sheet: number,
  r: number,
  c: number,
  text: string,
  original: string,
): void {
  xlsxPendingReplace(docKey, xlsxPendingPut(xlsxPendingGet(docKey), sheet, r, c, text, original));
}

export function xlsxPendingClear(docKey: string): void {
  xlsxPendingReplace(docKey, EMPTY_DOC);
}
