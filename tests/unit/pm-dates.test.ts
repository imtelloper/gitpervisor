// 프로젝트(작업 관리) 날짜 계산 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import { pmIsOverdue, pmResolveDateToken, pmShortDate, pmTodayLocal } from "../../src/lib/pm-dates.ts";

test("로컬 오늘은 로컬 연·월·일로 — 자정 직전·직후에 UTC 로 밀리지 않는다", () => {
  assert.equal(pmTodayLocal(new Date(2026, 11, 3, 23, 59)), "2026-12-03");
  assert.equal(pmTodayLocal(new Date(2026, 0, 1, 0, 0)), "2026-01-01");
});

test("기한 지남 — 어제는 지남, 오늘은 아직, 없으면 아님", () => {
  const today = "2026-12-03";
  assert.equal(pmIsOverdue("2026-12-02", today), true);
  assert.equal(pmIsOverdue("2026-12-03", today), false);
  assert.equal(pmIsOverdue("2026-12-04", today), false);
  assert.equal(pmIsOverdue(null, today), false);
  assert.equal(pmIsOverdue("2025-12-31", "2026-01-01"), true);
});

test("짧은 날짜 — 올해면 월/일, 다른 해면 연도까지", () => {
  assert.equal(pmShortDate("2026-12-11", "2026-12-03"), "12/11");
  assert.equal(pmShortDate("2027-01-05", "2026-12-03"), "2027/1/5");
  assert.equal(pmShortDate("bad", "2026-12-03"), "bad");
});

test("상대 날짜 토큰 — today±N 은 달 · 해 경계를 넘고, 날짜는 그대로, 나머지는 null", () => {
  assert.equal(pmResolveDateToken("today", "2026-12-03"), "2026-12-03");
  assert.equal(pmResolveDateToken("today+1", "2026-12-31"), "2027-01-01");
  assert.equal(pmResolveDateToken("today-3", "2026-03-01"), "2026-02-26");
  assert.equal(pmResolveDateToken("today+8", "2026-12-03"), "2026-12-11");
  assert.equal(pmResolveDateToken("2025-05-05", "2026-12-03"), "2025-05-05");
  assert.equal(pmResolveDateToken("tomorrow", "2026-12-03"), null);
  assert.equal(pmResolveDateToken("today+", "2026-12-03"), null);
  assert.equal(pmResolveDateToken("today", "bad"), null);
});
