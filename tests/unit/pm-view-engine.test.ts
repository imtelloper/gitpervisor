// 프로젝트(작업 관리) 뷰 엔진 · 낙관적 적용 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { PmFilterRule, PmProject, PmTask, PmViewConfig } from "../../src/lib/pm-types.ts";
import {
  pmApplyCreateTask,
  pmApplyDeleteTasks,
  pmApplyDeleteView,
  pmApplyMoveTasks,
  pmApplyReorderViews,
  pmApplyRestoreTasks,
  pmApplySaveView,
  pmApplyTaskChanges,
} from "../../src/lib/pm-optimistic.ts";
import {
  pmAllTasksGroups,
  pmBoardColumns,
  pmBoardDropTarget,
  pmDefaultViewConfig,
  pmDropPlan,
  pmFilterFormFromRules,
  pmFilterRulesFromForm,
  pmFilterTasks,
  pmGroupChange,
  pmGroupTasks,
  pmNextViewName,
  pmRowDropTarget,
  pmRowsLayout,
  pmSortTasks,
  pmStatusDeletePlan,
  pmStatusMoved,
  pmSubtaskCounts,
  pmTrashRoots,
  pmUnusedColor,
  type PmRow,
  type PmTaskRow,
} from "../../src/lib/pm-view-engine.ts";

const NOW = "2026-12-03T00:00:00.000Z";

function task(id: string, statusId: string, extra: Partial<PmTask> = {}): PmTask {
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
    statuses: [
      { id: "todo", name: "To do", color: "#aaa", kind: "todo" },
      { id: "doing", name: "Doing", color: "#bbb", kind: "active" },
      { id: "done", name: "Done", color: "#ccc", kind: "done" },
    ],
    tags: [
      { id: "tA", name: "Alpha", color: "#111" },
      { id: "tB", name: "beta", color: "#222" },
    ],
    members: [{ id: "m1", name: "Kim", color: "#333" }],
    views: [],
    tasks,
    createdAt: NOW,
  };
}

const TODAY = "2026-12-03";

function cfg(o: Partial<PmViewConfig> = {}): PmViewConfig {
  return { ...pmDefaultViewConfig(), ...o };
}

/** 1단계 테스트가 쓰던 모양 그대로 — 상태 그룹 · 중첩 · 수동 순서. */
function layout(p: PmProject, o: Partial<{ collapsed: string[]; expanded: string[]; showDone: boolean; config: Partial<PmViewConfig>; search: string }> = {}) {
  return pmRowsLayout(p, cfg({ showDone: o.showDone ?? true, ...o.config }), {
    collapsedGroups: new Set(o.collapsed ?? []),
    expandedTasks: new Set(o.expanded ?? []),
    search: o.search ?? "",
    today: TODAY,
  });
}

/** 행 배열을 읽기 쉬운 한 줄씩으로 — "g:그룹", "t:id@깊이", "q:그룹". */
function shape(rows: PmRow[]): string[] {
  return rows.map((r) =>
    r.kind === "group" ? `g:${r.group.key}` : r.kind === "task" ? `t:${r.task.id}@${r.depth}` : `q:${r.groupKey ?? ""}`,
  );
}

const ids = (tasks: PmTask[]) => tasks.map((t) => t.id);
const filtered = (p: PmProject, o: Partial<PmViewConfig>, search = "") => ids(pmFilterTasks(p, cfg(o), search, TODAY));
const rules = (op: "and" | "or", ...r: PmFilterRule[]) => ({ filter: { op, rules: r } });

test("그룹은 상태 배열 순서, 그룹 안은 tasks 배열 순서", () => {
  const p = project([task("b", "doing"), task("a", "todo"), task("c", "todo"), task("d", "done")]);
  assert.deepEqual(shape(layout(p)), [
    "g:todo", "t:a@0", "t:c@0", "q:todo",
    "g:doing", "t:b@0", "q:doing",
    "g:done", "t:d@0", "q:done",
  ]);
});

test("접힌 그룹은 헤더만 — 행도 빠른 추가도 없다, 개수는 그대로", () => {
  const p = project([task("a", "todo"), task("b", "todo")]);
  const rows = layout(p, { collapsed: ["todo"] });
  assert.deepEqual(shape(rows).slice(0, 2), ["g:todo", "g:doing"]);
  const head = rows[0];
  assert.ok(head.kind === "group" && head.collapsed && head.count === 2);
});

test("휴지통 작업은 빠진다", () => {
  const p = project([task("a", "todo"), task("x", "todo", { deletedAt: NOW })]);
  assert.deepEqual(shape(layout(p)).slice(0, 3), ["g:todo", "t:a@0", "q:todo"]);
});

