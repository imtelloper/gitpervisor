// 메모 본문에서 검색어가 걸린 자리 — 편집기 장식(memo-search-highlight.ts)과 MD 렌더 뷰의 강조가 같이 쓴다.
// React·CodeMirror 를 import 하지 않는다: `node --test` 가 이 파일을 그대로 실행한다.

export interface MemoSearchHit {
  from: number;
  to: number;
}

/** `text` 안의 `query`(앞뒤 공백 제거) 일치 전부 — 대소문자 무시, 앞에서부터 겹치지 않게. */
export function findMemoSearchHits(text: string, query: string): MemoSearchHit[] {
  const q = query.trim();
  if (!q) return [];
  let hay = text.toLowerCase();
  let needle = q.toLowerCase();
  // ponytail: 소문자로 바꾸면 길이가 달라지는 글자(`İ` → `i̇`)가 있으면 오프셋이 원문과 어긋난다 — 그때는
  // 대소문자 구분 검색으로 물러난다. 그런 글자가 흔해지면 글자 단위로 접어 원문 오프셋을 같이 들고 다닌다.
  if (hay.length !== text.length || needle.length !== q.length) {
    hay = text;
    needle = q;
  }
  const hits: MemoSearchHit[] = [];
  for (let at = hay.indexOf(needle); at !== -1; at = hay.indexOf(needle, at + needle.length)) {
    hits.push({ from: at, to: at + needle.length });
  }
  return hits;
}
