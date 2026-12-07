// Office 차트 그리기 계산 — 순수 함수(DOCS/office-viewer-design.md「⑤ 보기 보완 › 차트」). React 값·tauri·i18n import 금지:
// `node --test`(tests/unit/office-chart-layout.test.ts)가 이 파일을 그대로 실행한다.

import type { OfficeChart } from "./ipc";

export type OfficeChartPlotKind = "bar" | "line" | "area" | "scatter";
export type OfficeChartLegendPos = NonNullable<OfficeChart["legend"]>;
type OfficeChartSeries = OfficeChart["series"][number];
type ChartPt = [number, number];

// Office 기본 테마의 accent1~6 — 파일이 팔레트를 주지 않았을 때.
export const OFFICE_CHART_FALLBACK_PALETTE = ["#4472c4", "#ed7d31", "#a5a5a5", "#ffc000", "#5b9bd5", "#70ad47"];

function officeChartPalette(palette: string[]): string[] {
  return palette.length > 0 ? palette : OFFICE_CHART_FALLBACK_PALETTE;
}

export function officeChartSeriesColor(chart: Pick<OfficeChart, "series" | "palette">, i: number): string {
  const p = officeChartPalette(chart.palette);
  return chart.series[i]?.color ?? p[i % p.length];
}

export function officeChartPointColor(chart: Pick<OfficeChart, "pointColors" | "palette">, i: number): string {
  const p = officeChartPalette(chart.palette);
  return chart.pointColors?.[i] ?? p[i % p.length];
}

/** 계열이 실제로 그려질 종류 — 혼합 차트의 `series.kind` 가 판 종류보다 먼저다. */
export function officeChartSeriesKind(chartKind: OfficeChart["kind"], s: Pick<OfficeChartSeries, "kind">): OfficeChartPlotKind {
  if (s.kind) return s.kind;
  switch (chartKind) {
    case "bar":
    case "line":
    case "area":
    case "scatter":
      return chartKind;
    case "pie":
    case "doughnut":
    case "radar":
    case "unsupported":
      return "line";
    default: {
      const never: never = chartKind;
      return never;
    }
  }
}

/** 쌓기는 판 종류와 같은 종류의 계열끼리만 한다 — 혼합 차트의 꺾은선은 쌓인 막대 위에 제 값 그대로 선다. */
export function officeChartStacksSeries(chart: Pick<OfficeChart, "kind" | "grouping">, s: Pick<OfficeChartSeries, "kind">): boolean {
  if (chart.grouping !== "stacked" && chart.grouping !== "percentStacked") return false;
  if (chart.kind !== "bar" && chart.kind !== "line" && chart.kind !== "area") return false;
  return officeChartSeriesKind(chart.kind, s) === chart.kind;
}

export function officeChartCategoryCount(chart: Pick<OfficeChart, "categories" | "series">): number {
  return Math.max(chart.categories.length, ...chart.series.map((s) => s.values.length), 0);
}

export interface OfficeChartRange {
  y0: number;
  y1: number;
}

/**
 * [계열][범주] 값 → 쌓은 구간. 양수는 0 위로, 음수는 0 아래로 따로 쌓는다(Excel 과 같다).
 * percent 면 범주마다 |값| 합을 100 으로 본다. null 은 높이 0 인 구간(y0 = y1)이다 — 막대는 화면이 원래 값을 보고 건너뛴다.
 */
export function officeChartStackRanges(values: (number | null)[][], percent: boolean, count: number): OfficeChartRange[][] {
  const out: OfficeChartRange[][] = values.map(() => []);
  for (let c = 0; c < count; c++) {
    let total = 0;
    for (const row of values) total += Math.abs(row[c] ?? 0);
    let pos = 0;
    let neg = 0;
    values.forEach((row, s) => {
      const raw = row[c] ?? 0;
      const v = percent ? (total > 0 ? (raw / total) * 100 : 0) : raw;
      if (v >= 0) {
        out[s].push({ y0: pos, y1: pos + v });
        pos += v;
      } else {
        out[s].push({ y0: neg, y1: neg + v });
        neg += v;
      }
    });
  }
  return out;
}

