// Office 차트 — 차트 부품의 값 캐시만으로 직접 그리는 SVG(DOCS/office-viewer-design.md「⑤ 보기 보완 › 차트」). 세 뷰어가 같이 쓴다.
// 정확한 모양이 아니라 값을 읽을 수 있는 것이 목표다 — 막대 · 점 · 조각마다 <title> 로 계열 · 범주 · 값을 확인한다.
// 문서는 "종이"다(흰 바탕 · 검은 글자, 앱 테마를 따르지 않는다). 글자는 React 텍스트 노드로만 넣는다(문서는 신뢰할 수 없는 입력).
// 좌표 · 눈금 · 쌓기 계산은 lib/office-chart-layout.ts.

import type { ReactNode } from "react";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import type { OfficeChart } from "../../lib/ipc";
import {
  officeChartCategoryCount,
  officeChartFitText,
  officeChartFontSize,
  officeChartFormatNumber,
  officeChartFormatValue,
  officeChartFrame,
  officeChartLabelStride,
  officeChartLineRuns,
  officeChartNiceScale,
  officeChartPieSlices,
  officeChartPointColor,
  officeChartPolylinePath,
  officeChartScatterX,
  officeChartScatterXExtent,
  officeChartSeriesColor,
  officeChartSeriesKind,
  officeChartSlicePath,
  officeChartStackRanges,
  officeChartStacksSeries,
  officeChartTextWidth,
  officeChartValueExtent,
  type OfficeChartFrame,
  type OfficeChartScale,
} from "../../lib/office-chart-layout";

const OFFICE_CHART_INK = "#000";
const OFFICE_CHART_GRID = "#d9d9d9";
const OFFICE_CHART_AXIS = "#8c8c8c";
const OFFICE_CHART_FONT = `"Segoe UI", "Malgun Gothic", "Apple SD Gothic Neo", sans-serif`;

type ChartText = Messages["office"]["chart"];

interface OfficeChartPartProps {
  chart: OfficeChart;
  w: number;
  h: number;
  seriesName: (i: number) => string;
}

function officeChartKindName(t: ChartText, kind: OfficeChart["kind"]): string {
  switch (kind) {
    case "bar":
      return t.kindBar;
    case "line":
      return t.kindLine;
    case "area":
      return t.kindArea;
    case "pie":
      return t.kindPie;
    case "doughnut":
      return t.kindDoughnut;
    case "scatter":
      return t.kindScatter;
    case "radar":
      return t.kindRadar;
    case "unsupported":
      return t.kindUnsupported;
    default: {
      const never: never = kind;
      return never;
    }
  }
}

export default function OfficeChartView({ chart, width, height }: { chart: OfficeChart; width: number; height: number }) {
  const msg = useMessages();
  const t = msg.office.chart;
  const w = Number.isFinite(width) ? Math.max(0, width) : 0;
  const h = Number.isFinite(height) ? Math.max(0, height) : 0;
  const seriesName = (i: number) => chart.series[i]?.name || t.seriesFallback(i + 1);
  const props: OfficeChartPartProps = { chart, w, h, seriesName };

  let body: ReactNode;
  switch (chart.kind) {
    case "bar":
    case "line":
    case "area":
      body = <OfficeChartCartesian {...props} />;
      break;
    case "scatter":
      body = <OfficeChartScatter {...props} />;
      break;
    case "pie":
    case "doughnut":
      body = <OfficeChartPie {...props} />;
      break;
    case "radar":
      body = <OfficeChartRadar {...props} />;
      break;
    case "unsupported":
      // 자리 표시는 부모가 한다 — 여기서는 빈 종이.
      body = null;
      break;
    default: {
      const never: never = chart.kind;
      body = never;
    }
  }

  return (
    <svg
      role="img"
      aria-label={chart.title || officeChartKindName(t, chart.kind)}
      viewBox={`0 0 ${w} ${h}`}
      width={w}
      height={h}
      style={{ display: "block", fontFamily: OFFICE_CHART_FONT }}
    >
      <rect width={w} height={h} fill="#fff" />
      {body}
    </svg>
  );
}

