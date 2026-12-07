// pptx 미리 정의된 꼴(prstGeom) 중 조절값(adj · a:avLst)이 있어야 제 모양이 되는 것 — 순수 함수(DOCS/office-viewer-design.md
// 「⑤ 보기 보완 › PowerPoint」). 공식은 ECMA-376 presetShapeDefinitions 를 따르되, 화면에서 값 읽기에 지장 없는 장식은 줄였다("근사").
// 여기 없는 이름은 null — pptx-render-style.ts 의 pptxGeomPath(사각형 · 타원 · 다각형 꼴)가 받는다.
// React 값·tauri·i18n import 금지: `node --test`(tests/unit/pptx-preset-geometry.test.ts)가 이 파일을 그대로 실행한다.

type GeomPt = [number, number];
type AdjRead = (name: string, def: number, lo: number, hi: number) => number;
type PresetGeom = (w: number, h: number, a: AdjRead) => { d: string; open?: boolean };

const gNum = (n: number) => Math.round(n * 1000) / 1000 + 0; // + 0: -0 을 0 으로
const gPt = (x: number, y: number) => `${gNum(x)} ${gNum(y)}`;
const gPoly = (pts: GeomPt[]) => `M${pts.map(([x, y]) => gPt(x, y)).join("L")}Z`;
const gLine = (pts: GeomPt[]) => `M${pts.map(([x, y]) => gPt(x, y)).join("L")}`;
const gArc = (rx: number, ry: number, large: boolean, cw: boolean, x: number, y: number) =>
  `A${gNum(Math.abs(rx))} ${gNum(Math.abs(ry))} 0 ${large ? 1 : 0} ${cw ? 1 : 0} ${gPt(x, y)}`;
const DEG = 60000; // adj 각도 단위: 1/60000 도

/** 타원 위 "보이는" 각도(도, +x 에서 시계 방향)의 점 — DrawingML 의 arcTo · pie 각도는 늘린 원이 아니라 타원 위에서 잰다. */
function ellipseAt(cx: number, cy: number, rx: number, ry: number, deg: number): GeomPt {
  const th = (deg * Math.PI) / 180;
  const t = Math.atan2(rx * Math.sin(th), ry * Math.cos(th));
  return [cx + rx * Math.cos(t), cy + ry * Math.sin(t)];
}

/** stDeg 에서 swDeg 만큼(양수 = 시계 방향) 도는 호. 한 바퀴는 반원 둘로 쪼갠다. 반지름 0 이면 직선. */
function ellipseArc(cx: number, cy: number, rx: number, ry: number, stDeg: number, swDeg: number): string {
  const end = ellipseAt(cx, cy, rx, ry, stDeg + swDeg);
  if (rx <= 0 || ry <= 0) return `L${gPt(...end)}`;
  if (Math.abs(swDeg) >= 360 - 1e-6) {
    const mid = ellipseAt(cx, cy, rx, ry, stDeg + swDeg / 2);
    return gArc(rx, ry, false, swDeg > 0, ...mid) + gArc(rx, ry, false, swDeg > 0, ...end);
  }
  return gArc(rx, ry, Math.abs(swDeg) > 180, swDeg > 0, ...end);
}

function ellipsePath(cx: number, cy: number, rx: number, ry: number, ccw = false): string {
  return `M${gPt(cx + rx, cy)}${ellipseArc(cx, cy, rx, ry, 0, ccw ? -360 : 360)}Z`;
}

type CornerKind = "round" | "snip" | "concave";

/**
 * 네 모서리(왼쪽 위 · 오른쪽 위 · 오른쪽 아래 · 왼쪽 아래)를 둥글리거나 자르거나 안으로 판 사각형.
 * 모서리가 전부 0 이면 pptxGeomPath("rect") 와 같은 글자열 — 조절값 0 인 둥근 사각형이 사각형과 똑같이 그려진다.
 */
function cornerRect(w: number, h: number, r: [number, number, number, number], k: [CornerKind, CornerKind, CornerKind, CornerKind]): string {
  const lim = Math.min(w, h) / 2;
  const [tl, tr, br, bl] = r.map((v) => Math.max(0, Math.min(lim, v)));
  const corner = (rad: number, kind: CornerKind, x: number, y: number) => {
    if (rad <= 0) return "";
    switch (kind) {
      case "round":
        return gArc(rad, rad, false, true, x, y);
      case "concave":
        return gArc(rad, rad, false, false, x, y);
      case "snip":
        return `L${gPt(x, y)}`;
      default: {
        const never: never = kind;
        return never;
      }
    }
  };
  return (
    `M${gPt(tl, 0)}H${gNum(w - tr)}${corner(tr, k[1], w, tr)}` +
    `V${gNum(h - br)}${corner(br, k[2], w - br, h)}` +
    `H${gNum(bl)}${corner(bl, k[3], 0, h - bl)}` +
    (tl > 0 ? `V${gNum(tl)}${corner(tl, k[0], tl, 0)}` : "") +
    "Z"
  );
}

/** 사각형 + 지시선(말풍선 border · callout · accent). xy 는 [x비율, y비율] 쌍 — 상자 밖으로 나가도 된다. */
function calloutPath(w: number, h: number, a: AdjRead, defs: number[], accent: boolean): string {
  const pts: GeomPt[] = [];
  for (let i = 0; i + 1 < defs.length; i += 2) {
    const y = (h * a(`adj${i + 1}`, defs[i], -500000, 500000)) / 100000;
    const x = (w * a(`adj${i + 2}`, defs[i + 1], -500000, 500000)) / 100000;
    pts.push([x, y]);
  }
  const box = `M0 0H${gNum(w)}V${gNum(h)}H0Z`;
  const bar = accent && pts.length > 0 ? `M${gPt(pts[0][0], 0)}V${gNum(h)}` : "";
  // 지시선은 갔다가 같은 길로 돌아온다 — 꺾인 지시선을 그냥 두면 채우기가 꺾인 사이를 삼각형으로 칠한다.
  return box + bar + gLine([...pts, ...pts.slice(0, -1).reverse()]);
}

