import { create } from "zustand";

// 프로젝트(작업 관리) 화면의 UI 상태 — 창마다 따로다(모달이 뜨는 메인 창과 별도 창 doc-pm 이 각자 가진다).
// 데이터(프로젝트 · 작업)는 여기 두지 않는다 — react-query 캐시가 진실이다(queries/index.ts 의 usePmProject).

const LAST_KEY = "gp:pm-last";

interface PmUiState {
  /** 고른 프로젝트. 목록에 없으면(지워졌거나 처음) 화면이 첫 프로젝트로 떨어진다. */
  projectId: string | null;
  /** 상세 패널에 연 작업 */
  openTaskId: string | null;
  trashOpen: boolean;
  sidebarCollapsed: boolean;
  /** 사이드바의 새 프로젝트 입력줄이 열려 있다 — 빈 상태 화면의 [프로젝트 만들기]도 이걸 연다. */
  creatingProject: boolean;
  /** 접힌 그룹(상태 id) */
  collapsedGroups: Record<string, true>;
  /** 하위 작업을 펼친 작업 id */
  expandedTasks: Record<string, true>;
  /** 작업별 쓰다 만 댓글 — 상세를 닫았다 열어도 남는다(닫을 때 잃는 입력이 없어야 한다, 설계 R-2). */
  commentDrafts: Record<string, string>;
  selectProject: (id: string) => void;
  openTask: (id: string | null) => void;
  setTrashOpen: (open: boolean) => void;
  toggleSidebar: () => void;
  setCreatingProject: (on: boolean) => void;
  toggleGroup: (statusId: string) => void;
  setTaskExpanded: (taskId: string, expanded: boolean) => void;
  setCommentDraft: (taskId: string, text: string) => void;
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
  creatingProject: false,
  collapsedGroups: {},
  expandedTasks: {},
  commentDrafts: {},
  selectProject: (id) => {
    localStorage.setItem(LAST_KEY, id);
    set((s) => (s.projectId === id ? s : { projectId: id, openTaskId: null, trashOpen: false }));
  },
  openTask: (id) => set({ openTaskId: id }),
  setTrashOpen: (open) => set({ trashOpen: open, openTaskId: null }),
  toggleSidebar: () => set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),
  setCreatingProject: (on) => set(on ? { creatingProject: true, sidebarCollapsed: false } : { creatingProject: false }),
  toggleGroup: (statusId) =>
    set((s) => ({ collapsedGroups: toggled(s.collapsedGroups, statusId, !(statusId in s.collapsedGroups)) })),
  setTaskExpanded: (taskId, expanded) => set((s) => ({ expandedTasks: toggled(s.expandedTasks, taskId, expanded) })),
  setCommentDraft: (taskId, text) =>
    set((s) => {
      const next = { ...s.commentDrafts };
      if (text) next[taskId] = text;
      else delete next[taskId];
      return { commentDrafts: next };
    }),
}));