/** 제목 · 범례 · 축 제목 — 범례 견본 색은 index → color. */
function OfficeChartChrome({ frame, color }: { frame: OfficeChartFrame; color: (i: number) => string }) {
  const fs = frame.fontSize;
  const legend = frame.legend;
  return (
    <g fill={OFFICE_CHART_INK}>
      {frame.title && (
        <text x={frame.title.x} y={frame.title.y} fontSize={frame.titleFontSize} fontWeight={700} textAnchor="middle">
          {frame.title.text}
        </text>
      )}
      {legend?.items.map((it) => (
        <g key={it.index}>
          <rect x={it.x} y={it.y - legend.swatch / 2} width={legend.swatch} height={legend.swatch} fill={color(it.index)} />
          <text x={it.x + legend.swatch * 1.5} y={it.y} dy="0.35em" fontSize={fs}>
            {it.label}
          </text>
        </g>
      ))}
      {frame.bottomTitle && (
        <text x={frame.bottomTitle.x} y={frame.bottomTitle.y} fontSize={fs} fontWeight={700} textAnchor="middle">
          {frame.bottomTitle.text}
        </text>
      )}
      {frame.leftTitle && (
        <text
          x={frame.leftTitle.x}
          y={frame.leftTitle.y}
          fontSize={fs}
          fontWeight={700}
          textAnchor="middle"
          transform={`rotate(-90 ${frame.leftTitle.x} ${frame.leftTitle.y})`}
        >
          {frame.leftTitle.text}
        </text>
      )}
    </g>
  );
}

function officeChartTickCount(length: number, fs: number): number {
  return Math.max(2, Math.min(8, Math.floor(length / (fs * 2.5))));
}

function officeChartMarker(x: number, y: number, r: number, fill: string, title: string, key: string) {
  return (
    <circle key={key} cx={x} cy={y} r={r} fill={fill} stroke="#fff" strokeWidth={0.75}>
      <title>{title}</title>
    </circle>
  );
}

/** 값 축 눈금선 + 눈금 글자. vertical = 값이 위아래로 가는 축(세로 막대 · 꺾은선). */
function OfficeChartValueAxis({
  frame,
  scale,
  pos,
  vertical,
  suffix,
}: {
  frame: OfficeChartFrame;
  scale: OfficeChartScale;
  pos: (v: number) => number;
  vertical: boolean;
  suffix: string;
}) {
  const { plot, fontSize: fs } = frame;
  const labels = scale.ticks.map((v) => officeChartFormatNumber(v, scale.decimals) + suffix);
  const slot = scale.ticks.length > 1 ? plot.w / (scale.ticks.length - 1) : plot.w;
  const stride = vertical ? 1 : officeChartLabelStride(slot, Math.max(...labels.map((l) => officeChartTextWidth(l, fs))) + fs * 0.6);
  return (
    <g>
      {scale.ticks.map((v, i) => {
        const p = pos(v);
        return vertical ? (
          <line key={i} x1={plot.x} x2={plot.x + plot.w} y1={p} y2={p} stroke={OFFICE_CHART_GRID} strokeWidth={0.75} />
        ) : (
          <line key={i} y1={plot.y} y2={plot.y + plot.h} x1={p} x2={p} stroke={OFFICE_CHART_GRID} strokeWidth={0.75} />
        );
      })}
      {frame.showTickLabels &&
        scale.ticks.map((v, i) =>
          i % stride !== 0 ? null : vertical ? (
            <text key={i} x={plot.x - fs * 0.4} y={pos(v)} dy="0.35em" fontSize={fs} textAnchor="end" fill={OFFICE_CHART_INK}>
              {labels[i]}
            </text>
          ) : (
            <text key={i} x={pos(v)} y={plot.y + plot.h + fs * 1.1} fontSize={fs} textAnchor="middle" fill={OFFICE_CHART_INK}>
              {labels[i]}
            </text>
          ),
        )}
    </g>
  );
}

