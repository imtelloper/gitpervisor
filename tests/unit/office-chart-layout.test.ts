// Office 차트 계산 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { OfficeChart } from "../../src/lib/ipc.ts";
import {
  OFFICE_CHART_FALLBACK_PALETTE,
  officeChartFitText,
  officeChartFormatNumber,
  officeChartFrame,
  officeChartLabelStride,
  officeChartLineRuns,
  officeChartNiceScale,
  officeChartPieSlices,
  officeChartPointColor,
  officeChartSeriesColor,
  officeChartSlicePath,
  officeChartStackRanges,
  officeChartValueExtent,
} from "../../src/lib/office-chart-layout.ts";

const chart = (over: Partial<OfficeChart>): OfficeChart => ({ kind: "bar", categories: [], series: [], palette: [], ...over });
const noBadNumber = (s: string) => assert.doesNotMatch(s, /NaN|Infinity|undefined/, s);

test("눈금 — 1 · 2 · 5 × 10ⁿ 간격, 0 포함", () => {
  assert.deepEqual(officeChartNiceScale(3, 87, 5).ticks, [0, 20, 40, 60, 80, 100]);
  assert.deepEqual(officeChartNiceScale(-30, 45, 5).ticks, [-40, -20, 0, 20, 40, 60]);
  assert.deepEqual(officeChartNiceScale(-7, -2, 5).ticks, [-8, -6, -4, -2, 0]);
  const small = officeChartNiceScale(0.1, 0.3, 5);
  assert.deepEqual(small.ticks, [0, 0.1, 0.2, 0.3]); // 0.1 + 0.2 오차가 눈금에 새지 않는다
  assert.equal(small.decimals, 1);
  assert.equal(officeChartNiceScale(0, 0.04, 4).decimals, 2);
  assert.equal(officeChartNiceScale(0, 1_234_567, 5).step, 500_000);
});

test("눈금 — 값이 없거나 전부 0 이어도 NaN 없이 0 ~ 1", () => {
  for (const [a, b] of [[0, 0], [NaN, NaN], [Infinity, -Infinity]] as const) {
    const s = officeChartNiceScale(a, b, 5);
    assert.equal(s.min, 0);
    assert.equal(s.max, 1);
    assert.ok(s.ticks.every(Number.isFinite));
  }
  assert.deepEqual(officeChartNiceScale(5, 5, 0).ticks, [0, 5]);
});

test("눈금 글자 — 천 단위 쉼표 · 소수 자릿수 · -0 없음", () => {
  assert.equal(officeChartFormatNumber(1234567, 0), "1,234,567");
  assert.equal(officeChartFormatNumber(0.25, 2), "0.25");
  assert.equal(officeChartFormatNumber(-0, 0), "0");
  assert.equal(officeChartFormatNumber(-1500, 1), "-1,500.0");
});

test("쌓기 — 양수는 위로 · 음수는 아래로 · 백분율 · null 은 높이 0", () => {
  const r = officeChartStackRanges([[10, -5, null], [30, -5, 4]], false, 3);
  assert.deepEqual(r[0][0], { y0: 0, y1: 10 });
  assert.deepEqual(r[1][0], { y0: 10, y1: 40 });
  assert.deepEqual(r[1][1], { y0: -5, y1: -10 });
  assert.deepEqual(r[0][2], { y0: 0, y1: 0 });
  const p = officeChartStackRanges([[1, 0], [3, 0]], true, 2);
  assert.deepEqual(p[0][0], { y0: 0, y1: 25 });
  assert.deepEqual(p[1][0], { y0: 25, y1: 100 });
  assert.deepEqual(p[1][1], { y0: 0, y1: 0 }); // 합이 0 인 범주
});

test("값 범위 — 쌓은 막대는 합, 혼합 꺾은선은 제 값", () => {
  const c = chart({
    grouping: "stacked",
    categories: ["a", "b"],
    series: [
      { name: "x", values: [10, 20] },
      { name: "y", values: [5, 30] },
      { name: "line", values: [70, 1], kind: "line" },
    ],
  });
  assert.deepEqual(officeChartValueExtent(c), { min: 0, max: 70 });
  assert.deepEqual(officeChartValueExtent({ ...c, series: c.series.slice(0, 2) }), { min: 0, max: 50 });
  assert.deepEqual(officeChartValueExtent(chart({ grouping: "percentStacked", series: [{ name: "a", values: [1, 2] }] })), { min: 0, max: 100 });
  assert.deepEqual(officeChartValueExtent(chart({})), { min: 0, max: 0 });
});

