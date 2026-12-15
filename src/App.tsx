import { useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { FolderGit2 } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";

import { AggregateTerminals } from "./components/AggregateTerminals";
import { ChangesPanel } from "./components/changes/ChangesPanel";
import { ConfirmHost } from "./components/common/ConfirmDialog";
import { PromptHost } from "./components/common/PromptDialog";
import { ConnectionDialog } from "./components/db/ConnectionDialog";
import { EmptyState } from "./components/common/EmptyState";
import { Toasts } from "./components/common/Toast";
import { TranslateHost } from "./components/common/TranslateCard";
import { GitDialog } from "./components/git/GitDialog";
import { GitGate } from "./components/GitGate";
import { GlobalShortcuts, KeyboardShortcuts } from "./components/KeyboardShortcuts";
import { QuickOpenHost } from "./components/quickopen/QuickOpenHost";
import { SearchPanel } from "./components/search/SearchPanel";
import { SymbolSearch } from "./components/symbolsearch/SymbolSearch";
import { useSearch } from "./stores/search";
import { LogPanel } from "./components/log/LogPanel";
import { MemoDialog } from "./components/memo/MemoDialog";
import { SettingsDialog } from "./components/settings/SettingsDialog";
import { ProjectList } from "./components/sidebar/ProjectList";
import { ProjectPathMissing } from "./components/ProjectPathMissing";
import { RemoteHostApprovalDialog } from "./components/remote/RemoteHostApprovalDialog";
import { useRemoteLogonStartupNotice } from "./components/settings/sections/RemoteLogonAccess";
import { ReportView } from "./components/report/ReportView";
import { StatusBar } from "./components/StatusBar";
import { TitleBar } from "./components/TitleBar";
import { HealthBanner } from "./components/common/HealthBanner";
import { bumpLaunchCount, StarPrompt } from "./components/common/StarPrompt";
import { Toolbar } from "./components/toolbar/Toolbar";
import { SessionHistoryDialog } from "./components/sessions/SessionHistoryDialog";
import { FileTreeDialog } from "./components/tree/FileTreeDialog";
import { FileTreePanel } from "./components/tree/FileTreePanel";
import { WorkspaceTabs } from "./components/workspace/WorkspaceTabs";
import { currentMessages, useMessages } from "./i18n/ui-language";
import { useAgentNotifications } from "./lib/agent-notify";
import { openDocWindow } from "./lib/floating";
import { useMcpTerminalEvents } from "./lib/mcp-terminal-events";
import { errorMessage, ipc, type Project, type RecordSaved } from "./lib/ipc";
import { isWindows } from "./lib/platform";
import { isRemoteFeatureVisible } from "./lib/remote-availability";
import { useReportSchedule } from "./lib/report-schedule";
import { joinPathsForPrompt } from "./lib/path";
import { getTerminal, listTerminals, refreshTerminalThemes } from "./lib/terminal";
import {
  keys,
  useProjectRootsPrefetch,
  useProjects,
  useSettings,
  useStatus,
} from "./queries";
import { useTerminals } from "./stores/terminals";
import { useUi } from "./stores/ui";
import { useUpdater } from "./stores/updater";

// 이미지 편집기는 무겁고(canvas + avif wasm 동적 로드) 자주 안 열리므로 처음 열 때만 로드한다.
const ImageEditor = lazy(() => import("./components/image/ImageEditor"));

// 업데이트 재확인 주기 — 릴리스는 주 1회도 안 나오고 요청은 latest.json 1회 fetch라
// 더 촘촘히 볼 이유가 없다. 절전에서 깨어나 늦게 발화해도 무해하다.
const UPDATE_RECHECK_MS = 12 * 60 * 60_000;

// status_of 의 경로 소실 오류(Rust `text_git_net::project_path_not_found`) — 오류 코드가 없어 문구로 판정한다.
// Rust 가 그 문구를 현재 언어로 만들므로 두 언어를 다 받는다(언어를 바꾼 직후 캐시에 옛 언어 문구가 남아도 맞게).
// 화면에 보이지 않는 비교값이다.
const PATH_MISSING_ERRORS = new Set([
  "프로젝트 경로를 찾을 수 없습니다", // i18n-ok: Rust status_of 오류와 비교(표시 안 함)
  "Project path not found",
]);

/** 절대경로가 등록된 프로젝트 안이면 그 프로젝트와 `/` 상대경로. Windows 는 대소문자·구분자가 섞여 와서 정규화해 비교한다. */
function projectFileOf(projects: Project[] | undefined, abs: string): { projectId: string; rel: string } | null {
  const norm = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "");
  const key = (p: string) => (isWindows ? p.toLowerCase() : p);
  const file = norm(abs);
  for (const p of projects ?? []) {
    const root = norm(p.path);
    if (key(file).startsWith(`${key(root)}/`)) return { projectId: p.id, rel: file.slice(root.length + 1) };
  }
  return null;
}

