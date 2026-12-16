import { copyWithToast } from "../../lib/clipboard";
import { isMac, isMod } from "../../lib/platform";
import { open } from "@tauri-apps/plugin-dialog";
import {
  ArrowDownUp,
  ArrowUpToLine,
  Bot,
  Code2,
  Copy,
  Download,
  ExternalLink,
  FolderOpen,
  FolderPlus,
  FolderSync,
  GitBranchPlus,
  HardDrive,
  History,
  ChevronDown,
  ChevronRight,
  ImageOff,
  MapIcon,
  Palette,
  Plus,
  RefreshCw,
  Settings as SettingsIcon,
  Sparkles,
  StickyNote,
  Tag,
  Tags,
  Terminal,
  Trash2,
  Upload,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { openTerminalWith, type TerminalAgent, useStartAgent } from "../../lib/agent-launch";
import { openCodeMapWindow, openLogWindow } from "../../lib/floating";
import { openProjectWindow } from "../../lib/project-window";
import type { OpenTarget, Project } from "../../lib/ipc";
import { errorMessage, ipc, isIpcError } from "../../lib/ipc";
import { usePanelWidth } from "../../lib/use-panel-width";
import { NO_COLOR, useProjectColors } from "../../lib/project-color";
import {
  useAddProject,
  useProjects,
  useRefreshProjectSizes,
  useProjectGitOps,
  useRemoveProjectFull,
  useRemoveWorktree,
  useReorderProjects,
  useSetProjectLogo,
  useStatuses,
  useUpdateProjectPath,
  useWorktreeParents,
} from "../../queries";
import { useAgentScanner } from "../../stores/agentActivity";
import { useOccludesWebview } from "../../stores/occlusion";
import { useUi } from "../../stores/ui";
import { ResizeHandle } from "../common/ResizeHandle";
import { ProjectItem } from "./ProjectItem";
import { ProjectTagsDialog } from "./ProjectTagsDialog";
import { WorktreeCreateDialog } from "./WorktreeCreateDialog";

interface MenuState {
  x: number;
  y: number;
  project: Project;
}

interface ProjectTagGroup {
  /** null = 태그 없음 묶음 */
  tag: string | null;
  projects: Project[];
}

/** 첫 태그로 묶는다 — 묶음은 태그 이름순, 태그 없음은 맨 아래, 묶음 안은 들어온 순서 그대로. */
const COLLAPSED_PROJECT_TAGS_KEY = "gp:project-tag-collapsed";
function loadCollapsedProjectTags(): ReadonlySet<string> {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(COLLAPSED_PROJECT_TAGS_KEY) ?? "[]");
    return new Set(Array.isArray(raw) ? raw.filter((v): v is string => typeof v === "string") : []);
  } catch {
    // 손상된 저장값은 "전부 펼침"으로 — 접힘 상태는 잃어도 되는 화면 취향이다.
    return new Set();
  }
}

function groupProjectsByFirstTag(list: Project[]): ProjectTagGroup[] {
  const byTag = new Map<string, Project[]>();
  const untagged: Project[] = [];
  for (const p of list) {
    const tag = p.tags[0];
    if (tag === undefined) {
      untagged.push(p);
      continue;
    }
    const bucket = byTag.get(tag);
    if (bucket) bucket.push(p);
    else byTag.set(tag, [p]);
  }
  const groups: ProjectTagGroup[] = [...byTag]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([tag, projects]) => ({ tag, projects }));
  if (untagged.length > 0) groups.push({ tag: null, projects: untagged });
  return groups;
}

/** 워크트리 자식을 부모 바로 뒤로 — 자식은 자기 순서·태그를 갖지 않고 부모를 따라다닌다(DOCS/agent-worktree-orchestration-design.md §3.4). */
function withWorktreeChildren(list: Project[], childrenOf: ReadonlyMap<string, Project[]>): Project[] {
  return list.flatMap((p) => [p, ...(childrenOf.get(p.id) ?? [])]);
}

function MenuItem({
  icon: Icon,
  label,
  danger,
  disabled,
  onClick,
}: {
  icon: typeof FolderOpen;
  label: string;
  danger?: boolean;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      className={`flex w-full items-center gap-2 px-3 py-1.5 text-left hover:bg-raised disabled:pointer-events-none disabled:opacity-40 ${
        danger ? "text-danger" : "text-fg-muted hover:text-fg"
      }`}
    >
      <Icon size={14} className="shrink-0" />
      {label}
    </button>
  );
}