/** 꼬리 달린 말풍선 사각형 — 꼬리 끝이 위아래 쪽이면 위 · 아래 변, 옆쪽이면 왼 · 오른 변에서 뻗는다(밑변은 변의 2/12~5/12 또는 7/12~10/12). */
function wedgeRect(w: number, h: number, a: AdjRead, radius: number): string {
  const tx = w / 2 + (w * a("adj1", -20833, -500000, 500000)) / 100000;
  const ty = h / 2 + (h * a("adj2", 62500, -500000, 500000)) / 100000;
  const dx = tx - w / 2;
  const dy = ty - h / 2;
  const vertical = Math.abs(dy) * w > Math.abs(dx) * h;
  const r = Math.max(0, Math.min(radius, Math.min(w, h) / 2));
  const side: "top" | "right" | "bottom" | "left" = vertical ? (dy < 0 ? "top" : "bottom") : dx < 0 ? "left" : "right";
  const xs = dx < 0 ? [(w * 2) / 12, (w * 5) / 12] : [(w * 7) / 12, (w * 10) / 12];
  const ys = dy < 0 ? [(h * 2) / 12, (h * 5) / 12] : [(h * 7) / 12, (h * 10) / 12];
  const tip = gPt(tx, ty);
  const arc = (x: number, y: number) => (r > 0 ? gArc(r, r, false, true, x, y) : `L${gPt(x, y)}`);
  return (
    `M${gPt(r, 0)}` +
    (side === "top" ? `L${gPt(xs[0], 0)}L${tip}L${gPt(xs[1], 0)}` : "") +
    `L${gPt(w - r, 0)}${arc(w, r)}` +
    (side === "right" ? `L${gPt(w, ys[0])}L${tip}L${gPt(w, ys[1])}` : "") +
    `L${gPt(w, h - r)}${arc(w - r, h)}` +
    (side === "bottom" ? `L${gPt(xs[1], h)}L${tip}L${gPt(xs[0], h)}` : "") +
    `L${gPt(r, h)}${arc(0, h - r)}` +
    (side === "left" ? `L${gPt(0, ys[1])}L${tip}L${gPt(0, ys[0])}` : "") +
    `L${gPt(0, r)}${arc(r, 0)}Z`
  );
}

/** 별 — 꼭짓점 n 개, 안쪽 반지름 = 조절값 / 50000(바깥 1). 위 꼭짓점부터. */
function starPath(w: number, h: number, n: number, inner: number): string {
  const pts: GeomPt[] = [];
  for (let i = 0; i < n * 2; i++) {
    const r = i % 2 === 0 ? 1 : inner;
    const t = -Math.PI / 2 + (i * Math.PI) / n;
    pts.push([w / 2 + (w / 2) * r * Math.cos(t), h / 2 + (h / 2) * r * Math.sin(t)]);
  }
  return gPoly(pts);
}

function star(n: number, def: number): PresetGeom {
  return (w, h, a) => ({ d: starPath(w, h, n, a("adj", def, 0, 50000) / 50000) });
}

/** spec 의 path w · h 좌표계(대개 21600)로 적힌 다각형을 상자에 늘린다. */
function scaledPoly(pts: GeomPt[], pw: number, ph: number, w: number, h: number): string {
  return gPoly(pts.map(([x, y]) => [(x * w) / pw, (y * h) / ph]));
}

function rightArrowPts(w: number, h: number, a: AdjRead, maxHeadPct: number): { pts: GeomPt[]; x1: number; y1: number; y2: number } {
  const ss = Math.min(w, h);
  const a1 = a("adj1", 50000, 0, 100000);
  const a2 = a("adj2", 50000, 0, (maxHeadPct * w) / ss);
  const x1 = w - (ss * a2) / 100000;
  const dy = (h * a1) / 200000;
  const y1 = h / 2 - dy;
  const y2 = h / 2 + dy;
  return { pts: [[0, y1], [x1, y1], [x1, 0], [w, h / 2], [x1, h], [x1, y2], [0, y2]], x1, y1, y2 };
}

function upArrowPts(w: number, h: number, a: AdjRead): GeomPt[] {
  const ss = Math.min(w, h);
  const a1 = a("adj1", 50000, 0, 100000);
  const a2 = a("adj2", 50000, 0, (100000 * h) / ss);
  const y1 = (ss * a2) / 100000;
  const dx = (w * a1) / 200000;
  return [[w / 2, 0], [w, y1], [w / 2 + dx, y1], [w / 2 + dx, h], [w / 2 - dx, h], [w / 2 - dx, y1], [0, y1]];
}

