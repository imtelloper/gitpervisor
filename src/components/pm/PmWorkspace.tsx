import { FolderKanban, Plus, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage } from "../../lib/ipc";
import type { PmProject } from "../../lib/pm-types";
import { usePmProject, usePmProjects } from "../../queries";
import { usePm } from "../../stores/pm";
import { useUi } from "../../stores/ui";
import { EmptyState } from "../common/EmptyState";
import { PmRowsView } from "./PmRowsView";
import { PmSidebar } from "./PmSidebar";
import { PmTaskDetail } from "./PmTaskDetail";
import { PmTrash } from "./PmTrash";

/**
 * 프로젝트(작업 관리) 화면 전체 — 모달(PmModal)과 별도 창(DocWindow 의 PmWindow)이 **같은 이 컴포넌트**를 그린다.
 *
 * Esc 는 여기 한 곳에서 안쪽부터 닫는다: 인라인 편집 · 메뉴는 자기 Esc 를 먼저 먹고(전파를 끊는다) → 작업 상세 → 휴지통 보기 →
 * `onEscapeEmpty`(모달이면 모달 닫기, 창이면 없음). 리스너를 층마다 따로 걸면 한 번의 Esc 에 여러 층이 같이 닫힌다.
 */
export function PmWorkspace({ onEscapeEmpty }: { onEscapeEmpty?: () => void }) {
  const msg = useMessages();
  const { data: projects, error, isLoading } = usePmProjects();
  const storedId = usePm((s) => s.projectId);
  const setCreatingProject = usePm((s) => s.setCreatingProject);
  const projectId = projects?.some((p) => p.id === storedId) ? storedId : (projects?.[0]?.id ?? null);

  const escRef = useRef(onEscapeEmpty);
  escRef.current = onEscapeEmpty;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const ui = useUi.getState();
      if (ui.confirm || ui.prompt) return; // 그 대화상자의 Esc 다
      const pm = usePm.getState();
      if (pm.openTaskId !== null) {
        pm.openTask(null);
        return;
      }
      if (pm.trashOpen) {
        pm.setTrashOpen(false);
        return;
      }
      escRef.current?.();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  let main: React.ReactNode;
  if (error) main = <EmptyState icon={FolderKanban} title={msg.pm.loadFailed(errorMessage(error))} />;
  else if (isLoading || !projects) main = <PmCenterText text={msg.pm.loading} />;
  else if (projectId === null)
    main = (
      <EmptyState
        icon={FolderKanban}
        title={msg.pm.empty.noProjectTitle}
        desc={msg.pm.empty.noProjectDesc}
        action={
          <button
            onClick={() => setCreatingProject(true)}
            className="flex items-center gap-1 rounded bg-accent px-3 py-1.5 text-[12px] font-medium text-on-accent hover:bg-accent-hover"
          >
            <Plus size={13} /> {msg.pm.empty.create}
          </button>
        }
      />
    );
  else main = <PmProjectPane projectId={projectId} />;

  return (
    <div data-gpv="pm-workspace" className="flex h-full min-h-0 w-full bg-base">
      <PmSidebar projects={projects ?? []} selectedId={projectId} />
      <div className="relative flex min-w-0 flex-1 flex-col">{main}</div>
    </div>
  );
}

function PmCenterText({ text }: { text: string }) {
  return <div className="flex h-full items-center justify-center text-xs text-fg-dim">{text}</div>;
}

function PmProjectPane({ projectId }: { projectId: string }) {
  const msg = useMessages();
  const { data: project, error } = usePmProject(projectId);
  if (error) return <EmptyState icon={FolderKanban} title={msg.pm.loadFailed(errorMessage(error))} />;
  if (!project) return <PmCenterText text={msg.pm.loading} />;
  return <PmProjectBody project={project} />;
}

function PmProjectBody({ project }: { project: PmProject }) {
  const msg = useMessages();
  const trashOpen = usePm((s) => s.trashOpen);
  const setTrashOpen = usePm((s) => s.setTrashOpen);
  const openTaskId = usePm((s) => s.openTaskId);
  // 1단계 뷰는 목록 하나다. 뷰 종류별 렌더러(보드 · 캘린더 · 간트)는 2~4단계 — 그 전에 다른 종류의 뷰가 있으면
  // 같은 데이터를 목록으로 보인다(표는 설계상 원래 목록과 같은 렌더러다, §4.3).
  const [viewId, setViewId] = useState<string | null>(null);
  const view = project.views.find((v) => v.id === viewId) ?? project.views[0];
  const openTask = openTaskId === null ? undefined : project.tasks.find((t) => t.id === openTaskId);

  return (
    <>
      <div className="flex h-10 shrink-0 items-center gap-3 border-b border-edge px-4">
        <span className="size-2.5 shrink-0 rounded-full" style={{ background: project.color }} />
        <span className="min-w-0 truncate text-[14px] font-semibold text-fg">{project.name}</span>
        <div className="flex min-w-0 items-center gap-0.5">
          {project.views.map((v) => (
            <button
              key={v.id}
              onClick={() => {
                setViewId(v.id);
                setTrashOpen(false);
              }}
              className={`rounded px-2 py-0.5 text-[12px] ${
                !trashOpen && v.id === view?.id
                  ? "bg-selection font-semibold text-accent"
                  : "text-fg-dim hover:bg-raised hover:text-fg"
              }`}
            >
              {v.name}
            </button>
          ))}
        </div>
        <div className="flex-1" />
        <button
          data-gpv="pm-trash-button"
          onClick={() => setTrashOpen(!trashOpen)}
          title={msg.pm.header.trashTitle}
          className={`flex items-center gap-1 rounded px-2 py-1 text-[12px] ${
            trashOpen ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
          }`}
        >
          <Trash2 size={13} /> {msg.pm.header.trash}
        </button>
      </div>
      <div className="min-h-0 flex-1">
        {trashOpen ? (
          <PmTrash project={project} />
        ) : (
          <PmRowsView project={project} showDone={view?.config.showDone ?? true} />
        )}
      </div>
      {/* 본문 열(사이드바 제외) 전체를 덮는다 — 기준은 PmWorkspace 의 relative 열. key: 다른 작업을 열면 다시 마운트해
          앞 작업의 설명 디바운스를 flush 하고(언마운트) 편집기 실행 취소 기록도 가른다. */}
      {openTaskId !== null && <PmTaskDetail key={openTaskId} project={project} task={openTask} />}
    </>
  );
}
