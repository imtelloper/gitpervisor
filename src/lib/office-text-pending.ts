// Word · PowerPoint 보기의 저장 안 한 문단 글자 편집(DOCS/office-viewer-design.md「④ 수정 · 저장 — Word · PowerPoint 글자(2차)」).
// 모듈 수준에 둔다 — 뷰어는 탭을 오갈 때마다 새로 마운트되는데, 고친 글자는 저장하거나 되돌리기 전까지 남아야 한다.
// React·tauri·i18n import 금지: `node --test`(tests/unit/office-text-pending.test.ts)가 이 파일을 그대로 실행한다.

import type { DocxRun, OfficeTextEdit, PptxParagraph, PptxRun, PptxSlide, PptxTextBody } from "./ipc";

export interface OfficeTextPending {
  /** 편집을 시작할 때 받은 글자 — 저장이 파일의 글자와 맞대 본다 */
  was: string;
  text: string;
}

/** 부품 경로 → 문단 주소 at → 편집. 바꿀 때마다 새 객체 — useSyncExternalStore 가 참조로 변화를 본다. */
export type OfficeTextPendingDoc = ReadonlyMap<string, ReadonlyMap<number, OfficeTextPending>>;

export const OFFICE_TEXT_PENDING_EMPTY: OfficeTextPendingDoc = new Map();

/** 편집 하나를 넣는다 — 받은 글자와 같으면 편집이 아니므로 그 문단의 편집을 지운다. */
export function officeTextPendingPut(
  doc: OfficeTextPendingDoc,
  part: string,
  at: number,
  was: string,
  text: string,
): OfficeTextPendingDoc {
  const paras = doc.get(part);
  if (text === was) {
    if (!paras?.has(at)) return doc;
    const nextParas = new Map(paras);
    nextParas.delete(at);
    const next = new Map(doc);
    if (nextParas.size === 0) next.delete(part);
    else next.set(part, nextParas);
    return next;
  }
  const cur = paras?.get(at);
  if (cur && cur.was === was && cur.text === text) return doc;
  return new Map(doc).set(part, new Map(paras).set(at, { was, text }));
}

export function officeTextPendingCount(doc: OfficeTextPendingDoc): number {
  let n = 0;
  for (const paras of doc.values()) n += paras.size;
  return n;
}

/** 저장 IPC 로 보낼 목록 — 부품 → 주소 순서. */
export function officeTextPendingToEdits(doc: OfficeTextPendingDoc): OfficeTextEdit[] {
  const out: OfficeTextEdit[] = [];
  for (const [part, paras] of doc) for (const [at, e] of paras) out.push({ part, at, was: e.was, text: e.text });
  return out.sort((a, b) => (a.part < b.part ? -1 : a.part > b.part ? 1 : a.at - b.at));
}

// ── 미저장 문단 그리기: 새 글자를 첫 글자 run 의 서식으로 한 덩어리 run 목록으로 ──

type DocxTextRun = Extract<DocxRun, { t: "text" }>;
type PptxTextRun = Extract<PptxRun, { t: "text" }>;

/**
 * docx 문단 run → 새 글자 run(`\n` 은 줄바꿈 run). 그림 · 수식 같은 글자 아닌 run 은 그리지 않는다(파일에는 남는다 — 저장 뒤 다시 읽으면 보인다).
 * 각주 번호 run 은 글자 모형에서 불투명이라 서식 기준으로 삼지 않고, 링크는 서식이 아니라 동작이라 뺀다.
 */
export function officeDocxPendingRuns(runs: readonly DocxRun[], text: string): DocxRun[] {
  const first = runs.find((r): r is DocxTextRun => r.t === "text" && r.text !== "" && !r.note);
  let base: DocxTextRun = { t: "text", text: "" };
  if (first) {
    const { link: _link, note: _note, ...fmt } = first;
    base = fmt;
  }
  const out: DocxRun[] = [];
  text.split("\n").forEach((line, i) => {
    if (i > 0) out.push({ t: "break" });
    if (line !== "") out.push({ ...base, text: line });
  });
  return out;
}

/** pptx 문단 run → 새 글자 run. 글자 run 이 없던 문단은 문단의 빈 줄 크기(emptySize)로. */
export function officePptxPendingRuns(p: Pick<PptxParagraph, "runs" | "emptySize">, text: string): PptxRun[] {
  const first = p.runs.find((r): r is PptxTextRun => r.t === "text" && r.text !== "");
  let base: PptxTextRun = { t: "text", text: "", fontSize: p.emptySize };
  if (first) {
    const { link: _link, ...fmt } = first;
    base = fmt;
  }
  const out: PptxRun[] = [];
  text.split("\n").forEach((line, i) => {
    if (i > 0) out.push({ t: "break", fontSize: base.fontSize });
    if (line !== "") out.push({ ...base, text: line });
  });
  return out;
}

/** 슬라이드에 미저장 편집을 입힌다(도형 글상자 · 표 칸). 바뀐 것이 없으면 같은 객체 — 찾기 · 그리기가 같은 모형을 본다. */
export function officePptxSlideWithPending(
  slide: PptxSlide,
  paras: ReadonlyMap<number, OfficeTextPending> | undefined,
): PptxSlide {
  if (!paras || paras.size === 0) return slide;
  let changed = false;
  const body = (b: PptxTextBody): PptxTextBody => {
    let hit = false;
    const paragraphs = b.paragraphs.map((p) => {
      const e = p.at === undefined ? undefined : paras.get(p.at);
      if (!e) return p;
      hit = true;
      return { ...p, runs: officePptxPendingRuns(p, e.text) };
    });
    if (!hit) return b;
    changed = true;
    return { ...b, paragraphs };
  };
  const shapes = slide.shapes.map((s) => {
    if (s.type === "shape" && s.text) {
      const text = body(s.text);
      return text === s.text ? s : { ...s, text };
    }
    if (s.type === "table") return { ...s, rows: s.rows.map((row) => ({ ...row, cells: row.cells.map((c) => ({ ...c, text: body(c.text) })) })) };
    return s;
  });
  return changed ? { ...slide, shapes } : slide;
}

// ── 모듈 수준 저장소: 프로젝트 id + 경로 → 문서의 편집 ──

const pendingDocs = new Map<string, OfficeTextPendingDoc>();
const pendingListeners = new Set<() => void>();

export function officeTextPendingDocKey(projectId: string, path: string): string {
  return `${projectId}\n${path}`;
}

export function officeTextPendingSubscribe(listener: () => void): () => void {
  pendingListeners.add(listener);
  return () => pendingListeners.delete(listener);
}

export function officeTextPendingGet(docKey: string): OfficeTextPendingDoc {
  return pendingDocs.get(docKey) ?? OFFICE_TEXT_PENDING_EMPTY;
}

function officeTextPendingReplace(docKey: string, next: OfficeTextPendingDoc): void {
  if (next === officeTextPendingGet(docKey)) return;
  if (next.size === 0) pendingDocs.delete(docKey);
  else pendingDocs.set(docKey, next);
  for (const l of pendingListeners) l();
}

export function officeTextPendingSet(docKey: string, part: string, at: number, was: string, text: string): void {
  officeTextPendingReplace(docKey, officeTextPendingPut(officeTextPendingGet(docKey), part, at, was, text));
}

export function officeTextPendingClear(docKey: string): void {
  officeTextPendingReplace(docKey, OFFICE_TEXT_PENDING_EMPTY);
}
