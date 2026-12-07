// xlsx 저장 안 한 편집 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { XlsxCell } from "../../src/lib/ipc.ts";
import {
  xlsxCellOriginalText,
  xlsxEditorInitialText,
  xlsxPendingClear,
  xlsxPendingCount,
  xlsxPendingDocKey,
  xlsxPendingGet,
  xlsxPendingPut,
  xlsxPendingSet,
  xlsxPendingSubscribe,
  xlsxPendingToEdits,
  type XlsxPendingDoc,
} from "../../src/lib/xlsx-pending-edits.ts";

const NUM: XlsxCell = { c: 0, v: "1,234.50", k: "n", e: "1234.5" };
const FORMULA: XlsxCell = { c: 1, v: "3", k: "n", f: "SUM(A1:A2)", e: "3" };
const TEXT: XlsxCell = { c: 2, v: "abc", k: "s" };

test("원래 글자 — 수식 → e → v, 칸이 없으면 빈 문자열", () => {
  assert.equal(xlsxCellOriginalText(FORMULA), "=SUM(A1:A2)");
  assert.equal(xlsxCellOriginalText(NUM), "1234.5");
  assert.equal(xlsxCellOriginalText(TEXT), "abc");
  assert.equal(xlsxCellOriginalText(undefined), "");
});

test("편집 상자 첫 값 — 미저장 편집 > 수식 > e > v, 빈 칸은 빈 문자열", () => {
  assert.equal(xlsxEditorInitialText("new", FORMULA), "new");
  assert.equal(xlsxEditorInitialText("", FORMULA), ""); // 비운 편집도 편집이다
  assert.equal(xlsxEditorInitialText(undefined, FORMULA), "=SUM(A1:A2)");
  assert.equal(xlsxEditorInitialText(undefined, NUM), "1234.5");
  assert.equal(xlsxEditorInitialText(undefined, TEXT), "abc");
  assert.equal(xlsxEditorInitialText(undefined, undefined), "");
});

test("편집 넣기 · 덮어쓰기 · 원래 값으로 되돌리면 사라짐", () => {
  let doc: XlsxPendingDoc = new Map();
  doc = xlsxPendingPut(doc, 0, 3, 1, "x", "=SUM(A1:A2)");
  assert.equal(doc.get(0)?.get("3:1"), "x");
  const before = doc;
  doc = xlsxPendingPut(doc, 0, 3, 1, "x", "=SUM(A1:A2)");
  assert.equal(doc, before, "같은 글자를 다시 넣으면 객체가 그대로(구독자에게 변화 없음)");
  doc = xlsxPendingPut(doc, 0, 3, 1, "y", "=SUM(A1:A2)");
  assert.equal(doc.get(0)?.get("3:1"), "y");
  assert.equal(xlsxPendingCount(doc), 1);
  doc = xlsxPendingPut(doc, 0, 3, 1, "=SUM(A1:A2)", "=SUM(A1:A2)");
  assert.equal(xlsxPendingCount(doc), 0);
  assert.equal(doc.has(0), false, "빈 시트 묶음은 남기지 않는다");
  // 원래 값과 같은 글자는 처음부터 편집이 아니다
  assert.equal(xlsxPendingPut(doc, 0, 0, 0, "1234.5", "1234.5"), doc);
  // 비우기는 편집이다(원래 값이 있으면)
  assert.equal(xlsxPendingPut(doc, 0, 0, 0, "", "1234.5").get(0)?.get("0:0"), "");
});

test("시트별 · 전체 개수, IPC 목록은 시트 → 행 → 열 순서", () => {
  let doc: XlsxPendingDoc = new Map();
  doc = xlsxPendingPut(doc, 2, 0, 0, "c", "");
  doc = xlsxPendingPut(doc, 0, 10, 2, "b", "");
  doc = xlsxPendingPut(doc, 0, 10, 1, "a", "");
  doc = xlsxPendingPut(doc, 0, 2, 5, "z", "");
  assert.equal(xlsxPendingCount(doc, 0), 3);
  assert.equal(xlsxPendingCount(doc, 2), 1);
  assert.equal(xlsxPendingCount(doc, 1), 0);
  assert.equal(xlsxPendingCount(doc), 4);
  assert.deepEqual(xlsxPendingToEdits(doc), [
    { sheet: 0, r: 2, c: 5, text: "z" },
    { sheet: 0, r: 10, c: 1, text: "a" },
    { sheet: 0, r: 10, c: 2, text: "b" },
    { sheet: 2, r: 0, c: 0, text: "c" },
  ]);
});

test("저장소 — 프로젝트 + 경로가 다르면 섞이지 않고, 비우기는 그 문서만", () => {
  const a = xlsxPendingDocKey("p1", "book.xlsx");
  const b = xlsxPendingDocKey("p2", "book.xlsx");
  const c = xlsxPendingDocKey("p1", "other.xlsx");
  let calls = 0;
  const off = xlsxPendingSubscribe(() => calls++);
  xlsxPendingSet(a, 0, 1, 1, "A", "");
  xlsxPendingSet(b, 0, 1, 1, "B", "");
  xlsxPendingSet(c, 1, 0, 0, "C", "");
  assert.equal(calls, 3);
  assert.equal(xlsxPendingGet(a).get(0)?.get("1:1"), "A");
  assert.equal(xlsxPendingGet(b).get(0)?.get("1:1"), "B");
  assert.equal(xlsxPendingCount(xlsxPendingGet(c)), 1);
  const snap = xlsxPendingGet(a);
  xlsxPendingSet(a, 0, 1, 1, "A", "");
  assert.equal(calls, 3, "바뀐 것이 없으면 알리지 않는다");
  assert.equal(xlsxPendingGet(a), snap, "스냅숏이 그대로(useSyncExternalStore 무한 렌더 방지)");
  xlsxPendingClear(a);
  assert.equal(xlsxPendingCount(xlsxPendingGet(a)), 0);
  assert.equal(xlsxPendingGet(b).get(0)?.get("1:1"), "B");
  assert.equal(xlsxPendingGet(xlsxPendingDocKey("p1", "book.xlsx")), xlsxPendingGet(a), "빈 문서는 같은 빈 객체");
  off();
  xlsxPendingClear(b);
  xlsxPendingClear(c);
  assert.equal(calls, 4, "구독을 끊은 뒤에는 알리지 않는다");
});
