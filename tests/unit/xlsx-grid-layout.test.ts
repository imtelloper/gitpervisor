// xlsx 보기 화면 계산 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { XlsxCell, XlsxSheetView } from "../../src/lib/ipc.ts";
import {
  xlsxColumnEdgeAt,
  xlsxColumnName,
  xlsxFindCell,
  xlsxFindCells,
  xlsxHAlign,
  xlsxIndexAt,
  xlsxLoadedRowEnd,
  xlsxMergeAt,
  xlsxMergeChunks,
  xlsxMergesInRange,
  xlsxOffsets,
  xlsxOverflowEnd,
  xlsxOverflows,
  xlsxRect,
  xlsxRevealScroll,
  xlsxRowSizes,
  xlsxStepSelection,
  xlsxVisibleRange,
} from "../../src/lib/xlsx-grid-layout.ts";

const STYLE = { bold: false, italic: false, underline: false, strike: false, wrap: false };

function chunk(over: Partial<XlsxSheetView>): XlsxSheetView {
  return {
    sheetNames: [],
    sheetIndex: 0,
    colWidths: [],
    defaultRowHeight: 20,
    rowHeights: [],
    rowCount: 12000,
    rows: [],
    merges: [],
    styles: [],
    truncated: false,
    totalRows: 12000,
    drawings: [],
    ...over,
  };
}

test("행 조각 잇기 — 스타일 번호를 밀어 붙이고 모양은 첫 조각 것", () => {
  const a = chunk({
    sheetNames: ["S"],
    colWidths: [64, 64],
    merges: [{ r1: 0, c1: 0, r2: 0, c2: 1 }],
    styles: [{ ...STYLE, bold: true }],
    rows: [{ r: 0, cells: [{ c: 0, v: "a", k: "s", s: 0 }] }],
    nextRowStart: 5000,
  });
  const b = chunk({
    styles: [{ ...STYLE, italic: true }, { ...STYLE, color: "#ff0000" }],
    rows: [{ r: 5000, cells: [{ c: 0, v: "b", k: "s", s: 1 }, { c: 1, v: "1", k: "n" }] }],
    nextRowStart: 10000,
  });
  const c = chunk({ styles: [{ ...STYLE, strike: true }], rows: [{ r: 10000, cells: [{ c: 1, v: "c", k: "s", s: 0 }] }] });
  assert.equal(xlsxMergeChunks([a]), a);
  const m = xlsxMergeChunks([a, b, c]);
  assert.deepEqual(m.sheetNames, ["S"]);
  assert.deepEqual(m.colWidths, [64, 64]);
  assert.equal(m.merges.length, 1);
  assert.equal(m.styles.length, 4);
  assert.deepEqual(m.rows.map((r) => r.r), [0, 5000, 10000]);
  assert.equal(m.rows[1].cells[0].s, 2);
  assert.equal(m.styles[2].color, "#ff0000");
  assert.equal(m.rows[1].cells[1].s, undefined);
  assert.equal(m.rows[2].cells[0].s, 3);
  assert.equal(m.styles[3].strike, true);
  assert.equal(m.nextRowStart, undefined);
  assert.equal(xlsxLoadedRowEnd(xlsxMergeChunks([a, b])), 10000);
  assert.equal(xlsxLoadedRowEnd(m), 12000);
});

test("열 경계 잡기 — ±tol, 숨긴 열 건너뛰기", () => {
  const colX = xlsxOffsets([64, 0, 30, 64]);
  assert.equal(xlsxColumnEdgeAt(colX, 64, 3), 0);
  assert.equal(xlsxColumnEdgeAt(colX, 66, 3), 0);
  assert.equal(xlsxColumnEdgeAt(colX, 62, 3), 0);
  assert.equal(xlsxColumnEdgeAt(colX, 94, 3), 2);
  assert.equal(xlsxColumnEdgeAt(colX, 80, 3), null);
  assert.equal(xlsxColumnEdgeAt(colX, 157, 3), 3);
  assert.equal(xlsxColumnEdgeAt(colX, -10, 3), null);
});

test("열 이름", () => {
  assert.deepEqual([0, 25, 26, 27, 51, 52, 701, 702].map(xlsxColumnName), ["A", "Z", "AA", "AB", "AZ", "BA", "ZZ", "AAA"]);
});