test("완료 숨김 — done 그룹과 완료된 하위 작업이 빠진다", () => {
  const p = project([
    task("a", "todo"),
    task("a1", "done", { parentId: "a" }),
    task("a2", "todo", { parentId: "a" }),
    task("d", "done"),
  ]);
  const s = shape(layout(p, { showDone: false, expanded: ["a"] }));
  assert.deepEqual(s, ["g:todo", "t:a@0", "t:a2@1", "q:todo", "g:doing", "q:doing"]);
});

test("하위 작업은 부모가 펼쳐졌을 때만, 깊이를 달고 부모 아래에", () => {
  const p = project([
    task("a", "todo"),
    task("a1", "todo", { parentId: "a" }),
    task("a1x", "todo", { parentId: "a1" }),
  ]);
  assert.deepEqual(shape(layout(p)).slice(0, 3), ["g:todo", "t:a@0", "q:todo"]);
  assert.deepEqual(shape(layout(p, { expanded: ["a"] })).slice(0, 4), ["g:todo", "t:a@0", "t:a1@1", "q:todo"]);
  assert.deepEqual(shape(layout(p, { expanded: ["a", "a1"] })).slice(0, 5), [
    "g:todo", "t:a@0", "t:a1@1", "t:a1x@2", "q:todo",
  ]);
  const row = layout(p).find((r) => r.kind === "task" && r.task.id === "a");
  assert.ok(row?.kind === "task" && row.childCount === 1 && !row.expanded);
});

test("부모와 다른 상태의 하위 작업은 부모 그룹에 중첩되고 자기 그룹엔 안 나온다", () => {
  // 두 곳에 그리면 같은 작업이 두 번 보인다 — 중첩 자리 하나만(pmRowsLayout 주석).
  const p = project([task("a", "todo"), task("a1", "doing", { parentId: "a" })]);
  const rows = layout(p, { expanded: ["a"] });
  assert.deepEqual(shape(rows), ["g:todo", "t:a@0", "t:a1@1", "q:todo", "g:doing", "q:doing", "g:done", "q:done"]);
  const sub = rows[2];
  assert.ok(sub.kind === "task" && sub.groupKey === "todo" && sub.status?.id === "doing");
  const doing = rows[4];
  assert.ok(doing.kind === "group" && doing.count === 0);
});

test("부모가 휴지통에 있는 하위 작업(고아)은 최상위로 올라온다", () => {
  const p = project([task("a", "todo", { deletedAt: NOW }), task("a1", "todo", { parentId: "a" })]);
  assert.deepEqual(shape(layout(p)).slice(0, 3), ["g:todo", "t:a1@0", "q:todo"]);
});

test("하위 작업 수 · 완료 수는 휴지통을 뺀다", () => {
  const p = project([
    task("a", "todo"),
    task("a1", "done", { parentId: "a" }),
    task("a2", "todo", { parentId: "a" }),
    task("a3", "todo", { parentId: "a", deletedAt: NOW }),
  ]);
  assert.deepEqual(pmSubtaskCounts(p).get("a"), { total: 2, done: 1 });
});

test("드래그 놓을 자리 — 다른 그룹 행 위 = 그 앞 + 그 그룹 상태, 아래쪽 절반 = 다음 작업 앞", () => {
  const p = project([task("a", "todo"), task("b", "todo"), task("c", "doing")]);
  const rows = layout(p);
  const dragged = rows.find((r) => r.kind === "task" && r.task.id === "a") as PmTaskRow;
  const cIdx = rows.findIndex((r) => r.kind === "task" && r.task.id === "c");
  assert.deepEqual(pmRowDropTarget(rows, p.tasks, dragged, cIdx, false), { beforeId: "c", groupKey: "doing" });
  const bIdx = rows.findIndex((r) => r.kind === "task" && r.task.id === "b");
  assert.deepEqual(pmRowDropTarget(rows, p.tasks, dragged, bIdx, true), { beforeId: "c", groupKey: "todo" });
  // 자기 자신 위는 놓을 수 없다
  assert.equal(pmRowDropTarget(rows, p.tasks, dragged, rows.indexOf(dragged), false), null);
});

test("하위 작업은 형제 사이에서만 놓을 수 있다", () => {
  const p = project([task("a", "todo"), task("a1", "todo", { parentId: "a" }), task("a2", "todo", { parentId: "a" }), task("b", "todo")]);
  const rows = layout(p, { expanded: ["a"] });
  const a2 = rows.find((r) => r.kind === "task" && r.task.id === "a2") as PmTaskRow;
  const a1Idx = rows.findIndex((r) => r.kind === "task" && r.task.id === "a1");
  const bIdx = rows.findIndex((r) => r.kind === "task" && r.task.id === "b");
  assert.deepEqual(pmRowDropTarget(rows, p.tasks, a2, a1Idx, false), { beforeId: "a1", groupKey: "todo" });
  assert.equal(pmRowDropTarget(rows, p.tasks, a2, bIdx, false), null);
  assert.equal(pmRowDropTarget(rows, p.tasks, a2, 0, false), null); // 그룹 헤더
});

