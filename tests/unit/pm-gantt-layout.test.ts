// 프로젝트(작업 관리) 간트 배치 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { PmProject, PmTask } from "../../src/lib/pm-types.ts";
import {
  pmDependencyCandidates,
  pmDependencyWouldCycle,
  pmGanttLinks,
  pmGanttRange,
  pmGanttRows,
  pmGanttTaskSpan,
  pmGanttTicks,
  type PmGanttRow,
} from "../../src/lib/pm-gantt-layout.ts";

const NOW = "2026-12-03T00:00:00.000Z";
const TODAY = "2026-12-03"; // 목요일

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

function project(tasks: PmTask[]): PmProject {
  return {
    schema: 1,
    rev: 1,
    id: "p",
    name: "P",
    key: "P",
    color: "#888888",
    nextSeq: 10,
    statuses: [{ id: "todo", name: "To do", color: "#aaa", kind: "todo" }],
    tags: [],
    members: [],
    views: [],
    tasks,
    createdAt: NOW,
  };
}

const brief = (rows: PmGanttRow[]) =>
  rows.map((r) => `${r.task.id}:${r.depth}:${r.start ?? "-"}~${r.end ?? "-"}${r.summary ? ":S" : ""}${r.expanded ? ":open" : ""}`);

const tree = [
  task("P"),
  task("A", { parentId: "P", startDate: "2026-12-05", dueDate: "2026-12-10" }),
  task("B", { parentId: "P", dueDate: "2026-12-08" }),
  task("C", { parentId: "A", startDate: "2026-12-20" }),
  task("D", { parentId: "P" }),
];

test("작업 구간 — 한쪽만 있으면 하루, 시작 > 마감이면 마감일 하루, 둘 다 없으면 null", () => {
  assert.deepEqual(pmGanttTaskSpan({ startDate: "2026-12-01", dueDate: "2026-12-04" }), { start: "2026-12-01", end: "2026-12-04" });
  assert.deepEqual(pmGanttTaskSpan({ startDate: null, dueDate: "2026-12-04" }), { start: "2026-12-04", end: "2026-12-04" });
  assert.deepEqual(pmGanttTaskSpan({ startDate: "2026-12-04", dueDate: null }), { start: "2026-12-04", end: "2026-12-04" });
  assert.deepEqual(pmGanttTaskSpan({ startDate: "2026-12-10", dueDate: "2026-12-05" }), { start: "2026-12-05", end: "2026-12-05" });
  assert.equal(pmGanttTaskSpan({ startDate: null, dueDate: null }), null);
});

test("요약 구간 = 자손 min~max, 접힌 자손도 들어가고 날짜 없는 자손은 무시한다", () => {
  const p = project(tree);
  assert.deepEqual(brief(pmGanttRows(p, tree, new Set(["P"]))), [
    "P:0:2026-12-05~2026-12-20:S:open",
    "A:1:2026-12-05~2026-12-20:S", // 접혀서 C 는 줄에 없지만 요약에는 들어간다
    "B:1:2026-12-08~2026-12-08",
    "D:1:-~-",
  ]);
  // 다 접어도 부모의 요약은 그대로
  assert.deepEqual(brief(pmGanttRows(p, tree, new Set())), ["P:0:2026-12-05~2026-12-20:S"]);
  const all = pmGanttRows(p, tree, new Set(["P", "A"]));
  assert.deepEqual(
    all.map((r) => [r.task.id, r.hasChildren]),
    [["P", true], ["A", true], ["C", false], ["B", false], ["D", false]],
  );
});

