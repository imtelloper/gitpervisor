// docx 보기의 서식 → CSS 변환 — 순수 함수(DOCS/office-viewer-design.md「② Word 보기」). React 값·tauri·i18n import 금지:
// `node --test`(tests/unit/docx-render-style.test.ts)가 이 파일을 그대로 실행한다.

import type { CSSProperties } from "react";

import type { DocxBorder, DocxParagraph, DocxRun, MathNode } from "./ipc";

/** Word 하이퍼링크 기본색 — 링크 run 은 파일의 색 대신 이것으로 그린다(눌러지는 글자임을 알리려고). */
export const DOCX_LINK_COLOR = "#0563c1";

const DRAWABLE_IMAGE_MIME = new Set(["image/png", "image/jpeg", "image/gif", "image/bmp", "image/webp", "image/svg+xml"]);

export function docxImageDrawable(img: { mime: string; data: string } | undefined): boolean {
  return !!img && img.data !== "" && DRAWABLE_IMAGE_MIME.has(img.mime.toLowerCase());
}

/** 종이를 창 폭에 맞추는 배율 — 넓으면 1(키우지 않는다). */
export function docxFitScale(available: number, paperWidth: number): number {
  if (!(available > 0) || !(paperWidth > 0)) return 1;
  return Math.min(1, available / paperWidth);
}

export function docxBorderCss(b: DocxBorder | undefined): string | undefined {
  // double 은 3px 이 안 되면 두 줄로 안 보인다.
  return b && `${b.line === "double" ? Math.max(3, b.width) : Math.max(1, b.width)}px ${b.line} ${b.color}`;
}

/** `"fontName", "fontNameEa", sans-serif` — 라틴 글꼴에 없는 한글은 브라우저가 다음 글꼴로 넘긴다. */
export function docxFontFamily(fontName: string | undefined, fontNameEa: string | undefined): string | undefined {
  const names = [fontName, fontNameEa]
    // 큰따옴표를 \x22 로 적는 까닭: 정규식 안의 맨 큰따옴표를 e2e 66 의 주석 제거기(i18n-scan.mjs)가 문자열 시작으로 읽어 뒤 주석을 코드로 센다.
    .map((n) => n?.replace(/[\x22\\]/g, "").trim())
    .filter((n): n is string => !!n);
  if (names.length === 0) return undefined;
  return [...new Set(names)].map((n) => `"${n}"`).join(", ") + ", sans-serif";
}

/**
 * Word 의 줄 간격 "1줄"은 글꼴 높이(대략 글자 크기의 1.2배)이고 CSS 의 배수 1 은 글자 크기 그대로다 — 배수를 그대로 쓰면
 * 줄이 붙어 표 안 글자가 테두리에 닿는다(2026-12-07 실측). 1줄은 브라우저의 normal 에 맡기고 나머지는 1.2 를 곱한다.
 */
export function docxLineHeightCss(p: Pick<DocxParagraph, "lineHeight" | "lineHeightPx">): string | number {
  if (p.lineHeightPx !== undefined) return `${p.lineHeightPx}px`;
  if (p.lineHeight === undefined || p.lineHeight === 1) return "normal";
  return Math.round(p.lineHeight * 1.2 * 1000) / 1000;
}

export function docxParagraphStyle(p: DocxParagraph): CSSProperties {
  return {
    textAlign: p.align,
    paddingLeft: p.indentLeft,
    paddingRight: p.indentRight,
    // 내어쓰기 = 음수 text-indent — 첫 줄이 padding-left 보다 왼쪽에서 시작한다(목록 기호가 그 자리에 선다).
    textIndent: p.indentFirstLine,
    marginTop: p.spaceBefore,
    marginBottom: p.spaceAfter,
    lineHeight: docxLineHeightCss(p),
    background: p.bg,
    borderTop: docxBorderCss(p.borderTop),
    borderBottom: docxBorderCss(p.borderBottom),
  };
}

/** 목록 기호 칸 폭 — 내어쓰기가 있으면 그 폭을 채워 본문 첫 글자가 둘째 줄과 맞는다. */
export function docxMarkerWidth(p: DocxParagraph): number | undefined {
  return p.indentFirstLine !== undefined && p.indentFirstLine < 0 ? -p.indentFirstLine : undefined;
}

type DocxTextRun = Extract<DocxRun, { t: "text" }>;

export function docxRunStyle(run: DocxTextRun): CSSProperties {
  const deco = [(run.underline || run.link) && "underline", run.strike && "line-through"].filter(Boolean).join(" ");
  // 위·아래 첨자는 Word 처럼 글자를 줄인다 — vertical-align 만으로는 크기가 그대로라 줄 높이가 벌어진다.
  const pt = run.fontSize !== undefined ? run.fontSize * (run.vertAlign ? 0.65 : 1) : undefined;
  return {
    fontWeight: run.bold ? 700 : undefined,
    fontStyle: run.italic ? "italic" : undefined,
    textDecoration: deco || undefined,
    textTransform: run.caps ? "uppercase" : undefined,
    color: run.link ? DOCX_LINK_COLOR : run.color,
    background: run.highlight,
    fontSize: pt !== undefined ? (pt * 96) / 72 : run.vertAlign ? "0.65em" : undefined,
    fontFamily: docxFontFamily(run.fontName, run.fontNameEa),
    verticalAlign: run.vertAlign,
  };
}