test("휴지통 목록은 묶음의 맨 위만", () => {
  const p = project([
    task("a", "todo", { deletedAt: "2026-12-01T00:00:00.000Z" }),
    task("a1", "todo", { parentId: "a", deletedAt: "2026-12-01T00:00:00.000Z" }),
    task("b", "todo"),
    task("b1", "todo", { parentId: "b", deletedAt: "2026-12-02T00:00:00.000Z" }),
  ]);
  assert.deepEqual(pmTrashRoots(p).map((t) => t.id), ["b1", "a"]);
});

test("낙관적 적용은 원본을 바꾸지 않는다", () => {
  const p = project([task("a", "todo"), task("a1", "todo", { parentId: "a" }), task("b", "todo")]);
  const frozen = structuredClone(p);

  const changed = pmApplyTaskChanges(p, ["a"], [{ field: "status", value: "done" }, { field: "dueDate", value: "2026-12-31" }], NOW);
  const moved = pmApplyMoveTasks(p, ["b"], "a", [{ field: "status", value: "doing" }], NOW);
  const created = pmApplyCreateTask(p, { id: "n", title: "new", parentId: "a", statusId: null }, NOW);
  const deleted = pmApplyDeleteTasks(p, ["a"], NOW);
  const restored = pmApplyRestoreTasks(deleted, ["a"]);
  assert.deepEqual(p, frozen);

  const a = changed.tasks.find((t) => t.id === "a");
  assert.equal(a?.statusId, "done");
  assert.equal(a?.closedAt, NOW);
  assert.equal(a?.dueDate, "2026-12-31");
  assert.deepEqual(moved.tasks.map((t) => t.id), ["b", "a", "a1"]);
  assert.equal(moved.tasks[0].statusId, "doing");
  assert.equal(created.tasks.at(-1)?.statusId, "todo"); // 부모 상태
  assert.equal(created.tasks.at(-1)?.seq, 10);
  assert.equal(created.nextSeq, 11);
  assert.deepEqual(deleted.tasks.filter((t) => t.deletedAt).map((t) => t.id), ["a", "a1"]);
  assert.ok(restored.tasks.every((t) => t.deletedAt === null));
});

test("작업 생성 — 초안의 날짜를 그대로 싣고, 없으면 null", () => {
  const p = project([task("a", "todo")]);
  const dated = pmApplyCreateTask(p, { id: "n", title: "new", parentId: null, statusId: null, dueDate: "2026-12-24" }, NOW);
  const n = dated.tasks.at(-1);
  assert.equal(n?.id, "n");
  assert.equal(n?.dueDate, "2026-12-24");
  assert.equal(n?.startDate, null);
  const both = pmApplyCreateTask(p, { id: "m", title: "m", parentId: null, statusId: null, startDate: "2026-12-01", dueDate: "2026-12-03" }, NOW);
  assert.deepEqual([both.tasks.at(-1)?.startDate, both.tasks.at(-1)?.dueDate], ["2026-12-01", "2026-12-03"]);
  const plain = pmApplyCreateTask(p, { id: "o", title: "o", parentId: null, statusId: null }, NOW);
  assert.deepEqual([plain.tasks.at(-1)?.startDate, plain.tasks.at(-1)?.dueDate], [null, null]);
});

// ───────── 2단계: 필터 · 정렬 · 그룹 · 보드 · 드롭 · 뷰 ─────────

test("필터 — 상태 · 우선순위(none) · 담당자 · 태그 · 제목, is/isNot/empty/notEmpty", () => {
  const p = project([
    task("a", "todo", { priority: "high", assigneeIds: ["m1"], tagIds: ["tA"], title: "Fix Login" }),
    task("b", "doing", { tagIds: ["tB"] }),
    task("c", "done", { priority: "low", assigneeIds: ["m1"] }),
  ]);
  assert.deepEqual(filtered(p, rules("and", { field: "status", cmp: "is", value: ["todo", "done"] })), ["a", "c"]);
  assert.deepEqual(filtered(p, rules("and", { field: "status", cmp: "isNot", value: ["todo"] })), ["b", "c"]);
  assert.deepEqual(filtered(p, rules("and", { field: "priority", cmp: "is", value: ["none"] })), ["b"]);
  assert.deepEqual(filtered(p, rules("and", { field: "priority", cmp: "isNot", value: ["high", "none"] })), ["c"]);
  assert.deepEqual(filtered(p, rules("and", { field: "assignees", cmp: "is", value: ["m1"] })), ["a", "c"]);
  assert.deepEqual(filtered(p, rules("and", { field: "assignees", cmp: "empty", value: [] })), ["b"]);
  assert.deepEqual(filtered(p, rules("and", { field: "tags", cmp: "notEmpty", value: [] })), ["a", "b"]);
  assert.deepEqual(filtered(p, rules("and", { field: "tags", cmp: "isNot", value: ["tA"] })), ["b", "c"]);
  assert.deepEqual(filtered(p, rules("and", { field: "title", cmp: "contains", value: ["login"] })), ["a"]);
  // 지워진 id 를 가리키는 값은 아무것도 안 맞는다
  assert.deepEqual(filtered(p, rules("and", { field: "tags", cmp: "is", value: ["gone"] })), []);
});

