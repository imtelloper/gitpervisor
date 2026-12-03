// 프로젝트(작업 관리) 뷰 엔진 · 낙관적 적용 단위 테스트 — `npm run test:unit`(node --test, 타입만 지우고 실행).

import assert from "node:assert/strict";
import { test } from "node:test";

import type { PmProject, PmTask } from "../../src/lib/pm-types.ts";
import {
  pmApplyCreateTask,
  pmApplyDeleteTasks,
  pmApplyMoveTasks,
  pmApplyRestoreTasks,
  pmApplyTaskChanges,
} from "../../src/lib/pm-optimistic.ts";
import {
  pmRowDropTarget,
  pmRowsLayout,
  pmSubtaskCounts,
  pmTrashRoots,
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
    tags: [],
    members: [],
    views: [],
    tasks,
    createdAt: NOW,
  };
}

const opts = (o: Partial<{ collapsed: string[]; expanded: string[]; showDone: boolean }> = {}) => ({
  collapsedGroups: new Set(o.collapsed ?? []),
  expandedTasks: new Set(o.expanded ?? []),
  showDone: o.showDone ?? true,
});

/** 행 배열을 읽기 쉬운 한 줄씩으로 — "g:상태", "t:id@깊이", "q:상태". */
function shape(rows: PmRow[]): string[] {
  return rows.map((r) =>
    r.kind === "group" ? `g:${r.status.id}` : r.kind === "task" ? `t:${r.task.id}@${r.depth}` : `q:${r.statusId}`,
  );
}

test("그룹은 상태 배열 순서, 그룹 안은 tasks 배열 순서", () => {
  const p = project([task("b", "doing"), task("a", "todo"), task("c", "todo"), task("d", "done")]);
  assert.deepEqual(shape(pmRowsLayout(p, opts())), [
    "g:todo", "t:a@0", "t:c@0", "q:todo",
    "g:doing", "t:b@0", "q:doing",
    "g:done", "t:d@0", "q:done",
  ]);
});

test("접힌 그룹은 헤더만 — 행도 빠른 추가도 없다, 개수는 그대로", () => {
  const p = project([task("a", "todo"), task("b", "todo")]);
  const rows = pmRowsLayout(p, opts({ collapsed: ["todo"] }));
  assert.deepEqual(shape(rows).slice(0, 2), ["g:todo", "g:doing"]);
  const head = rows[0];
  assert.ok(head.kind === "group" && head.collapsed && head.count === 2);
});

test("휴지통 작업은 빠진다", () => {
  const p = project([task("a", "todo"), task("x", "todo", { deletedAt: NOW })]);
  assert.deepEqual(shape(pmRowsLayout(p, opts())).slice(0, 3), ["g:todo", "t:a@0", "q:todo"]);
});

test("완료 숨김 — done 그룹과 완료된 하위 작업이 빠진다", () => {
  const p = project([
    task("a", "todo"),
    task("a1", "done", { parentId: "a" }),
    task("a2", "todo", { parentId: "a" }),
    task("d", "done"),
  ]);
  const s = shape(pmRowsLayout(p, opts({ showDone: false, expanded: ["a"] })));
  assert.deepEqual(s, ["g:todo", "t:a@0", "t:a2@1", "q:todo", "g:doing", "q:doing"]);
});

test("하위 작업은 부모가 펼쳐졌을 때만, 깊이를 달고 부모 아래에", () => {
  const p = project([
    task("a", "todo"),
    task("a1", "todo", { parentId: "a" }),
    task("a1x", "todo", { parentId: "a1" }),
  ]);
  assert.deepEqual(shape(pmRowsLayout(p, opts())).slice(0, 3), ["g:todo", "t:a@0", "q:todo"]);
  assert.deepEqual(shape(pmRowsLayout(p, opts({ expanded: ["a"] }))).slice(0, 4), ["g:todo", "t:a@0", "t:a1@1", "q:todo"]);
  assert.deepEqual(shape(pmRowsLayout(p, opts({ expanded: ["a", "a1"] }))).slice(0, 5), [
    "g:todo", "t:a@0", "t:a1@1", "t:a1x@2", "q:todo",
  ]);
  const row = pmRowsLayout(p, opts()).find((r) => r.kind === "task" && r.task.id === "a");
  assert.ok(row?.kind === "task" && row.childCount === 1 && !row.expanded);
});

test("부모와 다른 상태의 하위 작업은 부모 그룹에 중첩되고 자기 그룹엔 안 나온다", () => {
  // 두 곳에 그리면 같은 작업이 두 번 보인다 — 중첩 자리 하나만(pmRowsLayout 주석).
  const p = project([task("a", "todo"), task("a1", "doing", { parentId: "a" })]);
  const rows = pmRowsLayout(p, opts({ expanded: ["a"] }));
  assert.deepEqual(shape(rows), ["g:todo", "t:a@0", "t:a1@1", "q:todo", "g:doing", "q:doing", "g:done", "q:done"]);
  const sub = rows[2];
  assert.ok(sub.kind === "task" && sub.groupStatusId === "todo" && sub.status?.id === "doing");
  const doing = rows[4];
  assert.ok(doing.kind === "group" && doing.count === 0);
});

test("부모가 휴지통에 있는 하위 작업(고아)은 최상위로 올라온다", () => {
  const p = project([task("a", "todo", { deletedAt: NOW }), task("a1", "todo", { parentId: "a" })]);
  assert.deepEqual(shape(pmRowsLayout(p, opts())).slice(0, 3), ["g:todo", "t:a1@0", "q:todo"]);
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
  const rows = pmRowsLayout(p, opts());
  const dragged = rows.find((r) => r.kind === "task" && r.task.id === "a") as PmTaskRow;
  const cIdx = rows.findIndex((r) => r.kind === "task" && r.task.id === "c");
  assert.deepEqual(pmRowDropTarget(rows, p.tasks, dragged, cIdx, false), { beforeId: "c", statusId: "doing" });
  const bIdx = rows.findIndex((r) => r.kind === "task" && r.task.id === "b");
  assert.deepEqual(pmRowDropTarget(rows, p.tasks, dragged, bIdx, true), { beforeId: "c", statusId: "todo" });
  // 자기 자신 위는 놓을 수 없다
  assert.equal(pmRowDropTarget(rows, p.tasks, dragged, rows.indexOf(dragged), false), null);
});

test("하위 작업은 형제 사이에서만 놓을 수 있다", () => {
  const p = project([task("a", "todo"), task("a1", "todo", { parentId: "a" }), task("a2", "todo", { parentId: "a" }), task("b", "todo")]);
  const rows = pmRowsLayout(p, opts({ expanded: ["a"] }));
  const a2 = rows.find((r) => r.kind === "task" && r.task.id === "a2") as PmTaskRow;
  const a1Idx = rows.findIndex((r) => r.kind === "task" && r.task.id === "a1");
  const bIdx = rows.findIndex((r) => r.kind === "task" && r.task.id === "b");
  assert.deepEqual(pmRowDropTarget(rows, p.tasks, a2, a1Idx, false), { beforeId: "a1", statusId: "todo" });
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
