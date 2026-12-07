// 메모 목록 검색 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Memo } from "../../src/lib/ipc.ts";
import { visibleMemos } from "../../src/lib/memo-list.ts";

const at = "2026-01-01T00:00:00Z";
const memo = (id: string, text: string, category?: string): Memo => ({
  id,
  text,
  createdAt: at,
  updatedAt: at,
  ...(category ? { category } : {}),
});
const ids = (list: Memo[]) => list.map((m) => m.id);

const memos = [
  memo("body", "Release checklist"),
  memo("cat", "아무 내용", "Work"),
  memo("both", "work log", "Work"),
  memo("none", "장보기", "Home"),
];

test("본문 또는 카테고리 이름에 걸리면 보인다 — 대소문자 무시", () => {
  assert.deepEqual(ids(visibleMemos(memos, { sort: "manual", filter: { kind: "all" }, query: "WORK" })), ["cat", "both"]);
  assert.deepEqual(ids(visibleMemos(memos, { sort: "manual", filter: { kind: "all" }, query: "release" })), ["body"]);
  assert.deepEqual(ids(visibleMemos(memos, { sort: "manual", filter: { kind: "all" }, query: "없는말" })), []);
});

test("카테고리 필터와는 AND", () => {
  const home = { kind: "category", name: "Home" } as const;
  assert.deepEqual(ids(visibleMemos(memos, { sort: "manual", filter: home, query: "work" })), []);
  assert.deepEqual(ids(visibleMemos(memos, { sort: "manual", filter: { kind: "uncategorized" }, query: "work" })), []);
  assert.deepEqual(ids(visibleMemos(memos, { sort: "manual", filter: home, query: "home" })), ["none"]);
});

test("keepId 는 검색에 안 걸려도 남는다", () => {
  assert.deepEqual(
    ids(visibleMemos(memos, { sort: "manual", filter: { kind: "all" }, query: "release", keepId: "none" })),
    ["body", "none"],
  );
});