function OfficeChartCartesian({ chart, w, h, seriesName }: OfficeChartPartProps) {
  const horizontal = chart.kind === "bar" && !!chart.horizontal;
  const percent = chart.grouping === "percentStacked";
  const n = officeChartCategoryCount(chart);
  const cats = Array.from({ length: n }, (_, i) => chart.categories[i] ?? String(i + 1));
  const fs0 = officeChartFontSize(w, h);
  const ext = officeChartValueExtent(chart);
  const scale = officeChartNiceScale(ext.min, ext.max, officeChartTickCount((horizontal ? w : h) * 0.6, fs0));
  const suffix = percent ? "%" : "";
  const catWidth = Math.max(0, ...cats.map((c) => officeChartTextWidth(c, fs0)));
  const valueWidth = Math.max(...scale.ticks.map((v) => officeChartTextWidth(officeChartFormatNumber(v, scale.decimals) + suffix, fs0)));
  const frame = officeChartFrame({
    width: w,
    height: h,
    title: chart.title,
    legend: chart.legend,
    legendLabels: chart.series.map((_, i) => seriesName(i)),
    // xTitle = 범주 축, yTitle = 값 축(분산형은 가로 값 축이 xTitle) — 가로 막대는 범주 축이 왼쪽에 선다.
    bottomTitle: horizontal ? chart.yTitle : chart.xTitle,
    leftTitle: horizontal ? chart.xTitle : chart.yTitle,
    leftLabelWidth: horizontal ? Math.min(catWidth, w * 0.3) : valueWidth,
    bottomLabelHeight: fs0 * 1.4,
    radial: false,
  });
  const { plot, fontSize: fs } = frame;
  const span = scale.max - scale.min;
  const vPos = (v: number) => (horizontal ? plot.x + ((v - scale.min) / span) * plot.w : plot.y + plot.h - ((v - scale.min) / span) * plot.h);
  const band = (horizontal ? plot.h : plot.w) / Math.max(1, n);
  const cPos = (i: number) => (horizontal ? plot.y + plot.h - band * (i + 0.5) : plot.x + band * (i + 0.5));
  const base = vPos(0);

  const stackIdx = chart.series.flatMap((s, i) => (officeChartStacksSeries(chart, s) ? [i] : []));
  const ranges = officeChartStackRanges(stackIdx.map((i) => chart.series[i].values), percent, n);
  const rangeOf = (si: number) => {
    const k = stackIdx.indexOf(si);
    return k >= 0 ? ranges[k] : null;
  };
  const kinds = chart.series.map((s) => officeChartSeriesKind(chart.kind, s));
  const valueTitle = (si: number, c: number, v: number) => `${seriesName(si)} · ${cats[c]}: ${officeChartFormatValue(v)}`;
  const markerR = Math.max(2, fs * 0.3);

  // 막대: 쌓인 막대 묶음은 한 칸, 나머지 막대 계열은 저마다 한 칸씩 범주 안에 나란히.
  const barIdx = kinds.flatMap((k, i) => (k === "bar" ? [i] : []));
  const clusterBars = barIdx.filter((i) => !rangeOf(i));
  const hasStackedBars = barIdx.length > clusterBars.length;
  const slots = clusterBars.length + (hasStackedBars ? 1 : 0);
  const bw = slots > 1 ? (band * 0.7) / slots : band * 0.6;
  const slotOffset = (k: number) => (k - (slots - 1) / 2) * bw;
  const barRect = (c: number, k: number, a: number, b: number) => {
    const p0 = vPos(a);
    const p1 = vPos(b);
    const across = cPos(c) + slotOffset(k) - bw / 2;
    return horizontal
      ? { x: Math.min(p0, p1), y: across, width: Math.abs(p1 - p0), height: bw }
      : { x: across, y: Math.min(p0, p1), width: bw, height: Math.abs(p1 - p0) };
  };
  const at = (c: number, v: number): [number, number] => (horizontal ? [vPos(v), cPos(c)] : [cPos(c), vPos(v)]);

  const areas: ReactNode[] = [];
  const bars: ReactNode[] = [];
  const lines: ReactNode[] = [];
  chart.series.forEach((s, si) => {
    const color = officeChartSeriesColor(chart, si);
    const range = rangeOf(si);
    const kind = kinds[si];
    switch (kind) {
      case "bar": {
        const k = range ? clusterBars.length : clusterBars.indexOf(si);
        for (let c = 0; c < n; c++) {
          const v = s.values[c];
          if (typeof v !== "number" || !Number.isFinite(v)) continue;
          const r = range ? barRect(c, k, range[c].y0, range[c].y1) : barRect(c, k, 0, v);
          bars.push(
            <rect key={`${si}-${c}`} {...r} fill={color}>
              <title>{valueTitle(si, c, v)}</title>
            </rect>,
          );
        }
        break;
      }
      case "area": {
        // 빈 값은 0 으로 잇는다(Excel 영역형의 기본값).
        const top = Array.from({ length: n }, (_, c) => at(c, range ? range[c].y1 : (s.values[c] ?? 0)));
        const bottom = Array.from({ length: n }, (_, c) => at(c, range ? range[c].y0 : 0)).reverse();
        if (n > 0)
          areas.push(
            <path key={si} d={officeChartPolylinePath([...top, ...bottom], true)} fill={color} fillOpacity={range ? 1 : 0.75}>
              <title>{seriesName(si)}</title>
            </path>,
          );
        s.values.forEach((v, c) => {
          if (typeof v !== "number" || !Number.isFinite(v) || c >= n) return;
          const [x, y] = top[c];
          areas.push(
            <circle key={`${si}-${c}`} cx={x} cy={y} r={markerR + 2} fill="transparent">
              <title>{valueTitle(si, c, v)}</title>
            </circle>,
          );
        });
        break;
      }
      case "line":
      case "scatter": {
        const pts = Array.from({ length: n }, (_, c) => {
          const v = s.values[c];
          if (typeof v !== "number" || !Number.isFinite(v)) return null;
          return at(c, range ? range[c].y1 : v);
        });
        if (kind === "line")
          officeChartLineRuns(pts).forEach((run, ri) =>
            lines.push(<path key={`${si}-l${ri}`} d={officeChartPolylinePath(run)} fill="none" stroke={color} strokeWidth={2} strokeLinejoin="round" />),
          );
        pts.forEach((p, c) => {
          const v = s.values[c];
          if (p && typeof v === "number") lines.push(officeChartMarker(p[0], p[1], markerR, color, valueTitle(si, c, v), `${si}-m${c}`));
        });
        break;
      }
      default: {
        const never: never = kind;
        return never;
      }
    }
  });

  const catLabelW = horizontal ? fs * 1.2 : Math.min(catWidth, plot.w * 0.4) + fs * 0.6;
  const catStride = officeChartLabelStride(band, catLabelW);
  const catMax = horizontal ? Math.min(catWidth, w * 0.3) : band * catStride - fs * 0.3;

  return (
    <g>
      <OfficeChartValueAxis frame={frame} scale={scale} pos={vPos} vertical={!horizontal} suffix={suffix} />
      {areas}
      {bars}
      {horizontal ? (
        <line x1={base} x2={base} y1={plot.y} y2={plot.y + plot.h} stroke={OFFICE_CHART_AXIS} strokeWidth={1} />
      ) : (
        <line x1={plot.x} x2={plot.x + plot.w} y1={base} y2={base} stroke={OFFICE_CHART_AXIS} strokeWidth={1} />
      )}
      {lines}
      {frame.showTickLabels &&
        cats.map((c, i) => {
          if (i % catStride !== 0) return null;
          const text = officeChartFitText(c, catMax, fs);
          return horizontal ? (
            <text key={i} x={plot.x - fs * 0.4} y={cPos(i)} dy="0.35em" fontSize={fs} textAnchor="end" fill={OFFICE_CHART_INK}>
              {text}
            </text>
          ) : (
            <text key={i} x={cPos(i)} y={plot.y + plot.h + fs * 1.1} fontSize={fs} textAnchor="middle" fill={OFFICE_CHART_INK}>
              {text}
            </text>
          );
        })}
      <OfficeChartChrome frame={frame} color={(i) => officeChartSeriesColor(chart, i)} />
    </g>
  );
}

