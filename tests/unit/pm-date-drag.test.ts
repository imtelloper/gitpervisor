// 막대 끌기 → 날짜 변경 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import { pmDateDragChanges } from "../../src/lib/pm-date-drag.ts";
import { pmAddDays, pmDiffDays, pmMonthShift, pmWeekday } from "../../src/lib/pm-dates.ts";

test("날짜 도우미 — 달 · 해 · 윤년 경계", () => {
  assert.equal(pmAddDays("2026-12-30", 3), "2027-01-02");
  assert.equal(pmAddDays("2028-03-01", -1), "2028-02-29");
  assert.equal(pmDiffDays("2026-12-30", "2027-01-02"), 3);
  assert.equal(pmDiffDays("2027-01-02", "2026-12-30"), -3);
  assert.equal(pmWeekday("2026-12-06"), 0); // 일요일
  assert.equal(pmWeekday("2026-12-05"), 6);
  assert.equal(pmMonthShift("2026-12-17", 1), "2027-01-01");
  assert.equal(pmMonthShift("2026-01-31", -1), "2025-12-01");
});

test("이동 — 양쪽 날짜가 같이 옮겨진다", () => {
  assert.deepEqual(pmDateDragChanges({ startDate: "2026-12-01", dueDate: "2026-12-03" }, "move", 2), [
    { field: "startDate", value: "2026-12-03" },
    { field: "dueDate", value: "2026-12-05" },
  ]);
});

test("이동 — 있는 날짜만 옮기고 없는 쪽을 만들지 않는다", () => {
  assert.deepEqual(pmDateDragChanges({ startDate: null, dueDate: "2026-12-03" }, "move", -1), [
    { field: "dueDate", value: "2026-12-02" },
  ]);
  assert.deepEqual(pmDateDragChanges({ startDate: "2026-12-03", dueDate: null }, "move", 1), [
    { field: "startDate", value: "2026-12-04" },
  ]);
});

test("끝 조절 — 그 끝만, 반대 끝을 넘으면 반대 끝에서 멈춘다", () => {
  const t = { startDate: "2026-12-01", dueDate: "2026-12-05" };
  assert.deepEqual(pmDateDragChanges(t, "start", -2), [{ field: "startDate", value: "2026-11-29" }]);
  assert.deepEqual(pmDateDragChanges(t, "start", 10), [{ field: "startDate", value: "2026-12-05" }]);
  assert.deepEqual(pmDateDragChanges(t, "end", 3), [{ field: "dueDate", value: "2026-12-08" }]);
  assert.deepEqual(pmDateDragChanges(t, "end", -10), [{ field: "dueDate", value: "2026-12-01" }]);
});

test("한쪽 날짜만 있는 작업의 끝을 끌면 없는 쪽이 생긴다", () => {
  // 마감만 있는 작업의 시작을 앞으로 2일 → 시작일 생성, 마감은 그대로
  assert.deepEqual(pmDateDragChanges({ startDate: null, dueDate: "2026-12-10" }, "start", -2), [
    { field: "startDate", value: "2026-12-08" },
  ]);
  // 마감만 있는 작업의 마감을 뒤로 → 시작일은 원래 마감에 고정
  assert.deepEqual(pmDateDragChanges({ startDate: null, dueDate: "2026-12-10" }, "end", 2), [
    { field: "dueDate", value: "2026-12-12" },
    { field: "startDate", value: "2026-12-10" },
  ]);
  // 시작만 있는 작업의 시작을 앞으로 → 마감은 원래 시작에 고정
  assert.deepEqual(pmDateDragChanges({ startDate: "2026-12-10", dueDate: null }, "start", -1), [
    { field: "startDate", value: "2026-12-09" },
    { field: "dueDate", value: "2026-12-10" },
  ]);
});

test("바뀌는 게 없으면 빈 배열 — 0일 · 날짜 없음 · 하루짜리를 안쪽으로 조절", () => {
  assert.deepEqual(pmDateDragChanges({ startDate: "2026-12-01", dueDate: "2026-12-03" }, "move", 0), []);
  assert.deepEqual(pmDateDragChanges({ startDate: null, dueDate: null }, "move", 3), []);
  assert.deepEqual(pmDateDragChanges({ startDate: null, dueDate: "2026-12-10" }, "start", 2), []);
  assert.deepEqual(pmDateDragChanges({ startDate: "2026-12-10", dueDate: null }, "end", -2), []);
});
