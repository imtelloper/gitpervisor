import { useEffect, useState } from "react";

import { AggregateTerminals } from "./components/AggregateTerminals";
import { ConfirmHost } from "./components/common/ConfirmDialog";
import { PromptHost } from "./components/common/PromptDialog";
import { Toasts } from "./components/common/Toast";
import { ConnectionDialog } from "./components/db/ConnectionDialog";
import { TranslateHost } from "./components/common/TranslateCard";
import { FloatTitleBar } from "./components/FloatTitleBar";
import { AgentUsageBars } from "./components/StatusBar";
import { TitleBarTools } from "./components/TitleBarTools";
import { GitDialog } from "./components/git/GitDialog";
import { MemoDialog } from "./components/memo/MemoDialog";
import { QuickOpenHost } from "./components/quickopen/QuickOpenHost";
import { SessionHistoryDialog } from "./components/sessions/SessionHistoryDialog";
import { SymbolSearch } from "./components/symbolsearch/SymbolSearch";
import { FileTreeDialog } from "./components/tree/FileTreeDialog";
import { FileTreePanel } from "./components/tree/FileTreePanel";
import { ProjectWorkspace } from "./components/workspace/ProjectWorkspace";
import { useMessages } from "./i18n/ui-language";
import { announceAggregateWindow, persistWindowGeom } from "./lib/aggregate-window";
import { announceProjectWindow, projectWindowGeomKey, useProjectWindowView } from "./lib/project-window";
import { refreshTerminalThemes } from "./lib/terminal";
import { useProjects, useSettings } from "./queries";
import { useAgentScanner } from "./stores/agentActivity";
import { useUi } from "./stores/ui";

/**
 * 터미널 모아보기 전용 창(label="aggregate") — 보조 모니터에 띄우는 터미널 벽.
 *
 * 이 창은 메인이 만든 PTY에 **재연결**해 보여준다(AggregateTerminals의 attach 분기). PTY 출력
 * 소비자는 하나뿐이라 붙는 순간 메인 창의 같은 터미널은 멈추므로, 메인은 이 창이 떠 있는 동안
 * 터미널 패널을 "다른 창에서 표시 중"으로 접는다(lib/aggregate-window.ts § 소유권 이전).
 *
 * 창을 닫아도 PTY는 살아 있다 — 라벨이 `float-`가 아니라 Rust의 Destroyed 핸들러가 세션을
 * 종료하지 않기 때문. 닫히면 메인이 다시 이어받는다.
 *
 * `onlyProjectId` = 프로젝트 창(label=`project-<id>`, lib/project-window.ts) — 사이드바에서 열었으면 파일 트리 + 작업 화면
 * (ProjectWindowWorkspace), 모아보기에서 열었으면 그 프로젝트 셀만 거른 모아보기. 모달 호스트 목록을 두 벌로 두지 않으려고
 * 이 컴포넌트를 같이 쓴다. 제목은 프로젝트 이름, 자리는 프로젝트마다 기억한다.
 */