/** 값 축이 담아야 할 범위(쌓기 반영). 그릴 값이 없으면 0 ~ 0. */
export function officeChartValueExtent(chart: Pick<OfficeChart, "kind" | "grouping" | "series" | "categories">): { min: number; max: number } {
  let min = Infinity;
  let max = -Infinity;
  const take = (v: number | null | undefined) => {
    if (typeof v !== "number" || !Number.isFinite(v)) return;
    if (v < min) min = v;
    if (v > max) max = v;
  };
  const stacked = chart.series.filter((s) => officeChartStacksSeries(chart, s));
  const ranges = officeChartStackRanges(stacked.map((s) => s.values), chart.grouping === "percentStacked", officeChartCategoryCount(chart));
  for (const row of ranges) for (const r of row) { take(r.y0); take(r.y1); }
  for (const s of chart.series) if (!officeChartStacksSeries(chart, s)) s.values.forEach(take);
  return min <= max ? { min, max } : { min: 0, max: 0 };
}

/** 산점도 가로 값 — `xValues` 가 없으면 1, 2, 3 … (Excel 과 같다). */
export function officeChartScatterX(s: Pick<OfficeChartSeries, "xValues">, i: number): number | null {
  if (!s.xValues) return i + 1;
  const x = s.xValues[i];
  return typeof x === "number" && Number.isFinite(x) ? x : null;
}

export function officeChartScatterXExtent(series: Pick<OfficeChartSeries, "xValues" | "values">[]): { min: number; max: number } {
  let min = Infinity;
  let max = -Infinity;
  for (const s of series)
    s.values.forEach((_, i) => {
      const x = officeChartScatterX(s, i);
      if (x === null) return;
      min = Math.min(min, x);
      max = Math.max(max, x);
    });
  return min <= max ? { min, max } : { min: 0, max: 0 };
}

export interface OfficeChartScale {
  min: number;
  max: number;
  step: number;
  ticks: number[];
  /** 눈금 글자의 소수 자릿수 */
  decimals: number;
}

/** "보기 좋은" 눈금 — 간격은 1 · 2 · 5 × 10ⁿ, 범위는 항상 0 을 담는다. 값이 전부 같거나 없어도 0 ~ 1 이상을 준다. */
export function officeChartNiceScale(dataMin: number, dataMax: number, maxTicks: number): OfficeChartScale {
  let lo = Math.min(0, Number.isFinite(dataMin) ? dataMin : 0);
  let hi = Math.max(0, Number.isFinite(dataMax) ? dataMax : 0);
  if (lo === hi) hi = lo + 1;
  const rough = (hi - lo) / Math.max(1, Math.floor(maxTicks));
  const mag = 10 ** Math.floor(Math.log10(rough));
  const norm = rough / mag;
  const step = (norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 5 ? 5 : 10) * mag;
  const decimals = Math.min(10, Math.max(0, -Math.floor(Math.log10(step) + 1e-9)));
  // 나눗셈 오차(0.30000000000000004)가 눈금 글자에 새지 않게 자릿수로 자른다.
  const clean = (n: number) => Number(n.toFixed(decimals)) + 0;
  lo = clean(Math.floor(lo / step + 1e-9) * step);
  hi = clean(Math.ceil(hi / step - 1e-9) * step);
  const ticks: number[] = [];
  for (let i = 0; i <= Math.round((hi - lo) / step); i++) ticks.push(clean(lo + i * step));
  return { min: lo, max: hi, step, ticks, decimals };
}

const OFFICE_CHART_NUMBER_FORMATS = new Map<number, Intl.NumberFormat>();

/** 눈금 숫자 — 천 단위 쉼표, 정해진 소수 자릿수. */
export function officeChartFormatNumber(v: number, decimals: number): string {
  let fmt = OFFICE_CHART_NUMBER_FORMATS.get(decimals);
  if (!fmt) {
    fmt = new Intl.NumberFormat("en-US", { minimumFractionDigits: decimals, maximumFractionDigits: decimals });
    OFFICE_CHART_NUMBER_FORMATS.set(decimals, fmt);
  }
  return fmt.format(v + 0);
}

