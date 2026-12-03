// 프로젝트(작업 관리) 표 뷰 · "모든 작업" 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { PmProject, PmTask } from "../../src/lib/pm-types.ts";
import {
  PM_TABLE_COLUMNS,
  pmCommonLabelIds,
  pmCsvCell,
  pmLabelBatches,
  pmParseEstimate,
  pmTableCsv,
  pmTableMove,
  pmTableNextSort,
  pmTableRange,
  pmTableRows,
  type PmTableCsvLabels,
} from "../../src/lib/pm-table.ts";
import { pmAllTasksGroups, pmDefaultViewConfig } from "../../src/lib/pm-view-engine.ts";

const NOW = "2026-12-03T00:00:00.000Z";
const TODAY = "2026-12-03";

function task(id: string, extra: Partial<PmTask> = {}): PmTask {
  return {
    id,
    seq: 1,
    parentId: null,
    title: id,
    description: "",
    statusId: "todo",
    priority: null,
    assigneeIds: [],
    tagIds: [],
    startDate: null,
    dueDate: null,
    estimateMin: null,
    checklist: [],
    comments: [],
    dependsOn: [],
    createdAt: NOW,
    updatedAt: NOW,
    closedAt: null,
    deletedAt: null,
    ...extra,
  };
}

function project(id: string, key: string, tasks: PmTask[]): PmProject {
  return {
    schema: 1,
    rev: 1,
    id,
    name: id,
    key,
    color: "#888888",
    nextSeq: 10,
    statuses: [
      { id: "todo", name: "To do", color: "#aaa", kind: "todo" },
      { id: "doing", name: "Doing", color: "#bbb", kind: "active" },
      { id: "done", name: "Done", color: "#ccc", kind: "done" },
    ],
    tags: [
      { id: "tA", name: "Alpha", color: "#111" },
      { id: "tB", name: "Beta", color: "#222" },
    ],
    members: [
      { id: "m1", name: "Kim", color: "#333" },
      { id: "m2", name: "Lee", color: "#444" },
    ],
    views: [],
    tasks,
    createdAt: NOW,
  };
}

// ───────────────────────── 셀 이동 ─────────────────────────

test("pmTableMove: 방향키는 가장자리에서 멈춘다", () => {
  assert.deepEqual(pmTableMove({ row: 0, col: 0 }, "ArrowUp", 3, 4), { row: 0, col: 0 });
  assert.deepEqual(pmTableMove({ row: 0, col: 0 }, "ArrowLeft", 3, 4), { row: 0, col: 0 });
  assert.deepEqual(pmTableMove({ row: 2, col: 3 }, "ArrowDown", 3, 4), { row: 2, col: 3 });
  assert.deepEqual(pmTableMove({ row: 2, col: 3 }, "ArrowRight", 3, 4), { row: 2, col: 3 });
  assert.deepEqual(pmTableMove({ row: 1, col: 1 }, "ArrowDown", 3, 4), { row: 2, col: 1 });
  assert.deepEqual(pmTableMove({ row: 1, col: 1 }, "ArrowRight", 3, 4), { row: 1, col: 2 });
  assert.deepEqual(pmTableMove({ row: 1, col: 2 }, "Home", 3, 4), { row: 1, col: 0 });
  assert.deepEqual(pmTableMove({ row: 1, col: 0 }, "End", 3, 4), { row: 1, col: 3 });
});

test("pmTableMove: Tab 은 줄 끝에서 다음 줄 처음으로, 마지막 셀에서는 표 밖(null)", () => {
  assert.deepEqual(pmTableMove({ row: 0, col: 2 }, "Tab", 3, 4), { row: 0, col: 3 });
  assert.deepEqual(pmTableMove({ row: 0, col: 3 }, "Tab", 3, 4), { row: 1, col: 0 });
  assert.equal(pmTableMove({ row: 2, col: 3 }, "Tab", 3, 4), null);
  assert.deepEqual(pmTableMove({ row: 1, col: 0 }, "Shift+Tab", 3, 4), { row: 0, col: 3 });
  assert.equal(pmTableMove({ row: 0, col: 0 }, "Shift+Tab", 3, 4), null);
});

