// 파일 매니저 목록 정렬·형식 라벨 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { FmEntry } from "../../src/lib/ipc.ts";
import { fmEntryTypeLabel, fmSortEntries, type FmTypeLabels } from "../../src/lib/fm-entry-sort.ts";

const labels: FmTypeLabels = { folder: "Folder", link: "Link", file: "File" };
const noSize = () => undefined;
const dir = (name: string, mtimeMs: number | null = null): FmEntry => ({ name, kind: "dir", size: 0, mtimeMs });
const file = (name: string, size = 0, mtimeMs: number | null = null): FmEntry => ({ name, kind: "file", size, mtimeMs });
const names = (list: FmEntry[]) => list.map((e) => e.name);

test("수정 날짜 정렬은 폴더·파일을 가르지 않는다 — 4월 파일이 7월 폴더보다 앞", () => {
  const list = [dir("jul", 700), dir("oct", 1000), file("apr.txt", 1, 400), file("aug.txt", 1, 800), file("none.txt", 1, null)];
  assert.deepEqual(names(fmSortEntries(list, "mtime", false, labels, noSize)), ["none.txt", "apr.txt", "jul", "aug.txt", "oct"]);
  assert.deepEqual(names(fmSortEntries(list, "mtime", true, labels, noSize)), ["oct", "aug.txt", "jul", "apr.txt", "none.txt"]);
});

test("날짜가 같으면 이름순 — 방향과 무관", () => {
  const list = [file("b", 0, 5), file("a", 0, 5), dir("c", 5)];
  assert.deepEqual(names(fmSortEntries(list, "mtime", true, labels, noSize)), ["a", "b", "c"]);
});

test("이름 정렬은 폴더 먼저 — 내림차순이어도", () => {
  const list = [file("a.txt"), dir("z"), file("b10.txt"), file("b2.txt"), dir("m")];
  assert.deepEqual(names(fmSortEntries(list, "name", false, labels, noSize)), ["m", "z", "a.txt", "b2.txt", "b10.txt"]);
  assert.deepEqual(names(fmSortEntries(list, "name", true, labels, noSize)), ["z", "m", "b10.txt", "b2.txt", "a.txt"]);
});

test("형식 정렬 — 폴더 먼저, 형식 문자열, 같은 형식은 이름순", () => {
  const list = [file("b.pdf"), file("a.mp4"), dir("y"), file("a.pdf"), file("README"), dir("x")];
  assert.deepEqual(names(fmSortEntries(list, "type", false, labels, noSize)), ["x", "y", "README", "a.mp4", "a.pdf", "b.pdf"]);
  assert.deepEqual(names(fmSortEntries(list, "type", true, labels, noSize)), ["x", "y", "a.pdf", "b.pdf", "a.mp4", "README"]);
});

test("크기 정렬은 잰 폴더 크기를 쓴다 — 모르는 폴더는 0", () => {
  const sizes = new Map([["big", 5000]]);
  const list = [dir("big"), dir("unknown"), file("mid.bin", 100), file("small.bin", 10)];
  const dirSize = (n: string) => sizes.get(n);
  assert.deepEqual(names(fmSortEntries(list, "size", false, labels, dirSize)), ["unknown", "small.bin", "mid.bin", "big"]);
  assert.deepEqual(names(fmSortEntries(list, "size", true, labels, dirSize)), ["big", "mid.bin", "small.bin", "unknown"]);
});

test("형식 라벨 — 확장자 대문자, 점으로 시작·확장자 없음은 파일, 링크·기타", () => {
  assert.equal(fmEntryTypeLabel(file("report.final.pdf"), labels), "PDF");
  assert.equal(fmEntryTypeLabel(file("clip.Mp4"), labels), "MP4");
  assert.equal(fmEntryTypeLabel(file(".gitconfig"), labels), "File");
  assert.equal(fmEntryTypeLabel(file("Makefile"), labels), "File");
  assert.equal(fmEntryTypeLabel(file("trailing."), labels), "File");
  assert.equal(fmEntryTypeLabel(dir("src"), labels), "Folder");
  assert.equal(fmEntryTypeLabel({ name: "l", kind: "symlink", size: 0, mtimeMs: null }, labels), "Link");
  assert.equal(fmEntryTypeLabel({ name: "p", kind: "other", size: 0, mtimeMs: null }, labels), "");
});
