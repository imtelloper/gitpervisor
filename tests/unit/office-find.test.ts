// Office 찾기 · 확대 계산 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  officeFindClamp,
  officeFindHits,
  officeFindSegmentHits,
  officeFindStep,
  officeZoomClamp,
  officeZoomStep,
} from "../../src/lib/office-find.ts";

test("찾기 — 대소문자 무시 · 겹치지 않게 · 빈 검색어는 없음", () => {
  assert.deepEqual(officeFindHits("Abc aBC abc", "abc"), [{ from: 0, to: 3 }, { from: 4, to: 7 }, { from: 8, to: 11 }]);
  assert.deepEqual(officeFindHits("aaaa", "aa"), [{ from: 0, to: 2 }, { from: 2, to: 4 }]);
  assert.deepEqual(officeFindHits("abc", "  "), []);
  assert.deepEqual(officeFindHits("매출 합계", " 합계 "), [{ from: 3, to: 5 }]);
});

test("조각 찾기 — run 이 갈린 낱말도 걸리고, 문단 경계는 넘지 않는다", () => {
  assert.deepEqual(officeFindSegmentHits(["Hel", "", "lo Wor", "ld"], "lo wo"), [{ startSeg: 2, startOff: 0, endSeg: 2, endOff: 5 }]);
  assert.deepEqual(officeFindSegmentHits(["He", "llo"], "hello"), [{ startSeg: 0, startOff: 0, endSeg: 1, endOff: 3 }]);
  assert.deepEqual(officeFindSegmentHits(["ab", null, "cd"], "bc"), []);
  assert.deepEqual(officeFindSegmentHits(["ab", null, "cd"], "c"), [{ startSeg: 2, startOff: 0, endSeg: 2, endOff: 1 }]);
  assert.deepEqual(officeFindSegmentHits([], "a"), []);
});

test("결과 이동 — 돌아가기 · 결과 없음 · 범위 밖 번호", () => {
  assert.equal(officeFindStep(2, 3, 1), 0);
  assert.equal(officeFindStep(0, 3, -1), 2);
  assert.equal(officeFindStep(-1, 3, -1), 2);
  assert.equal(officeFindStep(-1, 0, 1), -1);
  assert.equal(officeFindClamp(5, 3), 0);
  assert.equal(officeFindClamp(1, 3), 1);
  assert.equal(officeFindClamp(0, 0), -1);
});

test("확대 — 10%p 단계, 25 ~ 400 에서 멈춘다", () => {
  assert.equal(officeZoomStep(100, 1), 110);
  assert.equal(officeZoomStep(100, -1), 90);
  assert.equal(officeZoomStep(105, 1), 110);
  assert.equal(officeZoomStep(105, -1), 100);
  assert.equal(officeZoomStep(25, -1), 25);
  assert.equal(officeZoomStep(25, 1), 30);
  assert.equal(officeZoomStep(30, -1), 25);
  assert.equal(officeZoomStep(400, 1), 400);
  assert.equal(officeZoomClamp(NaN), 100);
  assert.equal(officeZoomClamp(1000), 400);
});