test("누적합·행 높이 예외·숨김", () => {
  const rows = xlsxRowSizes({ rowCount: 4, defaultRowHeight: 20, rowHeights: [{ r: 1, h: 0 }, { r: 3, h: 40 }, { r: 9, h: 5 }] });
  assert.deepEqual([...rows], [20, 0, 20, 40]);
  assert.deepEqual([...xlsxOffsets(rows)], [0, 20, 20, 40, 80]);
});

test("위치 → 칸(이분 탐색) — 숨긴 칸은 고르지 않는다", () => {
  const off = xlsxOffsets([20, 0, 20, 40]);
  assert.equal(xlsxIndexAt(off, 0), 0);
  assert.equal(xlsxIndexAt(off, 19.9), 0);
  assert.equal(xlsxIndexAt(off, 20), 2);
  assert.equal(xlsxIndexAt(off, 79), 3);
  assert.equal(xlsxIndexAt(off, 999), 3);
  assert.equal(xlsxIndexAt(off, -5), 0);
});

test("보이는 범위 + 여유", () => {
  const off = xlsxOffsets(new Array(100).fill(10));
  assert.deepEqual(xlsxVisibleRange(off, 200, 95, 2), [18, 31]);
  assert.deepEqual(xlsxVisibleRange(off, 0, 30, 5), [0, 8]);
  assert.deepEqual(xlsxVisibleRange(off, 990, 50, 3), [96, 99]);
  assert.deepEqual(xlsxVisibleRange(xlsxOffsets([]), 0, 100, 3), [0, -1]);
});

test("병합 — 화면 밖에서 시작해 안으로 뻗는 것도 잡는다", () => {
  const merges = [{ r1: 0, c1: 0, r2: 10, c2: 1 }, { r1: 50, c1: 5, r2: 51, c2: 6 }];
  assert.deepEqual(xlsxMergesInRange(merges, 5, 20, 1, 4), [merges[0]]);
  assert.deepEqual(xlsxMergesInRange(merges, 11, 49, 0, 10), []);
  assert.equal(xlsxMergeAt(merges, 51, 6), merges[1]);
  assert.equal(xlsxMergeAt(merges, 51, 7), null);
  const colX = xlsxOffsets([64, 30, 64]);
  const rowY = xlsxOffsets([20, 20, 20]);
  assert.deepEqual(xlsxRect(colX, rowY, { r1: 1, c1: 0, r2: 2, c2: 1 }), { x: 0, y: 20, w: 94, h: 40 });
});

test("정렬 기본값·넘침", () => {
  const s: XlsxCell = { c: 0, v: "abc", k: "s" };
  assert.equal(xlsxHAlign({ c: 0, v: "1", k: "n" }, undefined), "right");
  assert.equal(xlsxHAlign({ c: 0, v: "TRUE", k: "b" }, undefined), "center");
  assert.equal(xlsxHAlign({ c: 0, v: "#N/A", k: "e" }, undefined), "center");
  assert.equal(xlsxHAlign(s, undefined), "left");
  const style = { bold: false, italic: false, underline: false, strike: false, wrap: false };
  assert.equal(xlsxHAlign(s, { ...style, hAlign: "center" }), "center");
  assert.equal(xlsxOverflows(s, undefined), true);
  assert.equal(xlsxOverflows(s, { ...style, wrap: true }), false);
  assert.equal(xlsxOverflows({ c: 0, v: "123", k: "n", s: 0 }, { ...style, hAlign: "left" }), false);
});

test("넘침 끝 — 값 있는 다음 셀·병합 앞까지, 빈 배경 셀은 막지 않는다", () => {
  const cells: XlsxCell[] = [
    { c: 1, v: "long text", k: "s" },
    { c: 2, v: "", k: "s", s: 0 },
    { c: 5, v: "x", k: "s" },
  ];
  assert.equal(xlsxOverflowEnd(cells, 0, 3, 10, []), 5);
  assert.equal(xlsxOverflowEnd(cells, 0, 3, 10, [{ r1: 0, c1: 4, r2: 3, c2: 4 }]), 4);
  assert.equal(xlsxOverflowEnd(cells, 2, 3, 10, []), 10);
  assert.equal(xlsxFindCell(cells, 5)?.v, "x");
  assert.equal(xlsxFindCell(cells, 3), undefined);
});