test("pmTableMove: 줄이 줄어 범위 밖이 된 위치는 끝으로 당긴 뒤 움직이고, 빈 표는 null", () => {
  assert.deepEqual(pmTableMove({ row: 9, col: 1 }, "ArrowUp", 3, 4), { row: 1, col: 1 });
  assert.equal(pmTableMove({ row: 0, col: 0 }, "ArrowDown", 0, 4), null);
});

test("pmTableRange: anchor 부터 이번 줄까지 화면 순서, 거꾸로 눌러도 같은 범위", () => {
  const ids = ["a", "b", "c", "d"];
  assert.deepEqual(pmTableRange(ids, "b", "d"), ["b", "c", "d"]);
  assert.deepEqual(pmTableRange(ids, "d", "b"), ["b", "c", "d"]);
  assert.deepEqual(pmTableRange(ids, null, "c"), ["c"]);
  assert.deepEqual(pmTableRange(ids, "gone", "c"), ["c"]);
});

test("pmTableNextSort: 다른 필드 → 오름, 같은 필드 오름 → 내림 → 수동", () => {
  assert.deepEqual(pmTableNextSort([], "dueDate"), [{ field: "dueDate", dir: "asc" }]);
  assert.deepEqual(pmTableNextSort([{ field: "dueDate", dir: "asc" }], "dueDate"), [{ field: "dueDate", dir: "desc" }]);
  assert.deepEqual(pmTableNextSort([{ field: "dueDate", dir: "desc" }], "dueDate"), []);
  assert.deepEqual(pmTableNextSort([{ field: "title", dir: "desc" }], "dueDate"), [{ field: "dueDate", dir: "asc" }]);
});

test("pmParseEstimate: 빈 칸 = null, 소수는 반올림, 음수는 0, 글자는 undefined", () => {
  assert.equal(pmParseEstimate(" "), null);
  assert.equal(pmParseEstimate("90"), 90);
  assert.equal(pmParseEstimate("12.6"), 13);
  assert.equal(pmParseEstimate("-5"), 0);
  assert.equal(pmParseEstimate("abc"), undefined);
});

test("PM_TABLE_COLUMNS: 설계 순서 그대로", () => {
  assert.deepEqual(
    [...PM_TABLE_COLUMNS],
    ["select", "index", "key", "title", "status", "priority", "assignees", "tags", "startDate", "dueDate", "estimate", "updatedAt"],
  );
});

test("pmTableRows: 그룹 · 하위 작업 설정과 무관하게 하위 작업도 독립 줄, 정렬은 뷰 설정", () => {
  const p = project("p", "P", [
    task("parent", { seq: 1, dueDate: "2026-12-10" }),
    task("child", { seq: 2, parentId: "parent", dueDate: "2026-12-05" }),
    task("gone", { seq: 3, deletedAt: NOW }),
  ]);
  const nested = { ...pmDefaultViewConfig(), subtasks: "hidden" as const };
  assert.deepEqual(
    pmTableRows(p, nested, "", TODAY).map((t) => t.id),
    ["parent", "child"],
  );
  assert.deepEqual(
    pmTableRows(p, { ...nested, sort: [{ field: "dueDate", dir: "asc" }] }, "", TODAY).map((t) => t.id),
    ["child", "parent"],
  );
});

// ───────────────────────── 일괄 변경 ─────────────────────────

