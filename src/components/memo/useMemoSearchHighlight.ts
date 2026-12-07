import { useEffect } from "react";

import { findMemoSearchHits } from "../../lib/memo-search-hits";

const MEMO_SEARCH_HIGHLIGHT_NAME = "gpv-memo-search";

/**
 * MD 렌더 뷰에서 검색어 일치를 칠한다 — 렌더된 마크다운 DOM 은 React 가 가진 것이라 손대지 않고 CSS Custom
 * Highlight 로 덮는다. 색은 styles.css 의 `::highlight(gpv-memo-search)`.
 */
export function useMemoSearchHighlight(root: HTMLElement | null, query: string, text: string) {
  useEffect(() => {
    // 옛 WebKitGTK(배포판 리눅스 웹뷰)에는 CSS Custom Highlight API 가 없다 — 강조 없이 둔다.
    if (!("highlights" in CSS)) return;
    if (!root || !query.trim()) return;
    const ranges: Range[] = [];
    // ponytail: 텍스트 노드 하나 안의 일치만 잡는다 — 굵게·링크 등으로 노드가 갈린 일치는 놓친다. 필요해지면
    // 노드들의 글자를 이어 붙인 오프셋 지도에서 찾고 Range 를 노드 경계에 걸쳐 만든다.
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      for (const hit of findMemoSearchHits(node.textContent ?? "", query)) {
        const range = document.createRange();
        range.setStart(node, hit.from);
        range.setEnd(node, hit.to);
        ranges.push(range);
      }
    }
    if (ranges.length === 0) return;
    // 이름 하나를 창 전체가 나눠 쓴다(메모 패널이 한 창에 둘 뜰 수 있다) — 통째로 set/delete 하지 않고 내 Range 만 넣고 뺀다.
    let highlight = CSS.highlights.get(MEMO_SEARCH_HIGHLIGHT_NAME);
    if (!highlight) {
      highlight = new Highlight();
      CSS.highlights.set(MEMO_SEARCH_HIGHLIGHT_NAME, highlight);
    }
    const shared = highlight;
    for (const range of ranges) shared.add(range);
    return () => {
      for (const range of ranges) shared.delete(range);
    };
    // text: 같은 컨테이너에 본문만 바뀌어 다시 렌더되면 옛 Range 가 사라진 노드를 가리킨다.
  }, [root, query, text]);
}
