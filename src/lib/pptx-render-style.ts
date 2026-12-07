// pptx 보기의 꼴·서식 계산 — 순수 함수(DOCS/office-viewer-design.md「③ PowerPoint 보기」). React 값·tauri·i18n import 금지:
// `node --test`(tests/unit/pptx-render-style.test.ts)가 이 파일을 그대로 실행한다(그래서 값 import 는 `.ts` 확장자까지 쓴다).

import type { CSSProperties } from "react";

import { DOCX_LINK_COLOR, docxFontFamily } from "./docx-render-style.ts";
import type { PptxFill, PptxLine, PptxParagraph, PptxRun, PptxShadow, PptxSlide, PptxTextBody } from "./ipc";

type Pt = [number, number];

const ptToPx = (pt: number) => (pt * 96) / 72;
const round = (n: number) => Math.round(n * 1000) / 1000 + 0; // + 0: -0 을 0 으로(path 문자열에 "-0" 이 박히지 않게)

/**
 * prstGeom 이름 → 다각형 꼭짓점(px). 조절값(adj)은 PowerPoint 기본값으로 고정한다 — 파일의 avLst 는 계약에 없다.
 * 다각형으로 안 되는 꼴(rect · roundRect · ellipse · line · custom)과 모르는 이름은 null.
 */
export function pptxGeomPolygon(geom: string, w: number, h: number): Pt[] | null {
  const m = Math.min(w, h);
  switch (geom) {
    case "triangle":
      return [[w / 2, 0], [w, h], [0, h]];
    case "rtTriangle":
      return [[0, 0], [w, h], [0, h]];
    case "diamond":
    case "flowChartDecision":
      return [[w / 2, 0], [w, h / 2], [w / 2, h], [0, h / 2]];
    // L 자 — 사각형으로 그리면 꺾인 안쪽의 내용을 통째로 가린다(실제 자료 37개에서 56번 나왔다).
    case "corner": {
      const a = m / 2;
      return [[0, 0], [a, 0], [a, h - a], [w, h - a], [w, h], [0, h]];
    }
    case "parallelogram": {
      const a = m * 0.25;
      return [[a, 0], [w, 0], [w - a, h], [0, h]];
    }
    case "trapezoid": {
      const a = m * 0.25;
      return [[a, 0], [w - a, 0], [w, h], [0, h]];
    }
    case "pentagon":
      return [[w / 2, 0], [w, h * 0.382], [w * 0.809, h], [w * 0.191, h], [0, h * 0.382]];
    case "hexagon": {
      const a = m * 0.25;
      return [[a, 0], [w - a, 0], [w, h / 2], [w - a, h], [a, h], [0, h / 2]];
    }
    case "octagon": {
      const a = m * 0.2929;
      return [[a, 0], [w - a, 0], [w, a], [w, h - a], [w - a, h], [a, h], [0, h - a], [0, a]];
    }
    case "rightArrow":
    case "leftArrow": {
      const hx = w - m * 0.5;
      const pts: Pt[] = [[0, h * 0.25], [hx, h * 0.25], [hx, 0], [w, h / 2], [hx, h], [hx, h * 0.75], [0, h * 0.75]];
      return geom === "rightArrow" ? pts : pts.map(([x, y]) => [w - x, y]);
    }
    case "upArrow":
    case "downArrow": {
      const hy = m * 0.5;
      const pts: Pt[] = [[w / 2, 0], [w, hy], [w * 0.75, hy], [w * 0.75, h], [w * 0.25, h], [w * 0.25, hy], [0, hy]];
      return geom === "upArrow" ? pts : pts.map(([x, y]) => [x, h - y]);
    }
    case "chevron": {
      const a = m * 0.5;
      return [[0, 0], [w - a, 0], [w, h / 2], [w - a, h], [0, h], [a, h / 2]];
    }
    case "homePlate": {
      const a = m * 0.5;
      return [[0, 0], [w - a, 0], [w, h / 2], [w - a, h], [0, h]];
    }
    case "star5": {
      const pts: Pt[] = [];
      for (let i = 0; i < 10; i++) {
        const r = i % 2 === 0 ? 1 : 0.382; // 정오각별의 안쪽 반지름 비
        const a = -Math.PI / 2 + (i * Math.PI) / 5;
        pts.push([w / 2 + (Math.cos(a) * r * w) / 2, h / 2 + (Math.sin(a) * r * h) / 2]);
      }
      return pts;
    }
    default:
      return null;
  }
}