test("pmLabelBatches: 더하기 — 기존 값을 지키고 결과가 같은 작업끼리 한 묶음", () => {
  const ts = [
    task("a", { assigneeIds: [] }),
    task("b", { assigneeIds: ["m1"] }),
    task("c", { assigneeIds: [] }),
    task("d", { assigneeIds: ["m2", "m1"] }),
  ];
  assert.deepEqual(pmLabelBatches(ts, "assignees", ["m1"], []), [
    { taskIds: ["a", "c"], value: ["m1"] },
    // b 는 이미 m1 이 있어 빠지고, d 도 바뀔 게 없다
  ]);
  assert.deepEqual(pmLabelBatches(ts, "assignees", ["m2"], []), [
    { taskIds: ["a", "c"], value: ["m2"] },
    { taskIds: ["b"], value: ["m1", "m2"] },
  ]);
});

test("pmLabelBatches: 빼기는 가진 작업에서만, 태그 필드는 tagIds 를 본다", () => {
  const ts = [task("a", { tagIds: ["tA", "tB"] }), task("b", { tagIds: ["tB"] }), task("c", { tagIds: [] })];
  assert.deepEqual(pmLabelBatches(ts, "tags", [], ["tB"]), [
    { taskIds: ["a"], value: ["tA"] },
    { taskIds: ["b"], value: [] },
  ]);
});

test("pmCommonLabelIds: 모두 가진 것만, 고른 게 없으면 빈 배열", () => {
  const ts = [task("a", { tagIds: ["tB", "tA"] }), task("b", { tagIds: ["tA"] })];
  assert.deepEqual(pmCommonLabelIds(ts, "tags"), ["tA"]);
  assert.deepEqual(pmCommonLabelIds([], "tags"), []);
});

// ───────────────────────── CSV ─────────────────────────

const LABELS: PmTableCsvLabels = {
  headers: {
    key: "Key",
    title: "Title",
    status: "Status",
    priority: "Priority",
    assignees: "Assignees",
    tags: "Tags",
    startDate: "Start",
    dueDate: "Due",
    estimate: "Estimate",
    updatedAt: "Updated",
  },
  priorityNames: { urgent: "Urgent", high: "High", normal: "Normal", low: "Low" },
};

test("pmCsvCell: 수식으로 읽히는 첫 글자에는 ' 를 붙인다", () => {
  assert.equal(pmCsvCell("=1+1"), "'=1+1");
  assert.equal(pmCsvCell("+82 10"), "'+82 10");
  assert.equal(pmCsvCell("-3"), "'-3");
  assert.equal(pmCsvCell("@SUM(A1)"), "'@SUM(A1)");
  assert.equal(pmCsvCell("a=b"), "a=b");
  assert.equal(pmCsvCell("2026-12-03"), "2026-12-03");
});

test("pmCsvCell: RFC 4180 — 쉼표 · 따옴표 · 줄바꿈이면 감싸고 따옴표는 두 번, 주입 방지와 겹쳐도", () => {
  assert.equal(pmCsvCell("plain"), "plain");
  assert.equal(pmCsvCell("a,b"), '"a,b"');
  assert.equal(pmCsvCell('say "hi"'), '"say ""hi"""');
  assert.equal(pmCsvCell("two\nlines"), '"two\nlines"');
  assert.equal(pmCsvCell('=HYPERLINK("x")'), `"'=HYPERLINK(""x"")"`);
});

test("pmTableCsv: BOM + 머리 + 줄마다 CRLF, 이름표 · 상태 · 우선순위는 이름으로", () => {
  const p = project("p", "NQ", [
    task("a", {
      seq: 12,
      title: "웹, 이관",
      statusId: "doing",
      priority: "high",
      assigneeIds: ["m2", "m1", "missing"],
      tagIds: ["tB"],
      startDate: "2026-12-01",
      dueDate: "2026-12-11",
      estimateMin: 90,
      updatedAt: "2026-12-02T03:04:05.000Z",
    }),
    task("b", { seq: 13, title: "=cmd|' /C calc'!A0" }),
  ]);
  const csv = pmTableCsv(p.tasks, p, LABELS);
  assert.equal(
    csv,
    "﻿Key,Title,Status,Priority,Assignees,Tags,Start,Due,Estimate,Updated\r\n" +
      'NQ-12,"웹, 이관",Doing,High,"Lee, Kim",Beta,2026-12-01,2026-12-11,90,2026-12-02T03:04:05.000Z\r\n' +
      `NQ-13,'=cmd|' /C calc'!A0,To do,,,,,,,${NOW}\r\n`,
  );
});

