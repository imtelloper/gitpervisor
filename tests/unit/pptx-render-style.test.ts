// pptx 보기 꼴·서식 계산 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { PptxParagraph } from "../../src/lib/ipc.ts";
import {
  pptxBulletStyle,
  pptxCropStyle,
  pptxFillCss,
  pptxFindSegments,
  pptxGeomPath,
  pptxGeomPolygon,
  pptxGradientVector,
  pptxLineHeightCss,
  pptxParagraphStyle,
  pptxRunStyle,
  pptxStrokeProps,
} from "../../src/lib/pptx-render-style.ts";

test("꼴 — 사각형 · 선 · custom · 모르는 이름", () => {
  assert.equal(pptxGeomPath("rect", 100, 50), "M0 0H100V50H0Z");
  assert.equal(pptxGeomPath("noSuchGeom", 100, 50), "M0 0H100V50H0Z");
  assert.equal(pptxGeomPath("line", 100, 0), "M0 0L100 0");
  assert.equal(pptxGeomPath("custom", 100, 50), null);
  assert.match(pptxGeomPath("ellipse", 100, 50) ?? "", /^M0 25A50 25/);
  assert.match(pptxGeomPath("roundRect", 100, 60) ?? "", /^M10 0H90A10 10/);
});

test("다각형 꼴 — 상자 안에 들어오고 화살표는 방향대로 뒤집힌다", () => {
  for (const g of ["triangle", "rtTriangle", "diamond", "parallelogram", "trapezoid", "pentagon", "hexagon", "octagon",
    "rightArrow", "leftArrow", "upArrow", "downArrow", "chevron", "homePlate", "star5"]) {
    const pts = pptxGeomPolygon(g, 200, 100);
    assert.ok(pts && pts.length >= 3, g);
    for (const [x, y] of pts) assert.ok(x >= -1e-9 && x <= 200 + 1e-9 && y >= -1e-9 && y <= 100 + 1e-9, `${g} ${x},${y}`);
  }
  assert.deepEqual(pptxGeomPolygon("rightArrow", 200, 100)?.[3], [200, 50]);
  assert.deepEqual(pptxGeomPolygon("leftArrow", 200, 100)?.[3], [0, 50]);
  assert.deepEqual(pptxGeomPolygon("upArrow", 100, 200)?.[0], [50, 0]);
  assert.deepEqual(pptxGeomPolygon("downArrow", 100, 200)?.[0], [50, 200]);
  assert.equal(pptxGeomPolygon("rect", 10, 10), null);
});

test("그러데이션 각도 → 좌표", () => {
  assert.deepEqual(pptxGradientVector(90), { x1: 0, y1: 0.5, x2: 1, y2: 0.5 }); // 왼 → 오른
  assert.deepEqual(pptxGradientVector(180), { x1: 0.5, y1: 0, x2: 0.5, y2: 1 }); // 위 → 아래
  assert.deepEqual(pptxGradientVector(135), { x1: 0, y1: 0, x2: 1, y2: 1 }); // 왼쪽 위 → 오른쪽 아래
  assert.equal(
    pptxFillCss({ kind: "gradient", angle: 90, stops: [{ pos: 0, color: "#ff0000" }, { pos: 100, color: "#0000ff" }] }),
    "linear-gradient(90deg, #ff0000 0%, #0000ff 100%)",
  );
  assert.equal(pptxFillCss({ kind: "solid", color: "#112233aa" }), "#112233aa");
  assert.equal(pptxFillCss({ kind: "image", part: "ppt/media/a.png", mime: "image/png" }), undefined);
});

test("줄 간격 — 글꼴 높이(× 1.2) 기준", () => {
  assert.equal(pptxLineHeightCss({}), 1.2);
  assert.equal(pptxLineHeightCss({ lineHeight: 0.9 }), 1.08);
  assert.equal(pptxLineHeightCss({ lineHeight: 2, lineHeightPx: 30 }), "30px");
});

test("문단 · 글머리 기호 · 글자", () => {
  const p: PptxParagraph = {
    runs: [{ t: "text", text: "a", fontSize: 24, color: "#ff0000", bold: true }],
    marginLeft: 30,
    indent: -20,
    emptySize: 18,
    bullet: { text: "•", sizePct: 50 },
  };
  const ps = pptxParagraphStyle(p);
  assert.equal(ps.paddingLeft, 30);
  assert.equal(ps.textIndent, -20);
  assert.equal(ps.fontSize, 24);
  const b = pptxBulletStyle(p);
  assert.equal(b.minWidth, 20);
  assert.equal(b.color, "#ff0000");
  assert.equal(b.fontSize, 16);
  assert.equal(pptxBulletStyle({ ...p, indent: undefined }).paddingRight, "0.3em");
  assert.equal(pptxRunStyle({ t: "text", text: "x", fontSize: 12 }).color, "#000");
  assert.equal(pptxRunStyle({ t: "text", text: "x", fontSize: 12, vertAlign: "sub" }).fontSize, 10.4);
});

test("선 · 자르기", () => {
  assert.deepEqual(pptxStrokeProps(undefined), { stroke: "none" });
  assert.equal(pptxStrokeProps({ color: "#000", width: 2, dash: "dash" }).strokeDasharray, "8 6");
  assert.equal(pptxStrokeProps({ color: "#000", width: 2, dash: "dot" }).strokeDasharray, "2 2");
  assert.deepEqual(pptxCropStyle(undefined), { left: "0%", top: "0%", width: "100%", height: "100%" });
  assert.deepEqual(pptxCropStyle({ l: 0.25, t: 0, r: 0.25, b: 0.5 }), { left: "-50%", top: "0%", width: "200%", height: "200%" });
  assert.deepEqual(pptxCropStyle({ l: 0.6, t: 0, r: 0.6, b: 0 }), { left: "0%", top: "0%", width: "100%", height: "100%" });
});

test("pptx 꼴: L 자(corner)는 안쪽이 비고 flowChartDecision 은 마름모다", () => {
  assert.deepEqual(pptxGeomPolygon("corner", 100, 60), [[0, 0], [30, 0], [30, 30], [100, 30], [100, 60], [0, 60]]);
  assert.deepEqual(pptxGeomPolygon("flowChartDecision", 10, 10), pptxGeomPolygon("diamond", 10, 10));
});

test("pptx 찾기 조각 — 화면 순서(글상자 · 표 칸 · 노트), 문단마다 경계, 줄바꿈 run 은 글자 없음", () => {
  const body = (texts: string[]) => ({
    anchor: "top" as const,
    insets: [0, 0, 0, 0] as [number, number, number, number],
    wrap: true,
    paragraphs: texts.map((text) => ({ runs: [{ t: "text" as const, text, fontSize: 12 }, { t: "break" as const, fontSize: 12 }], emptySize: 12 })),
  });
  const segs = pptxFindSegments({
    shapes: [
      { type: "shape", geom: "rect", x: 0, y: 0, w: 1, h: 1, text: body(["제목", "부제"]) },
      { type: "chart", x: 0, y: 0, w: 1, h: 1, chart: { kind: "bar", categories: ["무시"], series: [], palette: [] } },
      { type: "table", x: 0, y: 0, w: 1, h: 1, colWidths: [1], rows: [{ height: 1, cells: [{ text: body(["칸"]) }] }] },
    ],
    notes: "노트",
  });
  assert.deepEqual(segs, [null, "제목", null, "부제", null, "칸", null, "노트"]);
});
