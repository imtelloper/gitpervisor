// Office 찾기 표시 — 그려진 DOM 글자에서 찾아 CSS Custom Highlight 로 칠한다(DOCS/office-viewer-design.md「⑤ › 찾기 · 확대」).
// 문서 DOM 은 React 가 가진 것이라 손대지 않고 Range 로 덮는다. 색은 styles.css 의 `::highlight(gpv-office-find)` ·
// `::highlight(gpv-office-find-current)`. 찾는 계산은 lib/office-find.ts.

import { useEffect, useState } from "react";

import { officeFindSegmentHits } from "../../lib/office-find";

const OFFICE_FIND_HIGHLIGHT = "gpv-office-find";
const OFFICE_FIND_HIGHLIGHT_CURRENT = "gpv-office-find-current";
// 이 요소가 바뀌면 문단이 바뀐 것으로 본다 — 두 문단에 걸친 일치를 막는다.
const OFFICE_FIND_BLOCK = "p,li,td,th,h1,h2,h3,h4,h5,h6,div";
// 찾지 않는 글자 — 차트(SVG) 안 글자, 슬라이드 번호 · 글머리 기호 · 자리 표시 상자처럼 문서 글이 아닌 것(`data-office-find-skip`).
// pptx 는 모델에서 센 k 번째 결과를 DOM 의 k 번째 일치로 표시하므로 모델에 없는 글자는 반드시 빼야 순서가 맞는다.
const OFFICE_FIND_SKIP = "svg,[data-office-find-skip]";

/** root 안의 텍스트 노드 → 일치 Range 들. root 가 없거나 검색어가 비면 []. */
export function officeFindDomRanges(root: HTMLElement | null, query: string): Range[] {
  if (!root || !query.trim()) return [];
  const nodes: (Text | null)[] = [];
  let block: Element | null = null;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const text = n as Text; // SHOW_TEXT 라 Text 만 온다
    if (text.parentElement?.closest(OFFICE_FIND_SKIP)) continue;
    const b = text.parentElement?.closest(OFFICE_FIND_BLOCK) ?? null;
    if (nodes.length > 0 && b !== block) nodes.push(null);
    block = b;
    nodes.push(text);
  }
  return officeFindSegmentHits(
    nodes.map((n) => (n ? n.data : null)),
    query,
  ).flatMap((h) => {
    const start = nodes[h.startSeg];
    const end = nodes[h.endSeg];
    if (!start || !end) return [];
    const range = document.createRange();
    range.setStart(start, h.startOff);
    range.setEnd(end, h.endOff);
    return [range];
  });
}

function officeSharedHighlight(name: string): Highlight {
  let hl = CSS.highlights.get(name);
  if (!hl) {
    hl = new Highlight();
    CSS.highlights.set(name, hl);
  }
  return hl;
}

/**
 * ranges 전부 + current 를 다른 색으로 칠하고 current 로 스크롤한다. Custom Highlight 가 없는 웹뷰(옛 WebKitGTK)에서는
 * current 만 선택 영역으로 보인다.
 */
export function useOfficeFindPaint(ranges: Range[], current: number) {
  useEffect(() => {
    const cur = current >= 0 ? ranges[current] : undefined;
    cur?.startContainer.parentElement?.scrollIntoView({ block: "center", inline: "nearest" });
    if (!("highlights" in CSS)) {
      if (!cur) return;
      const sel = window.getSelection();
      sel?.removeAllRanges();
      sel?.addRange(cur);
      return () => sel?.removeAllRanges();
    }
    // 이름 하나를 창 전체가 나눠 쓴다(같은 창에 Office 뷰어가 둘 뜰 수 있다) — 통째로 지우지 않고 내 Range 만 넣고 뺀다.
    const all = officeSharedHighlight(OFFICE_FIND_HIGHLIGHT);
    const now = officeSharedHighlight(OFFICE_FIND_HIGHLIGHT_CURRENT);
    now.priority = 1;
    for (const r of ranges) if (r !== cur) all.add(r);
    if (cur) now.add(cur);
    return () => {
      for (const r of ranges) all.delete(r);
      if (cur) now.delete(cur);
    };
  }, [ranges, current]);
}

/** root 안의 일치 Range — 검색어 · 다시 그림(version)마다 다시 찾는다. 칠하기는 useOfficeFindPaint. */
export function useOfficeFindRanges(root: HTMLElement | null, query: string, version: unknown): Range[] {
  const [ranges, setRanges] = useState<Range[]>([]);
  useEffect(() => {
    setRanges(officeFindDomRanges(root, query));
    // version: 같은 root 에 문서만 다시 그려지면 옛 Range 가 사라진 노드를 가리킨다.
  }, [root, query, version]);
  return ranges;
}
