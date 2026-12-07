// 파일 매니저 목록 정렬·형식 라벨 — 순수 함수. React·tauri·i18n import 금지:
// `node --test`(tests/unit/fm-entry-sort.test.ts)가 이 파일을 그대로 실행한다.

import type { FmEntry } from "./ipc";

export type FmSortKey = "name" | "mtime" | "type" | "size";
export interface FmTypeLabels {
  folder: string;
  link: string;
  file: string;
}

const fmCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** 형식 열 값 — 파일은 확장자 대문자. `.gitconfig` 처럼 점으로 시작하거나 확장자가 없으면 "파일". */
export function fmEntryTypeLabel(e: FmEntry, labels: FmTypeLabels): string {
  switch (e.kind) {
    case "dir":
      return labels.folder;
    case "symlink":
      return labels.link;
    case "other":
      return "";
    case "file": {
      const dot = e.name.lastIndexOf(".");
      return dot <= 0 || dot === e.name.length - 1 ? labels.file : e.name.slice(dot + 1).toUpperCase();
    }
    default: {
      const never: never = e.kind;
      return never;
    }
  }
}

/**
 * 이름·형식은 폴더를 먼저(방향 무관) 두고, 수정 날짜·크기는 폴더·파일을 가르지 않고 값 하나로 줄 세운다 —
 * 폴더를 먼저 두면 날짜 오름차순인데 최근 폴더 뒤에 옛 파일이 와서 순서가 틀려 보인다(사용자 지적).
 * 값이 같으면 이름 오름차순. 폴더 크기는 `dirSize` 가 아직 모르면 0.
 */
export function fmSortEntries(
  list: FmEntry[],
  key: FmSortKey,
  desc: boolean,
  labels: FmTypeLabels,
  dirSize: (name: string) => number | undefined,
): FmEntry[] {
  const dir = desc ? -1 : 1;
  const sizeOf = (e: FmEntry) => (e.kind === "dir" ? (dirSize(e.name) ?? 0) : e.size);
  return [...list].sort((a, b) => {
    if (key === "name" || key === "type") {
      const ad = a.kind === "dir";
      if (ad !== (b.kind === "dir")) return ad ? -1 : 1;
      if (key === "name") return fmCollator.compare(a.name, b.name) * dir;
    }
    let c = 0;
    if (key === "type") c = fmCollator.compare(fmEntryTypeLabel(a, labels), fmEntryTypeLabel(b, labels));
    else if (key === "mtime") c = (a.mtimeMs ?? 0) - (b.mtimeMs ?? 0);
    else c = sizeOf(a) - sizeOf(b);
    return c !== 0 ? c * dir : fmCollator.compare(a.name, b.name);
  });
}