test("요약 구간은 부모 자기 날짜도 합치고, 자손에 날짜가 하나도 없으면 보통 막대", () => {
  const withOwn = tree.map((t) => (t.id === "P" ? { ...t, startDate: "2026-11-30" } : t));
  assert.deepEqual(brief(pmGanttRows(project(withOwn), withOwn, new Set())), ["P:0:2026-11-30~2026-12-20:S"]);
  const plain = [task("X", { dueDate: "2026-12-15" }), task("Y", { parentId: "X" }), task("Z", { parentId: "X", deletedAt: NOW, dueDate: "2027-01-01" })];
  assert.deepEqual(brief(pmGanttRows(project(plain), plain.slice(0, 2), new Set(["X"]))), [
    "X:0:2026-12-15~2026-12-15:open", // 휴지통 자손(Z)의 날짜도 요약에 안 들어간다
    "Y:1:-~-",
  ]);
});

test("부모가 필터로 빠진 작업은 최상위로 올리고, 형제 순서는 넘겨받은 순서를 따른다", () => {
  const p = project(tree);
  const [, A, B, C] = tree;
  assert.deepEqual(brief(pmGanttRows(p, [A, C], new Set(["A"]))), ["A:0:2026-12-05~2026-12-20:S:open", "C:1:2026-12-20~2026-12-20"]);
  assert.deepEqual(brief(pmGanttRows(p, [C, B], new Set())), ["C:0:2026-12-20~2026-12-20", "B:0:2026-12-08~2026-12-08"]);
  assert.deepEqual(
    pmGanttRows(p, [tree[0], B, A], new Set(["P"])).map((r) => r.task.id),
    ["P", "B", "A"],
  );
});

test("범위 — 주 눈금: 막대가 없으면 오늘 ± 여유, 최소 84일, 시작은 일요일 · 끝은 토요일", () => {
  assert.deepEqual(pmGanttRange([], TODAY, "week"), { start: "2026-11-15", end: "2027-02-06" });
});

test("범위 — 월 눈금: 막대와 오늘을 덮고 최소 180일, 시작은 1일 · 끝은 그달 말일", () => {
  const rows = pmGanttRows(project([task("a", { startDate: "2027-01-10", dueDate: "2027-03-05" })]), [task("a", { startDate: "2027-01-10", dueDate: "2027-03-05" })], new Set());
  assert.deepEqual(pmGanttRange(rows, TODAY, "month"), { start: "2026-11-01", end: "2027-04-30" });
});

test("범위 — 일 눈금: 막대가 최소 폭보다 길면 앞뒤 7일 여유", () => {
  const t = task("a", { startDate: "2026-12-01", dueDate: "2027-02-20" });
  const rows = pmGanttRows(project([t]), [t], new Set());
  assert.deepEqual(pmGanttRange(rows, TODAY, "day"), { start: "2026-11-24", end: "2027-02-27" });
  // 오늘이 막대보다 뒤면 오늘까지 덮는다
  const old = task("o", { dueDate: "2026-06-01" });
  const r2 = pmGanttRange(pmGanttRows(project([old]), [old], new Set()), TODAY, "day");
  assert.deepEqual(r2, { start: "2026-05-25", end: "2026-12-10" });
});

test("눈금 — 주: 아랫줄 12주(7일씩), 윗줄 월은 범위에 잘린 첫 칸부터", () => {
  const { top, bottom } = pmGanttTicks({ start: "2026-11-15", end: "2027-02-06" }, "week");
  assert.equal(bottom.length, 12);
  assert.deepEqual(bottom[0], { ymd: "2026-11-15", offsetDays: 0, spanDays: 7 });
  assert.deepEqual(bottom[11], { ymd: "2027-01-31", offsetDays: 77, spanDays: 7 });
  assert.deepEqual(top, [
    { ymd: "2026-11-01", offsetDays: 0, spanDays: 16 },
    { ymd: "2026-12-01", offsetDays: 16, spanDays: 31 },
    { ymd: "2027-01-01", offsetDays: 47, spanDays: 31 },
    { ymd: "2027-02-01", offsetDays: 78, spanDays: 6 },
  ]);
});

