import { create } from "zustand";

import type { PmAllTasksGroupBy } from "../lib/pm-view-engine";

// 프로젝트(작업 관리) 화면의 UI 상태 — 창마다 따로다(모달이 뜨는 메인 창과 별도 창 doc-pm 이 각자 가진다).
// 데이터(프로젝트 · 작업)는 여기 두지 않는다 — react-query 캐시가 진실이다(queries/index.ts 의 usePmProject).

const LAST_KEY = "gp:pm-last";
/** 프로젝트별 고른 뷰 id — JSON `Record<projectId, viewId>`. gp:pm-last 는 맨 문자열이라 형식을 바꾸지 않고 키를 따로 둔다. */
const VIEWS_KEY = "gp:pm-views";

/** 펼친 작업 · 접은 그룹 — 모달을 닫았다 열거나 앱을 다시 켜도 그대로(창끼리도 같은 origin 이라 공유). JSON 배열. */
const EXPANDED_KEY = "gp:pm-expanded-tasks";
const COLLAPSED_KEY = "gp:pm-collapsed-groups";

// ponytail: 지운 작업 id 도 남는다 — 작업 하나가 수십 바이트라 수천 개가 쌓여야 문제가 된다. 그때 프로젝트 로드 시 정리를 붙인다.
function loadIdSet(key: string): Record<string, true> {
  const raw = localStorage.getItem(key);
  if (!raw) return {};
  try {
    const v: unknown = JSON.parse(raw);
    if (!Array.isArray(v)) return {};
    return Object.fromEntries(v.filter((x): x is string => typeof x === "string").map((x) => [x, true as const]));
  } catch (e) {
    // 깨진 값이면 전부 접힌 처음 상태로 떨어질 뿐이다 — 다음 펼치기가 덮어쓴다.
    console.warn(`[pm] unreadable ${key}`, e);
    return {};
  }
}

function saveIdSet(key: string, set: Record<string, true>): Record<string, true> {
  localStorage.setItem(key, JSON.stringify(Object.keys(set)));
  return set;
}

function loadViewByProject(): Record<string, string> {
  const raw = localStorage.getItem(VIEWS_KEY);
  if (!raw) return {};
  try {
    const v: unknown = JSON.parse(raw);
    if (typeof v !== "object" || v === null) return {};
    return Object.fromEntries(Object.entries(v).filter((e): e is [string, string] => typeof e[1] === "string"));
  } catch (e) {
    // 깨진 값이면 첫 뷰로 떨어질 뿐이다 — 다음 선택이 덮어쓴다.
    console.warn(`[pm] unreadable ${VIEWS_KEY}`, e);
    return {};
  }
}

interface PmUiState {
  /** 고른 프로젝트. 목록에 없으면(지워졌거나 처음) 화면이 첫 프로젝트로 떨어진다. */
  projectId: string | null;
  /** 상세 패널에 연 작업 */
  openTaskId: string | null;
  trashOpen: boolean;
  sidebarCollapsed: boolean;
  /** 캘린더 옆 패널(일정 없음 · 기한 지남) 접힘 */
  calendarSideCollapsed: boolean;
  /** 사이드바의 새 프로젝트 입력줄이 열려 있다 — 빈 상태 화면의 [프로젝트 만들기]도 이걸 연다. */
  creatingProject: boolean;
  /** 프로젝트별 고른 뷰 id. 없거나 지워진 id 면 화면이 첫 뷰를 그린다. */
  viewByProject: Record<string, string>;
  /** 검색어 — 창마다의 임시 상태(뷰에 저장하지 않는다). 프로젝트를 바꾸면 비운다. */
  search: string;
  /** 툴바 [+ 작업] — 지금 뷰의 첫 그룹/열 빠른 추가 입력을 열어 달라는 요청. 그 입력이 열면서 끈다. */
  quickAddFirst: boolean;
  /** 접힌 그룹(pmGroupTasks 의 그룹 key) */
  collapsedGroups: Record<string, true>;
  /** 하위 작업을 펼친 작업 id */
  expandedTasks: Record<string, true>;
  /** 사이드바 "모든 작업" 화면 — 켜져 있으면 프로젝트 화면 대신 그린다. 프로젝트를 고르면 꺼진다. */
  allTasksOpen: boolean;
  /** "모든 작업" 화면의 검색어 · 묶기 · 완료 포함 — 뷰가 아니라 창마다의 상태라 저장하지 않는다. */
  allTasksSearch: string;
  allTasksGroupBy: PmAllTasksGroupBy;
  allTasksIncludeDone: boolean;
  /** 작업별 쓰다 만 댓글 — 상세를 닫았다 열어도 남는다(닫을 때 잃는 입력이 없어야 한다, 설계 R-2). */
  commentDrafts: Record<string, string>;
  selectProject: (id: string) => void;
  openTask: (id: string | null) => void;
  setTrashOpen: (open: boolean) => void;
  toggleSidebar: () => void;
  toggleCalendarSide: () => void;
  setCreatingProject: (on: boolean) => void;
  selectView: (projectId: string, viewId: string) => void;
  setSearch: (search: string) => void;
  setQuickAddFirst: (on: boolean) => void;
  toggleGroup: (groupKey: string) => void;
  setTaskExpanded: (taskId: string, expanded: boolean) => void;
  /** 툴바 [전체 펼치기 · 전체 접기] — 하위 작업이 있는 작업들을 한 번에 */
  setTasksExpanded: (taskIds: readonly string[], expanded: boolean) => void;
  setCommentDraft: (taskId: string, text: string) => void;
  setAllTasksOpen: (open: boolean) => void;
  setAllTasksSearch: (search: string) => void;
  setAllTasksGroupBy: (groupBy: PmAllTasksGroupBy) => void;
  setAllTasksIncludeDone: (on: boolean) => void;
}