function OfficeChartScatter({ chart, w, h, seriesName }: OfficeChartPartProps) {
  const fs0 = officeChartFontSize(w, h);
  const ye = officeChartValueExtent(chart);
  const xe = officeChartScatterXExtent(chart.series);
  const ys = officeChartNiceScale(ye.min, ye.max, officeChartTickCount(h * 0.6, fs0));
  const xs = officeChartNiceScale(xe.min, xe.max, officeChartTickCount(w * 0.6, fs0 * 1.5));
  const yWidth = Math.max(...ys.ticks.map((v) => officeChartTextWidth(officeChartFormatNumber(v, ys.decimals), fs0)));
  const frame = officeChartFrame({
    width: w,
    height: h,
    title: chart.title,
    legend: chart.legend,
    legendLabels: chart.series.map((_, i) => seriesName(i)),
    bottomTitle: chart.xTitle,
    leftTitle: chart.yTitle,
    leftLabelWidth: yWidth,
    bottomLabelHeight: fs0 * 1.4,
    radial: false,
  });
  const { plot, fontSize: fs } = frame;
  const xPos = (v: number) => plot.x + ((v - xs.min) / (xs.max - xs.min)) * plot.w;
  const yPos = (v: number) => plot.y + plot.h - ((v - ys.min) / (ys.max - ys.min)) * plot.h;
  const r = Math.max(2, fs * 0.3);
  return (
    <g>
      <OfficeChartValueAxis frame={frame} scale={ys} pos={yPos} vertical suffix="" />
      <OfficeChartValueAxis frame={frame} scale={xs} pos={xPos} vertical={false} suffix="" />
      <line x1={plot.x} x2={plot.x + plot.w} y1={yPos(0)} y2={yPos(0)} stroke={OFFICE_CHART_AXIS} strokeWidth={1} />
      <line x1={xPos(0)} x2={xPos(0)} y1={plot.y} y2={plot.y + plot.h} stroke={OFFICE_CHART_AXIS} strokeWidth={1} />
      {chart.series.map((s, si) => {
        const color = officeChartSeriesColor(chart, si);
        return s.values.map((v, i) => {
          const x = officeChartScatterX(s, i);
          if (x === null || typeof v !== "number" || !Number.isFinite(v)) return null;
          return officeChartMarker(xPos(x), yPos(v), r, color, `${seriesName(si)}: (${officeChartFormatValue(x)}, ${officeChartFormatValue(v)})`, `${si}-${i}`);
        });
      })}
      <OfficeChartChrome frame={frame} color={(i) => officeChartSeriesColor(chart, i)} />
    </g>
  );
}