test("필터 — and 는 모두, or 는 하나라도. 지원하지 않는 조합은 무시", () => {
  const p = project([
    task("a", "todo", { priority: "high" }),
    task("b", "doing", { priority: "high" }),
    task("c", "todo"),
  ]);
  const st: PmFilterRule = { field: "status", cmp: "is", value: ["todo"] };
  const pr: PmFilterRule = { field: "priority", cmp: "is", value: ["high"] };
  assert.deepEqual(filtered(p, rules("and", st, pr)), ["a"]);
  assert.deepEqual(filtered(p, rules("or", st, pr)), ["a", "b", "c"]);
  // status contains · seq is 는 지원하지 않는다 — 없는 규칙으로 친다
  assert.deepEqual(filtered(p, rules("and", pr, { field: "status", cmp: "contains", value: ["x"] })), ["a", "b"]);
  assert.deepEqual(filtered(p, rules("and", { field: "seq", cmp: "is", value: ["1"] })), ["a", "b", "c"]);
});

test("필터 — 날짜: 상대 토큰 · before/after 는 그 날짜 미포함 · empty", () => {
  const p = project([
    task("past", "todo", { dueDate: "2026-12-02" }),
    task("today", "todo", { dueDate: "2026-12-03" }),
    task("week", "todo", { dueDate: "2026-12-10" }),
    task("later", "todo", { dueDate: "2026-12-11" }),
    task("none", "todo"),
    task("s", "todo", { startDate: "2026-12-05" }),
  ]);
  const due = (cmp: PmFilterRule["cmp"], v: string) => filtered(p, rules("and", { field: "dueDate", cmp, value: [v] }));
  assert.deepEqual(due("before", "today"), ["past"]);
  assert.deepEqual(due("before", "today+1"), ["past", "today"]);
  assert.deepEqual(due("before", "today+8"), ["past", "today", "week"]);
  assert.deepEqual(due("after", "today+7"), ["later"]);
  assert.deepEqual(due("is", "2026-12-03"), ["today"]);
  assert.deepEqual(due("before", "garbage"), []);
  assert.deepEqual(filtered(p, rules("and", { field: "dueDate", cmp: "empty", value: [] })), ["none", "s"]);
  assert.deepEqual(filtered(p, rules("and", { field: "startDate", cmp: "after", value: ["today-1"] })), ["s"]);
});

test("필터 — 하위 작업 모드: nested 는 자손이 맞으면 부모를 남기고, flat 은 각자, hidden 은 최상위만", () => {
  const p = project([
    task("a", "todo"),
    task("a1", "todo", { parentId: "a", priority: "urgent" }),
    task("a2", "todo", { parentId: "a" }),
    task("b", "todo", { priority: "urgent" }),
    task("c", "todo"),
  ]);
  const urgent = rules("and", { field: "priority", cmp: "is", value: ["urgent"] });
  assert.deepEqual(filtered(p, { ...urgent, subtasks: "nested" }), ["a", "a1", "b"]);
  assert.deepEqual(filtered(p, { ...urgent, subtasks: "flat" }), ["a1", "b"]);
  assert.deepEqual(filtered(p, { ...urgent, subtasks: "hidden" }), ["b"]);
  // 목록: 부모 a 는 맥락으로 남고, 펼치면 맞는 하위 작업 a1 만 보인다
  assert.deepEqual(shape(layout(p, { expanded: ["a"], config: urgent })).slice(0, 5), [
    "g:todo", "t:a@0", "t:a1@1", "t:b@0", "q:todo",
  ]);
});