/** 값 확인(`<title>`)용 — 저장된 값을 소수 넷째 자리까지. */
export function officeChartFormatValue(v: number): string {
  return new Intl.NumberFormat("en-US", { maximumFractionDigits: 4 }).format(v + 0);
}

/** 원 조각 각도(라디안) — 위(−π/2)에서 시계 방향. 음수는 절댓값으로(Excel 과 같다), null 은 0. */
export function officeChartPieSlices(values: (number | null)[]): { start: number; end: number }[] {
  const abs = values.map((v) => (typeof v === "number" && Number.isFinite(v) ? Math.abs(v) : 0));
  const total = abs.reduce((a, b) => a + b, 0);
  let a = -Math.PI / 2;
  return abs.map((v) => {
    const start = a;
    a += total > 0 ? (v / total) * Math.PI * 2 : 0;
    return { start, end: a };
  });
}

const chartNum = (n: number) => Math.round(n * 100) / 100 + 0;
const chartPt = (x: number, y: number) => `${chartNum(x)} ${chartNum(y)}`;

/** 조각(inner > 0 이면 도넛 고리) path. 각도 폭이 0 이면 "". */
export function officeChartSlicePath(cx: number, cy: number, r: number, inner: number, start: number, end: number): string {
  const sweep = end - start;
  if (!(sweep > 1e-9) || !(r > 0)) return "";
  const at = (rad: number, a: number) => chartPt(cx + rad * Math.cos(a), cy + rad * Math.sin(a));
  const arc = (rad: number, a: number, large: boolean, cw: boolean) =>
    `A${chartNum(rad)} ${chartNum(rad)} 0 ${large ? 1 : 0} ${cw ? 1 : 0} ${at(rad, a)}`;
  const ri = Math.max(0, Math.min(inner, r));
  if (sweep >= Math.PI * 2 - 1e-9) {
    // 한 바퀴는 호 하나로 못 그린다(시작 = 끝) — 반원 둘. 안쪽 원은 반대로 돌아 nonzero 채우기에서 구멍이 된다.
    const outer = `M${at(r, start)}${arc(r, start + Math.PI, false, true)}${arc(r, start, false, true)}Z`;
    return ri > 0 ? `${outer}M${at(ri, start)}${arc(ri, start + Math.PI, false, false)}${arc(ri, start, false, false)}Z` : outer;
  }
  const large = sweep > Math.PI;
  const head = `M${at(r, start)}${arc(r, end, large, true)}`;
  return ri > 0 ? `${head}L${at(ri, end)}${arc(ri, start, large, false)}Z` : `${head}L${chartPt(cx, cy)}Z`;
}

/** 꺾은선 점 → null 에서 끊긴 조각들(Excel 의 "빈 셀은 간격으로" 기본값). */
export function officeChartLineRuns(points: (ChartPt | null)[]): ChartPt[][] {
  const runs: ChartPt[][] = [];
  let cur: ChartPt[] = [];
  for (const p of points) {
    if (p) cur.push(p);
    else if (cur.length > 0) {
      runs.push(cur);
      cur = [];
    }
  }
  if (cur.length > 0) runs.push(cur);
  return runs;
}

export function officeChartPolylinePath(run: ChartPt[], close = false): string {
  if (run.length === 0) return "";
  return `M${run.map(([x, y]) => chartPt(x, y)).join("L")}${close ? "Z" : ""}`;
}

/** 범주 글자 n 칸마다 하나 — 칸이 글자보다 좁으면 겹치지 않게 건너뛴다. */
export function officeChartLabelStride(slot: number, labelSize: number): number {
  if (!(slot > 0)) return Number.MAX_SAFE_INTEGER;
  return Math.max(1, Math.ceil(labelSize / slot));
}

/** 글자 폭 어림 — 한글 · 한자는 1em, 나머지는 0.6em(SVG 는 그리기 전에 폭을 모른다). */
export function officeChartTextWidth(text: string, fontSize: number): number {
  let w = 0;
  for (const ch of text) w += (ch.codePointAt(0) ?? 0) >= 0x2e80 ? 1 : 0.6;
  return w * fontSize;
}