// ── 수식(OMML → MathML) ── 화면은 이 나무를 React.createElement 로 옮기기만 한다(문자열 주입 없음).

/** MathML 요소 하나 — tag 는 MathML 태그 이름, 자식 문자열은 텍스트 노드가 된다. */
export interface DocxMathEl {
  tag: string;
  attrs?: Record<string, string>;
  children: (DocxMathEl | string)[];
}

const mathEl = (tag: string, children: (DocxMathEl | string)[], attrs?: Record<string, string>): DocxMathEl =>
  attrs ? { tag, attrs, children } : { tag, children };

/** 자식이 하나면 그대로, 여럿이면 mrow 로 묶는다 — mfrac · msup 같은 요소는 자식 개수가 정해져 있다. */
const mathRow = (items: DocxMathEl[]): DocxMathEl => (items.length === 1 ? items[0] : mathEl("mrow", items));

/**
 * 글자 → 토큰 요소. 숫자 묶음은 mn, 글자는 한 자씩 mi(한 자짜리 mi 는 기울여 그려진다 — Word 수식의 변수 모양),
 * 나머지 기호는 mo. `plain`(m:nor)이면 글자 묶음을 통째로 기울이지 않는 mi 하나로. 공백은 버린다(간격은 mo 가 정한다).
 */
export function docxMathTokens(text: string, plain?: boolean): DocxMathEl[] {
  const out: DocxMathEl[] = [];
  for (const m of text.matchAll(/(\d+(?:\.\d+)?)|(\p{L}+)|(\s+)|(.)/gsu)) {
    if (m[1]) out.push(mathEl("mn", [m[1]]));
    else if (m[2]) {
      if (plain) out.push(mathEl("mi", [m[2]], { mathvariant: "normal" }));
      else for (const ch of m[2]) out.push(mathEl("mi", [ch]));
    } else if (m[4]) out.push(mathEl("mo", [m[4]]));
  }
  return out;
}

const INTEGRAL_OPS = new Set(["∫", "∬", "∭", "∮", "∯", "∰"]);

/** 첨자 둘(아래 · 위) 중 있는 것만 붙인다 — 적분은 옆(msub/msup), 합 · 곱은 위아래(munder/mover). */
function mathScripts(base: DocxMathEl, sub: DocxMathEl | undefined, sup: DocxMathEl | undefined, beside: boolean): DocxMathEl {
  if (sub && sup) return mathEl(beside ? "msubsup" : "munderover", [base, sub, sup]);
  if (sub) return mathEl(beside ? "msub" : "munder", [base, sub]);
  if (sup) return mathEl(beside ? "msup" : "mover", [base, sup]);
  return base;
}

export function docxMathTree(node: MathNode): DocxMathEl {
  switch (node.m) {
    case "row":
      return mathEl("mrow", node.items.map(docxMathTree));
    case "text":
      return mathRow(docxMathTokens(node.text, node.plain));
    case "frac":
      return mathEl("mfrac", [docxMathTree(node.num), docxMathTree(node.den)]);
    case "sup":
      return mathEl("msup", [docxMathTree(node.base), docxMathTree(node.sup)]);
    case "sub":
      return mathEl("msub", [docxMathTree(node.base), docxMathTree(node.sub)]);
    case "subsup":
      return mathEl("msubsup", [docxMathTree(node.base), docxMathTree(node.sub), docxMathTree(node.sup)]);
    case "rad":
      return node.deg ? mathEl("mroot", [docxMathTree(node.body), docxMathTree(node.deg)]) : mathEl("msqrt", [docxMathTree(node.body)]);
    case "nary": {
      const op = node.op || "∫";
      const opEl = mathEl("mo", [op], { largeop: "true" });
      const sub = node.sub && docxMathTree(node.sub);
      const sup = node.sup && docxMathTree(node.sup);
      return mathEl("mrow", [mathScripts(opEl, sub, sup, INTEGRAL_OPS.has(op)), docxMathTree(node.body)]);
    }
    case "delim": {
      const items: DocxMathEl[] = [];
      if (node.open) items.push(mathEl("mo", [node.open], { fence: "true" }));
      node.items.forEach((it, i) => {
        if (i > 0 && node.sep) items.push(mathEl("mo", [node.sep], { separator: "true" }));
        items.push(docxMathTree(it));
      });
      if (node.close) items.push(mathEl("mo", [node.close], { fence: "true" }));
      return mathEl("mrow", items);
    }
    case "func":
      // U+2061(함수 적용) — 이름과 인자 사이 간격을 MathML 이 함수답게 잡는다.
      return mathEl("mrow", [docxMathTree(node.name), mathEl("mo", ["⁡"]), docxMathTree(node.arg)]);
    case "matrix":
      return mathEl(
        "mtable",
        node.rows.map((row) => mathEl("mtr", row.map((cell) => mathEl("mtd", [docxMathTree(cell)])))),
      );
    case "over":
      return mathEl("mover", [docxMathTree(node.body), mathEl("mo", [node.mark])], { accent: "true" });
    case "under":
      return mathEl("munder", [docxMathTree(node.body), mathEl("mo", [node.mark])], { accentunder: "true" });
  }
}
