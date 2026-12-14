// 코드 지도(DOCS/code-map-design.md) — 창 · 기능 모음 타일 · 들어가는 문(사이드바 · 커밋 상세 · 세션 기록).

import { defineText } from "./define-text";
import { fmtInt, plural } from "./format-locale";

const ko = {
  name: "코드 지도",
  windowTitle: (project: string) => `${project} — 코드 지도`,
  buttonTitle: "지금 고른 프로젝트를 한 장의 지도로 보고, 바뀐 곳을 색으로 봅니다",
  buttonNoProject: "코드 지도는 프로젝트 단위입니다 — 사이드바에서 프로젝트를 먼저 고르세요",
  openFromCommit: "지도에서 보기",
  openFromCommitTitle: "이 커밋이 바꾼 곳을 코드 지도에서 봅니다",
  openFromSession: "이 세션이 고친 곳",
  openFromSessionTitle: "이 세션이 고친 파일을 코드 지도에서 봅니다",
  openFromSessionNoProject: "이 세션의 작업 경로를 품은 등록 프로젝트가 없습니다",

  sourceWorktree: "작업트리",
  sourceCommit: "커밋",
  sourceSession: "세션",
  sourceChurn: "최근 변경",
  sourceWorktreeTitle: "커밋하지 않은 변경(추적하지 않는 새 파일 포함)",
  sourceCommitTitle: "커밋 하나가 바꾼 곳",
  sourceSessionTitle: "Claude · Codex 세션 하나가 고친 곳",
  sourceChurnTitle: "최근 며칠 동안 커밋이 건드린 곳",
  days: (n: number) => `${n}일`,
  daysTitle: (n: number) => `최근 ${n}일`,
  atlasTab: "Atlas",
  atlasTabTitle: "Atlas 가 만든 구조 지도(.atlas/atlas.html)를 엽니다",
  atlasReload: "새로 고침",
  atlasReloadTitle: "Atlas 를 다시 빌드한 뒤 누르면 새 지도를 읽습니다",

  viewAll: "전체 지도",
  viewChanged: "바뀐 곳만",
  viewAllTitle: "칸 넓이 = 파일 크기 · 바뀐 칸만 색",
  viewChangedTitle: "바뀐 파일만 · 칸 넓이 = 바뀐 양",

  crumbTitle: (path: string) => `${path} 로 돌아가기`,
  summaryLines: (files: number, added: number, deleted: number) =>
    `파일 ${fmtInt(files)} · +${fmtInt(added)} −${fmtInt(deleted)}`,
  summaryTouches: (files: number, touches: number) => `파일 ${fmtInt(files)} · 고친 횟수 ${fmtInt(touches)}`,
  churnCommits: (n: number) => `커밋 ${fmtInt(n)}개`,
  legendLess: "안 바뀜",
  legendMore: "많이",
  legendTitleLines: "색의 진하기 = 바뀐 줄 수(1–9 · 10–49 · 50–199 · 200+)",
  legendTitleTouches: "색의 진하기 = 고친 횟수(1 · 2–3 · 4–7 · 8+)",

  loading: "지도를 그리는 중…",
  loadFailed: "지도를 불러오지 못했습니다",
  notARepo: "git 저장소가 아닙니다",
  notARepoHint: "코드 지도는 git 저장소의 변경을 그립니다. 폴더 크기는 디스크 사용량에서 볼 수 있습니다.",
  retry: "다시 시도",
  pickCommit: "왼쪽 목록에서 커밋을 고르세요",
  pickSession: "왼쪽 목록에서 세션을 고르세요",
  sessionsLoading: "세션 목록을 읽는 중…",
  sessionsLoadFailed: "세션 목록을 불러오지 못했습니다",
  noSessions: "이 프로젝트에서 연 세션이 없습니다",
  untitled: "(제목 없음)",
  emptyMap: "그릴 파일이 없습니다",
  noChanges: "바뀐 파일이 없습니다",

  limitSession: "Edit · Write · apply_patch 로 고친 파일입니다. 셸 명령으로 바꾼 파일은 빠집니다.",
  limitTruncated: (n: number) => `커밋 ${fmtInt(n)}개에서 잘랐습니다 — 더 오래된 변경은 빠졌습니다.`,
  limitMerge: "병합 커밋은 첫 부모와의 차이입니다.",

  listHeading: (n: number) => `바뀐 파일 ${fmtInt(n)}`,
  listOrderLines: "많이 바뀐 순",
  listOrderTouches: "많이 고친 순",
  touchesShort: (n: number) => `${fmtInt(n)}회`,
  binaryBadge: "이진",
  missingBadge: "없음",
  missingCannotOpen: "지금은 없는 파일이라 열 수 없습니다",
  offMap: (n: number) => `저장소 밖 ${fmtInt(n)}개`,
  offMapMore: (n: number) => `…외 ${fmtInt(n)}개`,

  cellLines: (path: string, added: number, deleted: number, level: number) =>
    `${path}\n+${fmtInt(added)} −${fmtInt(deleted)} · 단계 ${level}`,
  cellTouches: (path: string, touches: number, level: number) =>
    `${path}\n고친 횟수 ${fmtInt(touches)} · 단계 ${level}`,
  cellDir: (path: string, files: number) => `${path}\n바뀐 파일 ${fmtInt(files)} · 누르면 들어갑니다`,
  cellBinary: "이진 파일",
  cellMissing: "지금은 없는 파일",
};