test("필터 — 검색어는 제목과 KEY-seq 에 대소문자 무시, 완료 숨김이어도 미완료 하위 작업의 완료 부모는 맥락으로 남는다", () => {
  const p = project([
    task("a", "todo", { seq: 12, title: "Deploy" }),
    task("b", "todo", { seq: 3, title: "write DOCS" }),
    task("d", "done", { seq: 4 }),
    task("d1", "todo", { seq: 5, parentId: "d" }),
    task("e", "done", { seq: 6 }),
    task("e1", "done", { seq: 7, parentId: "e" }),
  ]);
  assert.deepEqual(filtered(p, {}, "p-12"), ["a"]);
  assert.deepEqual(filtered(p, {}, "docs"), ["b"]);
  // 완료 부모 e 아래가 전부 완료면 e 도 숨는다. d1 은 열린 작업이라 부모 d 와 함께 보인다.
  assert.deepEqual(filtered(p, { showDone: false }), ["a", "b", "d", "d1"]);
  assert.deepEqual(filtered(p, { showDone: false, subtasks: "flat" }), ["a", "b", "d1"]);
  assert.deepEqual(filtered(p, { showDone: false, subtasks: "hidden" }), ["a", "b"]);
});

test("완료 숨김 — 완료 부모가 남으면 done 그룹은 그 부모만 담아 나오고, 비면 안 나온다", () => {
  const p = project([task("a", "todo"), task("d", "done"), task("d1", "todo", { parentId: "d" }), task("x", "done")]);
  assert.deepEqual(shape(layout(p, { showDone: false, expanded: ["d"] })), [
    "g:todo", "t:a@0", "q:todo",
    "g:doing", "q:doing",
    "g:done", "t:d@0", "t:d1@1", "q:done",
  ]);
  const noOpen = project([task("a", "todo"), task("x", "done")]);
  assert.deepEqual(shape(layout(noOpen, { showDone: false })), ["g:todo", "t:a@0", "q:todo", "g:doing", "q:doing"]);
  // 보드도 같은 그룹 규칙
  const cols = pmBoardColumns(p, cfg({ showDone: false }), "", TODAY);
  assert.deepEqual(cols.map((c) => `${c.group.key}:${c.cards.map((k) => k.task.id).join(",")}`), ["todo:a", "doing:", "done:d"]);
});

test("필터 — 툴바 \"기한 지남\"은 완료 작업을 빼고, 다른 마감 필터 · 일반 날짜 규칙은 날짜만 본다", () => {
  const p = project([
    task("late", "todo", { dueDate: "2026-12-01" }),
    task("lateDone", "done", { dueDate: "2026-12-01" }),
    task("todayDone", "done", { dueDate: "2026-12-03" }),
  ]);
  const form = (due: "overdue" | "dueToday") => pmFilterRulesFromForm({ status: [], priority: [], assignees: [], tags: [], due }, []);
  assert.deepEqual(filtered(p, { filter: { op: "and", rules: form("overdue") } }), ["late"]);
  assert.deepEqual(filtered(p, { filter: { op: "and", rules: form("dueToday") } }), ["late", "lateDone", "todayDone"]);
  // 같은 날짜 비교라도 툴바 규칙과 모양이 다르면(MCP · 저장된 날짜) 완료도 맞는다
  assert.deepEqual(filtered(p, rules("and", { field: "dueDate", cmp: "before", value: ["2026-12-03"] })), ["late", "lateDone"]);
});

test("작업 생성 — 완료된 부모의 하위 작업은 첫 todo · closedAt 없음, 진행 중 부모면 부모 상태", () => {
  const p = project([task("d", "done"), task("g", "doing")]);
  const underDone = pmApplyCreateTask(p, { id: "n", title: "n", parentId: "d", statusId: null }, NOW).tasks.at(-1);
  assert.deepEqual([underDone?.statusId, underDone?.closedAt], ["todo", null]);
  const underDoing = pmApplyCreateTask(p, { id: "m", title: "m", parentId: "g", statusId: null }, NOW).tasks.at(-1);
  assert.equal(underDoing?.statusId, "doing");
  // 상태를 직접 고르면 그대로
  const explicit = pmApplyCreateTask(p, { id: "o", title: "o", parentId: "d", statusId: "done" }, NOW).tasks.at(-1);
  assert.deepEqual([explicit?.statusId, explicit?.closedAt], ["done", NOW]);
});

test("모든 작업 마감별 — 완료 작업은 날짜와 무관하게 맨 끝 \"완료\" 묶음", () => {
  const p = project([
    task("late", "todo", { dueDate: "2026-12-01" }),
    task("lateDone", "done", { dueDate: "2026-12-01" }),
    task("noDateDone", "done"),
    task("none", "todo"),
  ]);
  const groups = pmAllTasksGroups([p], { search: "", groupBy: "due", includeDone: true }, TODAY);
  assert.deepEqual(
    groups.map((g) => `${g.key}:${g.items.map((it) => it.task.id).join(",")}`),
    ["overdue:late", "none:none", "done:lateDone,noDateDone"],
  );
  const open = pmAllTasksGroups([p], { search: "", groupBy: "due", includeDone: false }, TODAY);
  assert.deepEqual(open.map((g) => g.key), ["overdue", "none"]);
});

