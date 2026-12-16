import type { Project } from "../../lib/ipc";
import { useStatus } from "../../queries";
import { useSearch } from "../../stores/search";
import { ChangesPanel } from "../changes/ChangesPanel";
import { KeyboardShortcuts } from "../KeyboardShortcuts";
import { LogPanel } from "../log/LogPanel";
import { ProjectPathMissing } from "../ProjectPathMissing";
import { SearchPanel } from "../search/SearchPanel";
import { Toolbar } from "../toolbar/Toolbar";
import { WorkspaceTabs } from "./WorkspaceTabs";

// status_of 의 경로 소실 오류(Rust `text_git_net::project_path_not_found`) — 오류 코드가 없어 문구로 판정한다.
// Rust 가 그 문구를 현재 언어로 만들므로 두 언어를 다 받는다(언어를 바꾼 직후 캐시에 옛 언어 문구가 남아도 맞게).
// 화면에 보이지 않는 비교값이다.
const PATH_MISSING_ERRORS = new Set([
  "프로젝트 경로를 찾을 수 없습니다", // i18n-ok: Rust status_of 오류와 비교(표시 안 함)
  "Project path not found",
]);

/** 프로젝트 하나의 작업 화면 — 툴바·변경 목록·뷰어/터미널 탭·검색·로그. 메인 창과 프로젝트 창이 같이 쓴다(파일 트리는 그 왼쪽에 따로). */
export function ProjectWorkspace({ project }: { project: Project }) {
  const searchOpen = useSearch((s) => s.open);
  const { data: status } = useStatus(project.id);
  if (status?.error && PATH_MISSING_ERRORS.has(status.error)) return <ProjectPathMissing project={project} />;
  return (
    <>
      <Toolbar project={project} />
      <div className="flex min-h-0 flex-1">
        <ChangesPanel projectId={project.id} />
        <WorkspaceTabs projectId={project.id} />
      </div>
      {searchOpen && <SearchPanel projectId={project.id} />}
      <LogPanel projectId={project.id} />
      <KeyboardShortcuts projectId={project.id} />
    </>
  );
}