export const codeMapText = defineText(ko, {
  en: {
    name: "Code map",
    windowTitle: (project) => `${project} — Code map`,
    buttonTitle: "See the selected project as one map, with what changed in color",
    buttonNoProject: "The code map works per project — select a project in the sidebar first",
    openFromCommit: "Show on map",
    openFromCommitTitle: "See what this commit changed on the code map",
    openFromSession: "Files this session changed",
    openFromSessionTitle: "See the files this session changed on the code map",
    openFromSessionNoProject: "No registered project contains this session's working folder",

    sourceWorktree: "Working tree",
    sourceCommit: "Commit",
    sourceSession: "Session",
    sourceChurn: "Recent changes",
    sourceWorktreeTitle: "Uncommitted changes (including new untracked files)",
    sourceCommitTitle: "What one commit changed",
    sourceSessionTitle: "What one Claude · Codex session changed",
    sourceChurnTitle: "What commits touched in the last few days",
    days: (n) => `${n}d`,
    daysTitle: (n) => `Last ${n} ${plural(n, "day", "days")}`,
    atlasTab: "Atlas",
    atlasTabTitle: "Open the structure map Atlas built (.atlas/atlas.html)",
    atlasReload: "Reload",
    atlasReloadTitle: "After rebuilding Atlas, click to load the new map",

    viewAll: "Whole map",
    viewChanged: "Changed only",
    viewAllTitle: "Area = file size · only changed cells are colored",
    viewChangedTitle: "Changed files only · area = amount changed",

    crumbTitle: (path) => `Back to ${path}`,
    summaryLines: (files, added, deleted) =>
      `${fmtInt(files)} ${plural(files, "file", "files")} · +${fmtInt(added)} −${fmtInt(deleted)}`,
    summaryTouches: (files, touches) =>
      `${fmtInt(files)} ${plural(files, "file", "files")} · ${fmtInt(touches)} ${plural(touches, "edit", "edits")}`,
    churnCommits: (n) => `${fmtInt(n)} ${plural(n, "commit", "commits")}`,
    legendLess: "Unchanged",
    legendMore: "More",
    legendTitleLines: "Shade = lines changed (1–9 · 10–49 · 50–199 · 200+)",
    legendTitleTouches: "Shade = number of edits (1 · 2–3 · 4–7 · 8+)",

    loading: "Drawing the map…",
    loadFailed: "Couldn't load the map",
    notARepo: "Not a git repository",
    notARepoHint: "The code map draws changes in a git repository. For folder sizes, use Disk usage.",
    retry: "Retry",
    pickCommit: "Pick a commit from the list on the left",
    pickSession: "Pick a session from the list on the left",
    sessionsLoading: "Reading sessions…",
    sessionsLoadFailed: "Couldn't load the session list",
    noSessions: "No sessions were opened in this project",
    untitled: "(Untitled)",
    emptyMap: "Nothing to draw",
    noChanges: "No changed files",

    limitSession: "Files changed with Edit · Write · apply_patch. Files changed by shell commands aren't included.",
    limitTruncated: (n) => `Stopped at ${fmtInt(n)} commits — older changes aren't included.`,
    limitMerge: "A merge commit is shown as its difference from the first parent.",

    listHeading: (n) => `${fmtInt(n)} changed ${plural(n, "file", "files")}`,
    listOrderLines: "Most changed first",
    listOrderTouches: "Most edited first",
    touchesShort: (n) => `${fmtInt(n)}×`,
    binaryBadge: "Binary",
    missingBadge: "Gone",
    missingCannotOpen: "This file no longer exists, so it can't be opened",
    offMap: (n) => `${fmtInt(n)} outside the repository`,
    offMapMore: (n) => `…and ${fmtInt(n)} more`,

    cellLines: (path, added, deleted, level) =>
      `${path}\n+${fmtInt(added)} −${fmtInt(deleted)} · level ${level}`,
    cellTouches: (path, touches, level) =>
      `${path}\n${fmtInt(touches)} ${plural(touches, "edit", "edits")} · level ${level}`,
    cellDir: (path, files) => `${path}\n${fmtInt(files)} changed ${plural(files, "file", "files")} · click to open`,
    cellBinary: "Binary file",
    cellMissing: "File no longer exists",
  },
});