test("색 — 계열 색 · 팔레트 순환 · 빈 팔레트는 기본 6색", () => {
  const c = chart({ palette: ["#111111", "#222222"], series: [{ name: "a", values: [] }, { name: "b", values: [], color: "#ff0000" }, { name: "c", values: [] }] });
  assert.equal(officeChartSeriesColor(c, 0), "#111111");
  assert.equal(officeChartSeriesColor(c, 1), "#ff0000");
  assert.equal(officeChartSeriesColor(c, 2), "#111111");
  assert.equal(officeChartPointColor({ palette: [], pointColors: [null, "#00ff00"] }, 0), OFFICE_CHART_FALLBACK_PALETTE[0]);
  assert.equal(officeChartPointColor({ palette: [], pointColors: [null, "#00ff00"] }, 1), "#00ff00");
});

test("원 조각 — 위에서 시계 방향, 음수는 절댓값, 합 0 이면 폭 0", () => {
  const s = officeChartPieSlices([1, -1, null, 2]);
  assert.equal(s[0].start, -Math.PI / 2);
  assert.ok(Math.abs(s[0].end - 0) < 1e-12);
  assert.ok(Math.abs(s[1].end - Math.PI / 2) < 1e-12);
  assert.equal(s[2].start, s[2].end);
  assert.ok(Math.abs(s[3].end - Math.PI * 1.5) < 1e-12);
  assert.ok(officeChartPieSlices([0, 0]).every((x) => x.start === x.end));
  assert.equal(officeChartSlicePath(50, 50, 40, 0, 1, 1), "");
});

test("원 조각 path — 반원 · 한 바퀴 · 도넛", () => {
  const half = officeChartSlicePath(50, 50, 40, 0, -Math.PI / 2, Math.PI / 2);
  assert.equal(half, "M50 10A40 40 0 0 1 50 90L50 50Z");
  const big = officeChartSlicePath(50, 50, 40, 0, 0, Math.PI * 1.5);
  assert.match(big, /A40 40 0 1 1/);
  const full = officeChartSlicePath(50, 50, 40, 20, 0, Math.PI * 2);
  assert.equal((full.match(/A/g) ?? []).length, 4);
  for (const d of [half, big, full]) noBadNumber(d);
});

test("꺾은선 — null 에서 끊긴다", () => {
  assert.deepEqual(officeChartLineRuns([[0, 0], [1, 1], null, [3, 3], null, null]), [[[0, 0], [1, 1]], [[3, 3]]]);
  assert.deepEqual(officeChartLineRuns([null]), []);
});

test("글자 — 건너뛰기 · 자르기", () => {
  assert.equal(officeChartLabelStride(50, 30), 1);
  assert.equal(officeChartLabelStride(10, 35), 4);
  assert.equal(officeChartLabelStride(0, 10) > 1000, true);
  assert.equal(officeChartFitText("abc", 100, 10), "abc");
  assert.equal(officeChartFitText("abcdefghij", 30, 10), "abcd…");
  assert.equal(officeChartFitText("가나다", 5, 10), "");
});

test("판 — 넉넉하면 다 그리고, 작으면 범례 → 축 제목 → 눈금 글자 순으로 버린다", () => {
  const base = {
    title: "매출",
    legend: "right" as const,
    legendLabels: ["2024", "2025"],
    bottomTitle: "월",
    leftTitle: "원",
    leftLabelWidth: 30,
    bottomLabelHeight: 14,
    radial: false,
  };
  const big = officeChartFrame({ ...base, width: 600, height: 400 });
  assert.equal(big.legend?.pos, "right");
  assert.equal(big.legend?.items.length, 2);
  assert.ok(big.bottomTitle && big.leftTitle && big.showTickLabels && big.title);
  assert.ok(big.plot.w > 400 && big.plot.h > 300);

  const small = officeChartFrame({ ...base, width: 200, height: 120 });
  for (const v of [small.plot.x, small.plot.y, small.plot.w, small.plot.h]) assert.ok(Number.isFinite(v) && v >= 0);
  assert.ok(small.plot.w >= 60 && small.plot.h >= 30, JSON.stringify(small.plot));

  const tiny = officeChartFrame({ ...base, width: 100, height: 60 });
  assert.equal(tiny.legend, undefined);
  assert.equal(tiny.bottomTitle, undefined);
  assert.equal(tiny.showTickLabels, false);

  // 옆 범례가 폭의 30% 를 넘으면 아래로 내린다.
  const narrow = officeChartFrame({ ...base, legendLabels: ["아주 긴 계열 이름입니다"], width: 300, height: 300 });
  assert.equal(narrow.legend?.pos, "bottom");

  const zero = officeChartFrame({ ...base, width: 0, height: 0 });
  assert.deepEqual(zero.plot, { x: zero.plot.x, y: zero.plot.y, w: 0, h: 0 });
  assert.equal(officeChartFrame({ ...base, legend: undefined, width: 600, height: 400 }).legend, undefined);
});