export function AggregateWindow({ onlyProjectId }: { onlyProjectId?: string } = {}) {
  const msg = useMessages();
  const { data: settings } = useSettings();
  const { data: projects } = useProjects();
  const projectName = onlyProjectId ? projects?.find((p) => p.id === onlyProjectId)?.name : undefined;
  // 사용량 막대의 리셋 남은 시간용 시계 — 메인 상태 줄과 같은 30초 간격.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(t);
  }, []);

  // 열림만 여기서 알린다. "닫힘"은 Rust의 Destroyed 훅이 메인에 보낸다(lib.rs) — 예전엔 이 창의
  // beforeunload가 보냈는데, 창이 죽는 중의 비동기 IPC라 **유실**돼 메인이 "다른 창에서 표시 중"에
  // 갇혔다(2026-09-02 실측). 효과 정리에서도 보내지 않는다 — StrictMode 이중 마운트가 true·true·false
  // 순서로 도착해 창이 열려 있는데 마지막 false가 남았다(같은 날 실측).
  useEffect(() => {
    if (onlyProjectId) announceProjectWindow(onlyProjectId);
    else announceAggregateWindow(true);
  }, [onlyProjectId]);

  // 위치·크기·최대화를 적어 둔다 — 다음에 열 때(재시작 포함) 같은 모니터·같은 자리로 연다(태스크 78 D3).
  useEffect(() => persistWindowGeom(onlyProjectId ? projectWindowGeomKey(onlyProjectId) : undefined), [onlyProjectId]);

  // AI 작업 감지 — 이 창이 터미널을 가져온 동안 버퍼는 여기에만 있다. 여기서 스캔해 셀·칩을 물들이고 메인에도 보낸다.
  useAgentScanner(true);

  // 이 창에도 저장된 테마 적용 — attach된 xterm은 생성 시 테마가 박제라 확정값으로 재적용한다.
  useEffect(() => {
    if (!settings?.theme) return;
    document.documentElement.dataset.theme = settings.theme;
    refreshTerminalThemes();
  }, [settings?.theme]);

  return (
    <div className="flex h-screen flex-col overflow-hidden bg-base">
      <FloatTitleBar
        title={onlyProjectId ? (projectName ?? "") : msg.windows.aggregateWindow.title}
        badge={onlyProjectId ? msg.windows.projectWindow.badge : msg.windows.aggregateWindow.badge}
        // 메인 TitleBar 가운데와 같은 도구 줄(모아보기 토글만 뺌 — 이 창이 모아보기다). 이 창엔 TitleBar가 없어서, 없으면 스크린샷
        // 경로를 집거나 메모를 열려고 메인 창으로 건너가야 한다. 버튼은 TitleBar 것을 그대로 쓴다(두 벌이면 한쪽만 고쳐진다).
        // 프로젝트 창엔 두지 않는다 — 한 프로젝트를 보는 창이고, 도구 줄의 DB·리포트는 전체 모아보기 몫이다.
        center={
          onlyProjectId ? undefined : (
            <TitleBarTools withAggregate={false} dataGpv="aggregate-titlebar-tools" />
          )
        }
        actions={
          <div className="mr-2 flex min-w-0 shrink text-[11px] text-fg-dim">
            <AgentUsageBars now={now} />
          </div>
        }
      />
      <div className="min-h-0 flex-1">
        {onlyProjectId ? <ProjectWindowBody projectId={onlyProjectId} /> : <AggregateTerminals />}
      </div>
      {/* 이 창에도 확인 모달·토스트가 필요하다 — 터미널 닫기 확인(askConfirm)이 이 창에서 뜨고,
          셀의 프롬프트 목록 복사는 성공/실패를 알려야 한다. 스토어는 창마다 별개라
          (웹뷰 = 별도 JS 컨텍스트) 메인 창의 호스트가 여기 대신 그려 주지 않는다(SysMonitorWindow와 동일). */}
      <ConfirmHost />
      {/* 파일 트리 모달의 새 파일·새 폴더·이름 바꾸기가 askPrompt를 쓴다 — 호스트가 없으면
          이 창에서는 입력창이 아예 안 뜬다(창마다 useUi가 별개, 태스크 62). */}
      <PromptHost />
      <Toasts />
      {/* 셀 헤더의 Git 버튼이 여는 변경·로그 모달도 같은 이유로 이 창에 마운트한다(태스크 55). */}
      <GitDialog />
      {/* 셀 헤더의 파일 트리 버튼이 여는 모달 — 이 창엔 사이드바가 없어 유일한 동선이다(태스크 62). */}
      <FileTreeDialog />
      {/* 셀 헤더의 세션 기록 버튼이 여는 Claude 세션 기록 — 같은 이유(창마다 useUi)로 이 창에도 둔다(태스크 77). */}
      <SessionHistoryDialog />
      {/* "+" → DB 탭의 연결 추가·편집 — 같은 이유(창마다 useUi·useDb)로 이 창에도 둔다. */}
      <ConnectionDialog />
      {/* 칩 메뉴의 '선택 영역 번역' 카드도 이 창 안에 뜬다(태스크 61). */}
      <TranslateHost />
    </div>
  );
}

/** 프로젝트 창의 본문 — 어디서 열었느냐에 따라 작업 화면 또는 이 프로젝트만 거른 모아보기. */
function ProjectWindowBody({ projectId }: { projectId: string }) {
  const view = useProjectWindowView(projectId);
  return view === "workspace" ? (
    <ProjectWindowWorkspace projectId={projectId} />
  ) : (
    <AggregateTerminals onlyProjectId={projectId} />
  );
}

/** 메인 창에서 프로젝트 목록을 뺀 나머지 — 파일 트리 + 작업 화면. 이 화면의 단축키·버튼이 여는 모달도 여기서만 띄운다. */
function ProjectWindowWorkspace({ projectId }: { projectId: string }) {
  const { data: projects } = useProjects();
  const project = projects?.find((p) => p.id === projectId);
  const fileTreeOpen = useUi((s) => s.fileTreeOpen);
  if (!project) return null; // 목록을 받기 전, 또는 다른 창에서 지운 프로젝트
  return (
    <div className="flex h-full">
      {fileTreeOpen && <FileTreePanel projectId={projectId} />}
      <main className="flex min-w-0 flex-1 flex-col">
        <ProjectWorkspace project={project} />
      </main>
      <QuickOpenHost />
      <SymbolSearch />
      <MemoDialog />
    </div>
  );
}