test("정렬 — 값 없는 것은 방향과 무관하게 맨 뒤, 다중 키, 같은 값은 원래 순서(안정)", () => {
  const p = project([
    task("n", "todo"),
    task("x", "doing", { dueDate: "2026-12-10" }),
    task("y", "todo", { dueDate: "2026-12-01" }),
    task("z", "todo", { dueDate: "2026-12-10" }),
  ]);
  const sorted = (sort: PmViewConfig["sort"]) => ids(pmSortTasks(p, p.tasks, sort));
  assert.deepEqual(sorted([{ field: "dueDate", dir: "asc" }]), ["y", "x", "z", "n"]);
  assert.deepEqual(sorted([{ field: "dueDate", dir: "desc" }]), ["x", "z", "y", "n"]);
  assert.deepEqual(sorted([{ field: "dueDate", dir: "asc" }, { field: "status", dir: "asc" }]), ["y", "z", "x", "n"]);
  assert.deepEqual(sorted([]), ["n", "x", "y", "z"]);
});

test("정렬 — 우선순위는 긴급부터, 상태는 상태 순서, 태그는 첫 이름표 이름(언어 규칙)", () => {
  const p = project([
    task("lo", "done", { priority: "low", tagIds: ["tB"] }),
    task("none", "todo"),
    task("ur", "doing", { priority: "urgent", tagIds: ["tA"] }),
    task("hi", "todo", { priority: "high" }),
  ]);
  const sorted = (field: PmViewConfig["sort"][number]["field"], dir: "asc" | "desc" = "asc") =>
    ids(pmSortTasks(p, p.tasks, [{ field, dir }]));
  assert.deepEqual(sorted("priority"), ["ur", "hi", "lo", "none"]);
  assert.deepEqual(sorted("priority", "desc"), ["lo", "hi", "ur", "none"]);
  assert.deepEqual(sorted("status"), ["none", "hi", "ur", "lo"]);
  // "Alpha" < "beta" (대소문자보다 글자 순서) · 태그 없는 것은 뒤
  assert.deepEqual(sorted("tags"), ["ur", "lo", "none", "hi"]);
});

test("그룹 — 빈 그룹도 내고, 다중 값은 그룹마다 한 번씩(행 key 는 그룹:작업)", () => {
  const p = project([task("a", "todo", { tagIds: ["tA", "tB"] }), task("b", "todo")]);
  const g = pmGroupTasks(p, "tags", true, p.tasks);
  assert.deepEqual(g.map((x) => [x.group.key, ids(x.tasks)]), [["tA", ["a"]], ["tB", ["a"]], ["none", ["b"]]]);
  const pr = pmGroupTasks(p, "priority", true, p.tasks);
  assert.deepEqual(pr.map((x) => [x.group.key, ids(x.tasks)]), [
    ["urgent", []], ["high", []], ["normal", []], ["low", []], ["none", ["a", "b"]],
  ]);
  const rows = layout(p, { config: { groupBy: "tags" } });
  assert.deepEqual(shape(rows), ["g:tA", "t:a@0", "q:tA", "g:tB", "t:a@0", "q:tB", "g:none", "t:b@0", "q:none"]);
  const keys = rows.map((r) => r.key);
  assert.equal(new Set(keys).size, keys.length);
  assert.ok(keys.includes("t:tA:a") && keys.includes("t:tB:a"));
});

test("그룹 없음 — 헤더 없이 행들과 맨 아래 빠른 추가 하나. 지원하지 않는 groupBy 도 같다", () => {
  const p = project([task("a", "doing"), task("b", "todo")]);
  assert.deepEqual(shape(layout(p, { config: { groupBy: null } })), ["t:a@0", "t:b@0", "q:"]);
  assert.deepEqual(shape(layout(p, { config: { groupBy: "dueDate" } })), ["t:a@0", "t:b@0", "q:"]);
});

test("flat 은 하위 작업도 맨 위 행이고 펼칠 수 없다", () => {
  const p = project([task("a", "todo"), task("a1", "doing", { parentId: "a" })]);
  const rows = layout(p, { expanded: ["a"], config: { subtasks: "flat" } });
  assert.deepEqual(shape(rows).slice(0, 6), ["g:todo", "t:a@0", "q:todo", "g:doing", "t:a1@0", "q:doing"]);
  const a = rows[1];
  assert.ok(a.kind === "task" && !a.expandable && !a.expanded && a.childCount === 1);
});