/** maxWidth 에 들어가게 뒤를 "…" 로 자른다. 한 글자도 안 들어가면 "". */
export function officeChartFitText(text: string, maxWidth: number, fontSize: number): string {
  if (officeChartTextWidth(text, fontSize) <= maxWidth) return text;
  const chars = [...text];
  while (chars.length > 0 && officeChartTextWidth(chars.join("") + "…", fontSize) > maxWidth) chars.pop();
  return chars.length > 0 ? chars.join("") + "…" : "";
}

/** 축 · 범례 글자 크기(px) — 차트 크기를 따라 8~12. */
export function officeChartFontSize(width: number, height: number): number {
  const m = Math.min(width, height);
  return Number.isFinite(m) ? Math.max(8, Math.min(12, Math.round(m / 22))) : 8;
}

export interface OfficeChartFrameInput {
  width: number;
  height: number;
  title?: string;
  legend?: OfficeChartLegendPos;
  legendLabels: string[];
  /** 화면 위치 기준 축 제목 — 아래 · 왼쪽. 범주/값 축(xTitle/yTitle)을 어디에 둘지는 화면이 정한다(가로 막대는 뒤바뀐다) */
  bottomTitle?: string;
  leftTitle?: string;
  /** 왼쪽 눈금 글자 폭 · 아래 눈금 글자 높이(px). 축이 없는 차트(원 · 방사형)는 0 */
  leftLabelWidth: number;
  bottomLabelHeight: number;
  /** 원 · 방사형은 정사각에 가까운 판만 있으면 된다 */
  radial: boolean;
}

export interface OfficeChartLegendItem {
  /** 색 견본 왼쪽 · 줄 가운데 */
  x: number;
  y: number;
  label: string;
  index: number;
}

export interface OfficeChartFrame {
  fontSize: number;
  titleFontSize: number;
  title?: { x: number; y: number; text: string };
  legend?: { pos: OfficeChartLegendPos; items: OfficeChartLegendItem[]; swatch: number };
  plot: { x: number; y: number; w: number; h: number };
  bottomTitle?: { x: number; y: number; text: string };
  leftTitle?: { x: number; y: number; text: string };
  showTickLabels: boolean;
}

/**
 * 제목 · 범례 · 축 제목 · 눈금 글자 자리를 떼고 남는 판. 판이 너무 작아지면 범례 → 축 제목 → 눈금 글자 순으로 버린다
 * (작은 슬라이드 썸네일 크기 차트도 값 막대는 보이게).
 */
export function officeChartFrame(input: OfficeChartFrameInput): OfficeChartFrame {
  const fontSize = officeChartFontSize(input.width, input.height);
  const tries: [boolean, boolean, boolean][] = [
    [true, true, true],
    [false, true, true],
    [false, false, true],
    [false, false, false],
  ];
  const minW = input.radial ? 40 : 60;
  const minH = input.radial ? 40 : 30;
  let frame: OfficeChartFrame | undefined;
  for (const t of tries) {
    frame = officeChartFrameTry(input, fontSize, ...t);
    if (frame.plot.w >= minW && frame.plot.h >= minH) break;
  }
  return frame ?? officeChartFrameTry(input, fontSize, false, false, false);
}

