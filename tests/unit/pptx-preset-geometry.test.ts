// pptx 미리 정의된 꼴(adj 반영) 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import { PPTX_PRESET_GEOMETRY_NAMES, pptxPresetGeometry } from "../../src/lib/pptx-preset-geometry.ts";
import { pptxGeomPath } from "../../src/lib/pptx-render-style.ts";

/** 절대 좌표 path 의 끝점들(제어점 · 호 반지름은 빼고). 이 꼴 코드는 대문자 명령만 쓴다. */
function endpoints(d: string): [number, number][] {
  const tokens = d.match(/[MLHVCQAZ]|-?\d*\.?\d+(?:e[-+]?\d+)?/g) ?? [];
  const out: [number, number][] = [];
  let i = 0;
  let cmd = "";
  let x = 0;
  let y = 0;
  const num = () => Number(tokens[i++]);
  while (i < tokens.length) {
    if (/[A-Z]/.test(tokens[i])) cmd = tokens[i++];
    switch (cmd) {
      case "M":
      case "L":
        x = num();
        y = num();
        break;
      case "H":
        x = num();
        break;
      case "V":
        y = num();
        break;
      case "C":
        i += 4;
        x = num();
        y = num();
        break;
      case "Q":
        i += 2;
        x = num();
        y = num();
        break;
      case "A":
        i += 5;
        x = num();
        y = num();
        break;
      case "Z":
        continue;
      default:
        throw new Error(`알 수 없는 명령 ${cmd} in ${d}`);
    }
    out.push([x, y]);
  }
  return out;
}

const LEAVES_BOX = /^(wedge|borderCallout|callout|accentCallout)/;

test("모든 꼴 — M 으로 시작, NaN · Infinity 없음, 끝점이 상자 안(말풍선 꼬리 · 지시선 제외)", () => {
  assert.ok(PPTX_PRESET_GEOMETRY_NAMES.length >= 100, `${PPTX_PRESET_GEOMETRY_NAMES.length}`);
  for (const [w, h] of [[200, 100], [80, 240], [50, 50]]) {
    for (const g of PPTX_PRESET_GEOMETRY_NAMES) {
      const r = pptxPresetGeometry(g, w, h);
      assert.ok(r, g);
      assert.match(r.d, /^M/, g);
      assert.doesNotMatch(r.d, /NaN|Infinity|undefined/, `${g}: ${r.d}`);
      if (LEAVES_BOX.test(g)) continue;
      for (const [x, y] of endpoints(r.d)) {
        assert.ok(x >= -0.01 && x <= w + 0.01 && y >= -0.01 && y <= h + 0.01, `${g} ${w}x${h}: ${x},${y}`);
      }
    }
  }
});

test("모든 꼴 — 이상한 조절값(음수 · 과대 · NaN)에도 NaN 없음", () => {
  const bad = [{ adj: -1e9, adj1: -1e9, adj2: 1e9, adj3: NaN, adj4: 1e12 }, { adj: 1e9, adj1: 1e9, adj2: -1e9, adj3: 1e9 }];
  for (const adj of bad)
    for (const g of PPTX_PRESET_GEOMETRY_NAMES) {
      const r = pptxPresetGeometry(g, 120, 80, adj);
      assert.ok(r, g);
      assert.doesNotMatch(r.d, /NaN|Infinity|undefined/, `${g}: ${r.d}`);
    }
});

test("w 나 h 가 0 — 연결선은 그리고(NaN 없이) 나머지는 null", () => {
  for (const g of PPTX_PRESET_GEOMETRY_NAMES) {
    for (const [w, h] of [[100, 0], [0, 100], [0, 0]]) {
      const r = pptxPresetGeometry(g, w, h);
      if (/Connector\d$/.test(g)) {
        assert.ok(r, g);
        assert.doesNotMatch(r.d, /NaN|Infinity/, `${g}: ${r.d}`);
      } else assert.equal(r, null, g);
    }
  }
  assert.equal(pptxPresetGeometry("straightConnector1", 100, 0)?.d, "M0 0L100 0");
});

test("연결선은 선만(open) · 도형은 채운다", () => {
  assert.equal(pptxPresetGeometry("bentConnector3", 100, 50)?.open, true);
  assert.equal(pptxPresetGeometry("curvedConnector3", 100, 50)?.open, true);
  assert.equal(pptxPresetGeometry("arc", 100, 50)?.open, true);
  assert.equal(pptxPresetGeometry("bracePair", 100, 50)?.open, true);
  assert.equal(pptxPresetGeometry("roundRect", 100, 50)?.open, undefined);
});

test("bentConnector3 — adj1 이 꺾이는 x 를 옮긴다", () => {
  assert.equal(pptxPresetGeometry("bentConnector3", 200, 100)?.d, "M0 0L100 0L100 100L200 100");
  assert.equal(pptxPresetGeometry("bentConnector3", 200, 100, { adj1: 25000 })?.d, "M0 0L50 0L50 100L200 100");
  // 상자 밖으로 돌아 나가는 연결선(음수)도 그대로 둔다.
  assert.equal(pptxPresetGeometry("bentConnector3", 200, 100, { adj1: -10000 })?.d, "M0 0L-20 0L-20 100L200 100");
});

test("roundRect — adj 0 은 사각형과 같고, adj 가 모서리 반지름을 정한다", () => {
  assert.equal(pptxPresetGeometry("roundRect", 100, 50, { adj: 0 })?.d, pptxGeomPath("rect", 100, 50));
  assert.match(pptxPresetGeometry("roundRect", 100, 50, { adj: 50000 })?.d ?? "", /^M25 0H75A25 25/);
  assert.match(pptxPresetGeometry("roundRect", 100, 60)?.d ?? "", /^M10 0H90A10 10/); // 기본 16667 = 기존 pptxGeomPath 와 같다
  assert.match(pptxPresetGeometry("roundRect", 100, 50, { adj: 999999 })?.d ?? "", /^M25 0/); // 50000 으로 잘린다
});

test("rightArrow — adj2 가 머리 길이, adj1 이 몸통 굵기", () => {
  const head = (adj?: Record<string, number>) => endpoints(pptxPresetGeometry("rightArrow", 200, 100, adj)?.d ?? "")[1][0];
  assert.equal(head(), 150);
  assert.equal(head({ adj2: 100000 }), 100);
  assert.equal(head({ adj2: 20000 }), 180);
  const body = endpoints(pptxPresetGeometry("rightArrow", 200, 100, { adj1: 20000 })?.d ?? "");
  assert.deepEqual(body[0], [0, 40]);
  assert.deepEqual(endpoints(pptxPresetGeometry("leftArrow", 200, 100)?.d ?? "")[3], [0, 50]);
});

test("pie — 기본은 0° → 270°(시계 방향 3/4), 각도는 adj", () => {
  assert.equal(pptxPresetGeometry("pie", 100, 100)?.d, "M50 50L100 50A50 50 0 1 1 50 0Z");
  assert.equal(pptxPresetGeometry("pie", 100, 100, { adj1: 0, adj2: 5400000 })?.d, "M50 50L100 50A50 50 0 0 1 50 100Z");
  assert.match(pptxPresetGeometry("pie", 100, 100, { adj1: 0, adj2: 0 })?.d ?? "", /^M100 50A/); // 같은 각도 = 한 바퀴
});

test("모르는 이름 · 기존 pptxGeomPath 몫 · 프로토타입 키는 null", () => {
  for (const g of ["noSuchGeom", "rect", "ellipse", "line", "triangle", "custom", "constructor", "toString", "__proto__"])
    assert.equal(pptxPresetGeometry(g, 100, 50), null, g);
});
