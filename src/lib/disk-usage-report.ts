// 디스크 사용량 보고서 — 스캔 결과를 LLM 에 붙여 넣을 텍스트로 만든다(리소스 모니터 › 디스크 › 보고서 복사).
// 런타임 import 는 하지 않는다: `npm run test:unit`(node --test)이 이 파일을 그대로 읽어야 해서
// ipc.ts·format.ts(i18n 스토어를 끌고 온다)는 타입만 가져오고, 크기 표기는 호출부가 formatBytes 를 넘긴다.

import type { DiskRoot, DiskScanStatus, DiskTopFile, DiskTreemapNode } from "./ipc";

/** `disk_treemap` 의 깊이 상한(disk_scan.rs TREEMAP_MAX_DEPTH) — 이보다 깊게 달라고 해도 Rust 가 자른다. */
const DISK_REPORT_TREE_DEPTH = 4;
/** 깊이 한도에서 잘린 가지를 한 번 더 받아 올 개수 — 호출이 순차라 많을수록 버튼이 오래 묶인다. */
const DISK_REPORT_MAX_REFETCH = 30;
const DISK_REPORT_MAX_FOLDER_LINES = 300;
const DISK_REPORT_MAX_FILES = 100;
const DISK_REPORT_MIN_THRESHOLD = 100 * 1024 * 1024;

/** 스캔 루트 + rel + name → 절대경로 ("탐색기에서 열기"용). 루트의 구분자를 따른다. */
export function absPath(root: string, rel: string, name?: string): string {
  const sep = root.includes("\\") ? "\\" : "/";
  const base = root.endsWith(sep) ? root.slice(0, -1) : root;
  const parts = [base, ...rel.split(/[/\\]/).filter(Boolean)];
  if (name) parts.push(name);
  return parts.join(sep);
}

export function fmtDate(ms: number | null): string {
  if (!ms) return "—";
  const d = new Date(ms);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(
    d.getDate(),
  ).padStart(2, "0")}`;
}

function fmtDateTime(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${fmtDate(d.getTime())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** 폴더 임계값 — 이보다 작은 폴더는 보고서에 싣지 않는다(작은 스캔은 100MB, 큰 스캔은 전체의 0.2%). */
export function diskReportThreshold(scanBytes: number): number {
  return Math.max(DISK_REPORT_MIN_THRESHOLD, scanBytes / 500);
}

/** text-sysmon.ts 의 `diskUsage.report` — 문구는 카탈로그에만 둔다(e2e 66). */
export interface DiskUsageReportLabels {
  title: string;
  root: string;
  generatedAt: string;
  total: (bytes: string, allocated: string | null) => string;
  counts: (files: number, dirs: number) => string;
  volume: (free: string, total: string) => string;
  skipped: (count: number) => string;
  threshold: (size: string) => string;
  foldersTitle: string;
  foldersNote: string;
  ownFiles: (count: number, size: string) => string;
  omittedFolders: (count: number, max: number) => string;
  branchFailed: (path: string, error: string) => string;
  noFolders: string;
  filesTitle: (count: number) => string;
  filesNote: string;
  noFiles: string;
}

export interface DiskReportBranchFailure {
  rel: string;
  error: string;
}

export interface DiskUsageReportInput {
  scan: Pick<DiskScanStatus, "root" | "bytes" | "alloc" | "files" | "dirs" | "skipped">;
  volume: Pick<DiskRoot, "total" | "available"> | null;
  tree: DiskTreemapNode;
  failedBranches: DiskReportBranchFailure[];
  topFiles: DiskTopFile[];
  generatedAt: Date;
  formatBytes: (bytes: number) => string;
  labels: DiskUsageReportLabels;
}

interface FolderEntry {
  node: DiskTreemapNode;
  depth: number;
  lines: number; // 폴더 줄 + (직속 파일 몫이 크면) 그 줄
}

export function buildDiskUsageReport(input: DiskUsageReportInput): string {
  const { scan, labels: t, formatBytes: size } = input;
  const root = scan.root ?? "";
  const threshold = diskReportThreshold(scan.bytes);
  const out: string[] = [`# ${t.title}`, "", `${t.root}: ${root}`];
  out.push(`${t.generatedAt}: ${fmtDateTime(input.generatedAt)}`);
  // 할당 크기가 0.5% 이상 다르면(압축·스파스 볼륨) 함께 — 스캔 완료 줄과 같은 규칙.
  const allocDiffers = Math.abs(scan.alloc - scan.bytes) > scan.bytes * 0.005;
  out.push(t.total(size(scan.bytes), allocDiffers ? size(scan.alloc) : null));
  out.push(t.counts(scan.files, scan.dirs));
  if (input.volume) out.push(t.volume(size(input.volume.available), size(input.volume.total)));
  if (scan.skipped > 0) out.push(t.skipped(scan.skipped));
  out.push(t.threshold(size(threshold)));

  // ── 큰 폴더: 트리 순서(부모 → 자식, 형제는 크기 내림차순)로 임계값 이상만 ──
  const entries: FolderEntry[] = [];
  const walk = (node: DiskTreemapNode, depth: number) => {
    if (node.bytes < threshold) return; // 자식은 부모보다 클 수 없다 — 가지째 끝
    entries.push({ node, depth, lines: node.ownBytes >= threshold ? 2 : 1 });
    for (const c of [...node.children].sort((a, b) => b.bytes - a.bytes)) walk(c, depth + 1);
  };
  walk(input.tree, 0);

  // 줄 수 상한 — 큰 폴더부터 담고, 들어가지 않는 첫 폴더에서 멈춘다(그보다 작은 건 전부 뺀다).
  // 안정 정렬이라 크기가 같으면 트리 순서(부모 먼저)를 지켜, 남긴 자식의 부모가 빠지지 않는다.
  const kept = new Set<FolderEntry>();
  let used = 0;
  for (const e of [...entries].sort((a, b) => b.node.bytes - a.node.bytes)) {
    if (used + e.lines > DISK_REPORT_MAX_FOLDER_LINES) break;
    kept.add(e);
    used += e.lines;
  }

  out.push("", `## ${t.foldersTitle}`, t.foldersNote);
  if (entries.length === 0) out.push(t.noFolders);
  for (const e of entries) {
    if (!kept.has(e)) continue;
    const indent = "  ".repeat(e.depth);
    // 루트 줄은 스캔 루트를 그대로 — absPath 는 끝 구분자를 떼서 드라이브 루트가 "C:"(현재 폴더 뜻)가 된다.
    const path = e.node.rel ? absPath(root, e.node.rel) : root;
    out.push(`${indent}${size(e.node.bytes)}  ${path}`);
    if (e.lines === 2) out.push(`${indent}  ${t.ownFiles(e.node.ownFiles, size(e.node.ownBytes))}`);
  }
  if (kept.size < entries.length) {
    out.push(t.omittedFolders(entries.length - kept.size, DISK_REPORT_MAX_FOLDER_LINES));
  }
  for (const f of input.failedBranches) out.push(t.branchFailed(absPath(root, f.rel), f.error));

  // ── 큰 파일 ──
  const files = input.topFiles.slice(0, DISK_REPORT_MAX_FILES);
  out.push("", `## ${t.filesTitle(files.length)}`, t.filesNote);
  if (files.length === 0) out.push(t.noFiles);
  for (const f of files) out.push(`${size(f.bytes)}  ${fmtDate(f.modified)}  ${f.path}`);

  return `${out.join("\n")}\n`;
}