/** 꼴 → SVG path d. `custom` 은 null(꼴 없이 글자만), 모르는 이름은 사각형. 선은 상자의 왼쪽 위 → 오른쪽 아래(뒤집기는 층 전체에 건다). */
export function pptxGeomPath(geom: string, w: number, h: number): string | null {
  const f = (n: number) => round(n);
  switch (geom) {
    case "custom":
      return null;
    case "line":
      return `M0 0L${f(w)} ${f(h)}`;
    case "ellipse": {
      const rx = w / 2;
      const ry = h / 2;
      return `M0 ${f(ry)}A${f(rx)} ${f(ry)} 0 1 0 ${f(w)} ${f(ry)}A${f(rx)} ${f(ry)} 0 1 0 0 ${f(ry)}Z`;
    }
    case "roundRect": {
      const r = Math.min(w, h) * 0.16667;
      return (
        `M${f(r)} 0H${f(w - r)}A${f(r)} ${f(r)} 0 0 1 ${f(w)} ${f(r)}V${f(h - r)}` +
        `A${f(r)} ${f(r)} 0 0 1 ${f(w - r)} ${f(h)}H${f(r)}A${f(r)} ${f(r)} 0 0 1 0 ${f(h - r)}V${f(r)}A${f(r)} ${f(r)} 0 0 1 ${f(r)} 0Z`
      );
    }
  }
  const poly = pptxGeomPolygon(geom, w, h);
  if (poly) return `M${poly.map(([x, y]) => `${f(x)} ${f(y)}`).join("L")}Z`;
  return `M0 0H${f(w)}V${f(h)}H0Z`;
}

/** CSS linear-gradient 각도(0 = 아래→위, 시계 방향) → SVG linearGradient 좌표(objectBoundingBox 0~1). */
export function pptxGradientVector(angle: number): { x1: number; y1: number; x2: number; y2: number } {
  const a = (angle * Math.PI) / 180;
  const dx = Math.sin(a);
  const dy = -Math.cos(a);
  // CSS 처럼 그러데이션 선이 상자의 두 모서리에 닿게 늘인다.
  const half = (Math.abs(dx) + Math.abs(dy)) / 2;
  return { x1: round(0.5 - dx * half), y1: round(0.5 - dy * half), x2: round(0.5 + dx * half), y2: round(0.5 + dy * half) };
}

/** 배경 채우기 → CSS background(image 는 URL 이 있어야 하므로 화면이 따로 그린다). */
export function pptxFillCss(fill: PptxFill | undefined): string | undefined {
  if (!fill) return undefined;
  switch (fill.kind) {
    case "solid":
      return fill.color;
    case "gradient":
      return fill.stops.length === 0
        ? undefined
        : `linear-gradient(${fill.angle}deg, ${fill.stops.map((s) => `${s.color} ${s.pos}%`).join(", ")})`;
    case "image":
      return undefined;
  }
}

/** 선 → SVG stroke 속성. */
/** a:outerShdw → CSS filter. blur 는 PowerPoint 의 흐림 반지름이라 CSS drop-shadow 의 표준편차로 반쯤 줄인다. */
export function pptxShadowFilter(shadow: PptxShadow | undefined): string | undefined {
  return shadow && `drop-shadow(${round(shadow.dx)}px ${round(shadow.dy)}px ${round(shadow.blur / 2)}px ${shadow.color})`;
}

export function pptxStrokeProps(line: PptxLine | undefined): {
  stroke: string;
  strokeWidth?: number;
  strokeDasharray?: string;
} {
  if (!line) return { stroke: "none" };
  const w = Math.max(line.width, 0.75);
  return {
    stroke: line.color,
    strokeWidth: w,
    strokeDasharray: line.dash === "dash" ? `${round(w * 4)} ${round(w * 3)}` : line.dash === "dot" ? `${round(w)} ${round(w)}` : undefined,
  };
}

/** 줄 간격 — PowerPoint 의 배수는 글꼴 높이(글자 크기 × 1.2) 기준이다. CSS 배수를 그대로 쓰면 줄이 붙는다(docx 실측과 같은 함정). */
export function pptxLineHeightCss(p: Pick<PptxParagraph, "lineHeight" | "lineHeightPx">): string | number {
  if (p.lineHeightPx !== undefined) return `${p.lineHeightPx}px`;
  return round((p.lineHeight ?? 1) * 1.2);
}