/** 세 개의 막대 + 바깥 원이 같은 방향으로 돌아야 nonzero 채우기에서 합쳐진다 — 다각형은 전부 시계 방향으로 만든다. */
function rectCw(x0: number, y0: number, x1: number, y1: number): string {
  return gPoly([[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
}

/** 두꺼운 선분(중심 c, 방향 각 φ, 반길이 len, 반두께 t)을 시계 방향 사각형으로. */
function thickBar(cx: number, cy: number, phi: number, len: number, t: number): string {
  const ux = Math.cos(phi);
  const uy = Math.sin(phi);
  const nx = -uy;
  const ny = ux;
  const p = (s: number, q: number): GeomPt => [cx + ux * s + nx * q, cy + uy * s + ny * q];
  return gPoly([p(-len, -t), p(len, -t), p(len, t), p(-len, t)]);
}

const PPTX_PRESETS: Record<string, PresetGeom> = {
  // ── 연결선(선만) — adj 는 상자 밖으로 돌아 나가는 연결선이 있어 0~100000 으로 자르지 않고 넉넉히만 막는다 ──
  straightConnector1: (w, h) => ({ d: gLine([[0, 0], [w, h]]), open: true }),
  bentConnector2: (w, h) => ({ d: gLine([[0, 0], [w, 0], [w, h]]), open: true }),
  bentConnector3: (w, h, a) => {
    const x1 = (w * a("adj1", 50000, -500000, 500000)) / 100000;
    return { d: gLine([[0, 0], [x1, 0], [x1, h], [w, h]]), open: true };
  },
  bentConnector4: (w, h, a) => {
    const x1 = (w * a("adj1", 50000, -500000, 500000)) / 100000;
    const y2 = (h * a("adj2", 50000, -500000, 500000)) / 100000;
    return { d: gLine([[0, 0], [x1, 0], [x1, y2], [w, y2], [w, h]]), open: true };
  },
  bentConnector5: (w, h, a) => {
    const x1 = (w * a("adj1", 50000, -500000, 500000)) / 100000;
    const y2 = (h * a("adj2", 50000, -500000, 500000)) / 100000;
    const x3 = (w * a("adj3", 50000, -500000, 500000)) / 100000;
    return { d: gLine([[0, 0], [x1, 0], [x1, y2], [x3, y2], [x3, h], [w, h]]), open: true };
  },
  curvedConnector2: (w, h) => ({ d: `M0 0C${gPt(w / 2, 0)} ${gPt(w, h / 2)} ${gPt(w, h)}`, open: true }),
  curvedConnector3: (w, h, a) => {
    const x2 = (w * a("adj1", 50000, -500000, 500000)) / 100000;
    const x1 = x2 / 2;
    const x3 = (w + x2) / 2;
    return {
      d: `M0 0C${gPt(x1, 0)} ${gPt(x2, h / 4)} ${gPt(x2, h / 2)}C${gPt(x2, (h * 3) / 4)} ${gPt(x3, h)} ${gPt(w, h)}`,
      open: true,
    };
  },
  curvedConnector4: (w, h, a) => {
    const x2 = (w * a("adj1", 50000, -500000, 500000)) / 100000;
    const y4 = (h * a("adj2", 50000, -500000, 500000)) / 100000;
    const x1 = x2 / 2;
    const x3 = (w + x2) / 2;
    const x4 = (x2 + x3) / 2;
    const x5 = (x3 + w) / 2;
    const y1 = y4 / 2;
    const y2 = y1 / 2;
    const y3 = (y1 + y4) / 2;
    const y5 = (h + y4) / 2;
    return {
      d: `M0 0C${gPt(x1, 0)} ${gPt(x2, y2)} ${gPt(x2, y1)}C${gPt(x2, y3)} ${gPt(x4, y4)} ${gPt(x3, y4)}C${gPt(x5, y4)} ${gPt(w, y5)} ${gPt(w, h)}`,
      open: true,
    };
  },
  curvedConnector5: (w, h, a) => {
    const x3 = (w * a("adj1", 50000, -500000, 500000)) / 100000;
    const y4 = (h * a("adj2", 50000, -500000, 500000)) / 100000;
    const x6 = (w * a("adj3", 50000, -500000, 500000)) / 100000;
    const x1 = (x3 + x6) / 2;
    const x2 = x3 / 2;
    const x4 = (x3 + x1) / 2;
    const x5 = (x6 + x1) / 2;
    const x7 = (x6 + w) / 2;
    const y1 = y4 / 2;
    const y2 = y1 / 2;
    const y3 = (y1 + y4) / 2;
    const y5 = (h + y4) / 2;
    const y6 = (y5 + y4) / 2;
    const y7 = (y5 + h) / 2;
    return {
      d:
        `M0 0C${gPt(x2, 0)} ${gPt(x3, y2)} ${gPt(x3, y1)}C${gPt(x3, y3)} ${gPt(x4, y4)} ${gPt(x1, y4)}` +
        `C${gPt(x5, y4)} ${gPt(x6, y6)} ${gPt(x6, y5)}C${gPt(x6, y7)} ${gPt(x7, h)} ${gPt(w, h)}`,
      open: true,
    };
  },

  // ── 말풍선 ──
  wedgeRectCallout: (w, h, a) => ({ d: wedgeRect(w, h, a, 0) }),
  wedgeRoundRectCallout: (w, h, a) => ({ d: wedgeRect(w, h, a, (Math.min(w, h) * a("adj3", 16667, 0, 50000)) / 100000) }),
  wedgeEllipseCallout: (w, h, a) => {
    const rx = w / 2;
    const ry = h / 2;
    const tx = rx + (w * a("adj1", -20833, -500000, 500000)) / 100000;
    const ty = ry + (h * a("adj2", 62500, -500000, 500000)) / 100000;
    // 꼬리 밑변 = 꼬리 쪽 방향 ±10°(타원 매개변수 각) — spec 의 밑변 폭과 눈으로 구별되지 않는다.
    const t = Math.atan2((ty - ry) / ry, (tx - rx) / rx);
    const d = Math.PI / 18;
    const p = (u: number): GeomPt => [rx + rx * Math.cos(u), ry + ry * Math.sin(u)];
    const b1 = p(t - d);
    const b2 = p(t + d);
    return { d: `M${gPt(...b2)}L${gPt(tx, ty)}L${gPt(...b1)}${gArc(rx, ry, true, false, ...b2)}Z` };
  },
  borderCallout1: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 112500, -38333], false) }),
  borderCallout2: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 18750, -16667, 112500, -46667], false) }),
  borderCallout3: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 18750, -16667, 100000, -16667, 112963, -8333], false) }),
  // callout1~3 근사: 테두리 없는 사각형인데 path 하나로는 사각형 선만 뺄 수 없어 border 와 같이 그린다.
  callout1: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 112500, -38333], false) }),
  callout2: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 18750, -16667, 112500, -46667], false) }),
  callout3: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 18750, -16667, 100000, -16667, 112963, -8333], false) }),
  accentCallout1: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 112500, -38333], true) }),
  accentCallout2: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 18750, -16667, 112500, -46667], true) }),
  accentCallout3: (w, h, a) => ({ d: calloutPath(w, h, a, [18750, -8333, 18750, -16667, 100000, -16667, 112963, -8333], true) }),

  // ── 모서리 꼴 · 상자 ──
  roundRect: (w, h, a) => {
    const r = (Math.min(w, h) * a("adj", 16667, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [r, r, r, r], ["round", "round", "round", "round"]) };
  },
  round1Rect: (w, h, a) => {
    const r = (Math.min(w, h) * a("adj", 16667, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [0, r, 0, 0], ["round", "round", "round", "round"]) };
  },
  round2SameRect: (w, h, a) => {
    const ss = Math.min(w, h);
    const t = (ss * a("adj1", 16667, 0, 50000)) / 100000;
    const b = (ss * a("adj2", 0, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [t, t, b, b], ["round", "round", "round", "round"]) };
  },
  round2DiagRect: (w, h, a) => {
    const ss = Math.min(w, h);
    const d1 = (ss * a("adj1", 16667, 0, 50000)) / 100000;
    const d2 = (ss * a("adj2", 0, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [d1, d2, d1, d2], ["round", "round", "round", "round"]) };
  },
  snip1Rect: (w, h, a) => {
    const r = (Math.min(w, h) * a("adj", 16667, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [0, r, 0, 0], ["snip", "snip", "snip", "snip"]) };
  },
  snip2SameRect: (w, h, a) => {
    const ss = Math.min(w, h);
    const t = (ss * a("adj1", 16667, 0, 50000)) / 100000;
    const b = (ss * a("adj2", 0, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [t, t, b, b], ["snip", "snip", "snip", "snip"]) };
  },
  snip2DiagRect: (w, h, a) => {
    const ss = Math.min(w, h);
    const d1 = (ss * a("adj1", 0, 0, 50000)) / 100000;
    const d2 = (ss * a("adj2", 16667, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [d1, d2, d1, d2], ["snip", "snip", "snip", "snip"]) };
  },
  snipRoundRect: (w, h, a) => {
    const ss = Math.min(w, h);
    const r = (ss * a("adj1", 16667, 0, 50000)) / 100000;
    const s = (ss * a("adj2", 16667, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [r, s, 0, 0], ["round", "snip", "round", "round"]) };
  },
  plaque: (w, h, a) => {
    const r = (Math.min(w, h) * a("adj", 16667, 0, 50000)) / 100000;
    return { d: cornerRect(w, h, [r, r, r, r], ["concave", "concave", "concave", "concave"]) };
  },
  foldedCorner: (w, h, a) => {
    const d = (Math.min(w, h) * a("adj", 16667, 0, 50000)) / 100000;
    const fold = d / 5;
    return {
      d: gPoly([[0, 0], [w, 0], [w, h - d], [w - d, h], [0, h]]) + gPoly([[w - d, h], [w - d + fold, h - d + fold], [w, h - d]]),
    };
  },
  // 근사: 네 면의 명암 없이 안쪽 사각형과 모서리 선만.
  bevel: (w, h, a) => {
    const i = (Math.min(w, h) * a("adj", 12500, 0, 50000)) / 100000;
    return {
      d:
        rectCw(0, 0, w, h) +
        rectCw(i, i, w - i, h - i) +
        gLine([[0, 0], [i, i]]) +
        gLine([[w, 0], [w - i, i]]) +
        gLine([[w, h], [w - i, h - i]]) +
        gLine([[0, h], [i, h - i]]),
    };
  },
  frame: (w, h, a) => {
    const i = (Math.min(w, h) * a("adj1", 12500, 0, 50000)) / 100000;
    // 안쪽 사각형을 반대로 돌려 nonzero 채우기에서 구멍으로 만든다.
    return { d: rectCw(0, 0, w, h) + gPoly([[i, i], [i, h - i], [w - i, h - i], [w - i, i]]) };
  },
  donut: (w, h, a) => {
    const dr = (Math.min(w, h) * a("adj", 25000, 0, 50000)) / 100000;
    return { d: ellipsePath(w / 2, h / 2, w / 2, h / 2) + ellipsePath(w / 2, h / 2, Math.max(0, w / 2 - dr), Math.max(0, h / 2 - dr), true) };
  },
  plus: (w, h, a) => {
    const x1 = (Math.min(w, h) * a("adj", 25000, 0, 50000)) / 100000;
    return {
      d: gPoly([[x1, 0], [w - x1, 0], [w - x1, x1], [w, x1], [w, h - x1], [w - x1, h - x1], [w - x1, h], [x1, h], [x1, h - x1], [0, h - x1], [0, x1], [x1, x1]]),
    };
  },
  can: (w, h, a) => {
    const ss = Math.min(w, h);
    const y1 = (ss * a("adj", 25000, 0, (50000 * h) / ss)) / 200000;
    const rx = w / 2;
    return {
      d:
        `M0 ${gNum(y1)}${gArc(rx, y1, false, true, w, y1)}L${gPt(w, h - y1)}${gArc(rx, y1, false, true, 0, h - y1)}Z` +
        `M0 ${gNum(y1)}${gArc(rx, y1, false, false, w, y1)}`,
    };
  },
  cube: (w, h, a) => {
    const d = (Math.min(w, h) * a("adj", 25000, 0, 100000)) / 100000;
    return {
      d: gPoly([[0, d], [w - d, d], [w - d, h], [0, h]]) + gPoly([[0, d], [d, 0], [w, 0], [w - d, d]]) + gPoly([[w - d, d], [w, 0], [w, h - d], [w - d, h]]),
    };
  },

  // ── 화살표 ──
  rightArrow: (w, h, a) => ({ d: gPoly(rightArrowPts(w, h, a, 100000).pts) }),
  leftArrow: (w, h, a) => ({ d: gPoly(rightArrowPts(w, h, a, 100000).pts.map(([x, y]) => [w - x, y])) }),
  upArrow: (w, h, a) => ({ d: gPoly(upArrowPts(w, h, a)) }),
  downArrow: (w, h, a) => ({ d: gPoly(upArrowPts(w, h, a).map(([x, y]) => [x, h - y])) }),
  leftRightArrow: (w, h, a) => {
    const ss = Math.min(w, h);
    const a1 = a("adj1", 50000, 0, 100000);
    const x1 = (ss * a("adj2", 50000, 0, (50000 * w) / ss)) / 100000;
    const dy = (h * a1) / 200000;
    const y1 = h / 2 - dy;
    const y2 = h / 2 + dy;
    return { d: gPoly([[0, h / 2], [x1, 0], [x1, y1], [w - x1, y1], [w - x1, 0], [w, h / 2], [w - x1, h], [w - x1, y2], [x1, y2], [x1, h]]) };
  },
  upDownArrow: (w, h, a) => {
    const ss = Math.min(w, h);
    const a1 = a("adj1", 50000, 0, 100000);
    const y1 = (ss * a("adj2", 50000, 0, (50000 * h) / ss)) / 100000;
    const dx = (w * a1) / 200000;
    const x1 = w / 2 - dx;
    const x2 = w / 2 + dx;
    return { d: gPoly([[w / 2, 0], [w, y1], [x2, y1], [x2, h - y1], [w, h - y1], [w / 2, h], [0, h - y1], [x1, h - y1], [x1, y1], [0, y1]]) };
  },
  bentArrow: (w, h, a) => {
    const ss = Math.min(w, h);
    const a2 = a("adj2", 25000, 0, 50000);
    const a1 = a("adj1", 25000, 0, a2 * 2);
    const a3 = a("adj3", 25000, 0, 50000);
    const th = (ss * a1) / 100000;
    const aw2 = (ss * a2) / 100000;
    const dh2 = aw2 - th / 2;
    const ah = (ss * a3) / 100000;
    const bs = Math.max(0, Math.min(w - ah, h - dh2));
    const bd = (ss * a("adj4", 43750, 0, (100000 * bs) / ss)) / 100000;
    const bd2 = Math.max(bd - th, 0);
    const x3 = th + bd2;
    const x4 = w - ah;
    const y3 = dh2 + th;
    const y4 = y3 + dh2;
    const y5 = dh2 + bd;
    return {
      d:
        `M0 ${gNum(h)}L${gPt(0, y5)}${ellipseArc(bd, y5, bd, bd, 180, 90)}` +
        `L${gPt(x4, dh2)}L${gPt(x4, 0)}L${gPt(w, aw2)}L${gPt(x4, y4)}L${gPt(x4, y3)}L${gPt(x3, y3)}` +
        `${ellipseArc(x3, y3 + bd2, bd2, bd2, 270, -90)}L${gPt(th, h)}Z`,
    };
  },
  notchedRightArrow: (w, h, a) => {
    const { pts, x1, y1 } = rightArrowPts(w, h, a, 100000);
    const notch = h > 0 ? ((h / 2 - y1) * (w - x1)) / (h / 2) : 0;
    return { d: gPoly([...pts, [notch, h / 2]]) };
  },
  // 근사: 줄무늬 두 개의 폭은 spec 비율(ss/32 · ss/16)을 따르고 머리 최대 길이 제한만 단순화했다.
  stripedRightArrow: (w, h, a) => {
    const ss = Math.min(w, h);
    const x4 = (ss * 5) / 32;
    const { pts, y1, y2 } = rightArrowPts(w - x4, h, a, 84375);
    return {
      d: rectCw(0, y1, ss / 32, y2) + rectCw(ss / 16, y1, ss / 8, y2) + gPoly(pts.map(([x, y]) => [x + x4, y])),
    };
  },
  chevron: (w, h, a) => {
    const ss = Math.min(w, h);
    const x1 = (ss * a("adj", 50000, 0, (100000 * w) / ss)) / 100000;
    return { d: gPoly([[0, 0], [w - x1, 0], [w, h / 2], [w - x1, h], [0, h], [x1, h / 2]]) };
  },
  homePlate: (w, h, a) => {
    const ss = Math.min(w, h);
    const dx = (ss * a("adj", 50000, 0, (100000 * w) / ss)) / 100000;
    return { d: gPoly([[0, 0], [w - dx, 0], [w, h / 2], [w - dx, h], [0, h]]) };
  },

  // ── 순서도 ──
  flowChartProcess: (w, h) => ({ d: rectCw(0, 0, w, h) }),
  flowChartAlternateProcess: (w, h) => {
    const r = Math.min(w, h) / 6;
    return { d: cornerRect(w, h, [r, r, r, r], ["round", "round", "round", "round"]) };
  },
  flowChartTerminator: (w, h) => {
    const rx = (w * 3475) / 21600;
    const ry = h / 2;
    return { d: `M${gPt(rx, 0)}L${gPt(w - rx, 0)}${gArc(rx, ry, false, true, w - rx, h)}L${gPt(rx, h)}${gArc(rx, ry, false, true, rx, 0)}Z` };
  },
  flowChartDocument: (w, h) => {
    const s = (x: number, y: number) => gPt((x * w) / 21600, (y * h) / 21600);
    return { d: `M0 0L${s(21600, 0)}L${s(21600, 17322)}C${s(10800, 17322)} ${s(10800, 23922)} ${s(0, 20172)}Z` };
  },
  flowChartInputOutput: (w, h) => ({ d: gPoly([[w / 5, 0], [w, 0], [(w * 4) / 5, h], [0, h]]) }),
  flowChartPredefinedProcess: (w, h) => ({ d: rectCw(0, 0, w, h) + gLine([[w / 8, 0], [w / 8, h]]) + gLine([[(w * 7) / 8, 0], [(w * 7) / 8, h]]) }),
  flowChartConnector: (w, h) => ({ d: ellipsePath(w / 2, h / 2, w / 2, h / 2) }),
  flowChartMagneticDisk: (w, h) => {
    const y1 = h / 6;
    const rx = w / 2;
    return {
      d:
        `M0 ${gNum(y1)}${gArc(rx, y1, false, true, w, y1)}L${gPt(w, h - y1)}${gArc(rx, y1, false, true, 0, h - y1)}Z` +
        `M0 ${gNum(y1)}${gArc(rx, y1, false, false, w, y1)}`,
    };
  },
  flowChartManualInput: (w, h) => ({ d: gPoly([[0, h / 5], [w, 0], [w, h], [0, h]]) }),
  flowChartPreparation: (w, h) => ({ d: scaledPoly([[0, 5], [2, 0], [8, 0], [10, 5], [8, 10], [2, 10]], 10, 10, w, h) }),
  flowChartMerge: (w, h) => ({ d: gPoly([[0, 0], [w, 0], [w / 2, h]]) }),
  flowChartExtract: (w, h) => ({ d: gPoly([[w / 2, 0], [w, h], [0, h]]) }),
  flowChartDelay: (w, h) => ({ d: `M0 0L${gPt(w / 2, 0)}${gArc(w / 2, h / 2, false, true, w / 2, h)}L${gPt(0, h)}Z` }),
  flowChartOffpageConnector: (w, h) => ({ d: scaledPoly([[0, 0], [10, 0], [10, 8], [5, 10], [0, 8]], 10, 10, w, h) }),

  // ── 원 · 호 ──
  pie: (w, h, a) => {
    const st = a("adj1", 0, -21600000, 21600000) / DEG;
    const en = a("adj2", 16200000, -21600000, 21600000) / DEG;
    let sw = (((en - st) % 360) + 360) % 360;
    if (sw === 0) sw = 360;
    const [cx, cy, rx, ry] = [w / 2, h / 2, w / 2, h / 2];
    if (sw >= 360) return { d: ellipsePath(cx, cy, rx, ry) };
    return { d: `M${gPt(cx, cy)}L${gPt(...ellipseAt(cx, cy, rx, ry, st))}${ellipseArc(cx, cy, rx, ry, st, sw)}Z` };
  },
  arc: (w, h, a) => {
    const st = a("adj1", 16200000, -21600000, 21600000) / DEG;
    const en = a("adj2", 0, -21600000, 21600000) / DEG;
    const sw = (((en - st) % 360) + 360) % 360 || 360;
    const [cx, cy, rx, ry] = [w / 2, h / 2, w / 2, h / 2];
    return { d: `M${gPt(...ellipseAt(cx, cy, rx, ry, st))}${ellipseArc(cx, cy, rx, ry, st, sw)}`, open: true };
  },
  blockArc: (w, h, a) => {
    const st = a("adj1", 10800000, -21600000, 21600000) / DEG;
    const en = a("adj2", 0, -21600000, 21600000) / DEG;
    const dr = (Math.min(w, h) * a("adj3", 25000, 0, 50000)) / 100000;
    const sw = (((en - st) % 360) + 360) % 360 || 360;
    const [cx, cy, rx, ry] = [w / 2, h / 2, w / 2, h / 2];
    const ix = Math.max(0, rx - dr);
    const iy = Math.max(0, ry - dr);
    return {
      d:
        `M${gPt(...ellipseAt(cx, cy, rx, ry, st))}${ellipseArc(cx, cy, rx, ry, st, sw)}` +
        `L${gPt(...ellipseAt(cx, cy, ix, iy, st + sw))}${ellipseArc(cx, cy, ix, iy, st + sw, -sw)}Z`,
    };
  },
  chord: (w, h, a) => {
    const st = a("adj1", 2700000, -21600000, 21600000) / DEG;
    const en = a("adj2", 16200000, -21600000, 21600000) / DEG;
    const sw = (((en - st) % 360) + 360) % 360 || 360;
    const [cx, cy, rx, ry] = [w / 2, h / 2, w / 2, h / 2];
    return { d: `M${gPt(...ellipseAt(cx, cy, rx, ry, st))}${ellipseArc(cx, cy, rx, ry, st, sw)}Z` };
  },
  teardrop: (w, h, a) => {
    const k = a("adj", 100000, 0, 200000) / 100000;
    const [rx, ry] = [w / 2, h / 2];
    return {
      d:
        `M0 ${gNum(ry)}${gArc(rx, ry, false, true, rx, 0)}L${gPt(rx + rx * k, ry - ry * k)}L${gPt(w, ry)}` +
        `${gArc(rx, ry, false, true, rx, h)}${gArc(rx, ry, false, true, 0, ry)}Z`,
    };
  },
  heart: (w, h) => {
    const hc = w / 2;
    const dx1 = (w * 49) / 48;
    const dx2 = (w * 10) / 48;
    const y1 = -h / 3;
    return {
      d: `M${gPt(hc, h / 4)}C${gPt(hc + dx2, y1)} ${gPt(hc + dx1, h / 4)} ${gPt(hc, h)}C${gPt(hc - dx1, h / 4)} ${gPt(hc - dx2, y1)} ${gPt(hc, h / 4)}Z`,
    };
  },
  // 근사: 타원 둘레에 볼록한 호 10개.
  cloud: (w, h) => {
    const n = 10;
    const pts: GeomPt[] = [];
    for (let i = 0; i < n; i++) {
      const t = (i * Math.PI * 2) / n;
      pts.push([w / 2 + w * 0.4 * Math.cos(t), h / 2 + h * 0.4 * Math.sin(t)]);
    }
    const r = Math.min(w, h) * 0.14;
    return { d: `M${gPt(...pts[0])}${pts.map((_, i) => gArc(r, r, false, true, ...pts[(i + 1) % n])).join("")}Z` };
  },
  moon: (w, h, a) => {
    const g = (Math.min(w, h) * a("adj", 50000, 0, 87500)) / 100000;
    const ry = h / 2;
    return { d: `M${gPt(w, 0)}${gArc(w, ry, false, false, w, h)}${gArc(Math.max(0, w - g), ry, false, true, w, 0)}Z` };
  },
  // 근사: 가운데 원 + 삼각 햇살 8개.
  sun: (w, h, a) => {
    const k = Math.max(0.2, Math.min(0.9, 1 - (2 * a("adj", 25000, 12500, 46875)) / 100000));
    const [cx, cy, rx, ry] = [w / 2, h / 2, w / 2, h / 2];
    let d = ellipsePath(cx, cy, rx * k * 0.85, ry * k * 0.85);
    for (let i = 0; i < 8; i++) {
      const t = (i * Math.PI) / 4;
      const p = (u: number, r: number): GeomPt => [cx + rx * r * Math.cos(u), cy + ry * r * Math.sin(u)];
      d += gPoly([p(t - 0.14, k), p(t, 1), p(t + 0.14, k)]);
    }
    return { d };
  },
  lightningBolt: (w, h) => ({
    d: scaledPoly(
      [[8472, 0], [12860, 6080], [11050, 6797], [16577, 12007], [14767, 12877], [21600, 21600], [10012, 14915], [12222, 13987], [5022, 9705], [7602, 8382], [0, 3890]],
      21600,
      21600,
      w,
      h,
    ),
  }),
  // 근사: 들쭉날쭉한 별(꼭짓점은 spec 근처의 값).
  irregularSeal1: (w, h) => ({
    d: scaledPoly(
      [[10800, 5800], [14522, 0], [14155, 5325], [18380, 4457], [16702, 7315], [21097, 8137], [17607, 10475], [21600, 13290], [16837, 12942],
        [18145, 18095], [14020, 14457], [13247, 19737], [10532, 14935], [8485, 21600], [7715, 15627], [4762, 17617], [5667, 13937], [135, 14587],
        [3722, 11775], [0, 8615], [4627, 7617], [370, 2295], [7312, 6320], [8352, 2295]],
      21600,
      21600,
      w,
      h,
    ),
  }),
  // 근사
  irregularSeal2: (w, h) => ({
    d: scaledPoly(
      [[11462, 4342], [14790, 0], [14525, 5777], [18007, 3172], [16380, 6532], [21600, 6645], [16985, 9402], [18270, 11290], [16380, 12310],
        [18877, 15632], [14640, 14350], [14942, 17370], [12180, 15935], [11612, 18842], [9872, 17370], [8700, 19712], [7527, 18125], [4917, 21600],
        [4805, 18240], [1285, 17825], [3330, 15370], [0, 12877], [3935, 11592], [1172, 8270], [5372, 7817], [4502, 3625], [8550, 6382], [9722, 1887]],
      21600,
      21600,
      w,
      h,
    ),
  }),
  star4: star(4, 12500),
  star6: star(6, 28868),
  star8: star(8, 38250),
  star10: star(10, 42533),
  star12: star(12, 37500),
  star16: star(16, 37500),
  star24: star(24, 37500),
  star32: star(32, 37500),

  // ── 수학 기호 ──
  mathPlus: (w, h, a) => {
    const t = (Math.min(w, h) * a("adj1", 23520, 0, 73490)) / 200000;
    const dx1 = (w * 73490) / 200000;
    const dy1 = (h * 73490) / 200000;
    const [cx, cy] = [w / 2, h / 2];
    return {
      d: gPoly([
        [cx - t, cy - dy1], [cx + t, cy - dy1], [cx + t, cy - t], [cx + dx1, cy - t], [cx + dx1, cy + t], [cx + t, cy + t],
        [cx + t, cy + dy1], [cx - t, cy + dy1], [cx - t, cy + t], [cx - dx1, cy + t], [cx - dx1, cy - t], [cx - t, cy - t],
      ]),
    };
  },
  mathMinus: (w, h, a) => {
    const dy = (h * a("adj1", 23520, 0, 100000)) / 200000;
    const dx = (w * 73490) / 200000;
    return { d: rectCw(w / 2 - dx, h / 2 - dy, w / 2 + dx, h / 2 + dy) };
  },
  // 근사: 상자 대각선 방향의 두꺼운 선 둘(nonzero 로 합쳐진다).
  mathMultiply: (w, h, a) => {
    const t = (Math.min(w, h) * a("adj1", 23520, 0, 51965)) / 200000;
    const th = Math.atan2(h, w);
    const s = Math.sin(th);
    const c = Math.cos(th);
    const len = Math.max(0, 0.9 * Math.min((w / 2 - t * s) / c, (h / 2 - t * c) / s));
    return { d: thickBar(w / 2, h / 2, th, len, t) + thickBar(w / 2, h / 2, -th, len, t) };
  },
  mathDivide: (w, h, a) => {
    const a1 = a("adj1", 23520, 1000, 36745);
    const dy1 = (h * a1) / 200000;
    const gap = (h * a("adj2", 5880, 0, 36745)) / 100000;
    const room = Math.max(0, (h / 2 - dy1 - gap) / 2);
    const rad = Math.min((Math.min(w, h) * a("adj3", 11760, 1000, 36745)) / 100000, room);
    const dx = (w * 73490) / 200000;
    const [cx, cy] = [w / 2, h / 2];
    return {
      d:
        rectCw(cx - dx, cy - dy1, cx + dx, cy + dy1) +
        ellipsePath(cx, cy - dy1 - gap - rad, rad, rad) +
        ellipsePath(cx, cy + dy1 + gap + rad, rad, rad),
    };
  },
  mathEqual: (w, h, a) => {
    const a1 = a("adj1", 23520, 0, 36745);
    const a2 = a("adj2", 11760, 0, 100000 - a1 * 2);
    const dy1 = (h * a1) / 100000;
    const dy2 = (h * a2) / 200000;
    const dx = (w * 73490) / 200000;
    const [cx, cy] = [w / 2, h / 2];
    return { d: rectCw(cx - dx, cy - dy2 - dy1, cx + dx, cy - dy2) + rectCw(cx - dx, cy + dy2, cx + dx, cy + dy2 + dy1) };
  },
  // 근사: 등호 + 비스듬한 막대(각도는 adj2).
  mathNotEqual: (w, h, a) => {
    const a1 = a("adj1", 23520, 0, 50000);
    const phi = (a("adj2", 6600000, 4200000, 6600000) / DEG) * (Math.PI / 180);
    const a3 = a("adj3", 11760, 0, 100000 - a1 * 2);
    const dy1 = (h * a1) / 100000;
    const dy2 = (h * a3) / 200000;
    const dx = (w * 73490) / 200000;
    const t = dy1 / 2;
    const [cx, cy] = [w / 2, h / 2];
    const sx = Math.abs(Math.cos(phi));
    const sy = Math.abs(Math.sin(phi));
    const len = Math.max(0, 0.95 * Math.min(sx > 1e-9 ? (w / 2 - t * sy) / sx : Infinity, sy > 1e-9 ? (h / 2 - t * sx) / sy : Infinity));
    return {
      d:
        rectCw(cx - dx, cy - dy2 - dy1, cx + dx, cy - dy2) +
        rectCw(cx - dx, cy + dy2, cx + dx, cy + dy2 + dy1) +
        thickBar(cx, cy, phi, Number.isFinite(len) ? len : 0, t),
    };
  },

  // ── 괄호 ──
  leftBracket: (w, h, a) => {
    const y1 = (Math.min(w, h) * a("adj", 8333, 0, (50000 * h) / Math.min(w, h))) / 100000;
    return { d: `M${gPt(w, h)}${gArc(w, y1, false, true, 0, h - y1)}L${gPt(0, y1)}${gArc(w, y1, false, true, w, 0)}`, open: true };
  },
  rightBracket: (w, h, a) => {
    const y1 = (Math.min(w, h) * a("adj", 8333, 0, (50000 * h) / Math.min(w, h))) / 100000;
    return { d: `M0 0${gArc(w, y1, false, true, w, y1)}L${gPt(w, h - y1)}${gArc(w, y1, false, true, 0, h)}`, open: true };
  },
  leftBrace: (w, h, a) => {
    const y3 = (h * a("adj2", 50000, 0, 100000)) / 100000;
    const y1 = Math.min((Math.min(w, h) * a("adj1", 8333, 0, 100000)) / 100000, Math.min(y3, h - y3) / 2);
    const rx = w / 2;
    return {
      d:
        `M${gPt(w, h)}${gArc(rx, y1, false, true, rx, h - y1)}L${gPt(rx, y3 + y1)}${gArc(rx, y1, false, false, 0, y3)}` +
        `${gArc(rx, y1, false, false, rx, y3 - y1)}L${gPt(rx, y1)}${gArc(rx, y1, false, true, w, 0)}`,
      open: true,
    };
  },
  rightBrace: (w, h, a) => {
    const y3 = (h * a("adj2", 50000, 0, 100000)) / 100000;
    const y1 = Math.min((Math.min(w, h) * a("adj1", 8333, 0, 100000)) / 100000, Math.min(y3, h - y3) / 2);
    const rx = w / 2;
    return {
      d:
        `M0 0${gArc(rx, y1, false, true, rx, y1)}L${gPt(rx, y3 - y1)}${gArc(rx, y1, false, false, w, y3)}` +
        `${gArc(rx, y1, false, false, rx, y3 + y1)}L${gPt(rx, h - y1)}${gArc(rx, y1, false, true, 0, h)}`,
      open: true,
    };
  },
  bracketPair: (w, h, a) => {
    const r = (Math.min(w, h) * a("adj", 16667, 0, 50000)) / 100000;
    return {
      d:
        `M${gPt(r, h)}${gArc(r, r, false, true, 0, h - r)}L${gPt(0, r)}${gArc(r, r, false, true, r, 0)}` +
        `M${gPt(w - r, 0)}${gArc(r, r, false, true, w, r)}L${gPt(w, h - r)}${gArc(r, r, false, true, w - r, h)}`,
      open: true,
    };
  },
  bracePair: (w, h, a) => {
    const r = Math.min((Math.min(w, h) * a("adj", 8333, 0, 25000)) / 100000, h / 4);
    const cy = h / 2;
    return {
      d:
        `M${gPt(r * 2, h)}${gArc(r, r, false, true, r, h - r)}L${gPt(r, cy + r)}${gArc(r, r, false, false, 0, cy)}` +
        `${gArc(r, r, false, false, r, cy - r)}L${gPt(r, r)}${gArc(r, r, false, true, r * 2, 0)}` +
        `M${gPt(w - r * 2, 0)}${gArc(r, r, false, true, w - r, r)}L${gPt(w - r, cy - r)}${gArc(r, r, false, false, w, cy)}` +
        `${gArc(r, r, false, false, w - r, cy + r)}L${gPt(w - r, h - r)}${gArc(r, r, false, true, w - r * 2, h)}`,
      open: true,
    };
  },

  // ── 그 밖 ──
  // 근사: 고리 + 왼쪽 위 → 오른쪽 아래 빗금(안쪽 원 위의 네 점).
  noSmoking: (w, h, a) => {
    const dr = (Math.min(w, h) * a("adj", 18750, 0, 50000)) / 100000;
    const [cx, cy] = [w / 2, h / 2];
    const ix = Math.max(0, w / 2 - dr);
    const iy = Math.max(0, h / 2 - dr);
    const avg = (ix + iy) / 2;
    const delta = avg > 0 ? Math.asin(Math.min(1, dr / 2 / avg)) : 0;
    const p = (u: number): GeomPt => [cx + ix * Math.cos(u), cy + iy * Math.sin(u)];
    const q = Math.PI / 4;
    return {
      d:
        ellipsePath(cx, cy, w / 2, h / 2) +
        ellipsePath(cx, cy, ix, iy, true) +
        gPoly([p(q - delta), p(q + delta), p(q + Math.PI - delta), p(q + Math.PI + delta)]),
    };
  },
  smileyFace: (w, h) => ({ d: ellipsePath(w / 2, h / 2, w / 2, h / 2) }),
  octagon: (w, h, a) => {
    const x1 = (Math.min(w, h) * a("adj", 29289, 0, 50000)) / 100000;
    return { d: gPoly([[x1, 0], [w - x1, 0], [w, x1], [w, h - x1], [w - x1, h], [x1, h], [0, h - x1], [0, x1]]) };
  },
  parallelogram: (w, h, a) => {
    const ss = Math.min(w, h);
    const x2 = (ss * a("adj", 25000, 0, (100000 * w) / ss)) / 100000;
    return { d: gPoly([[x2, 0], [w, 0], [w - x2, h], [0, h]]) };
  },
  trapezoid: (w, h, a) => {
    const ss = Math.min(w, h);
    const x2 = (ss * a("adj", 25000, 0, (50000 * w) / ss)) / 100000;
    return { d: gPoly([[0, h], [x2, 0], [w - x2, 0], [w, h]]) };
  },
  hexagon: (w, h, a) => {
    const ss = Math.min(w, h);
    const x1 = (ss * a("adj", 25000, 0, (50000 * w) / ss)) / 100000;
    return { d: gPoly([[0, h / 2], [x1, 0], [w - x1, 0], [w, h / 2], [w - x1, h], [x1, h]]) };
  },
};