// ───────────────────────── 모든 작업 ─────────────────────────

function allFixture() {
  const p1 = project("p1", "A", [
    task("a1", { seq: 1, dueDate: "2026-12-20" }),
    task("a2", { seq: 2, dueDate: "2026-12-01", title: "Deploy" }),
    task("a3", { seq: 3, statusId: "done", dueDate: "2026-12-02" }),
    task("a4", { seq: 4, deletedAt: NOW }),
    task("a5", { seq: 5, parentId: "a1", dueDate: "2026-12-03" }),
  ]);
  const p2 = project("p2", "B", [
    task("b1", { seq: 1 }),
    task("b2", { seq: 2, dueDate: "2026-12-03" }),
    task("b3", { seq: 3, dueDate: "2026-12-10" }),
  ]);
  const p3 = project("p3", "C", []);
  return [p1, p2, p3];
}

const ids = (g: { items: { task: PmTask }[] }) => g.items.map((it) => it.task.id);

test("pmAllTasksGroups: 프로젝트별 — 빈 프로젝트 · 휴지통 · 완료는 빠지고, 프로젝트 안은 마감 빠른 순(없으면 뒤)", () => {
  const groups = pmAllTasksGroups(allFixture(), { search: "", groupBy: "project", includeDone: false }, TODAY);
  assert.deepEqual(
    groups.map((g) => g.key),
    ["p1", "p2"],
  );
  assert.deepEqual(ids(groups[0]), ["a2", "a5", "a1"]);
  assert.deepEqual(ids(groups[1]), ["b2", "b3", "b1"]);
  assert.equal(groups[0].items[0].status?.name, "To do");
});

test("pmAllTasksGroups: 마감별 — 기한 지남 · 오늘 · 7일 안 · 이후 · 날짜 없음, 같은 마감은 프로젝트 순서", () => {
  const groups = pmAllTasksGroups(allFixture(), { search: "", groupBy: "due", includeDone: false }, TODAY);
  assert.deepEqual(
    groups.map((g) => [g.key, ids(g)]),
    [
      ["overdue", ["a2"]],
      ["today", ["a5", "b2"]],
      ["week", ["b3"]],
      ["later", ["a1"]],
      ["none", ["b1"]],
    ],
  );
});

test("pmAllTasksGroups: 7일 안은 오늘+7 까지 포함, 오늘+8 은 이후", () => {
  const p = project("p", "P", [task("in", { dueDate: "2026-12-10" }), task("out", { dueDate: "2026-12-11" })]);
  const groups = pmAllTasksGroups([p], { search: "", groupBy: "due", includeDone: false }, TODAY);
  assert.deepEqual(
    groups.map((g) => [g.key, ids(g)]),
    [
      ["week", ["in"]],
      ["later", ["out"]],
    ],
  );
});

test("pmAllTasksGroups: 완료 포함 · 검색(제목 · 번호)", () => {
  const withDone = pmAllTasksGroups(allFixture(), { search: "", groupBy: "project", includeDone: true }, TODAY);
  assert.deepEqual(ids(withDone[0]), ["a2", "a3", "a5", "a1"]);
  const byTitle = pmAllTasksGroups(allFixture(), { search: "deploy", groupBy: "project", includeDone: false }, TODAY);
  assert.deepEqual(byTitle.map((g) => [g.key, ids(g)]), [["p1", ["a2"]]]);
  const byKey = pmAllTasksGroups(allFixture(), { search: "b-3", groupBy: "due", includeDone: false }, TODAY);
  assert.deepEqual(byKey.map((g) => [g.key, ids(g)]), [["week", ["b3"]]]);
});
