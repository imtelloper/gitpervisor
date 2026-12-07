// 메모 검색어 일치 위치 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import { findMemoSearchHits } from "../../src/lib/memo-search-hits.ts";

test("여러 일치를 앞에서부터 전부", () => {
  assert.deepEqual(findMemoSearchHits("foo bar foo", "foo"), [
    { from: 0, to: 3 },
    { from: 8, to: 11 },
  ]);
});

test("대소문자 무시 — 검색어 앞뒤 공백은 버린다", () => {
  assert.deepEqual(findMemoSearchHits("Todo TODO todo", "  tOdO "), [
    { from: 0, to: 4 },
    { from: 5, to: 9 },
    { from: 10, to: 14 },
  ]);
});

test("한글", () => {
  const text = "회의록: 회의 일정, 다음 회의";
  const hits = findMemoSearchHits(text, "회의");
  assert.equal(hits.length, 3);
  for (const h of hits) assert.equal(text.slice(h.from, h.to), "회의");
});

test("빈 검색어·공백뿐인 검색어는 일치 없음", () => {
  assert.deepEqual(findMemoSearchHits("abc", ""), []);
  assert.deepEqual(findMemoSearchHits("a b c", "   "), []);
});

test("겹치지 않게 — aaaa 에서 aa 는 둘", () => {
  assert.deepEqual(findMemoSearchHits("aaaa", "aa"), [
    { from: 0, to: 2 },
    { from: 2, to: 4 },
  ]);
  assert.deepEqual(findMemoSearchHits("aaa", "aa"), [{ from: 0, to: 2 }]);
});

test("소문자로 바꾸면 길이가 달라지는 글자 — 오프셋이 문서 안에 있고 원문과 맞는다", () => {
  const text = "İstanbul abc İstanbul ABC abc";
  assert.notEqual(text.toLowerCase().length, text.length); // 전제: İ 는 소문자가 두 글자
  const hits = findMemoSearchHits(text, "abc");
  assert.ok(hits.length > 0);
  for (const h of hits) {
    assert.ok(h.from >= 0 && h.to <= text.length);
    assert.equal(text.slice(h.from, h.to), "abc");
  }
  // 검색어 쪽에 그런 글자가 있어도 원문 그대로의 일치는 찾는다.
  for (const h of findMemoSearchHits(text, "İstanbul")) {
    assert.equal(text.slice(h.from, h.to), "İstanbul");
  }
});
