// 디스크 사용량 보고서(리소스 모니터 › 디스크 › 보고서 복사) 단위 테스트 — `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  buildDiskUsageReport,
  collectDiskReportTree,
  type DiskUsageReportInput,
  type DiskUsageReportLabels,
} from "../../src/lib/disk-usage-report.ts";
import type { DiskTreemapNode } from "../../src/lib/ipc";

const MB = 1024 * 1024;
const GB = 1024 * MB;

const labels: DiskUsageReportLabels = {
  title: "REPORT",
  root: "Root",
  generatedAt: "Generated",
  total: (b, a) => `Total ${b}${a ? ` alloc ${a}` : ""}`,
  counts: (f, d) => `files ${f} dirs ${d}`,
  volume: (free, total) => `volume ${free}/${total}`,
  skipped: (n) => `skipped ${n}`,
  threshold: (s) => `threshold ${s}`,
  foldersTitle: "Folders",
  foldersNote: "folder-note",
  ownFiles: (n, s) => `own ${n}: ${s}`,
  omittedFolders: (n, max) => `omitted ${n} (max ${max})`,
  branchFailed: (p, e) => `failed ${p} ${e}`,
  noFolders: "no-folders",
  filesTitle: (n) => `Files ${n}`,
  filesNote: "file-note",
  noFiles: "no-files",
};

// 크기를 바이트 그대로 찍어 줄 대조를 정확하게 한다(실제 앱은 formatBytes 를 넘긴다).
const size = (b: number) => `${b}B`;

function node(rel: string, bytes: number, children: DiskTreemapNode[] = [], ownBytes = 0, otherBytes = 0): DiskTreemapNode {
  return {
    name: rel.split("/").pop() ?? "",
    rel,
    bytes,
    ownBytes,
    ownFiles: ownBytes > 0 ? 7 : 0,
    otherBytes,
    children,
  };
}

function input(tree: DiskTreemapNode, over: Partial<DiskUsageReportInput> = {}): DiskUsageReportInput {
  return {
    scan: { root: "C:\\", bytes: tree.bytes, alloc: tree.bytes, files: 10, dirs: 5, skipped: 0 },
    volume: null,
    tree,
    failedBranches: [],
    topFiles: [],
    generatedAt: new Date(2026, 11, 4, 9, 5),
    formatBytes: size,
    labels,
    ...over,
  };
}

test("임계값(최소 100MB) 미만 폴더는 빠지고, 남은 줄은 크기 + 절대 경로다", () => {
  const tree = node("", 2 * GB, [
    node("Users", 1500 * MB, [node("Users/me", 1200 * MB), node("Users/tiny", 50 * MB)]),
    node("small", 99 * MB),
  ]);
  const text = buildDiskUsageReport(input(tree));
  const lines = text.split("\n");
  assert.ok(lines.includes(`${2 * GB}B  C:\\`), text); // 루트 줄은 스캔 루트 그대로
  assert.ok(lines.includes(`  ${1500 * MB}B  C:\\Users`), text);
  assert.ok(lines.includes(`    ${1200 * MB}B  C:\\Users\\me`), text);
  assert.ok(!text.includes("tiny"), "50MB 폴더가 실렸다");
  assert.ok(!text.includes("small"), "99MB 폴더가 실렸다");
  assert.ok(text.includes("Generated: 2026-12-04 09:05"), text);
});

test("큰 스캔은 임계값이 전체의 1/500 로 오른다 · 직속 파일 몫이 크면 따로 한 줄", () => {
  // 전체 1000GB → 임계값 2GB. 3GB 폴더는 남고 1.5GB 폴더는 빠진다.
  const tree = node("", 1000 * GB, [node("a", 3 * GB, [], 2.5 * GB), node("b", 1.5 * GB)]);
  const text = buildDiskUsageReport(input(tree));
  assert.ok(text.includes(`threshold ${2 * GB}B`), text);
  assert.ok(text.includes(`${3 * GB}B  C:\\a\n    own 7: ${2.5 * GB}B`), text);
  assert.ok(!text.includes("C:\\b"), text);
});