function OfficeChartPie({ chart, w, h, seriesName }: OfficeChartPartProps) {
  const n = officeChartCategoryCount(chart);
  const cats = Array.from({ length: n }, (_, i) => chart.categories[i] ?? String(i + 1));
  const frame = officeChartFrame({
    width: w,
    height: h,
    title: chart.title,
    legend: chart.legend,
    legendLabels: cats,
    leftLabelWidth: 0,
    bottomLabelHeight: 0,
    radial: true,
  });
  const { plot } = frame;
  const cx = plot.x + plot.w / 2;
  const cy = plot.y + plot.h / 2;
  const r = (Math.min(plot.w, plot.h) / 2) * 0.95;
  // 원형은 첫 계열만, 도넛은 계열마다 고리 하나 — Excel 처럼 첫 계열이 가장 안쪽 고리다.
  const rings = chart.kind === "doughnut" ? chart.series : chart.series.slice(0, 1);
  const hole = chart.kind === "doughnut" ? r * 0.5 : 0;
  const th = rings.length > 0 ? (r - hole) / rings.length : 0;
  return (
    <g>
      {rings.map((s, si) => {
        const total = s.values.reduce<number>((a, v) => a + (typeof v === "number" && Number.isFinite(v) ? Math.abs(v) : 0), 0);
        const outer = r - (rings.length - 1 - si) * th;
        return officeChartPieSlices(s.values).map((sl, i) => {
          const v = s.values[i];
          const d = officeChartSlicePath(cx, cy, outer, chart.kind === "doughnut" ? outer - th : 0, sl.start, sl.end);
          if (!d || typeof v !== "number") return null;
          const pct = total > 0 ? officeChartFormatNumber((Math.abs(v) / total) * 100, 1) : "0";
          const who = rings.length > 1 ? `${seriesName(si)} · ${cats[i] ?? ""}` : (cats[i] ?? "");
          return (
            <path key={`${si}-${i}`} d={d} fill={officeChartPointColor(chart, i)} stroke="#fff" strokeWidth={1}>
              <title>{`${who}: ${officeChartFormatValue(v)} (${pct}%)`}</title>
            </path>
          );
        });
      })}
      <OfficeChartChrome frame={frame} color={(i) => officeChartPointColor(chart, i)} />
    </g>
  );
}