export function pptxParagraphStyle(p: PptxParagraph): CSSProperties {
  return {
    textAlign: p.align,
    paddingLeft: p.marginLeft,
    // 내어쓰기 = 음수 text-indent — 글머리 기호가 그 자리에 선다.
    textIndent: p.indent,
    marginTop: p.spaceBefore,
    marginBottom: p.spaceAfter,
    lineHeight: pptxLineHeightCss(p),
    // run 이 없는 문단은 이 크기로 한 줄 높이를 차지한다(run 은 자기 크기로 덮는다).
    fontSize: ptToPx(p.emptySize),
  };
}

type PptxTextRun = Extract<PptxRun, { t: "text" }>;

export function pptxRunStyle(run: PptxTextRun): CSSProperties {
  const deco = [(run.underline || run.link) && "underline", run.strike && "line-through"].filter(Boolean).join(" ");
  return {
    // 위·아래 첨자는 글자를 줄인다 — vertical-align 만으로는 줄 높이가 벌어진다(docx 와 같다).
    fontSize: ptToPx(run.fontSize * (run.vertAlign ? 0.65 : 1)),
    fontWeight: run.bold ? 700 : undefined,
    fontStyle: run.italic ? "italic" : undefined,
    textDecoration: deco || undefined,
    color: run.link ? DOCX_LINK_COLOR : (run.color ?? "#000"),
    fontFamily: docxFontFamily(run.fontName, run.fontNameEa),
    verticalAlign: run.vertAlign,
  };
}

/** 글머리 기호 — 내어쓰기 자리를 채우고, 색·글꼴·크기는 지정이 없으면 첫 글자를 따른다. */
export function pptxBulletStyle(p: PptxParagraph): CSSProperties {
  const first = p.runs.find((r): r is PptxTextRun => r.t === "text");
  const basePt = first?.fontSize ?? p.emptySize;
  const hanging = p.indent !== undefined && p.indent < 0 ? -p.indent : undefined;
  return {
    display: "inline-block",
    textIndent: 0,
    minWidth: hanging,
    paddingRight: hanging === undefined ? "0.3em" : undefined,
    color: p.bullet?.color ?? first?.color ?? "#000",
    fontFamily: p.bullet?.font ? docxFontFamily(p.bullet.font, undefined) : first && docxFontFamily(first.fontName, first.fontNameEa),
    fontSize: ptToPx((basePt * (p.bullet?.sizePct ?? 100)) / 100),
    fontWeight: first?.bold ? 700 : undefined,
  };
}

/** 그림 자르기(0~1) → 감싼 상자 안에서 키우고 옮긴 img 의 위치·크기(%). 자를 게 없거나 값이 이상하면 꽉 채운다. */
export function pptxCropStyle(crop: { l: number; t: number; r: number; b: number } | undefined): {
  left: string;
  top: string;
  width: string;
  height: string;
} {
  const fw = crop ? 1 - crop.l - crop.r : 1;
  const fh = crop ? 1 - crop.t - crop.b : 1;
  if (!crop || fw <= 0 || fh <= 0) return { left: "0%", top: "0%", width: "100%", height: "100%" };
  return {
    left: `${round((-crop.l / fw) * 100)}%`,
    top: `${round((-crop.t / fh) * 100)}%`,
    width: `${round(100 / fw)}%`,
    height: `${round(100 / fh)}%`,
  };
}

/**
 * 찾기용 슬라이드 글 조각 — 화면이 그리는 순서(도형 순서대로 글상자 · 표 칸, 그다음 노트) 그대로, 문단마다 null(경계)로 가른다.
 * 슬라이드는 보일 때만 DOM 이 있어 결과 수 · 순서는 모델에서 센다 — 화면은 이 순서의 k 번째 결과를 그 슬라이드 DOM 의 k 번째 일치로 칠한다.
 * 글머리 기호 · 차트 안 글자는 넣지 않는다(화면도 `data-office-find-skip` · SVG 로 뺀다).
 */
export function pptxFindSegments(slide: Pick<PptxSlide, "shapes" | "notes">): (string | null)[] {
  const out: (string | null)[] = [];
  const body = (b: PptxTextBody) => {
    for (const p of b.paragraphs) out.push(null, p.runs.map((r) => (r.t === "text" ? r.text : "")).join(""));
  };
  for (const s of slide.shapes) {
    if (s.type === "shape" && s.text) body(s.text);
    else if (s.type === "table") for (const row of s.rows) for (const cell of row.cells) body(cell.text);
  }
  if (slide.notes) out.push(null, slide.notes);
  return out;
}
