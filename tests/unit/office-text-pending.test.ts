// docx · pptx 저장 안 한 문단 글자 편집 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { DocxRun, PptxRun, PptxSlide } from "../../src/lib/ipc.ts";
import {
  OFFICE_TEXT_PENDING_EMPTY,
  officeDocxPendingRuns,
  officePptxPendingRuns,
  officePptxSlideWithPending,
  officeTextPendingClear,
  officeTextPendingCount,
  officeTextPendingDocKey,
  officeTextPendingGet,
  officeTextPendingPut,
  officeTextPendingSet,
  officeTextPendingSubscribe,
  officeTextPendingToEdits,
  type OfficeTextPendingDoc,
} from "../../src/lib/office-text-pending.ts";

const BODY = "word/document.xml";
const HEADER = "word/header1.xml";

test("편집 넣기 · 덮어쓰기 · 받은 글자로 되돌리면 사라짐", () => {
  let doc: OfficeTextPendingDoc = OFFICE_TEXT_PENDING_EMPTY;
  doc = officeTextPendingPut(doc, BODY, 120, "old", "new");
  assert.deepEqual(doc.get(BODY)?.get(120), { was: "old", text: "new" });
  const before = doc;
  assert.equal(officeTextPendingPut(doc, BODY, 120, "old", "new"), before, "같은 편집을 다시 넣으면 객체가 그대로");
  doc = officeTextPendingPut(doc, BODY, 120, "old", "newer");
  assert.equal(doc.get(BODY)?.get(120)?.text, "newer");
  assert.equal(officeTextPendingCount(doc), 1);
  doc = officeTextPendingPut(doc, BODY, 120, "old", "old");
  assert.equal(officeTextPendingCount(doc), 0);
  assert.equal(doc.has(BODY), false, "빈 부품 묶음은 남기지 않는다");
  assert.equal(officeTextPendingPut(doc, BODY, 7, "same", "same"), doc, "받은 글자와 같으면 처음부터 편집이 아니다");
  assert.equal(officeTextPendingPut(doc, BODY, 7, "abc", "").get(BODY)?.get(7)?.text, "", "다 지우기도 편집이다");
});

test("개수와 IPC 목록 — 부품 → 주소 순서", () => {
  let doc: OfficeTextPendingDoc = OFFICE_TEXT_PENDING_EMPTY;
  doc = officeTextPendingPut(doc, HEADER, 30, "h", "H");
  doc = officeTextPendingPut(doc, BODY, 900, "b", "B");
  doc = officeTextPendingPut(doc, BODY, 45, "a", "A");
  assert.equal(officeTextPendingCount(doc), 3);
  assert.deepEqual(officeTextPendingToEdits(doc), [
    { part: BODY, at: 45, was: "a", text: "A" },
    { part: BODY, at: 900, was: "b", text: "B" },
    { part: HEADER, at: 30, was: "h", text: "H" },
  ]);
});

test("저장소 — 문서끼리 섞이지 않고, 바뀐 것이 없으면 알리지 않는다", () => {
  const a = officeTextPendingDocKey("p1", "a.docx");
  const b = officeTextPendingDocKey("p1", "b.pptx");
  let calls = 0;
  const off = officeTextPendingSubscribe(() => calls++);
  officeTextPendingSet(a, BODY, 1, "x", "y");
  officeTextPendingSet(b, "ppt/slides/slide1.xml", 2, "x", "z");
  assert.equal(calls, 2);
  const snap = officeTextPendingGet(a);
  officeTextPendingSet(a, BODY, 1, "x", "y");
  assert.equal(calls, 2);
  assert.equal(officeTextPendingGet(a), snap, "스냅숏이 그대로(useSyncExternalStore 무한 렌더 방지)");
  officeTextPendingClear(a);
  assert.equal(officeTextPendingGet(a), OFFICE_TEXT_PENDING_EMPTY, "빈 문서는 같은 빈 객체");
  assert.equal(officeTextPendingCount(officeTextPendingGet(b)), 1);
  off();
  officeTextPendingClear(b);
  assert.equal(calls, 3, "구독을 끊은 뒤에는 알리지 않는다");
});

