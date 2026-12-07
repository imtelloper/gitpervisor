// docx 보기 서식 변환 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  DOCX_LINK_COLOR,
  docxBorderCss,
  docxFitScale,
  docxFontFamily,
  docxImageDrawable,
  docxMarkerWidth,
  docxMathTokens,
  docxMathTree,
  docxParagraphStyle,
  docxRunStyle,
  type DocxMathEl,
} from "../../src/lib/docx-render-style.ts";

/** 나무를 짧은 글로 — 단언을 읽기 쉽게. */
function mathSig(el: DocxMathEl | string): string {
  if (typeof el === "string") return el;
  const attrs = el.attrs ? `[${Object.entries(el.attrs).map(([k, v]) => `${k}=${v}`).join(",")}]` : "";
  return `${el.tag}${attrs}(${el.children.map(mathSig).join(" ")})`;
}

test("수식 글자 → mn · mi · mo", () => {
  assert.equal(docxMathTokens("x+12.5").map(mathSig).join(" "), "mi(x) mo(+) mn(12.5)");
  assert.equal(docxMathTokens("ab = 1").map(mathSig).join(" "), "mi(a) mi(b) mo(=) mn(1)");
  assert.equal(docxMathTokens("sin", true).map(mathSig).join(" "), "mi[mathvariant=normal](sin)");
});

test("수식 나무 — 분수 · 첨자 · 근호 · 큰 연산자 · 괄호 · 행렬 · 악센트", () => {
  const x = { m: "text", text: "x" } as const;
  const two = { m: "text", text: "2" } as const;
  assert.equal(mathSig(docxMathTree({ m: "frac", num: x, den: two })), "mfrac(mi(x) mn(2))");
  assert.equal(mathSig(docxMathTree({ m: "sup", base: x, sup: two })), "msup(mi(x) mn(2))");
  assert.equal(mathSig(docxMathTree({ m: "rad", body: x })), "msqrt(mi(x))");
  assert.equal(mathSig(docxMathTree({ m: "rad", deg: two, body: x })), "mroot(mi(x) mn(2))");
  assert.equal(
    mathSig(docxMathTree({ m: "nary", op: "∑", sub: { m: "text", text: "i=1" }, sup: { m: "text", text: "n" }, body: x })),
    "mrow(munderover(mo[largeop=true](∑) mrow(mi(i) mo(=) mn(1)) mi(n)) mi(x))",
  );
  assert.equal(
    mathSig(docxMathTree({ m: "nary", op: "", sub: { m: "text", text: "0" }, body: x })),
    "mrow(msub(mo[largeop=true](∫) mn(0)) mi(x))",
  );
  assert.equal(
    mathSig(docxMathTree({ m: "delim", open: "(", close: ")", sep: "|", items: [x, two] })),
    "mrow(mo[fence=true](() mi(x) mo[separator=true](|) mn(2) mo[fence=true]()))",
  );
  assert.equal(mathSig(docxMathTree({ m: "matrix", rows: [[x, two]] })), "mtable(mtr(mtd(mi(x)) mtd(mn(2))))");
  assert.equal(mathSig(docxMathTree({ m: "over", body: x, mark: "¯" })), "mover[accent=true](mi(x) mo(¯))");
});

test("종이 배율 — 좁을 때만 줄인다", () => {
  assert.equal(docxFitScale(397, 794), 0.5);
  assert.equal(docxFitScale(2000, 794), 1);
  assert.equal(docxFitScale(0, 794), 1);
  assert.equal(docxFitScale(500, 0), 1);
});

test("글꼴 목록 — 라틴, 동아시아, 기본 순서 · 중복·따옴표 제거", () => {
  assert.equal(docxFontFamily("Calibri", "맑은 고딕"), '"Calibri", "맑은 고딕", sans-serif');
  assert.equal(docxFontFamily("Arial", "Arial"), '"Arial", sans-serif');
  assert.equal(docxFontFamily('Evil", x', undefined), '"Evil, x", sans-serif');
  assert.equal(docxFontFamily(undefined, undefined), undefined);
});

test("문단 — 내어쓰기·간격·줄 간격", () => {
  const s = docxParagraphStyle({ runs: [], indentLeft: 48, indentFirstLine: -24, spaceAfter: 10, lineHeight: 1.15 });
  assert.equal(s.paddingLeft, 48);
  assert.equal(s.textIndent, -24);
  assert.equal(s.marginBottom, 10);
  assert.equal(s.lineHeight, 1.38); // Word 배수 1.15 × 글꼴 높이 1.2
  assert.equal(docxParagraphStyle({ runs: [], lineHeight: 1 }).lineHeight, "normal");
  assert.equal(docxParagraphStyle({ runs: [], lineHeight: 2, lineHeightPx: 20 }).lineHeight, "20px");
  assert.equal(docxParagraphStyle({ runs: [] }).lineHeight, "normal");
  assert.equal(docxMarkerWidth({ runs: [], indentFirstLine: -24 }), 24);
  assert.equal(docxMarkerWidth({ runs: [], indentFirstLine: 12 }), undefined);
});

test("테두리 — double 은 3px 이상", () => {
  assert.equal(docxBorderCss({ color: "#000000", width: 1, line: "double" }), "3px double #000000");
  assert.equal(docxBorderCss({ color: "#ff0000", width: 2, line: "dashed" }), "2px dashed #ff0000");
  assert.equal(docxBorderCss(undefined), undefined);
});

test("글자 — pt→px · 첨자 축소 · 링크 색과 밑줄", () => {
  const s = docxRunStyle({ t: "text", text: "a", fontSize: 12, bold: true, strike: true, caps: true });
  assert.equal(s.fontSize, 16);
  assert.equal(s.fontWeight, 700);
  assert.equal(s.textDecoration, "line-through");
  assert.equal(s.textTransform, "uppercase");
  assert.equal(docxRunStyle({ t: "text", text: "2", fontSize: 12, vertAlign: "super" }).fontSize, 10.4);
  const link = docxRunStyle({ t: "text", text: "x", color: "#ff0000", link: "https://a" });
  assert.equal(link.color, DOCX_LINK_COLOR);
  assert.equal(link.textDecoration, "underline");
});

test("그릴 수 있는 그림", () => {
  assert.equal(docxImageDrawable({ mime: "image/png", data: "AAAA" }), true);
  assert.equal(docxImageDrawable({ mime: "image/SVG+xml", data: "AAAA" }), true);
  assert.equal(docxImageDrawable({ mime: "image/png", data: "" }), false);
  assert.equal(docxImageDrawable({ mime: "image/x-emf", data: "AAAA" }), false);
  assert.equal(docxImageDrawable(undefined), false);
});
