// Office 보기의 찾기 · 확대 계산 — 순수 함수(DOCS/office-viewer-design.md「⑤ 보기 보완 › 찾기 · 확대」).
// React 값·tauri·i18n import 금지: `node --test`(tests/unit/office-find.test.ts)가 이 파일을 그대로 실행한다.

export interface OfficeFindHit {
  from: number;
  to: number;
}

/** `text` 안의 `query`(앞뒤 공백 제거) 일치 전부 — 대소문자 무시, 앞에서부터 겹치지 않게. */
export function officeFindHits(text: string, query: string): OfficeFindHit[] {
  const q = query.trim();
  if (!q) return [];
  let hay = text.toLowerCase();
  let needle = q.toLowerCase();
  // 소문자로 바꾸면 길이가 달라지는 글자(`İ`)가 있으면 오프셋이 원문과 어긋난다 — 그때만 대소문자를 구분해 찾는다.
  if (hay.length !== text.length || needle.length !== q.length) {
    hay = text;
    needle = q;
  }
  const hits: OfficeFindHit[] = [];
  for (let at = hay.indexOf(needle); at !== -1; at = hay.indexOf(needle, at + needle.length)) hits.push({ from: at, to: at + needle.length });
  return hits;
}

export interface OfficeFindSegmentHit {
  startSeg: number;
  startOff: number;
  endSeg: number;
  /** endSeg 안의 끝(그 글자 다음) 오프셋 */
  endOff: number;
}

/**
 * 글자 조각(DOM 텍스트 노드) 여러 개를 이어 붙여 찾는다 — 굵게 · 색 바뀜으로 run 이 갈린 낱말도 걸린다.
 * null 은 문단 경계다: 줄바꿈으로 이어 붙이므로(찾기 칸은 한 줄이라 검색어에 줄바꿈이 없다) 두 문단에 걸친 일치는 생기지 않는다.
 */
export function officeFindSegmentHits(segments: (string | null)[], query: string): OfficeFindSegmentHit[] {
  const starts: number[] = [];
  let total = 0;
  const parts = segments.map((s) => s ?? "\n");
  for (const p of parts) {
    starts.push(total);
    total += p.length;
  }
  // 글자 위치 pos 를 담은 조각 — 빈 조각은 건너뛴다(위치가 같은 앞 조각이 비어 있을 수 있다).
  const locate = (pos: number) => {
    let lo = 0;
    let hi = parts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (starts[mid] <= pos) lo = mid;
      else hi = mid - 1;
    }
    while (lo < parts.length - 1 && pos >= starts[lo] + parts[lo].length) lo++;
    return lo;
  };
  return officeFindHits(parts.join(""), query).map((h) => {
    const startSeg = locate(h.from);
    const endSeg = locate(h.to - 1);
    return { startSeg, startOff: h.from - starts[startSeg], endSeg, endOff: h.to - starts[endSeg] };
  });
}

/** 다음(1) · 이전(-1) 결과 — 끝에서 처음으로 돈다. 결과가 없으면 -1, 아직 고른 게 없으면 첫(마지막) 결과. */
export function officeFindStep(current: number, total: number, dir: 1 | -1): number {
  if (total <= 0) return -1;
  if (current < 0 || current >= total) return dir > 0 ? 0 : total - 1;
  return (current + dir + total) % total;
}

/** "3 / 17" 의 3 — 결과가 바뀌었을 때 옛 번호가 범위를 넘으면 처음으로. */
export function officeFindClamp(current: number, total: number): number {
  if (total <= 0) return -1;
  return current >= 0 && current < total ? current : 0;
}

export const OFFICE_ZOOM_MIN = 25;
export const OFFICE_ZOOM_MAX = 400;

export function officeZoomClamp(pct: number): number {
  if (!Number.isFinite(pct)) return 100;
  return Math.min(OFFICE_ZOOM_MAX, Math.max(OFFICE_ZOOM_MIN, pct));
}

/** 10%p 단계 — 사이 값(105%)은 다음 10 의 배수로 맞춘다(105 → + 110, − 100). */
export function officeZoomStep(pct: number, dir: 1 | -1): number {
  const p = officeZoomClamp(pct);
  const next = dir > 0 ? Math.floor(p / 10 + 1e-9) * 10 + 10 : Math.ceil(p / 10 - 1e-9) * 10 - 10;
  return officeZoomClamp(next);
}