test("docx 미저장 run — 첫 글자 run 서식, \\n 은 줄바꿈, 링크 · 각주 번호는 뺀다", () => {
  const runs: DocxRun[] = [
    { t: "text", text: "", bold: true },
    { t: "text", text: "1", vertAlign: "super", note: { kind: "foot", index: 0 } },
    { t: "text", text: "Hello", italic: true, fontSize: 14, link: "https://example.com" },
    { t: "image", image: 0, width: 10, height: 10 },
    { t: "text", text: " world", bold: true },
  ];
  assert.deepEqual(officeDocxPendingRuns(runs, "A\nB"), [
    { t: "text", text: "A", italic: true, fontSize: 14 },
    { t: "break" },
    { t: "text", text: "B", italic: true, fontSize: 14 },
  ]);
  assert.deepEqual(officeDocxPendingRuns([{ t: "image", image: 0, width: 1, height: 1 }], "x"), [{ t: "text", text: "x" }], "글자 run 이 없으면 서식 없는 run");
  assert.deepEqual(officeDocxPendingRuns(runs, ""), [], "빈 글자는 run 없음(빈 문단 한 줄로 그려진다)");
  assert.deepEqual(officeDocxPendingRuns(runs, "a\n"), [{ t: "text", text: "a", italic: true, fontSize: 14 }, { t: "break" }]);
});

test("pptx 미저장 run — 첫 글자 run 서식, 글자 run 이 없으면 emptySize", () => {
  const runs: PptxRun[] = [
    { t: "break", fontSize: 10 },
    { t: "text", text: "T", fontSize: 24, bold: true, link: "https://example.com" },
  ];
  assert.deepEqual(officePptxPendingRuns({ runs, emptySize: 18 }, "x\ny"), [
    { t: "text", text: "x", fontSize: 24, bold: true },
    { t: "break", fontSize: 24 },
    { t: "text", text: "y", fontSize: 24, bold: true },
  ]);
  assert.deepEqual(officePptxPendingRuns({ runs: [], emptySize: 18 }, "z"), [{ t: "text", text: "z", fontSize: 18 }]);
});

test("pptx 슬라이드에 편집 입히기 — 도형 · 표 칸, 편집이 없으면 같은 객체", () => {
  const para = (at: number | undefined, text: string) => ({
    runs: [{ t: "text" as const, text, fontSize: 20 }],
    emptySize: 18,
    at,
  });
  const body = (paragraphs: ReturnType<typeof para>[]) => ({
    anchor: "top" as const,
    insets: [0, 0, 0, 0] as [number, number, number, number],
    wrap: true,
    paragraphs,
  });
  const slide: PptxSlide = {
    part: "ppt/slides/slide1.xml",
    shapes: [
      { type: "shape", geom: "rect", x: 0, y: 0, w: 10, h: 10, text: body([para(100, "title"), para(undefined, "layout")]) },
      {
        type: "table",
        x: 0,
        y: 0,
        w: 10,
        h: 10,
        colWidths: [10],
        rows: [{ height: 5, cells: [{ text: body([para(300, "cell")]) }] }],
      },
    ],
  };
  assert.equal(officePptxSlideWithPending(slide, undefined), slide);
  assert.equal(officePptxSlideWithPending(slide, new Map([[999, { was: "q", text: "w" }]])), slide, "맞는 문단이 없으면 그대로");
  const out = officePptxSlideWithPending(
    slide,
    new Map([
      [100, { was: "title", text: "New" }],
      [300, { was: "cell", text: "C" }],
    ]),
  );
  assert.notEqual(out, slide);
  const shape = out.shapes[0];
  const table = out.shapes[1];
  assert.ok(shape.type === "shape" && table.type === "table");
  assert.deepEqual(shape.text?.paragraphs[0].runs, [{ t: "text", text: "New", fontSize: 20 }]);
  assert.equal(shape.text?.paragraphs[1].runs[0].t === "text" && shape.text.paragraphs[1].runs[0].text, "layout", "at 없는 문단은 그대로");
  assert.deepEqual(table.rows[0].cells[0].text.paragraphs[0].runs, [{ t: "text", text: "C", fontSize: 20 }]);
  assert.equal(slide.shapes[0].type === "shape" && slide.shapes[0].text?.paragraphs[0].runs[0].t === "text" && slide.shapes[0].text.paragraphs[0].runs[0].text, "title", "원본은 건드리지 않는다");
});