export function ProjectList() {
  const msg = useMessages();
  const { data: projects } = useProjects();
  const { data: statuses } = useStatuses();
  const addProject = useAddProject();
  const handleRemove = useRemoveProjectFull();
  const updatePath = useUpdateProjectPath();
  const setLogo = useSetProjectLogo();
  const refreshSizes = useRefreshProjectSizes();
  const selectedProjectId = useUi((s) => s.selectedProjectId);
  const selectProject = useUi((s) => s.selectProject);
  const sortByChanges = useUi((s) => s.projectSortByChanges);
  const toggleProjectSort = useUi((s) => s.toggleProjectSort);
  const groupByTag = useUi((s) => s.projectGroupByTag);
  const toggleProjectGroupByTag = useUi((s) => s.toggleProjectGroupByTag);
  const projectColorsOn = useUi((s) => s.projectColorsOn);
  const toggleProjectColors = useUi((s) => s.toggleProjectColors);
  const { width, startResize } = usePanelWidth("gp:projects-width", 240, 170, 440);
  // 행 배경·스트라이프 색 — 이름순 전체 배정이라 표시 순서(정렬·드래그)가 바뀌어도 색은 그대로다.
  const colors = useProjectColors();
  const gitOps = useProjectGitOps();
  const statusById = useMemo(
    () => new Map((statuses ?? []).map((s) => [s.projectId, s])),
    [statuses],
  );

  // 터미널의 AI 에이전트(Claude Code·OpenCode) 작업중/완료 상태를 주기 스캔(1회 마운트)
  useAgentScanner();

  const [menu, setMenu] = useState<MenuState | null>(null);
  const [tagsFor, setTagsFor] = useState<Project | null>(null);
  const [worktreeFor, setWorktreeFor] = useState<Project | null>(null);
  // 우클릭 메뉴가 워크스페이스 영역으로 넘어가면 네이티브 webview에 가린다 — 열린 동안 숨긴다.
  useOccludesWebview(!!menu || !!tagsFor || !!worktreeFor);

  // 워크트리 자식 → 부모. 백엔드가 등록된 것끼리만 짝지으므로 부모는 늘 목록에 있다.
  const { data: worktreeParents } = useWorktreeParents();
  const worktreeChildrenOf = useMemo(() => {
    const m = new Map<string, Project[]>();
    for (const p of projects ?? []) {
      const parent = worktreeParents?.[p.id];
      if (!parent) continue;
      const bucket = m.get(parent);
      if (bucket) bucket.push(p);
      else m.set(parent, [p]);
    }
    return m;
  }, [projects, worktreeParents]);

  // 변경/활동 우선 정렬: 작업트리 변경 있는 프로젝트 → push/pull 대기 → 깨끗한 순.
  // 같은 등급 안에서는 변경 수 많은 순, 그 다음 등록 순서(order)로 안정 정렬.
  // 정렬·태그 묶음·드래그는 최상위(워크트리 아닌 것)만 다룬다 — 자식은 그리기 직전에 부모 뒤로 끼운다.
  const orderedProjects = useMemo(() => {
    const list = (projects ?? []).filter((p) => !worktreeParents?.[p.id]);
    if (!sortByChanges) return list;
    const byId = new Map((statuses ?? []).map((s) => [s.projectId, s]));
    const changeCount = (p: Project) => {
      const s = byId.get(p.id);
      if (!s) return 0;
      return (
        s.staged.length +
        s.unstaged.length +
        s.untracked.length +
        s.conflicted.length +
        s.nestedChanges
      );
    };
    const rank = (p: Project) => {
      const s = byId.get(p.id);
      if (!s) return 3; // 상태 미로딩 → 맨 뒤(기존 순서 유지)
      if (changeCount(p) > 0) return 0;
      if (s.ahead > 0 || s.behind > 0) return 1;
      return 2;
    };
    return [...list].sort((a, b) => {
      const ra = rank(a);
      const rb = rank(b);
      if (ra !== rb) return ra - rb;
      const ca = changeCount(a);
      const cb = changeCount(b);
      if (ca !== cb) return cb - ca;
      return a.order - b.order;
    });
  }, [projects, statuses, sortByChanges, worktreeParents]);

  // 태그별 보기는 위 정렬(수동 또는 변경 우선) 결과를 묶기만 한다 — 묶음 안 순서는 그대로다.
  const tagGroups = useMemo(
    () => (groupByTag ? groupProjectsByFirstTag(orderedProjects) : null),
    [groupByTag, orderedProjects],
  );
  // 접어 둔 태그 묶음 — 이름으로 기억한다(태그 없음 묶음은 ""). 사라진 태그 이름이 남아도 해가 없어 정리하지 않는다.
  const [collapsedTags, setCollapsedTags] = useState<ReadonlySet<string>>(loadCollapsedProjectTags);
  const toggleTagCollapsed = (key: string) =>
    setCollapsedTags((cur) => {
      const next = new Set(cur);
      if (!next.delete(key)) next.add(key);
      localStorage.setItem(COLLAPSED_PROJECT_TAGS_KEY, JSON.stringify([...next]));
      return next;
    });
  // 화면에 보이는 순서 그대로 — Ctrl+Shift+↑/↓ 이동이 묶음 순서를 따라가야 한다. 접힌 묶음은 건너뛴다
  // (보이지 않는 프로젝트로 선택이 넘어가면 어디로 갔는지 알 수 없다).
  const displayedProjects = useMemo(
    () =>
      withWorktreeChildren(
        tagGroups
          ? tagGroups.filter((g) => !collapsedTags.has(g.tag ?? "")).flatMap((g) => g.projects)
          : orderedProjects,
        worktreeChildrenOf,
      ),
    [tagGroups, orderedProjects, collapsedTags, worktreeChildrenOf],
  );

  // ── 드래그 순서 정렬 (포인터 기반) ──
  // HTML5 drag&drop은 WebView2(Windows)에서 OS 드래그-드롭 가로채기·user-select 등으로 불안정하다.
  // 패널 리사이즈와 동일한 포인터 이벤트 방식으로 직접 구현: 좌클릭 후 임계(5px) 넘게 움직이면
  // 드래그로 전환 → 항목 중점 기준으로 삽입 위치(overId, null=맨 끝) 계산·표시 → 떼면 재정렬.
  const reorder = useReorderProjects();
  const reorderMutate = reorder.mutate;
  const [dragId, setDragId] = useState<string | null>(null);
  const [overId, setOverId] = useState<string | null>(null);
  const orderedRef = useRef(orderedProjects);
  orderedRef.current = orderedProjects;
  const listRef = useRef<HTMLDivElement | null>(null);

  const beginDrag = useCallback(
    (e: React.PointerEvent, id: string) => {
      if (e.button !== 0) return; // 좌클릭만 (우클릭=컨텍스트 메뉴)
      const startY = e.clientY;
      let dragging = false;
      let over: string | null = null;

      const move = (ev: PointerEvent) => {
        if (!dragging) {
          if (Math.abs(ev.clientY - startY) < 5) return; // 클릭/드래그 구분 임계
          dragging = true;
          setDragId(id);
        }
        const cont = listRef.current;
        if (!cont) return;
        // 포인터 Y가 어느 항목의 위쪽 절반에 있는지로 "그 항목 앞에 삽입"을 정한다. 끝이면 null.
        let target: string | null = null;
        for (const el of cont.querySelectorAll<HTMLElement>("[data-project-id]")) {
          // 끌고 있는 행 자신은 후보에서 뺀다 — 넣어 두면 그 행의 위쪽 절반에서 놓았을 때
          // over === id 가 되고, 아래 up()이 splice 후 indexOf에서 -1을 받아 **맨 끝으로** 보낸다
          // (그 상태에선 삽입선도 안 떠서 이유가 안 보인다). 빼면 다음 행이 잡혀 제자리다.
          if (el.dataset.projectId === id) continue;
          // 워크트리 자식 행은 삽입 기준이 못 된다 — 순서 목록(최상위만)에 없어 indexOf 가 -1 이 되면 맨 끝으로 간다.
          if (el.dataset.worktreeChild) continue;
          const r = el.getBoundingClientRect();
          if (ev.clientY < r.top + r.height / 2) {
            target = el.dataset.projectId ?? null;
            break;
          }
        }
        over = target;
        setOverId(target);
      };
      const up = () => {
        window.removeEventListener("pointermove", move);
        window.removeEventListener("pointerup", up);
        setDragId(null);
        setOverId(null);
        if (!dragging) return; // 임계 미달 = 단순 클릭 → onClick이 선택 처리
        const ids = orderedRef.current.map((p) => p.id);
        const fromIdx = ids.indexOf(id);
        if (fromIdx === -1) return;
        ids.splice(fromIdx, 1);
        let at = over == null ? ids.length : ids.indexOf(over);
        if (at === -1) at = ids.length;
        ids.splice(at, 0, id);
        // 드래그로 순서를 정했으니 변경 우선 정렬은 끄고 수동 순서로 전환(드래그가 보이게 반영)
        if (useUi.getState().projectSortByChanges)
          useUi.getState().toggleProjectSort();
        reorderMutate(ids);
      };
      window.addEventListener("pointermove", move);
      window.addEventListener("pointerup", up);
    },
    [reorderMutate],
  );

  // Ctrl+Shift+↑/↓ 로 프로젝트 선택을 위/아래로 이동 (표시 순서 기준, 양끝 wrap-around).
  // 최신 목록/선택을 ref로 참조해 리스너를 1회만 등록한다(KeyboardShortcuts와 동일 패턴).
  // 터미널 포커스 중에도 동작하도록 xterm은 이 조합을 PTY로 보내지 않고 흘려보낸다(terminal-engine).
  const navRef = useRef({ orderedProjects: displayedProjects, selectedProjectId });
  navRef.current = { orderedProjects: displayedProjects, selectedProjectId };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!isMod(e) || !e.shiftKey) return;
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      // mac 의 ⌘⇧↑/↓ 는 텍스트 "처음/끝까지 선택"이다 — 입력칸에서는 프로젝트를 바꾸지 않는다.
      // xterm 의 입력용 textarea 는 제외(터미널에서도 이동이 되도록 흘려보내는 조합이다).
      const t = e.target as HTMLElement | null;
      if (
        isMac && t && !t.closest(".xterm") &&
        (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)
      ) return;
      const { orderedProjects: list, selectedProjectId: sel } = navRef.current;
      if (list.length === 0) return;
      e.preventDefault();
      const idx = list.findIndex((p) => p.id === sel);
      const delta = e.key === "ArrowDown" ? 1 : -1;
      // 선택이 없으면 방향에 맞춰 양끝에서 시작
      const base = idx === -1 ? (delta === 1 ? -1 : 0) : idx;
      const next = (base + delta + list.length) % list.length;
      selectProject(list[next].id);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selectProject]);

  // 메뉴 열림 동안 바깥 클릭 / Esc 로 닫는다
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setMenu(null);
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [menu]);

  async function handleAdd() {
    const picked = await open({
      directory: true,
      multiple: true,
      title: msg.shell.projectList.addDialogTitle,
    });
    if (!picked) return;
    const paths = Array.isArray(picked) ? picked : [picked];
    // 순차 추가 — 동시 add는 projects 저장이 경합할 수 있다. 감시 등록을 백엔드가
    // 백그라운드로 미루므로 각 추가는 빠르다. 개별 실패(비-git 폴더 등)는 토스트로 알리고 계속.
    for (const p of paths) {
      try {
        await addProject.mutateAsync(p);
      } catch {
        /* onError가 토스트를 띄운다 — 다음 폴더 계속 */
      }
    }
  }

  // 새 프로젝트 폴더 만들기 — 위치 선택 → 이름 입력 → 폴더 생성 + git init → 기존 addProject로 등록.
  async function handleCreateFolder() {
    const parent = await open({
      directory: true,
      multiple: false,
      title: msg.shell.projectList.createLocationDialogTitle,
    });
    if (!parent || Array.isArray(parent)) return;
    useUi.getState().askPrompt({
      title: msg.shell.projectList.createPromptTitle,
      label: msg.shell.projectList.createPromptLabel(parent),
      placeholder: msg.shell.projectList.createPromptPlaceholder,
      confirmLabel: msg.shell.projectList.createPromptConfirm,
      validate: (v) => {
        const t = v.trim();
        if (!t) return msg.shell.projectList.folderNameRequired;
        if (/[\\/]/.test(t) || t.includes("..") || t === "." || t === "..")
          return msg.shell.projectList.folderNameInvalid;
        return null;
      },
      onConfirm: (name) => {
        void ipc
          .createProjectFolder(parent, name.trim(), true)
          .then((path) => addProject.mutateAsync(path))
          .catch((e) => useUi.getState().pushToast("error", errorMessage(e)));
      },
    });
  }

  // 프로젝트 이동 후 경로 수정 — 새 폴더를 고르면 백엔드가 정규화·중복검사 후 경로를 바꾼다.
  const updatePathMutate = updatePath.mutate;
  async function handleEditPath(project: Project) {
    setMenu(null);
    const picked = await open({
      directory: true,
      multiple: false,
      title: msg.shell.projectList.editPathDialogTitle(project.name),
    });
    if (!picked || Array.isArray(picked)) return;
    updatePathMutate({ id: project.id, path: picked });
  }

  const handleItemContextMenu = useCallback(
    (e: React.MouseEvent, project: Project) => {
      e.preventDefault();
      setMenu({ x: e.clientX, y: e.clientY, project });
    },
    [],
  );

  function handleOpenIn(project: Project, target: OpenTarget) {
    void ipc
      .openIn(project.id, target)
      .catch((e) => useUi.getState().pushToast("error", errorMessage(e)));
    setMenu(null);
  }

  // 모아보기 칩 메뉴와 같은 네 가지 — 선택 프로젝트를 그쪽으로 옮겨야 새 탭이 바로 보인다.
  const startAgent = useStartAgent();
  function handleNewSession(project: Project, agent: TerminalAgent | null) {
    setMenu(null);
    selectProject(project.id);
    openTerminalWith(project.id, agent);
  }

  // 워크트리 지우기 — 확인 → 지우기. git 이 변경 때문에 거절하면 "변경을 버리고 지우기"를 한 번 더 묻고 force 로.
  const removeWorktreeMutate = useRemoveWorktree().mutate;
  function runRemoveWorktree(project: Project, force: boolean) {
    removeWorktreeMutate(
      { projectId: project.id, force },
      {
        onError: (e) => {
          if (!isIpcError(e) || e.code !== "WORKTREE_DIRTY") return; // 그 밖의 실패는 훅이 토스트한다
          useUi.getState().askConfirm({
            title: msg.git.worktree.dirtyTitle,
            message: msg.git.worktree.dirtyMessage,
            detail: e.stderr ?? undefined,
            confirmLabel: msg.git.worktree.dirtyConfirm,
            danger: true,
            onConfirm: () => runRemoveWorktree(project, true),
          });
        },
      },
    );
  }
  function handleRemoveWorktree(project: Project) {
    setMenu(null);
    useUi.getState().askConfirm({
      title: msg.git.worktree.removeTitle,
      message: msg.git.worktree.removeMessage(statusById.get(project.id)?.branch ?? project.name),
      detail: project.path,
      confirmLabel: msg.git.worktree.removeConfirm,
      danger: true,
      onConfirm: () => runRemoveWorktree(project, false),
    });
  }

  function handleMemo(project: Project) {
    selectProject(project.id); // memoOpen 초기화됨 → 아래서 다시 연다
    useUi.getState().setMemoOpen(true);
    setMenu(null);
  }

  // 수동 순서(order)의 맨 앞으로 — 드래그 재정렬과 같은 커맨드다. 태그별 보기에서는 그 묶음의 맨 위가 된다.
  // 변경 우선 정렬이 켜져 있으면 드래그와 똑같이 끈다(안 끄면 눌러도 위치가 안 바뀌어 보인다).
  const manualTopId = projects?.[0]?.id;
  function handleMoveToTop(project: Project) {
    setMenu(null);
    const rest = (projects ?? []).map((p) => p.id).filter((id) => id !== project.id);
    if (useUi.getState().projectSortByChanges) useUi.getState().toggleProjectSort();
    reorderMutate([project.id, ...rest]);
  }

  function handleCopyPath(project: Project) {
    copyWithToast(project.path, msg.shell.projectList.pathCopied);
    setMenu(null);
  }

  // 이 레포 1개의 원격 새로고침 — 백엔드가 즉시 반환하고 배경 fetch(레이트리밋 무시,
  // in-flight면 no-op). 결과는 watcher/remote-freshness 이벤트가 배지로 반영한다.
  function handleRefreshRemote(project: Project) {
    void ipc
      .refreshRemotes([project.id], true)
      .catch((e) => useUi.getState().pushToast("error", errorMessage(e)));
    setMenu(null);
  }

  function handlePull(project: Project) {
    setMenu(null);
    gitOps.pull(project.id);
  }

  // usePushFlow와 동일 로직(detached 차단, 업스트림 없으면 -u 확인) — 메뉴는 임의 프로젝트라
  // 배치 status에서 조회. status를 모르면 그냥 시도(백엔드가 검증).
  function handlePush(project: Project) {
    setMenu(null);
    const status = statusById.get(project.id);
    if (status && !status.branch) {
      useUi.getState().pushToast("error", msg.shell.projectList.pushDetached);
      return;
    }
    if (status && !status.upstream) {
      useUi.getState().askConfirm({
        title: msg.shell.projectList.upstreamTitle,
        message: msg.shell.projectList.upstreamMessage(status.branch),
        confirmLabel: msg.shell.projectList.upstreamConfirm,
        onConfirm: () => gitOps.push(project.id, true),
      });
      return;
    }
    gitOps.push(project.id, false);
  }

  return (
    <aside
      style={{ width }}
      className="relative flex h-full shrink-0 flex-col border-r border-edge bg-panel"
    >
      <div className="flex items-center justify-between px-3 pb-1 pt-3">
        <span className="min-w-0 truncate text-[11px] font-semibold tracking-widest text-fg-dim">
          PROJECTS
        </span>
        <div className="flex items-center gap-0.5">
          <button
            onClick={handleAdd}
            disabled={addProject.isPending}
            title={msg.shell.projectList.addExistingTitle}
            className="shrink-0 rounded p-1 text-fg-dim hover:bg-raised hover:text-fg disabled:opacity-50"
          >
            <Plus size={14} />
          </button>
          <button
            onClick={() => void handleCreateFolder()}
            title={msg.shell.projectList.createNewTitle}
            className="shrink-0 rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <FolderPlus size={13} />
          </button>
          <button
            onClick={toggleProjectColors}
            title={
              projectColorsOn
                ? msg.shell.projectList.colorsOffTitle
                : msg.shell.projectList.colorsOnTitle
            }
            aria-pressed={projectColorsOn}
            className={`shrink-0 rounded p-1 ${
              projectColorsOn
                ? "text-accent"
                : "text-fg-dim hover:bg-raised hover:text-fg"
            }`}
          >
            <Palette size={13} />
          </button>
          <button
            onClick={toggleProjectSort}
            title={
              sortByChanges
                ? msg.shell.projectList.sortOffTitle
                : msg.shell.projectList.sortOnTitle
            }
            className={`shrink-0 rounded p-1 ${
              sortByChanges
                ? "text-accent"
                : "text-fg-dim hover:bg-raised hover:text-fg"
            }`}
          >
            <ArrowDownUp size={13} />
          </button>
          <button
            onClick={toggleProjectGroupByTag}
            title={
              groupByTag
                ? msg.shell.projectList.groupByTagOffTitle
                : msg.shell.projectList.groupByTagOnTitle
            }
            aria-pressed={groupByTag}
            className={`shrink-0 rounded p-1 ${
              groupByTag
                ? "text-accent"
                : "text-fg-dim hover:bg-raised hover:text-fg"
            }`}
          >
            <Tags size={13} />
          </button>
        </div>
      </div>

      <div ref={listRef} className="min-h-0 flex-1 overflow-y-auto">
        {(tagGroups ?? [{ tag: null, projects: orderedProjects }]).map((g) => {
          const collapsed = tagGroups !== null && collapsedTags.has(g.tag ?? "");
          // 접힌 묶음 안에 지금 프로젝트가 있으면 머리글이 그것을 알린다 — 선택이 화면에서 사라진 것처럼 보이지 않게.
          const hidesSelected = collapsed && g.projects.some((p) => p.id === selectedProjectId);
          return (
          <div key={g.tag ?? ""}>
            {tagGroups && (
              <button
                type="button"
                data-project-tag-group={g.tag ?? ""}
                aria-expanded={!collapsed}
                onClick={() => toggleTagCollapsed(g.tag ?? "")}
                className={`mt-1 flex w-full items-center gap-1 px-2 py-1 text-start text-[11px] font-semibold hover:bg-raised hover:text-fg ${
                  hidesSelected ? "text-accent" : "text-fg-dim"
                }`}
              >
                {collapsed ? (
                  <ChevronRight size={12} className="shrink-0" />
                ) : (
                  <ChevronDown size={12} className="shrink-0" />
                )}
                <Tag size={11} className="shrink-0" />
                <span className="min-w-0 truncate">
                  {g.tag ?? msg.shell.projectList.untaggedGroup}
                </span>
                {/* 접혔을 때 무엇이 숨었는지의 단서 — 펼친 상태에서도 같은 자리에 둬 머리글이 흔들리지 않는다. */}
                <span className="ms-auto shrink-0 ps-2 font-normal tabular-nums">{g.projects.length}</span>
              </button>
            )}
            {!collapsed && withWorktreeChildren(g.projects, worktreeChildrenOf).map((p) => {
              const worktreeChild = !!worktreeParents?.[p.id];
              return (
              <ProjectItem
                key={p.id}
                project={p}
                selected={p.id === selectedProjectId}
                onSelect={selectProject}
                onRemove={handleRemove}
                onContextMenu={handleItemContextMenu}
                isOver={overId === p.id && dragId !== p.id}
                isDragging={dragId === p.id}
                // 태그별 보기에서는 끌어서 정렬을 끈다 — 묶음을 넘는 드롭이 태그를 바꾸는지 순서만
                // 바꾸는지 모호하다. 순서는 "맨 위로 올리기"나 묶음을 끈 뒤 끌어서 바꾼다.
                // 워크트리 자식은 자기 순서가 없다(부모를 따라간다).
                onPointerDownDrag={tagGroups || worktreeChild ? undefined : beginDrag}
                // 색 구분을 끄면 여기서 NO_COLOR로 갈아 끼운다. ProjectItem은 받은 색을 그리기만
                // 하므로 그쪽도 project-color.ts도 건드릴 필요가 없다(계산은 계속 돌지만 Map 조회
                // 하나라 무시할 비용이고, 껐다 켤 때 재계산 깜빡임이 없다).
                color={projectColorsOn ? (colors.get(p.name) ?? NO_COLOR) : NO_COLOR}
                worktreeChild={worktreeChild}
              />
              );
            })}
          </div>
          );
        })}
        {/* 맨 끝에 삽입할 때의 표시선 */}
        {dragId && overId === null && (
          <div className="mx-2 h-0.5 bg-accent" />
        )}
        {projects && orderedProjects.length === 0 && (
          <div className="px-3 py-4 text-xs leading-5 text-fg-dim">
            {msg.shell.projectList.emptyTitle}
            <br />
            {msg.shell.projectList.emptyHintBeforeAddIcon}
            <Plus size={11} className="inline" />
            {msg.shell.projectList.emptyHintBetweenIcons}
            <FolderPlus size={11} className="inline" />
            {msg.shell.projectList.emptyHintAfterCreateIcon}
          </div>
        )}
      </div>

      {/* 설정은 사이드바 바닥에 둔다 — 툴바는 프로젝트를 고른 화면에만 뜨지만 여기는 모아보기·리포트·
          프로젝트 0개에서도 그대로 있다. */}
      <div className="flex shrink-0 items-center border-t border-edge px-2 py-1.5">
        <button
          onClick={() => useUi.getState().setSettingsOpen(true)}
          title={msg.shell.projectList.settingsTitle}
          aria-label={msg.shell.projectList.settingsTitle}
          className="rounded p-1.5 text-fg-dim hover:bg-raised hover:text-fg"
        >
          <SettingsIcon size={15} />
        </button>
      </div>

      {menu && (
        <div
          className="fixed z-50 min-w-44 rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl"
          style={{
            left: Math.min(menu.x, window.innerWidth - 320), // 세션 열기 항목이 프로젝트 이름을 담아 길다
            // 항목이 늘면 이 상수도 같이 늘려야 한다 — 안 그러면 마지막 항목이 화면 밖으로 나간다
            // (항목 하나 ≈ 30px · 지금 20~21개 + 구분선 4개).
            top: Math.max(8, Math.min(menu.y, window.innerHeight - 630)),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <MenuItem
            icon={Terminal}
            label={msg.app.aggregate.newTerminalIn(menu.project.name)}
            onClick={() => handleNewSession(menu.project, startAgent)}
          />
          <MenuItem
            icon={Sparkles}
            label={msg.app.aggregate.claudeSessionIn(menu.project.name)}
            onClick={() => handleNewSession(menu.project, "claude")}
          />
          <MenuItem
            icon={Code2}
            label={msg.app.aggregate.codexSessionIn(menu.project.name)}
            onClick={() => handleNewSession(menu.project, "codex")}
          />
          <MenuItem
            icon={Bot}
            label={msg.app.aggregate.openCodeSessionIn(menu.project.name)}
            onClick={() => handleNewSession(menu.project, "opencode")}
          />
          <MenuItem
            icon={ExternalLink}
            label={msg.app.aggregate.openProjectWindow}
            onClick={() => {
              // 파일 트리·뷰어·터미널 탭이 다 있는 작업 화면으로 — 떠 있는 동안 메인의 그 터미널은 "다른 창에서 표시 중"으로 접힌다.
              openProjectWindow(menu.project.id, "workspace");
              setMenu(null);
            }}
          />
          <div className="my-1 border-t border-edge" />
          <MenuItem
            icon={Download}
            label="git pull"
            onClick={() => handlePull(menu.project)}
          />
          <MenuItem
            icon={Upload}
            label="git push"
            onClick={() => handlePush(menu.project)}
          />
          <MenuItem
            icon={History}
            label="git log"
            onClick={() => {
              // 별도 OS 창 — 프로젝트당 하나(다시 누르면 포커스). 하단 Log 패널·Git 모달과 달리
              // 선택 프로젝트를 바꾸지 않아 지금 보던 화면을 가리지 않는다.
              openLogWindow(menu.project.id, menu.project.name);
              setMenu(null);
            }}
          />
          <MenuItem
            icon={MapIcon}
            label={msg.codeMap.name}
            onClick={() => {
              openCodeMapWindow(menu.project.id, menu.project.name);
              setMenu(null);
            }}
          />
          {/* 워크트리에서 또 만드는 길은 열지 않는다 — 자식은 부모를 따라다니는 한 단계 묶음이다. */}
          {!worktreeParents?.[menu.project.id] && (
            <MenuItem
              icon={GitBranchPlus}
              label={msg.git.worktree.menuCreate}
              onClick={() => {
                setWorktreeFor(menu.project);
                setMenu(null);
              }}
            />
          )}
          <div className="my-1 border-t border-edge" />
          <MenuItem
            icon={StickyNote}
            label={msg.shell.projectList.menuNotes}
            onClick={() => handleMemo(menu.project)}
          />
          <MenuItem
            icon={Tag}
            label={msg.shell.projectList.menuTags}
            onClick={() => {
              setTagsFor(menu.project);
              setMenu(null);
            }}
          />
          <MenuItem
            icon={ArrowUpToLine}
            label={msg.shell.projectList.menuMoveToTop}
            disabled={manualTopId === menu.project.id && !sortByChanges}
            onClick={() => handleMoveToTop(menu.project)}
          />
          <div className="my-1 border-t border-edge" />
          <MenuItem
            icon={FolderOpen}
            label={msg.shell.projectList.menuOpenInExplorer}
            onClick={() => handleOpenIn(menu.project, "explorer")}
          />
          <MenuItem
            icon={Terminal}
            label={msg.shell.projectList.menuOpenInTerminal}
            onClick={() => handleOpenIn(menu.project, "terminal")}
          />
          <MenuItem
            icon={Copy}
            label={msg.shell.projectList.menuCopyPath}
            onClick={() => handleCopyPath(menu.project)}
          />
          <MenuItem
            icon={FolderSync}
            label={msg.shell.projectList.menuEditPath}
            onClick={() => void handleEditPath(menu.project)}
          />
          <MenuItem
            icon={RefreshCw}
            label={msg.shell.projectList.menuRefreshRemote}
            onClick={() => handleRefreshRemote(menu.project)}
          />
          <MenuItem
            icon={HardDrive}
            label={msg.shell.projectList.menuRefreshSize}
            onClick={() => {
              refreshSizes();
              setMenu(null);
            }}
          />
          {/* 지정돼 있을 때만 — 해제하면 자동 감지 로고로 돌아간다(태스크 54). */}
          {menu.project.logo && (
            <MenuItem
              icon={ImageOff}
              label={msg.shell.projectList.menuClearLogo}
              onClick={() => {
                setLogo.mutate({ id: menu.project.id, relPath: null });
                setMenu(null);
              }}
            />
          )}
          <div className="my-1 border-t border-edge" />
          {/* 워크트리 자식에만 — 부모·일반 레포에서 폴더를 지우는 길은 없다(백엔드도 거절한다). */}
          {worktreeParents?.[menu.project.id] && (
            <MenuItem
              icon={Trash2}
              label={msg.git.worktree.menuRemove}
              danger
              onClick={() => handleRemoveWorktree(menu.project)}
            />
          )}
          <MenuItem
            icon={Trash2}
            label={msg.shell.projectList.menuRemoveProject}
            danger
            onClick={() => {
              handleRemove(menu.project.id);
              setMenu(null);
            }}
          />
        </div>
      )}

      {tagsFor && (
        <ProjectTagsDialog
          project={tagsFor}
          allProjects={projects ?? []}
          onClose={() => setTagsFor(null)}
        />
      )}

      {worktreeFor && (
        <WorktreeCreateDialog project={worktreeFor} onClose={() => setWorktreeFor(null)} />
      )}

      <ResizeHandle onMouseDown={startResize} />
    </aside>
  );
}