/** 이 파일이 그리는 꼴 이름 — 테스트가 전부 돌며 path 가 상자 안에 있는지 본다. */
export const PPTX_PRESET_GEOMETRY_NAMES: readonly string[] = Object.keys(PPTX_PRESETS);

const PPTX_CONNECTOR_NAME = /^(straight|bent|curved)Connector\d$/;

/**
 * prstGeom 이름 + 상자 크기(px) + 조절값 → SVG path. `open` 이면 선만 그리는 꼴(채우지 않는다). 모르는 이름은 null.
 * 조절값은 `a:avLst` 의 `gd` 이름 → 값 그대로(대개 1/100000 비율, 각도는 1/60000 도). 없으면 PowerPoint 기본값, 범위 밖은 자른다.
 */
export function pptxPresetGeometry(geom: string, w: number, h: number, adj?: Record<string, number>): { d: string; open?: boolean } | null {
  // in 대신 hasOwnProperty — 문서가 준 이름이 "constructor" 같은 프로토타입 키여도 함수로 오인하지 않게.
  if (!Object.prototype.hasOwnProperty.call(PPTX_PRESETS, geom)) return null;
  if (!Number.isFinite(w) || !Number.isFinite(h) || w < 0 || h < 0) return null;
  // 가로 · 세로 직선 연결선은 상자 한쪽이 0 이다. 그 밖의 꼴은 상자가 비면 그릴 것이 없다(ss = 0 으로 나누게 된다).
  if ((w === 0 || h === 0) && !PPTX_CONNECTOR_NAME.test(geom)) return null;
  const read: AdjRead = (name, def, lo, hi) => {
    const v = adj?.[name];
    const n = typeof v === "number" && Number.isFinite(v) ? v : def;
    return Math.min(Math.max(lo, hi), Math.max(lo, n));
  };
  return PPTX_PRESETS[geom](w, h, read);
}