function officeChartFrameTry(
  input: OfficeChartFrameInput,
  fs: number,
  withLegend: boolean,
  withAxisTitles: boolean,
  withTickLabels: boolean,
): OfficeChartFrame {
  const { width, height } = input;
  const titleFontSize = Math.round(fs * 1.3);
  const pad = Math.max(4, Math.round(fs * 0.5));
  let top = pad;
  let bottom = height - pad;
  let left = pad;
  let right = width - pad;
  const frame: OfficeChartFrame = { fontSize: fs, titleFontSize, plot: { x: 0, y: 0, w: 0, h: 0 }, showTickLabels: withTickLabels };

  if (input.title) {
    const text = officeChartFitText(input.title, width - pad * 2, titleFontSize);
    if (text) frame.title = { x: width / 2, y: top + titleFontSize, text };
    top += titleFontSize * 1.5;
  }

  if (withLegend && input.legend && input.legendLabels.length > 0) {
    const swatch = Math.round(fs * 0.8);
    const gap = Math.round(fs * 0.4);
    const itemH = fs * 1.5;
    const natural = Math.max(...input.legendLabels.map((l) => officeChartTextWidth(l, fs)));
    let pos = input.legend;
    // 옆 범례가 폭을 30% 넘게 먹으면 아래로 — 좁은 차트에서 판이 범례에 밀려 사라지지 않게.
    if ((pos === "left" || pos === "right") && swatch + gap + natural + pad > width * 0.3) pos = "bottom";
    const items: OfficeChartLegendItem[] = [];
    if (pos === "left" || pos === "right") {
      const boxW = swatch + gap + natural;
      const fit = Math.max(0, Math.floor((bottom - top) / itemH));
      const shown = input.legendLabels.slice(0, fit);
      const x = pos === "right" ? right - boxW : left;
      const y0 = top + (bottom - top - shown.length * itemH) / 2;
      shown.forEach((label, index) => items.push({ x, y: y0 + itemH * (index + 0.5), label, index }));
      if (pos === "right") right -= boxW + pad;
      else left += boxW + pad;
    } else {
      const avail = right - left;
      const rows: { label: string; index: number; w: number }[][] = [[]];
      let rowW = 0;
      input.legendLabels.forEach((raw, index) => {
        const label = officeChartFitText(raw, avail / 2, fs);
        const w = swatch + gap + officeChartTextWidth(label, fs) + fs;
        if (rowW + w > avail && rows[rows.length - 1].length > 0) {
          rows.push([]);
          rowW = 0;
        }
        rows[rows.length - 1].push({ label, index, w });
        rowW += w;
      });
      // 두 줄이 넘는 범례는 자른다 — 범례가 판을 다 먹는 것보다 낫다.
      const kept = rows.slice(0, 2);
      const boxH = kept.length * itemH;
      const yStart = pos === "top" ? top : bottom - boxH;
      kept.forEach((row, r) => {
        const total = row.reduce((a, it) => a + it.w, 0) - fs;
        let x = left + (avail - total) / 2;
        for (const it of row) {
          items.push({ x, y: yStart + itemH * (r + 0.5), label: it.label, index: it.index });
          x += it.w;
        }
      });
      if (pos === "top") top += boxH + pad / 2;
      else bottom -= boxH + pad / 2;
    }
    frame.legend = { pos, items, swatch };
  }

  const axisTitleSize = fs * 1.4;
  let bottomTitleY: number | undefined;
  let leftTitleX: number | undefined;
  if (withAxisTitles && !input.radial) {
    if (input.bottomTitle) {
      bottomTitleY = bottom - fs * 0.3;
      bottom -= axisTitleSize;
    }
    if (input.leftTitle) {
      leftTitleX = left + fs * 0.9;
      left += axisTitleSize;
    }
  }
  if (withTickLabels) {
    left += input.leftLabelWidth > 0 ? input.leftLabelWidth + fs * 0.5 : 0;
    bottom -= input.bottomLabelHeight;
  }
  // 오른쪽 끝 범주 글자가 잘리지 않게 조금 띄운다.
  if (!input.radial) right -= fs * 0.5;

  const plot = { x: left, y: top, w: Math.max(0, right - left), h: Math.max(0, bottom - top) };
  frame.plot = plot;
  if (bottomTitleY !== undefined && input.bottomTitle) {
    const text = officeChartFitText(input.bottomTitle, Math.max(0, plot.w), fs);
    if (text) frame.bottomTitle = { x: plot.x + plot.w / 2, y: bottomTitleY, text };
  }
  if (leftTitleX !== undefined && input.leftTitle) {
    const text = officeChartFitText(input.leftTitle, Math.max(0, plot.h), fs);
    if (text) frame.leftTitle = { x: leftTitleX, y: plot.y + plot.h / 2, text };
  }
  return frame;
}