function toggled(set: Record<string, true>, id: string, on: boolean): Record<string, true> {
  if (on === (id in set)) return set;
  const next = { ...set };
  if (on) next[id] = true;
  else delete next[id];
  return next;
}

export const usePm = create<PmUiState>((set) => ({
  projectId: localStorage.getItem(LAST_KEY),
  openTaskId: null,
  trashOpen: false,
  sidebarCollapsed: false,
  calendarSideCollapsed: false,
  creatingProject: false,
  viewByProject: loadViewByProject(),
  search: "",
  quickAddFirst: false,
  collapsedGroups: loadIdSet(COLLAPSED_KEY),
  expandedTasks: loadIdSet(EXPANDED_KEY),
  commentDrafts: {},
  allTasksOpen: false,
  allTasksSearch: "",
  allTasksGroupBy: "project",
  allTasksIncludeDone: false,
  selectProject: (id) => {
    localStorage.setItem(LAST_KEY, id);
    set((s) =>
      s.projectId === id
        ? s.allTasksOpen
          ? { allTasksOpen: false }
          : s
        : { projectId: id, openTaskId: null, trashOpen: false, search: "", allTasksOpen: false },
    );
  },
  openTask: (id) => set({ openTaskId: id }),
  setTrashOpen: (open) => set({ trashOpen: open, openTaskId: null }),
  toggleSidebar: () => set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),
  toggleCalendarSide: () => set((s) => ({ calendarSideCollapsed: !s.calendarSideCollapsed })),
  setCreatingProject: (on) => set(on ? { creatingProject: true, sidebarCollapsed: false } : { creatingProject: false }),
  selectView: (projectId, viewId) =>
    set((s) => {
      if (s.viewByProject[projectId] === viewId) return s;
      const viewByProject = { ...s.viewByProject, [projectId]: viewId };
      localStorage.setItem(VIEWS_KEY, JSON.stringify(viewByProject));
      return { viewByProject };
    }),
  setSearch: (search) => set({ search }),
  setQuickAddFirst: (on) => set({ quickAddFirst: on }),
  toggleGroup: (groupKey) =>
    set((s) => ({
      collapsedGroups: saveIdSet(COLLAPSED_KEY, toggled(s.collapsedGroups, groupKey, !(groupKey in s.collapsedGroups))),
    })),
  setTaskExpanded: (taskId, expanded) =>
    set((s) => ({ expandedTasks: saveIdSet(EXPANDED_KEY, toggled(s.expandedTasks, taskId, expanded)) })),
  setTasksExpanded: (taskIds, expanded) =>
    set((s) => ({ expandedTasks: saveIdSet(EXPANDED_KEY, taskIds.reduce((acc, id) => toggled(acc, id, expanded), s.expandedTasks)) })),
  setCommentDraft: (taskId, text) =>
    set((s) => {
      const next = { ...s.commentDrafts };
      if (text) next[taskId] = text;
      else delete next[taskId];
      return { commentDrafts: next };
    }),
  // 상세 · 휴지통을 닫는다 — 안 보이는 층이 남으면 Esc 가 그것부터 "닫아" 한 번 헛돈다.
  setAllTasksOpen: (open) => set(open ? { allTasksOpen: true, openTaskId: null, trashOpen: false } : { allTasksOpen: false }),
  setAllTasksSearch: (allTasksSearch) => set({ allTasksSearch }),
  setAllTasksGroupBy: (allTasksGroupBy) => set({ allTasksGroupBy }),
  setAllTasksIncludeDone: (allTasksIncludeDone) => set({ allTasksIncludeDone }),
}));