test("300줄 상한 — 작은 폴더부터 빼고 뺀 개수를 밝히며, 트리 순서는 유지한다", () => {
  // 루트 + 자식 400개(모두 임계값 100MB 이상, 크기가 서로 다름) → 401개 중 300개만(루트 + 자식 299개).
  const kids = Array.from({ length: 400 }, (_, i) => node(`d${i}`, (1000 - i) * MB));
  const tree = node("", 40 * GB, kids);
  const text = buildDiskUsageReport(input(tree));
  const folderLines = text.split("\n").filter((l) => /^\s*\d+B {2}C:/.test(l));
  assert.equal(folderLines.length, 300);
  assert.ok(text.includes("omitted 101 (max 300)"), text);
  assert.ok(text.includes("C:\\d298\n"), "남아야 할 폴더가 빠졌다");
  assert.ok(!text.includes("C:\\d299\n"), "가장 작은 쪽이 남았다");
  // 트리 순서: 루트가 맨 앞, 자식은 크기 내림차순.
  assert.match(folderLines[0], /^\d+B {2}C:\\$/);
  assert.ok(folderLines[1].endsWith("C:\\d0") && folderLines[2].endsWith("C:\\d1"));
});

test("큰 파일 줄은 크기  수정일  절대 경로, 최대 100줄", () => {
  const t = new Date(2026, 0, 2, 13, 0).getTime();
  const topFiles = Array.from({ length: 120 }, (_, i) => ({
    path: `D:\\big\\f${i}.bin`,
    bytes: 1000 - i,
    modified: i === 0 ? t : null,
  }));
  const text = buildDiskUsageReport(input(node("", 1 * GB), { topFiles }));
  assert.ok(text.includes("\n1000B  2026-01-02  D:\\big\\f0.bin\n"), text);
  assert.ok(text.includes("\n999B  —  D:\\big\\f1.bin\n"), text);
  assert.ok(text.includes("Files 100"), text);
  assert.ok(text.includes("f99.bin") && !text.includes("f100.bin"));
});

test("머리말 — 할당 크기 차이 · 볼륨 · 접근 불가는 있을 때만", () => {
  const tree = node("", 1 * GB);
  const plain = buildDiskUsageReport(input(tree));
  assert.ok(plain.includes(`Total ${GB}B\n`) && !plain.includes("volume") && !plain.includes("skipped"));
  const rich = buildDiskUsageReport(
    input(tree, {
      scan: { root: "/home", bytes: GB, alloc: GB / 2, files: 1, dirs: 1, skipped: 3 },
      volume: { total: 4 * GB, available: GB },
    }),
  );
  assert.ok(rich.includes(`Total ${GB}B alloc ${GB / 2}B`), rich);
  assert.ok(rich.includes(`volume ${GB}B/${4 * GB}B`) && rich.includes("skipped 3"), rich);
});

test("트리 수집 — 깊이 4에서 잘린 큰 가지만 다시 받아 잇고, 실패한 가지는 보고서에 남긴다", async () => {
  // 루트 → a → a/b → a/b/c → a/b/c/{d(잘림·큰 하위), e(잘림·실패), f(하위 폴더 없음)}
  const level4 = [
    node("a/b/c/d", 900 * MB, [], 0, 800 * MB),
    node("a/b/c/e", 700 * MB, [], 0, 600 * MB),
    node("a/b/c/f", 500 * MB, [], 500 * MB, 0),
  ];
  const root = node("", 3 * GB, [node("a", 2.5 * GB, [node("a/b", 2.2 * GB, [node("a/b/c", 2.1 * GB, level4)])])]);
  const calls: string[] = [];
  const fetchTree = async (rel: string, depth: number) => {
    calls.push(`${rel}@${depth}`);
    if (rel === "") return root;
    if (rel === "a/b/c/d") return node(rel, 900 * MB, [node("a/b/c/d/deep", 800 * MB)]);
    throw new Error("boom");
  };
  const { tree, failedBranches } = await collectDiskReportTree(3 * GB, fetchTree, (e) => String((e as Error).message));
  assert.deepEqual(calls, ["@4", "a/b/c/d@4", "a/b/c/e@4"]); // f 는 하위 폴더가 없어 다시 받지 않는다
  assert.deepEqual(failedBranches, [{ rel: "a/b/c/e", error: "boom" }]);
  const text = buildDiskUsageReport(input(tree, { scan: { root: "/r", bytes: 3 * GB, alloc: 3 * GB, files: 1, dirs: 1, skipped: 0 }, failedBranches }));
  assert.ok(text.includes(`          ${800 * MB}B  /r/a/b/c/d/deep`), text);
  assert.ok(text.includes("failed /r/a/b/c/e boom"), text);
});
