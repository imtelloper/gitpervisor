// 캘린더 배치 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  pmCalendarRange,
  pmCalendarSideLists,
  pmCalendarTasksOn,
  pmCalendarWeeks,
} from "../../src/lib/pm-calendar-layout.ts";
import type { PmStatus, PmTask } from "../../src/lib/pm-types";

const STATUSES: PmStatus[] = [
  { id: "todo", name: "할 일", color: "#888", kind: "todo" },
  { id: "done", name: "완료", color: "#0a0", kind: "done" },
];

function task(id: string, startDate: string | null, dueDate: string | null, statusId = "todo"): PmTask {
  return {
    id,
    seq: 1,
    parentId: null,
    title: id,
    description: "",
    statusId,
    priority: null,
    assigneeIds: [],
    tagIds: [],
    startDate,
    dueDate,
    estimateMin: null,
    checklist: [],
    comments: [],
    dependsOn: [],
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
    closedAt: null,
    deletedAt: null,
  };
}

test("월 범위 — 일요일 시작, 1일이 든 주부터 말일이 든 주까지", () => {
  // 2026-12-01 은 화요일 → 11/29(일)부터, 12/31(목)이 든 주까지 5주
  assert.deepEqual(pmCalendarRange("2026-12-17", "month"), [
    "2026-11-29",
    "2026-12-06",
    "2026-12-13",
    "2026-12-20",
    "2026-12-27",
  ]);
  // 2026-08: 1일이 토요일, 31일이 월요일 → 6주
  const aug = pmCalendarRange("2026-08-10", "month");
  assert.equal(aug.length, 6);
  assert.equal(aug[0], "2026-07-26");
  assert.equal(aug[5], "2026-08-30");
  // 2026-02: 1일이 일요일, 28일이 토요일 → 딱 4주
  assert.deepEqual(pmCalendarRange("2026-02-14", "month"), ["2026-02-01", "2026-02-08", "2026-02-15", "2026-02-22"]);
});

test("주 범위 — 그 날이 든 주의 일요일 하나", () => {
  assert.deepEqual(pmCalendarRange("2026-12-05", "week"), ["2026-11-29"]);
  assert.deepEqual(pmCalendarRange("2026-12-06", "week"), ["2026-12-06"]);
});

test("주를 넘는 막대는 주마다 잘리고 잘린 쪽에 continues 가 선다", () => {
  const weeks = pmCalendarWeeks([task("a", "2026-12-03", "2026-12-08")], ["2026-11-29", "2026-12-06"], 5);
  assert.deepEqual(weeks[0].days, [
    "2026-11-29",
    "2026-11-30",
    "2026-12-01",
    "2026-12-02",
    "2026-12-03",
    "2026-12-04",
    "2026-12-05",
  ]);
  const [w1] = weeks[0].bars;
  const [w2] = weeks[1].bars;
  assert.deepEqual(
    { s: w1.startCol, e: w1.endCol, l: w1.continuesLeft, r: w1.continuesRight },
    { s: 4, e: 6, l: false, r: true },
  );
  assert.deepEqual(
    { s: w2.startCol, e: w2.endCol, l: w2.continuesLeft, r: w2.continuesRight },
    { s: 0, e: 2, l: true, r: false },
  );
});

test("겹치는 막대의 줄 — 이른 시작 → 긴 것 → 수동 순서, 빈 줄은 다시 쓴다", () => {
  const tasks = [
    task("short", "2026-12-01", "2026-12-01"),
    task("long", "2026-12-01", "2026-12-04"),
    task("late", "2026-12-02", "2026-12-03"),
    task("after", "2026-12-02", "2026-12-02"),
    task("free", "2026-12-05", "2026-12-05"),
  ];
  const [w] = pmCalendarWeeks(tasks, ["2026-11-29"], 10);
  const lanes = Object.fromEntries(w.bars.map((b) => [b.task.id, b.lane]));
  // 순서 long · short · late(같은 날 시작 중 긴 것) · after · free.
  // late 는 short 가 12/1 에 끝난 줄 1 을 다시 쓰고, after 는 줄 0·1 이 다 차 줄 2, free 는 long 이 12/4 에 끝나 줄 0.
  assert.deepEqual(lanes, { long: 0, short: 1, late: 1, after: 2, free: 0 });
});

test("수동 순서가 마지막 기준 — 시작 · 길이가 같으면 배열 순서", () => {
  const [w] = pmCalendarWeeks([task("b", "2026-12-01", "2026-12-02"), task("a", "2026-12-01", "2026-12-02")], ["2026-11-29"], 10);
  assert.deepEqual(
    w.bars.map((b) => [b.task.id, b.lane]),
    [
      ["b", 0],
      ["a", 1],
    ],
  );
});

test("maxLanes 를 넘는 막대는 빠지고 덮는 날마다 hidden 이 오른다", () => {
  const tasks = [
    task("a", "2026-12-01", "2026-12-03"),
    task("b", "2026-12-01", "2026-12-02"),
    task("c", "2026-12-02", "2026-12-04"),
  ];
  const [w] = pmCalendarWeeks(tasks, ["2026-11-29"], 1);
  assert.deepEqual(
    w.bars.map((b) => b.task.id),
    ["a"],
  );
  // b: 12/1~2(칸 2,3) · c: 12/2~4(칸 3,4,5)
  assert.deepEqual(w.hidden, [0, 0, 1, 2, 1, 1, 0]);
});

test("한쪽 날짜만 있으면 하루짜리, 깨진 구간은 마감일 하루, 날짜 없으면 빠진다", () => {
  const tasks = [
    task("due", null, "2026-12-02"),
    task("start", "2026-12-04", null),
    task("broken", "2026-12-05", "2026-12-01"),
    task("none", null, null),
  ];
  const [w] = pmCalendarWeeks(tasks, ["2026-11-29"], 10);
  const cols = Object.fromEntries(w.bars.map((b) => [b.task.id, [b.startCol, b.endCol]]));
  assert.deepEqual(cols, { due: [3, 3], start: [5, 5], broken: [2, 2] });
});

test("그 날을 덮는 작업", () => {
  const tasks = [task("a", "2026-12-01", "2026-12-03"), task("b", null, "2026-12-03"), task("c", null, "2026-12-04")];
  assert.deepEqual(
    pmCalendarTasksOn(tasks, "2026-12-03").map((t) => t.id),
    ["a", "b"],
  );
});

test("옆 목록 — 일정 없음 · 기한 지남(마감 이른 순), 완료는 둘 다 제외", () => {
  const tasks = [
    task("noDate", null, null),
    task("noDateDone", null, null, "done"),
    task("late2", null, "2026-12-02"),
    task("late1", "2026-11-20", "2026-11-25"),
    task("lateDone", null, "2026-11-01", "done"),
    task("startOnly", "2026-11-01", null),
    task("today", null, "2026-12-03"),
  ];
  const { unscheduled, overdue } = pmCalendarSideLists(tasks, { statuses: STATUSES }, "2026-12-03");
  assert.deepEqual(
    unscheduled.map((t) => t.id),
    ["noDate"],
  );
  assert.deepEqual(
    overdue.map((t) => t.id),
    ["late1", "late2"],
  );
});