/** 트리 수집 — 루트에서 깊이 4까지 받고, 그 한도에서 잘린 큰 가지(최대 30개)만 한 번 더 받아 잇는다.
 *  `fetchTree` 는 `ipc.diskTreemap` — IPC 를 이 파일에 들이지 않으려고 호출부가 넘긴다.
 *  가지 하나가 실패해도 보고서는 낸다: 그 가지는 잘린 채로 두고 실패 목록에 남겨 보고서가 밝힌다. */
export async function collectDiskReportTree(
  scanBytes: number,
  fetchTree: (rel: string, depth: number) => Promise<DiskTreemapNode>,
  describeError: (e: unknown) => string,
): Promise<{ tree: DiskTreemapNode; failedBranches: DiskReportBranchFailure[] }> {
  const tree = await fetchTree("", DISK_REPORT_TREE_DEPTH);
  const threshold = diskReportThreshold(scanBytes);
  // 잘린 노드 = 한도 깊이에 있고 자식이 없는데 하위 폴더 몫(otherBytes)이 임계값 이상 — 그보다 작으면
  // 다시 받아 봐야 임계값을 넘는 하위 폴더가 나올 수 없다.
  const cut: DiskTreemapNode[] = [];
  const walk = (node: DiskTreemapNode, depth: number) => {
    if (depth === DISK_REPORT_TREE_DEPTH) {
      if (node.children.length === 0 && node.otherBytes >= threshold) cut.push(node);
      return;
    }
    for (const c of node.children) walk(c, depth + 1);
  };
  walk(tree, 0);
  cut.sort((a, b) => b.bytes - a.bytes);

  const failedBranches: DiskReportBranchFailure[] = [];
  // 순차 — Rust 쪽은 스캔 락 하나를 잡고 돈다. 동시에 던져 봐야 줄만 서고 시한(20초)만 먹는다.
  for (const node of cut.slice(0, DISK_REPORT_MAX_REFETCH)) {
    try {
      const sub = await fetchTree(node.rel, DISK_REPORT_TREE_DEPTH);
      node.children = sub.children;
      node.otherBytes = sub.otherBytes;
    } catch (e) {
      failedBranches.push({ rel: node.rel, error: describeError(e) });
    }
  }
  return { tree, failedBranches };
}