function OfficeChartRadar({ chart, w, h, seriesName }: OfficeChartPartProps) {
  const n = officeChartCategoryCount(chart);
  const cats = Array.from({ length: n }, (_, i) => chart.categories[i] ?? String(i + 1));
  const frame = officeChartFrame({
    width: w,
    height: h,
    title: chart.title,
    legend: chart.legend,
    legendLabels: chart.series.map((_, i) => seriesName(i)),
    leftLabelWidth: 0,
    bottomLabelHeight: 0,
    radial: true,
  });
  const { plot, fontSize: fs } = frame;
  const cx = plot.x + plot.w / 2;
  const cy = plot.y + plot.h / 2;
  const r = Math.max(0, Math.min(plot.w, plot.h) / 2 - (frame.showTickLabels ? fs * 1.5 : 0));
  const ext = officeChartValueExtent(chart);
  const scale = officeChartNiceScale(ext.min, ext.max, officeChartTickCount(r, fs));
  const span = scale.max - scale.min;
  const angle = (i: number) => -Math.PI / 2 + (i * Math.PI * 2) / Math.max(1, n);
  const at = (i: number, v: number): [number, number] => {
    const rr = ((v - scale.min) / span) * r;
    return [cx + rr * Math.cos(angle(i)), cy + rr * Math.sin(angle(i))];
  };
  const markerR = Math.max(2, fs * 0.3);
  return (
    <g>
      {n >= 3 &&
        scale.ticks.map((v, ti) => (
          <path
            key={ti}
            d={officeChartPolylinePath(cats.map((_, i) => at(i, v)), true)}
            fill="none"
            stroke={OFFICE_CHART_GRID}
            strokeWidth={0.75}
          />
        ))}
      {cats.map((_, i) => {
        const [x, y] = at(i, scale.max);
        return <line key={i} x1={cx} y1={cy} x2={x} y2={y} stroke={OFFICE_CHART_GRID} strokeWidth={0.75} />;
      })}
      {frame.showTickLabels &&
        // 가장 바깥 눈금 글자는 맨 위 범주 글자와 겹쳐 뺀다(바깥 고리가 곧 최댓값이다).
        scale.ticks.slice(0, -1).map((v, ti) => {
          const [x, y] = at(0, v);
          return (
            <text key={ti} x={x + fs * 0.3} y={y} dy="0.35em" fontSize={fs * 0.9} fill={OFFICE_CHART_INK}>
              {officeChartFormatNumber(v, scale.decimals)}
            </text>
          );
        })}
      {frame.showTickLabels &&
        cats.map((c, i) => {
          const a = angle(i);
          const cos = Math.cos(a);
          // 위아래 끝 글자는 글자 높이만큼 더 띄운다 — 가운데 정렬이라 반쯤 판에 걸친다.
          const off = fs * (0.5 + 0.6 * Math.abs(Math.sin(a)));
          const x = cx + (r + off) * cos;
          const y = cy + (r + off) * Math.sin(a);
          return (
            <text
              key={i}
              x={x}
              y={y}
              dy="0.35em"
              fontSize={fs}
              fill={OFFICE_CHART_INK}
              textAnchor={Math.abs(cos) < 0.2 ? "middle" : cos > 0 ? "start" : "end"}
            >
              {officeChartFitText(c, w * 0.25, fs)}
            </text>
          );
        })}
      {chart.series.map((s, si) => {
        const color = officeChartSeriesColor(chart, si);
        // 빈 값은 판의 가장 안쪽으로 — 다각형이 끊기면 계열을 알아보기 어렵다.
        const pts = cats.map((_, i) => {
          const v = s.values[i];
          return at(i, typeof v === "number" && Number.isFinite(v) ? v : scale.min);
        });
        return (
          <g key={si}>
            <path d={officeChartPolylinePath(pts, true)} fill="none" stroke={color} strokeWidth={2} strokeLinejoin="round" />
            {s.values.map((v, i) =>
              typeof v === "number" && Number.isFinite(v) && i < n
                ? officeChartMarker(pts[i][0], pts[i][1], markerR, color, `${seriesName(si)} · ${cats[i]}: ${officeChartFormatValue(v)}`, `${si}-${i}`)
                : null,
            )}
          </g>
        );
      })}
      <OfficeChartChrome frame={frame} color={(i) => officeChartSeriesColor(chart, i)} />
    </g>
  );
}