test("눈금 — 월: 아랫줄 6개월, 윗줄 연 / 일: 하루 한 칸", () => {
  const m = pmGanttTicks({ start: "2026-11-01", end: "2027-04-30" }, "month");
  assert.deepEqual(m.bottom.map((t) => [t.ymd, t.offsetDays, t.spanDays]), [
    ["2026-11-01", 0, 30],
    ["2026-12-01", 30, 31],
    ["2027-01-01", 61, 31],
    ["2027-02-01", 92, 28],
    ["2027-03-01", 120, 31],
    ["2027-04-01", 151, 30],
  ]);
  assert.deepEqual(m.top, [
    { ymd: "2026-01-01", offsetDays: 0, spanDays: 61 },
    { ymd: "2027-01-01", offsetDays: 61, spanDays: 120 },
  ]);
  const d = pmGanttTicks({ start: "2026-11-24", end: "2027-02-27" }, "day");
  assert.equal(d.bottom.length, 96);
  assert.deepEqual(d.bottom[95], { ymd: "2027-02-27", offsetDays: 95, spanDays: 1 });
  assert.deepEqual(d.top.map((t) => t.spanDays), [7, 31, 31, 27]);
});

test("의존성 — 둘 다 보이는 줄만, 후행 시작 <= 선행 끝이면 위반, 날짜가 없으면 위반 아님", () => {
  const ts = [
    task("T1", { startDate: "2026-12-01", dueDate: "2026-12-05" }),
    task("T2", { startDate: "2026-12-05", dueDate: "2026-12-07", dependsOn: ["T1"] }),
    task("T3", { startDate: "2026-12-06", dependsOn: ["T1"] }),
    task("T4", { dependsOn: ["T1", "ghost"] }),
  ];
  const rows = pmGanttRows(project(ts), ts, new Set());
  assert.deepEqual(pmGanttLinks(rows, new Set(["done"])), [
    { fromId: "T1", toId: "T2", fromRow: 0, toRow: 1, fromDone: false, violated: true },
    { fromId: "T1", toId: "T3", fromRow: 0, toRow: 2, fromDone: false, violated: false },
    { fromId: "T1", toId: "T4", fromRow: 0, toRow: 3, fromDone: false, violated: false },
  ]);
});

test("의존성 — 선행이 완료면 날짜가 겹쳐도 위반 아님", () => {
  const ts = [
    task("T1", { statusId: "done", startDate: "2026-12-01", dueDate: "2026-12-05" }),
    task("T2", { startDate: "2026-12-03", dueDate: "2026-12-07", dependsOn: ["T1"] }),
    task("T3", { startDate: "2026-12-04", dependsOn: ["T2"] }),
  ];
  const rows = pmGanttRows(project(ts), ts, new Set());
  assert.deepEqual(
    pmGanttLinks(rows, new Set(["done"])).map((l) => [l.fromId, l.fromDone, l.violated]),
    [
      ["T1", true, false],
      ["T2", false, true],
    ],
  );
});

test("순환 판정 — 후보가 직접 · 간접으로 나를 선행으로 가지면 순환", () => {
  const ts = [task("a", { dependsOn: ["b"] }), task("b", { dependsOn: ["c"] }), task("c")];
  assert.equal(pmDependencyWouldCycle(ts, "c", "a"), true);
  assert.equal(pmDependencyWouldCycle(ts, "c", "b"), true);
  assert.equal(pmDependencyWouldCycle(ts, "a", "c"), false);
  assert.equal(pmDependencyWouldCycle(ts, "a", "a"), true);
});

test("선행 후보 — 자기 · 자손 · 이미 고른 것 · 휴지통 · 순환을 뺀다", () => {
  const ts = [
    task("a", { dependsOn: ["b"] }),
    task("b", { dependsOn: ["c"] }),
    task("c", { dependsOn: ["g"] }),
    task("d", { parentId: "c" }),
    task("dd", { parentId: "d" }),
    task("e", { deletedAt: NOW }),
    task("f"),
    task("g"),
  ];
  assert.deepEqual(pmDependencyCandidates(ts, "c").map((t) => t.id), ["f"]);
  assert.deepEqual(pmDependencyCandidates(ts, "f").map((t) => t.id), ["a", "b", "c", "d", "dd", "g"]);
});
