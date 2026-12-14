// 스퀘어리파이드 트리맵 배치 — 디스크 트리맵(DiskTreemap)과 코드 지도(CodeMapTreemap)가 같이 쓴다.

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** 크기 내림차순 values를 rect 안에 배치 — 표준 squarified(행 worst aspect ratio 최소화). */
export function squarify(values: number[], rect: Rect): Rect[] {
  const out: Rect[] = new Array(values.length);
  const total = values.reduce((a, b) => a + b, 0);
  if (total <= 0 || rect.w <= 0 || rect.h <= 0) {
    return values.map(() => ({ x: rect.x, y: rect.y, w: 0, h: 0 }));
  }
  const scale = (rect.w * rect.h) / total;
  let { x, y, w, h } = rect;
  let i = 0;
  while (i < values.length && w > 0 && h > 0) {
    const side = Math.min(w, h);
    // 짧은 변을 따라 행을 쌓는다 — 항목을 추가했을 때 worst 비율이 나빠지기 직전까지.
    let rowSum = 0;
    let rowMin = Infinity;
    let rowMax = 0;
    let j = i;
    let prevWorst = Infinity;
    while (j < values.length) {
      const a = Math.max(values[j] * scale, 1e-6);
      const s = rowSum + a;
      const mn = Math.min(rowMin, a);
      const mx = Math.max(rowMax, a);
      const worst = Math.max(
        (side * side * mx) / (s * s),
        (s * s) / (side * side * mn),
      );
      if (worst > prevWorst) break;
      prevWorst = worst;
      rowSum = s;
      rowMin = mn;
      rowMax = mx;
      j++;
    }
    const thickness = rowSum / side;
    let off = 0;
    for (let k = i; k < j; k++) {
      const len = (Math.max(values[k] * scale, 1e-6) / rowSum) * side;
      out[k] =
        w >= h
          ? { x, y: y + off, w: thickness, h: len } // 왼쪽 세로 행
          : { x: x + off, y, w: len, h: thickness }; // 위쪽 가로 행
      off += len;
    }
    if (w >= h) {
      x += thickness;
      w -= thickness;
    } else {
      y += thickness;
      h -= thickness;
    }
    i = j;
  }
  // 배치 못 한 잔여(면적 0 수렴)는 크기 0으로.
  for (let k = i; k < values.length; k++) out[k] = { x, y, w: 0, h: 0 };
  return out;
}