test("그룹 이동의 뜻 — 상태 · 우선순위(none=null) · 태그 빼고 넣기, 같으면 빈 배열", () => {
  const p = project([]);
  const t = task("a", "todo", { priority: "high", tagIds: ["tA", "tB"], assigneeIds: [] });
  assert.deepEqual(pmGroupChange(p, "status", t, "todo", "doing"), [{ field: "status", value: "doing" }]);
  assert.deepEqual(pmGroupChange(p, "status", t, "todo", "missing"), []);
  assert.deepEqual(pmGroupChange(p, "priority", t, "high", "none"), [{ field: "priority", value: null }]);
  assert.deepEqual(pmGroupChange(p, "priority", t, "high", "low"), [{ field: "priority", value: "low" }]);
  assert.deepEqual(pmGroupChange(p, "tags", t, "tA", "none"), [{ field: "tags", value: ["tB"] }]);
  assert.deepEqual(pmGroupChange(p, "tags", t, "tA", "tB"), [{ field: "tags", value: ["tB"] }]);
  assert.deepEqual(pmGroupChange(p, "assignees", t, "none", "m1"), [{ field: "assignees", value: ["m1"] }]);
  assert.deepEqual(pmGroupChange(p, "tags", t, "tA", "tA"), []);
});

test("보드 — 열은 그룹(없으면 상태), 카드는 맨 위 작업, flat 이면 하위 작업도 카드", () => {
  const p = project([
    task("a", "todo"),
    task("a1", "done", { parentId: "a" }),
    task("b", "doing"),
  ]);
  const cols = (o: Partial<PmViewConfig>) =>
    pmBoardColumns(p, cfg(o), "", TODAY).map((c) => [c.group.key, c.cards.map((k) => k.task.id)]);
  assert.deepEqual(cols({ groupBy: null }), [["todo", ["a"]], ["doing", ["b"]], ["done", []]]);
  assert.deepEqual(cols({ subtasks: "flat" }), [["todo", ["a"]], ["doing", ["b"]], ["done", ["a1"]]]);
  const a = pmBoardColumns(p, cfg({}), "", TODAY)[0].cards[0];
  assert.deepEqual([a.key, a.childCount, a.childDoneCount], ["todo:a", 1, 1]);
});

test("보드 놓을 자리 — 카드 위/아래 · 열 끝 · 빈 열 · 자기 카드", () => {
  const p = project([task("a", "todo"), task("b", "todo"), task("c", "doing")]);
  const cols = pmBoardColumns(p, cfg({}), "", TODAY);
  assert.deepEqual(pmBoardDropTarget(cols, p.tasks, "c", "todo", "b", false), { groupKey: "todo", beforeId: "b" });
  assert.deepEqual(pmBoardDropTarget(cols, p.tasks, "c", "todo", "a", true), { groupKey: "todo", beforeId: "b" });
  assert.deepEqual(pmBoardDropTarget(cols, p.tasks, "a", "todo", null, false), { groupKey: "todo", beforeId: "c" });
  assert.deepEqual(pmBoardDropTarget(cols, p.tasks, "a", "done", null, false), { groupKey: "done", beforeId: null });
  assert.deepEqual(pmBoardDropTarget(cols, p.tasks, "a", "todo", "a", false), { groupKey: "todo", beforeId: "b" });
  assert.equal(pmBoardDropTarget(cols, p.tasks, "a", "nope", null, false), null);
});

test("드롭 계획 — 수동이면 자리+그룹, 제자리면 없음, 정렬 중이면 그룹 값만", () => {
  const p = project([task("a", "todo"), task("b", "todo"), task("c", "doing")]);
  const a = p.tasks[0];
  assert.deepEqual(pmDropPlan(p, "status", false, a, "todo", { groupKey: "doing", beforeId: "c" }), {
    kind: "move", beforeId: "c", changes: [{ field: "status", value: "doing" }],
  });
  assert.deepEqual(pmDropPlan(p, "status", false, a, "todo", { groupKey: "todo", beforeId: "b" }), { kind: "none" });
  assert.deepEqual(pmDropPlan(p, "status", false, a, "todo", { groupKey: "todo", beforeId: null }), {
    kind: "move", beforeId: null, changes: [],
  });
  assert.deepEqual(pmDropPlan(p, "status", true, a, "todo", { groupKey: "doing", beforeId: "c" }), {
    kind: "change", changes: [{ field: "status", value: "doing" }],
  });
  assert.deepEqual(pmDropPlan(p, "status", true, a, "todo", { groupKey: "todo", beforeId: null }), { kind: "none" });
  assert.deepEqual(pmDropPlan(p, null, true, a, null, { groupKey: null, beforeId: null }), { kind: "none" });
});