test("xlsx 찾기 — 값 · 수식에서 대소문자 무시, 행 → 열 순서", () => {
  const rows = [
    { r: 0, cells: [{ c: 0, v: "Total", k: "s" as const }, { c: 2, v: "3", k: "n" as const, f: "SUM(A1:A2)" }] },
    { r: 4, cells: [{ c: 1, v: "subtotal", k: "s" as const }] },
  ];
  assert.deepEqual(xlsxFindCells(rows, "total"), [{ r: 0, c: 0 }, { r: 4, c: 1 }]);
  assert.deepEqual(xlsxFindCells(rows, "sum("), [{ r: 0, c: 2 }]);
  assert.deepEqual(xlsxFindCells(rows, " "), []);
});

test("xlsx 칸 보이게 스크롤 — 보이면 그대로, 머리 뒤에 숨거나 밖이면 가운데로", () => {
  assert.equal(xlsxRevealScroll(100, 20, 50, 200, 20), 50);
  assert.equal(xlsxRevealScroll(60, 20, 50, 200, 20), 0); // 머리(20) 뒤에 가린다 → 가운데로(0 아래로는 안 간다)
  assert.equal(xlsxRevealScroll(1000, 20, 0, 200, 20), 1000 - 20 - (200 - 20 - 20) / 2);
});

test("xlsx 선택 이동 — 병합은 한 칸으로 넘고, 숨긴 행 · 열은 건너뛰고, 시트 끝에서 멈춘다", () => {
  // 행 5개(2번 숨김), 열 4개(1번 숨김). 병합 B4:C5 → (3,1)~(4,2)
  const rowY = xlsxOffsets([20, 20, 0, 20, 20]);
  const colX = xlsxOffsets([64, 0, 64, 64]);
  const merges = [{ r1: 3, c1: 2, r2: 4, c2: 3 }];
  // 숨긴 행 2 를 건너뛰어 병합 안(3,2)으로 → 왼쪽 위 칸
  assert.deepEqual(xlsxStepSelection({ r: 1, c: 3 }, 1, 0, merges, rowY, colX), { r: 3, c: 2 });
  // 병합에서 오른쪽 → 병합 오른쪽 끝(3) 다음 열은 없다 → 그대로
  assert.deepEqual(xlsxStepSelection({ r: 3, c: 2 }, 0, 1, merges, rowY, colX), { r: 3, c: 2 });
  // 병합에서 아래 → 병합 아래 끝(4) 다음 행은 없다 → 그대로
  assert.deepEqual(xlsxStepSelection({ r: 3, c: 2 }, 1, 0, merges, rowY, colX), { r: 3, c: 2 });
  // 병합에서 위 → 숨긴 행 2 를 건너 행 1
  assert.deepEqual(xlsxStepSelection({ r: 3, c: 2 }, -1, 0, merges, rowY, colX), { r: 1, c: 2 });
  // 왼쪽 → 숨긴 열 1 을 건너 열 0
  assert.deepEqual(xlsxStepSelection({ r: 3, c: 2 }, 0, -1, merges, rowY, colX), { r: 3, c: 0 });
  // 맨 위 · 맨 왼쪽에서 멈춤
  assert.deepEqual(xlsxStepSelection({ r: 0, c: 0 }, -1, 0, merges, rowY, colX), { r: 0, c: 0 });
  assert.deepEqual(xlsxStepSelection({ r: 0, c: 0 }, 0, -1, merges, rowY, colX), { r: 0, c: 0 });
  // 병합 아래 칸에서 위로 들어가면 왼쪽 위 칸
  const merges2 = [{ r1: 0, c1: 0, r2: 1, c2: 0 }];
  const rowY2 = xlsxOffsets([20, 20, 20]);
  const colX2 = xlsxOffsets([64, 64]);
  assert.deepEqual(xlsxStepSelection({ r: 2, c: 0 }, -1, 0, merges2, rowY2, colX2), { r: 0, c: 0 });
  assert.deepEqual(xlsxStepSelection({ r: 0, c: 0 }, 1, 0, merges2, rowY2, colX2), { r: 2, c: 0 });
});