export default function App() {
  const msg = useMessages();
  const qc = useQueryClient();
  // 실행 횟수는 **렌더 중** 올린다 — useEffect에 두면 자식(StarPrompt)이 이미 마운트하며
  // 증가 전 값을 읽어, 3번째 실행에서 카드가 한 박자 늦게(=다음 실행에) 뜬다.
  // 모듈 플래그로 멱등하므로 StrictMode 이중 마운트에도 1회다.
  useState(bumpLaunchCount);

  const { data: projects } = useProjects();
  const selectedProjectId = useUi((s) => s.selectedProjectId);
  const selectProject = useUi((s) => s.selectProject);
  const fileTreeOpen = useUi((s) => s.fileTreeOpen);
  const aggregateOpen = useUi((s) => s.aggregateOpen);
  const reportOpen = useUi((s) => s.reportOpen);
  const imageEditorPath = useUi((s) => s.imageEditorPath);
  const searchOpen = useSearch((s) => s.open);

  const { data: settings } = useSettings();
  // 자동 fetch는 Rust 스케줄러(fetch_scheduler.rs)가 담당 — 포커스 복귀 트리거는
  // events.ts의 focusManager 연결부에서 함께 배선된다(태스크 04).
  useProjectRootsPrefetch(); // 전 프로젝트 루트 병렬 프리페치 → 트리 즉시 표시
  useAgentNotifications(); // AI 작업 완료 OS 알림 (메인 창 1회 — 설정 모드별)
  useMcpTerminalEvents(); // MCP 쓰기 도구의 터미널 열기·닫기 (메인 창만 듣는다)
  useReportSchedule(); // 주간 리포트 예약 생성 (메인 창 1회 — 태스크 70 §10)
  useRemoteLogonStartupNotice(); // 업데이트가 꺼 둔 채 남긴 로그아웃 상태 접속 서비스 안내 (Windows 설치본 — 원격 설계 P8)

  // 선택 테마를 <html data-theme>로 적용 — CSS 변수 오버라이드가 전체 팔레트를 바꾼다
  useEffect(() => {
    const theme = settings?.theme ?? "material-monokai";
    document.documentElement.dataset.theme = theme;
    // 다음 실행의 첫 페인트용 캐시 — main.tsx가 렌더 전에 선적용해 시작 플래시를 없앤다
    try {
      localStorage.setItem("gp:theme", theme);
    } catch {
      /* localStorage 불가 환경 무시 */
    }
    // 이미 열린 xterm은 생성 시 테마가 박제되므로 즉시 재적용 (CSSOM 반영은 동기라 안전)
    refreshTerminalThemes();
  }, [settings?.theme]);

  // 시작 시 자동 업데이트 확인(옵트인, 기본 켬) — 콜드스타트 IPC 폭주와 안 겹치게 잠깐 지연.
  // 새 버전이 있으면 updater 스토어가 토스트로 알리고 설정 › 업데이트에 표시한다. 실패는 조용히.
  // 시작 1회로 끝내지 않고 주기적으로도 확인한다 — 이 앱은 종일 켜 둔 채로 쓰는 물건이라
  // 시작 시 1회만 보면 다음 재시작까지 새 릴리스를 모른다. 주기 확인을 **같은 효과 안**에 두는
  // 이유는 아래 dev·autoCheck 가드를 공유하기 위함이다(가드를 복제하면 한쪽만 고쳐진다).
  useEffect(() => {
    // dev 인스턴스는 확인하지 않는다 — 설치본과 나란히 띄우는 구성에서(package.json dev:app)
    // 여기서 "설치"를 누르면 지금 쓰고 있는 설치본을 통째로 갈아엎는다(installMode: passive).
    if (import.meta.env.DEV) return;
    if (!useUpdater.getState().autoCheck) return;
    const run = () => void useUpdater.getState().check({ silent: true });
    const t = setTimeout(run, 4000);
    const iv = setInterval(run, UPDATE_RECHECK_MS);
    return () => {
      clearTimeout(t);
      clearInterval(iv);
    };
  }, []);

  // 메인 창 닫기 확인 — 백엔드가 살아있는 PTY 세션이나 이 PC 로 들어온 원격 세션이 있을 때만 닫기를 막고 이 이벤트를 보낸다.
  // 확인하면 destroy()로 곧장 닫는다(CloseRequested를 다시 타지 않는다). 취소하면 백엔드 표식을
  // 되돌려 다음 X에서 다시 묻는다 — 안 되돌리면 그다음 오클릭이 확인 없이 통과한다.
  useEffect(() => {
    // 모양의 정본은 lib.rs 의 CloseRequested 처리(`app://close-requested` emit)다.
    const un = listen<{ terminals: number; remoteHosting: number }>("app://close-requested", (e) => {
      const { terminals, remoteHosting } = e.payload;
      const msg = currentMessages();
      const t = msg.windows.app;
      useUi.getState().askConfirm({
        title: terminals > 0 ? t.closeConfirmTitle : msg.remote.closeConfirmHostingTitle,
        message: [
          ...(terminals > 0 ? [t.closeConfirmMessage(terminals)] : []),
          ...(remoteHosting > 0 ? [msg.remote.closeConfirmHosting(remoteHosting)] : []),
        ].join(" "),
        confirmLabel: t.closeConfirmLabel,
        danger: true,
        onConfirm: () => void getCurrentWindow().destroy(),
        onCancel: () => void invoke("reset_close_guard").catch(() => {}),
      });
    });
    return () => void un.then((f) => f());
  }, []);

  // 화면 캡쳐 전역 단축키 등록 실패 — **조용히 넘기면 안 되는 종류의 고장이다.** 단축키가
  // 설정에 있는데 안 눌리면 사용자는 원인을 알 방법이 없다(대개 다른 앱이 조합을 선점한 것).
  useEffect(() => {
    const un = listen<string>("capture://hotkey-error", (e) =>
      useUi.getState().pushToast("error", e.payload),
    );
    return () => void un.then((f) => f());
  }, []);

  // 캡쳐 자동 저장(commands/capture.rs `start_save_png`) — 저장은 오버레이가 닫힌 뒤 스레드에서 끝나므로 결과는 여기서 알린다.
  // 실패해도 클립보드에는 이미 있다는 말이 문구에 들어 있다(그림을 잃은 게 아니다).
  useEffect(() => {
    const saved = listen<{ path: string; fileName: string }>("capture://saved", (e) => {
      const t = currentMessages().windows.captureOverlay;
      useUi.getState().pushToast("success", t.savedToast(e.payload.fileName), {
        label: t.openFolder,
        run: () =>
          void ipc.revealPath(e.payload.path).catch((err) => useUi.getState().pushToast("error", errorMessage(err))),
      });
    });
    const failed = listen<string>("capture://save-failed", (e) => useUi.getState().pushToast("error", e.payload));
    return () => {
      void saved.then((f) => f());
      void failed.then((f) => f());
    };
  }, []);

  // 화면 녹화(commands/record.rs) — 녹화 바는 정지와 함께 닫히므로 결과는 여기서 알린다.
  // 저장 폴더가 프로젝트 안이면 [편집기에서 열기](문서 창의 동영상 편집기 — 자르기·GIF)를 앞에 둔다. 문서 창은
  // 레포 상대경로로만 열리므로 프로젝트 밖이면 [폴더 열기]뿐이다. 깨진 파일은 편집기가 못 읽어 폴더만 준다.
  useEffect(() => {
    const saved = listen<RecordSaved>("record://saved", (e) => {
      const t = currentMessages().windows.captureOverlay;
      const { path, fileName, reason, broken, detail } = e.payload;
      const message = broken
        ? t.recBrokenToast(fileName, detail)
        : reason === "maxDuration" || reason === "maxSize" || reason === "diskLow"
          ? t.recLimitToast(reason, fileName)
          : t.recSavedToast(fileName);
      const openFolder = {
        label: t.openFolder,
        run: () => void ipc.revealPath(path).catch((err) => useUi.getState().pushToast("error", errorMessage(err))),
      };
      const inRepo = broken ? null : projectFileOf(qc.getQueryData<Project[]>(keys.projects), path);
      if (inRepo) {
        useUi.getState().pushToast(
          "success",
          message,
          { label: t.openInEditor, run: () => openDocWindow(inRepo.projectId, inRepo.rel, { size: [1180, 860] }) },
          { secondary: openFolder },
        );
      } else {
        useUi.getState().pushToast(broken ? "error" : "success", message, openFolder);
      }
    });
    const failed = listen<string>("record://failed", (e) => useUi.getState().pushToast("error", e.payload));
    return () => {
      void saved.then((f) => f());
      void failed.then((f) => f());
    };
  }, [qc]);

  /**
   * 폴더 창(태스크 66)의 "터미널에 경로 붙여넣기" — 그 창엔 터미널이 없어 이벤트로 넘어온다.
   * 스크린샷을 찍고 그 경로를 Claude 프롬프트에 넣는 동선이 이 기능의 전부다.
   *
   * `term.paste()` 를 거치는 이유는 붙여넣기 경로와 같다 — xterm 이 bracketed paste 로 감싸
   * 셸이 즉시 실행하지 않게 한다. 공백이 있으면 따옴표로 감싼다(경로에 공백은 흔하다).
   */
  useEffect(() => {
    // 폴더 창·미리보기에서 여러 장을 골라 보내면 `paths`(공백으로 이어 한 번에 붙인다).
    const un = listen<{ path?: string; paths?: string[] }>("fav:paste-path", (e) => {
      const ts = useTerminals.getState();
      const tabId = ts.activeTab[useUi.getState().selectedProjectId ?? ""];
      const tab = ts.terminals.find((t) => t.id === tabId);
      // **레지스트리에 실제로 붙어 있는 터미널을 고른다.** 스토어의 탭만 보고 고르면 안 된다 —
      // 선택된 프로젝트에 터미널 탭이 없으면 `terminals[0]`(다른 프로젝트의 탭)이 잡히는데,
      // 그 탭은 마운트돼 있지 않아 xterm 인스턴스가 없다 → 화면에 터미널이 멀쩡히 보이는데도
      // "터미널이 없습니다"가 뜬다(실측으로 여기서 걸렸다). 활성 탭 → 살아 있는 아무 것 순서.
      const inst =
        (tab && getTerminal(tab.activePaneId)) ??
        listTerminals().find((t) => t.status === "live");
      if (!inst) {
        useUi.getState().pushToast("error", currentMessages().windows.app.pastePathNoTerminal);
        return;
      }
      const paths = e.payload.paths ?? (e.payload.path ? [e.payload.path] : []);
      if (!paths.length) return;
      inst.term.paste(joinPathsForPrompt(paths));
      inst.term.focus();
    });
    return () => void un.then((f) => f());
  }, []);

  const selected = projects?.find((p) => p.id === selectedProjectId) ?? null;

  // 선택 프로젝트의 경로 소실(폴더 이동/삭제) 감지 — 문구는 백엔드 status_of와 동일(단일 진실).
  const { data: selStatus } = useStatus(selectedProjectId);
  const pathMissing = !!selStatus?.error && PATH_MISSING_ERRORS.has(selStatus.error);

  // 첫 로드 시 첫 프로젝트 자동 선택, 선택된 프로젝트가 제거되면 선택 정리
  useEffect(() => {
    if (!projects) return;
    if (selectedProjectId && !projects.some((p) => p.id === selectedProjectId)) {
      selectProject(projects[0]?.id ?? null);
    } else if (!selectedProjectId && projects.length > 0) {
      selectProject(projects[0].id);
    }
  }, [projects, selectedProjectId, selectProject]);

  return (
    <div className="flex h-screen flex-col overflow-hidden">
      <TitleBar />
      {/* 우측 하단 카드 스택 — 레이아웃 불점유(fixed). 빈 컨테이너가 클릭을 먹지 않게
          pointer-events는 카드에만 준다. 위: 메모리 압박 경보 / 지난 실행 비정상 종료 안내,
          아래: GitHub star 부탁(3번째 실행 1회). */}
      <div className="pointer-events-none fixed bottom-8 right-4 z-40 flex w-[380px] max-w-[calc(100vw-32px)] flex-col gap-2 [&>*]:pointer-events-auto">
        <HealthBanner />
        <StarPrompt />
      </div>
      <div className="min-h-0 flex-1">
        <GitGate>
          <div className="flex h-full flex-col">
            <div className="flex min-h-0 flex-1">
              <ProjectList />
              {selected && fileTreeOpen && (
                <FileTreePanel projectId={selected.id} />
              )}

              <main className="flex min-w-0 flex-1 flex-col">
                {aggregateOpen ? (
                  <AggregateTerminals />
                ) : reportOpen ? (
                  <ReportView />
                ) : selected && pathMissing ? (
                  <ProjectPathMissing project={selected} />
                ) : selected ? (
                  <>
                    <Toolbar project={selected} />
                    <div className="flex min-h-0 flex-1">
                      <ChangesPanel projectId={selected.id} />
                      <WorkspaceTabs projectId={selected.id} />
                    </div>
                    {searchOpen && <SearchPanel projectId={selected.id} />}
                    <LogPanel projectId={selected.id} />
                    <KeyboardShortcuts projectId={selected.id} />
                  </>
                ) : (
                  <EmptyState
                    icon={FolderGit2}
                    title={msg.windows.app.emptyTitle}
                    desc={msg.windows.app.emptyDesc}
                  />
                )}
              </main>
            </div>

            <StatusBar project={selected} />
            {/* 모아보기 토글 등 — 조건 분기 바깥에 상시 마운트(모아보기 중에도 닫기 동작) */}
            <GlobalShortcuts />
          </div>
          <Toasts />
          <ConfirmHost />
          {/* 터미널·뷰어 우클릭 번역 카드(태스크 61) — 창마다 useUi가 별개라 창마다 마운트한다. */}
          <TranslateHost />
          <PromptHost />
          <QuickOpenHost />
          <SymbolSearch />
          <SettingsDialog />
          <MemoDialog />
          <GitDialog />
          <FileTreeDialog />
          <SessionHistoryDialog />
          <ConnectionDialog />
          {/* 원격 접속 승인 창 — 호스트 쪽 새 창은 없고 메인 창의 모달이다(remote-desktop-design §9.3). */}
          {isRemoteFeatureVisible() && <RemoteHostApprovalDialog />}
          {/* 제품 경로는 별도 doc 창으로 옮겼지만(ImageView·파일트리 → openDocWindow) 이 마운트는
              **지우면 안 된다**: e2e 30-image-annotate 가 메인 창에서 useUi.openImageEditor 를
              직접 불러 편집기를 열고 ~50개 단언을 그 위에서 돌린다. 죽은 코드가 아니다. */}
          {imageEditorPath && (
            <Suspense fallback={null}>
              <ImageEditor />
            </Suspense>
          )}
        </GitGate>
      </div>
    </div>
  );
}