test("목록 놓을 자리는 그룹 key 를 돌려준다 — 우선순위 그룹 헤더 위 = 그 그룹 맨 위", () => {
  const p = project([task("a", "todo", { priority: "high" }), task("b", "todo")]);
  const rows = layout(p, { config: { groupBy: "priority" } });
  const b = rows.find((r) => r.kind === "task" && r.task.id === "b") as PmTaskRow;
  const highIdx = rows.findIndex((r) => r.kind === "group" && r.group.key === "high");
  assert.deepEqual(pmRowDropTarget(rows, p.tasks, b, highIdx, false), { beforeId: "a", groupKey: "high" });
  assert.equal(b.groupKey, "none");
});

test("필터 폼 ↔ 규칙 — 왕복, 폼이 모르는 규칙은 남는다", () => {
  const prev: PmFilterRule[] = [
    { field: "title", cmp: "contains", value: ["x"] },
    { field: "status", cmp: "is", value: ["todo"] },
    { field: "dueDate", cmp: "before", value: ["today+8"] },
  ];
  const form = pmFilterFormFromRules(prev);
  assert.deepEqual(form, { status: ["todo"], priority: [], assignees: [], tags: [], due: "week" });
  const next = pmFilterRulesFromForm({ ...form, priority: ["none"], due: "overdue" }, prev);
  assert.deepEqual(next, [
    { field: "title", cmp: "contains", value: ["x"] },
    { field: "status", cmp: "is", value: ["todo"] },
    { field: "priority", cmp: "is", value: ["none"] },
    { field: "dueDate", cmp: "before", value: ["today"] },
  ]);
  assert.deepEqual(pmFilterRulesFromForm({ ...form, status: [], due: "any" }, prev), [
    { field: "title", cmp: "contains", value: ["x"] },
  ]);
  assert.equal(pmFilterFormFromRules([{ field: "dueDate", cmp: "empty", value: [] }]).due, "none");
});

test("상태 관리 — 이동 · 삭제 계획(같은 종류로) · 종류의 마지막은 못 지운다 · 안 쓴 색", () => {
  const p = project([task("a", "doing"), task("b", "doing", { deletedAt: NOW })]);
  p.statuses.splice(2, 0, { id: "review", name: "Review", color: "#ddd", kind: "active" });
  assert.deepEqual(pmStatusMoved(p.statuses, "doing", 1).map((s) => s.id), ["todo", "review", "doing", "done"]);
  assert.deepEqual(pmStatusMoved(p.statuses, "todo", -1).map((s) => s.id), ["todo", "doing", "review", "done"]);
  const plan = pmStatusDeletePlan(p, "doing");
  assert.ok(plan);
  assert.deepEqual(plan.remap, { doing: "review" });
  assert.equal(plan.count, 1);
  assert.deepEqual(plan.statuses.map((s) => s.id), ["todo", "review", "done"]);
  assert.equal(pmStatusDeletePlan(p, "done"), null);
  assert.equal(pmStatusDeletePlan(p, "todo"), null);
  assert.equal(pmUnusedColor(["#aaa", "#BBB", "#ccc"], ["#AAA", "#bbb"]), "#ccc");
  assert.equal(pmUnusedColor(["#aaa", "#bbb"], ["#aaa", "#bbb", "#x"]), "#bbb");
});

test("뷰 — 새 이름은 겹치면 번호, 저장은 제자리 교체 · 없으면 끝, 마지막 뷰는 안 지운다", () => {
  assert.equal(pmNextViewName("Board", ["List"]), "Board");
  assert.equal(pmNextViewName("Board", ["Board", "Board 2"]), "Board 3");
  const v = (id: string, name: string) => ({ id, name, kind: "list" as const, config: cfg() });
  const p = { ...project([]), views: [v("v1", "A"), v("v2", "B")] };
  assert.deepEqual(pmApplySaveView(p, v("v1", "A2")).views.map((x) => x.name), ["A2", "B"]);
  assert.deepEqual(pmApplySaveView(p, v("v3", "C")).views.map((x) => x.id), ["v1", "v2", "v3"]);
  const one = pmApplyDeleteView(p, "v1");
  assert.deepEqual(one.views.map((x) => x.id), ["v2"]);
  assert.equal(pmApplyDeleteView(one, "v2").views.length, 1);
});

test("뷰 순서 — 지금 뷰 id 의 순열일 때만 재배열, 아니면 그대로", () => {
  const v = (id: string) => ({ id, name: id, kind: "list" as const, config: cfg() });
  const p = { ...project([]), views: [v("v1"), v("v2"), v("v3")] };
  assert.deepEqual(pmApplyReorderViews(p, ["v3", "v1", "v2"]).views.map((x) => x.id), ["v3", "v1", "v2"]);
  for (const bad of [["v3", "v1"], ["v3", "v1", "nope"], ["v3", "v3", "v1"], ["v3", "v1", "v2", "v2"]]) {
    assert.equal(pmApplyReorderViews(p, bad), p, bad.join(","));
  }
});
