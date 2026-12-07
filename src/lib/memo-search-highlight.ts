// 메모 편집기의 검색어 강조 — 메모 패널 검색칸의 글자가 본문 어디에 있는지 배경색으로 보인다.
// 장식일 뿐이라 문서는 건드리지 않는다. 색은 styles.css 의 `.cm-memo-search-hit`(MD 렌더 뷰의 ::highlight 와 같은 값).

import { StateEffect, StateField, type Extension } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView } from "@codemirror/view";

import { findMemoSearchHits } from "./memo-search-hits";

const setMemoSearchQuery = StateEffect.define<string>();

const memoSearchHitMark = Decoration.mark({ class: "cm-memo-search-hit" });

interface MemoSearchState {
  query: string;
  deco: DecorationSet;
}

function buildMemoSearchDecorations(text: string, query: string): DecorationSet {
  const hits = findMemoSearchHits(text, query);
  return hits.length === 0
    ? Decoration.none
    : Decoration.set(hits.map((h) => memoSearchHitMark.range(h.from, h.to)));
}

// ponytail: 편집할 때마다 문서 전체를 다시 훑는다(memo-live-preview 와 같은 한계) — 메모가 수백 KB 가 되면
// 보이는 범위만 훑는 ViewPlugin 으로 바꾼다.
const memoSearchField = StateField.define<MemoSearchState>({
  create: () => ({ query: "", deco: Decoration.none }),
  update(value, tr) {
    let query = value.query;
    for (const e of tr.effects) if (e.is(setMemoSearchQuery)) query = e.value;
    if (query === value.query && !tr.docChanged) return value;
    return { query, deco: buildMemoSearchDecorations(tr.state.doc.toString(), query) };
  },
  provide: (field) => EditorView.decorations.from(field, (v) => v.deco),
});

/** 편집기 확장 — `initialQuery` 는 마운트 때의 검색어. 이후 변경은 `setMemoEditorSearchQuery`. */
export function memoSearchHighlight(initialQuery: string): Extension {
  return memoSearchField.init((state) => {
    const query = initialQuery.trim();
    return { query, deco: buildMemoSearchDecorations(state.doc.toString(), query) };
  });
}

/** 첫 일치가 보이게 스크롤한다. 일치가 없으면 아무것도 안 한다. */
export function scrollToFirstMemoSearchHit(view: EditorView) {
  const first = view.state.field(memoSearchField).deco.iter();
  if (first.value) view.dispatch({ effects: EditorView.scrollIntoView(first.from, { y: "center" }) });
}

/** 검색어를 바꾸고 첫 일치로 스크롤한다. 같은 검색어(앞뒤 공백 무시)면 아무것도 안 한다. */
export function setMemoEditorSearchQuery(view: EditorView, query: string) {
  const q = query.trim();
  if (view.state.field(memoSearchField).query === q) return;
  view.dispatch({ effects: setMemoSearchQuery.of(q) });
  scrollToFirstMemoSearchHit(view);
}
