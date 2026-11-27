import { useQueryClient } from "@tanstack/react-query";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  CalendarDays,
  ExternalLink,
  FolderOpen,
  LayoutGrid,
  Plus,
  ScreenShare,
  ShieldAlert,
  StickyNote,
  X,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useMessages } from "../i18n/ui-language";
import { openAggregateWindow } from "../lib/aggregate-window";
import { openFolderWindow, openReportWindow } from "../lib/floating";
import { ipc, type FavoriteFolder } from "../lib/ipc";
import { isMac, modLabel } from "../lib/platform";
import { isRemoteFeatureVisible } from "../lib/remote-availability";
import { useProjects, useQuarantinedTools, useSettings, useSetSettings, useTodos } from "../queries";
import { useOccludesWebview } from "../stores/occlusion";
import { attachRemoteHostEvents } from "../stores/remote";
import { useTerminals } from "../stores/terminals";
import { useUi } from "../stores/ui";
import { FolderPeek } from "./folder/FolderPeek";
import { GlobalMemoPopover } from "./memo/GlobalMemoPopover";
import { useRemoteHostStatus } from "./remote/remote-panel-parts";
import { RemotePanel } from "./remote/RemotePanel";
import { SysMonitor } from "./SysMonitor";
import { PromptHistoryButton } from "./workspace/TermSessionControls";

const appWindow = getCurrentWindow();
const isMacOS = /Mac/i.test(navigator.userAgent);

/** 커스텀 타이틀바 — 좌: 브랜드 / 중앙: 편의 도구(모아보기·폴더·리포트·히스토리·메모장) / 우: 시스템 모니터 + 창 컨트롤. */
export function TitleBar() {
  const msg = useMessages();

  // F11: 최대화 토글 (전역)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "F11") {
        e.preventDefault();
        void appWindow.toggleMaximize();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    // 3칸 그리드(1fr | auto | 1fr) — 양옆이 같은 폭이라 도구 줄이 **창 정중앙**에 온다. absolute로 띄우지 않는
    // 이유: 예전 프로젝트명이 그랬다가 창을 줄이면 버튼 줄이 그 자리까지 자라 글자가 겹쳤다(사용자 제보
    // 2026-09-23). 1fr 트랙의 최소는 내용 폭(auto)이라 좁아지면 가운데가 옆으로 밀릴 뿐 겹치지 않는다 —
    // 그래서 양옆 칸에 min-w-0을 주면 안 된다(내용보다 줄어들어 가운데로 넘친다).
    <header
      data-tauri-drag-region
      className="relative grid h-8 shrink-0 cursor-default grid-cols-[1fr_auto_1fr] items-center border-b border-edge bg-panel select-none"
    >
      {/* 좌: 브랜드 (나머지 빈칸은 창 끌기 영역). 왼쪽 여백은 header가 아니라 이 칸에 — header에 주면 그리드가
          그만큼 오른쪽으로 밀려 가운데 칸이 창 중심에서 어긋난다(6px, e2e #14a). */}
      <div data-tauri-drag-region data-gpv="titlebar-left" className="flex h-full items-center gap-1.5 pl-3">
        <img
          src="/logo.png"
          alt=""
          draggable={false}
          className="h-[18px] w-[18px] rounded-[5px]"
        />
        <span className="text-xs font-semibold tracking-wide text-fg">
          Gitpervisor
        </span>
      </div>

      {/* 가운데: 모아보기 토글 + 즐겨찾기 폴더 + 작업 리포트 + 전체 프롬프트 히스토리 + 메모장 + 원격.
          버튼마다 오른쪽 mr-2.5가 붙어 있어 같은 폭(pl-2.5)을 왼쪽에 줘야 버튼들이 정확히 가운데다. */}
      <div data-gpv="titlebar-tools" className="flex h-full items-center pl-2.5">
        <AggregateButton />
        <FavoritesButton />
        <ReportButton />
        <PromptHistoryButton />
        <GlobalMemoButton />
        {isRemoteFeatureVisible() && <RemoteButton />}
      </div>

      {/* 우: 시스템 모니터 + macOS 격리 도구 배지(차단 항목 있을 때만) + 창 컨트롤 */}
      <div data-tauri-drag-region data-gpv="titlebar-right" className="flex h-full items-center justify-end">
        <SysMonitor />

        {isMacOS && <QuarantineBadge />}

        {/* 우끝: 창 컨트롤 */}
        <div className="ml-3 flex h-full">
          <CtlButton onClick={() => void appWindow.minimize()} title={msg.app.windowControls.minimize}>
            <Glyph>
              <line x1="1" y1="5.5" x2="10" y2="5.5" />
            </Glyph>
          </CtlButton>
          <MaxRestoreButton />
          <CtlButton onClick={() => void appWindow.close()} title={msg.app.windowControls.close} danger>
            <Glyph>
              <path d="M1.5 1.5 L9.5 9.5 M9.5 1.5 L1.5 9.5" />
            </Glyph>
          </CtlButton>
        </div>
      </div>
    </header>
  );
}

// 모아보기 토글 단축키 라벨 — mac은 심볼 관례(⌘⇧A), 그 외는 Ctrl+Shift+A
const hotkeyLabel = isMac ? `${modLabel}⇧A` : `${modLabel}+Shift+A`;

/**
 * 즐겨찾기 폴더 버튼 (태스크 66) — 스크린샷·다운로드 폴더를 한 번에 열어 본다.
 *
 * 이 드롭다운이 **관리 UI 자체다** — 설정 다이얼로그에 섹션을 따로 두지 않는다. 등록·삭제·이름
 * 바꾸기가 전부 여기 있고, 항목을 누르면 별도 창이 뜬다(`openFolderWindow`).
 *
 * 목록은 `Settings.favoriteFolders` 에 저장되고, **그 목록이 곧 백엔드의 허용 루트다** —
 * 여기서 지우면 그 폴더를 읽을 방법도 함께 사라진다(commands/favorites.rs `allowed`).
 */
export function FavoritesButton({ className }: { className?: string }) {
  const msg = useMessages();
  const [open, setOpen] = useState(false);
  const [presets, setPresets] = useState<FavoriteFolder[]>([]);
  const { data: settings } = useSettings();
  const setSettings = useSetSettings();
  const favs = settings?.favoriteFolders ?? [];

  /** 지금 미리보기를 펼친 즐겨찾기 경로(없으면 null) — FolderPeek 참조. */
  const [peek, setPeek] = useState<string | null>(null);
  const peekTimer = useRef<number | null>(null);
  const cancelPeek = () => {
    if (peekTimer.current !== null) window.clearTimeout(peekTimer.current);
    peekTimer.current = null;
  };
  /** 항목 위를 **스쳐 지나갈 때마다** favList·썸네일 요청이 나가지 않게 한 박자 쉰다.
   *  항목 위의 닫기(프리셋·폴더 추가 줄)도 같은 박자다 — 패널로 가는 길에 그 줄을 스치면 닫히면 안 된다.
   *  드롭다운 **밖으로** 나갈 때만 즉시 닫는다(컨테이너 onMouseLeave). */
  const showPeek = (p: string | null) => {
    cancelPeek();
    peekTimer.current = window.setTimeout(() => setPeek(p), 160);
  };
  /**
   * 왼쪽 미리보기 패널로 **가는 길에** 지나친 항목은 패널을 갈아 끼우지 않는다. 스크린샷에서 패널로
   * 대각선으로 내려가면 다운로드 줄을 스치는데, 그때 건 예약이 포인터가 패널에 들어간 **뒤에** 발화해
   * 패널이 다운로드로 바뀌었다(2026-09-17 실사례). 그래서 두 겹으로 막는다:
   *  - 왼쪽으로 움직이는 동안은 예약을 계속 미룬다 — 그 항목 위에서 **멈춰야** 바뀐다.
   *  - 패널에 닿으면 예약을 취소한다(FolderPeek 의 onMouseEnter).
   * 패널이 아직 없으면(첫 호버) 미룰 이유가 없다 — 그대로 둔다.
   */
  const aimPeek = (p: string | null, e: React.MouseEvent) => {
    if (peek !== null && peek !== p && e.movementX < 0) showPeek(p);
  };
  useEffect(
    () => () => {
      if (peekTimer.current !== null) window.clearTimeout(peekTimer.current);
    },
    [],
  );

  // **네이티브 자식 webview를 가려야 한다.** 미리보기는 드롭다운보다 훨씬 왼쪽(256px)까지
  // 뻗어 브라우저 pane 위로 올라가는데, webview는 React DOM과 z-합성되지 않아 가만두면
  // 패널이 그 뒤로 숨는다 — "호버해도 아무것도 안 뜬다"로 보인다(stores/occlusion 주석의 그 유형).
  useOccludesWebview(open);

  useEffect(() => {
    if (!open) {
      setPeek(null);
      return;
    }
    // 프리셋은 열 때마다 다시 묻는다 — 사용자가 그 사이 스크린샷 폴더를 만들었을 수 있다(값싸다).
    void ipc.favPresets().then(setPresets).catch(() => setPresets([]));
    const close = () => setOpen(false);
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  /** **직전 설정을 다시 읽어** 쓴다 — 설정 다이얼로그가 열린 채로 저장하면 그쪽 폼이 들고 있던
   *  낡은 스냅샷이 여기 추가분을 덮는다. `lspEnabledProjects` 와 같은 성질이라 완전히는 못 막지만,
   *  적어도 이 버튼이 원인이 되지는 않게 한다. */
  const write = async (next: (cur: FavoriteFolder[]) => FavoriteFolder[]) => {
    try {
      const cur = await ipc.getSettings();
      await setSettings.mutateAsync({
        ...cur,
        favoriteFolders: next(cur.favoriteFolders ?? []),
      });
    } catch (e) {
      useUi
        .getState()
        .pushToast(
          "error",
          msg.app.titleBar.favoritesSaveFailed(e instanceof Error ? e.message : String(e)),
        );
    }
  };

  const add = (f: FavoriteFolder) =>
    void write((cur) => (cur.some((x) => x.path === f.path) ? cur : [...cur, f]));
  const remove = (path: string) => void write((cur) => cur.filter((x) => x.path !== path));
  const rename = (f: FavoriteFolder) =>
    useUi.getState().askPrompt({
      title: msg.app.titleBar.renameFavoriteTitle,
      label: f.path,
      defaultValue: f.name,
      confirmLabel: msg.app.titleBar.renameFavoriteConfirm,
      validate: (v) => (v.trim() ? null : msg.app.titleBar.renameFavoriteEmpty),
      onConfirm: (v) =>
        void write((cur) =>
          cur.map((x) => (x.path === f.path ? { ...x, name: v.trim() } : x)),
        ),
    });

  const browse = async () => {
    const { open: pick } = await import("@tauri-apps/plugin-dialog");
    const picked = await pick({ directory: true, title: msg.app.titleBar.addFavoriteDialogTitle });
    if (typeof picked !== "string") return;
    add({ path: picked, name: picked.split(/[\\/]/).filter(Boolean).pop() ?? picked });
  };

  const unadded = presets.filter((p) => !favs.some((f) => f.path === p.path));

  return (
    <div className="relative mr-2.5" onClick={(e) => e.stopPropagation()}>
      <button
        onClick={() => setOpen((v) => !v)}
        title={msg.app.titleBar.favoritesButtonTitle}
        className={`flex items-center gap-1 rounded ${
          open ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
        } ${className ?? "px-1.5 py-0.5 text-[10px]"}`}
      >
        <FolderOpen size={11} /> {msg.app.titleBar.favoritesButton}
      </button>

      {open && (
        // onMouseLeave 는 **컨테이너에** 건다(항목이 아니라) — 항목에서 왼쪽 미리보기 패널로
        // 넘어가는 순간 항목의 mouseleave 가 떠서 패널이 닫히기 때문이다. 패널은 이 컨테이너의
        // 자식이라 그 이동이 컨테이너를 벗어나지 않는다.
        <div
          onMouseLeave={() => {
            cancelPeek();
            setPeek(null);
          }}
          className="absolute right-0 top-6 z-50 min-w-56 rounded-md border border-edge bg-panel py-1 text-[12px] shadow-xl"
        >
          {peek && <FolderPeek path={peek} onMouseEnter={cancelPeek} />}
          {favs.length === 0 && unadded.length === 0 && (
            <div className="px-3 py-1.5 text-[11px] text-fg-dim">
              {msg.app.titleBar.favoritesEmpty}
            </div>
          )}

          {favs.map((f) => (
            <div
              key={f.path}
              onMouseEnter={() => showPeek(f.path)}
              onMouseMove={(e) => aimPeek(f.path, e)}
              className="group/fav flex items-center"
            >
              <button
                onClick={() => {
                  openFolderWindow(f.path);
                  setOpen(false);
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  rename(f);
                  setOpen(false);
                }}
                title={msg.app.titleBar.favoriteItemTitle(f.path)}
                className="flex min-w-0 flex-1 items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:bg-raised hover:text-fg"
              >
                <FolderOpen size={13} className="shrink-0" />
                <span className="min-w-0 flex-1 truncate">{f.name}</span>
              </button>
              <button
                onClick={() => remove(f.path)}
                title={msg.app.titleBar.favoriteRemoveTitle}
                className="mr-1 shrink-0 rounded p-1 text-fg-dim opacity-0 hover:bg-raised hover:text-danger group-hover/fav:opacity-100"
              >
                <X size={12} />
              </button>
            </div>
          ))}

          {unadded.length > 0 && <div className="my-1 border-t border-edge" />}
          {unadded.map((p) => (
            <button
              key={p.path}
              onClick={() => add(p)}
              onMouseEnter={() => showPeek(null)}
              onMouseMove={(e) => aimPeek(null, e)}
              title={msg.app.titleBar.favoritePresetTitle(p.path)}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-fg-dim hover:bg-raised hover:text-fg"
            >
              <Plus size={13} className="shrink-0" />
              <span className="min-w-0 flex-1 truncate">{p.name}</span>
            </button>
          ))}

          <div className="my-1 border-t border-edge" />
          <button
            onClick={() => void browse()}
            onMouseEnter={() => showPeek(null)}
            onMouseMove={(e) => aimPeek(null, e)}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:bg-raised hover:text-fg"
          >
            <Plus size={13} className="shrink-0" />
            <span>{msg.app.titleBar.favoriteAddFolder}</span>
          </button>
        </div>
      )}
    </div>
  );
}

/** 터미널 모아보기 토글 버튼 — 열린 터미널이 하나라도 있을 때만 표시. 클릭할 때마다 열림/닫힘. */
function AggregateButton() {
  const msg = useMessages();
  const aggregateOpen = useUi((s) => s.aggregateOpen);
  const toggleAggregate = useUi((s) => s.toggleAggregate);
  // 별도 창으로 나가 있으면 메인 안에서는 열지 않는다(두 곳이 같은 터미널을 두고 다툰다)
  // — 대신 그 창으로 보낸다(백엔드가 싱글턴이라 이미 있으면 포커스만 준다).
  const windowOpen = useUi((s) => s.aggregateWindowOpen);
  const hasTerminals = useTerminals((s) => s.terminals.length > 0);
  if (!hasTerminals) return null;
  return (
    <button
      onClick={() => (windowOpen ? openAggregateWindow() : toggleAggregate())}
      // 우클릭 = 별도 창으로. 터미널을 그 창이 가져가고 메인은 "다른 창에서 표시 중"이 된다
      // (PTY 출력 소비자가 하나뿐이라 — lib/aggregate-window.ts § 소유권 이전).
      onContextMenu={(e) => {
        e.preventDefault();
        openAggregateWindow();
      }}
      title={
        windowOpen
          ? msg.app.titleBar.aggregateInWindowTitle
          : msg.app.titleBar.aggregateButtonTitle(hotkeyLabel)
      }
      className={`mr-2.5 flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px] ${
        aggregateOpen || windowOpen
          ? "bg-raised text-accent"
          : "text-fg-muted hover:bg-raised hover:text-fg"
      }`}
    >
      <LayoutGrid size={11} /> {msg.app.titleBar.aggregateButton}
    </button>
  );
}

/**
 * 작업 리포트 토글 — 잔디 + 기간 요약(태스크 60). 프로젝트가 하나도 없으면 보일 게 없어 숨긴다.
 * 우클릭 메뉴로 별도 창(태스크 67)도 연다.
 */
export function ReportButton({ className }: { className?: string }) {
  const msg = useMessages();
  const reportOpen = useUi((s) => s.reportOpen);
  const toggleReport = useUi((s) => s.toggleReport);
  const { data: projects } = useProjects();
  // 우클릭 메뉴 — 네이티브 자식 webview(내장 브라우저)가 항상 DOM 위에 그려지므로, 열려 있는
  // 동안 점유를 등록해 webview를 숨긴다(ViewerFileTabs 메뉴와 같은 계약).
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  useOccludesWebview(!!menu);
  useEffect(() => {
    if (!menu) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setMenu(null);
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [menu]);

  if (!projects?.length) return null;
  return (
    <>
      <button
        onClick={toggleReport}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        title={msg.app.titleBar.reportButtonTitle}
        className={`flex items-center gap-1 rounded ${
          reportOpen
            ? "bg-raised text-accent"
            : "text-fg-muted hover:bg-raised hover:text-fg"
        } ${className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"}`}
      >
        <CalendarDays size={11} /> {msg.app.titleBar.reportButton}
      </button>

      {menu && (
        // 백드롭이 바깥 클릭·우클릭을 삼켜 메뉴를 닫는다(브라우저 기본 메뉴도 막는다).
        <div
          className="fixed inset-0 z-50"
          onClick={() => setMenu(null)}
          onContextMenu={(e) => {
            e.preventDefault();
            setMenu(null);
          }}
        >
          <div
            data-gpv="report-menu"
            className="fixed min-w-44 rounded-md border border-edge bg-panel py-1 text-[13px] shadow-xl"
            style={{
              left: Math.min(menu.x, window.innerWidth - 200),
              top: Math.min(menu.y, window.innerHeight - 50),
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              data-gpv="report-open-window"
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-fg-muted hover:bg-raised hover:text-fg"
              onClick={() => {
                openReportWindow();
                // 메인 안의 리포트 뷰는 닫는다(공간 회수) — 같은 화면을 두 곳에서 보지 않는다.
                // 토글 setter뿐이라 열려 있을 때만 뒤집으면 되지만, 상태를 직접 못 박는 편이
                // "눌렀는데 도로 열렸다"를 만들지 않는다.
                useUi.setState({ reportOpen: false });
                setMenu(null);
              }}
            >
              <ExternalLink size={14} className="shrink-0" />
              {msg.app.titleBar.reportOpenInWindow}
            </button>
          </div>
        </div>
      )}
    </>
  );
}

/**
 * 전역 메모장 — 버튼 바로 아래에 팝오버로 연다.
 * 프로젝트 메모(사이드바 우클릭 → 메모)와 목록이 완전히 분리돼 있어 프로젝트 선택·터미널
 * 유무와 무관하다 — 그래서 모아보기 버튼과 달리 **항상 표시**한다.
 */
export function GlobalMemoButton({ className }: { className?: string }) {
  const msg = useMessages();
  const btnRef = useRef<HTMLButtonElement>(null);
  // 타이틀바 우측 버튼이라 좌측 기준(left)이면 팝오버가 창 밖으로 잘린다 — 우측 모서리 정렬
  const [anchor, setAnchor] = useState<{ right: number; top: number } | null>(
    null,
  );
  // 닫기는 팝오버가 심어 주는 close로만 한다 — setAnchor(null)로 직접 끄면 미저장 메모가
  // flush 없이 사라진다(디바운스 500ms 안의 입력 + 빈 초안 정리).
  const closeRef = useRef<(() => void) | null>(null);
  const { data: todos } = useTodos();
  const openTodoCount = todos?.filter((t) => t.doneAt === undefined).length ?? 0;

  const onClick = () => {
    if (anchor) {
      closeRef.current?.();
      return;
    }
    const r = btnRef.current?.getBoundingClientRect();
    if (r) setAnchor({ right: window.innerWidth - r.right, top: r.bottom + 6 });
  };

  return (
    <>
      <button
        ref={btnRef}
        onClick={onClick}
        data-global-memo-button
        title={msg.app.titleBar.memoButtonTitle}
        className={`flex items-center gap-1 rounded ${
          anchor
            ? "bg-raised text-accent"
            : "text-fg-muted hover:bg-raised hover:text-fg"
        } ${className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"}`}
      >
        <StickyNote size={11} /> {msg.app.titleBar.memoButton}
        {openTodoCount > 0 && (
          <span
            data-todo-badge
            className="rounded-full bg-accent px-1 text-[9px] font-semibold text-on-accent"
          >
            {openTodoCount}
          </span>
        )}
      </button>
      {anchor && (
        <GlobalMemoPopover
          anchor={anchor}
          onClose={() => setAnchor(null)}
          closeRef={closeRef}
        />
      )}
    </>
  );
}

/**
 * 원격 데스크톱 진입점(DOCS/remote-desktop-design.md §9.3) — 버튼 아래에 원격 패널을 팝오버로 연다.
 * 메모장처럼 프로젝트·터미널 유무와 무관해 **항상 표시**한다. 노출 여부(`isRemoteFeatureVisible`)는 부르는
 * 쪽이 가른다 — 여기서 가르면 숨긴 빌드에서도 아래 상태 조회가 돈다.
 *
 * 이 PC 에 접속이 들어와 있으면 버튼에 점을 단다(§5.4) — 화면 위 배너는 도우미가 그리지만 앱 안에서도 보여야 한다.
 */
export function RemoteButton({ className }: { className?: string }) {
  const msg = useMessages();
  const qc = useQueryClient();
  const btnRef = useRef<HTMLButtonElement>(null);
  const [anchor, setAnchor] = useState<{ right: number; top: number } | null>(null);
  useEffect(() => attachRemoteHostEvents(qc), [qc]);
  // 여기서는 주기 조회를 하지 않는다 — 이벤트가 캐시를 덮고, 패널을 열면 그쪽이 2초마다 다시 묻는다.
  const hostStatus = useRemoteHostStatus();
  const session = hostStatus.isError ? null : (hostStatus.data?.session ?? null);

  const onClick = () => {
    if (anchor) {
      setAnchor(null);
      return;
    }
    const r = btnRef.current?.getBoundingClientRect();
    if (r) setAnchor({ right: window.innerWidth - r.right, top: r.bottom + 6 });
  };

  return (
    <>
      <button
        ref={btnRef}
        onClick={onClick}
        data-gpv="remote-button"
        title={
          session
            ? msg.remote.buttonSessionTitle(session.name, session.permission)
            : msg.remote.buttonTitle
        }
        className={`flex items-center gap-1 rounded ${
          anchor ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
        } ${className ?? "mr-2.5 px-1.5 py-0.5 text-[10px]"}`}
      >
        <ScreenShare size={11} /> {msg.remote.button}
        {session && (
          <span data-gpv="remote-button-session" className="h-1.5 w-1.5 rounded-full bg-danger" />
        )}
      </button>
      {anchor && <RemotePanel anchor={anchor} onClose={() => setAnchor(null)} />}
    </>
  );
}

/**
 * macOS 격리 도구 배지 — brew cask CLI에 박힌 quarantine을 자동 스캔해 카운트로 노출.
 * 클릭하면 Settings를 열어 해제 섹션으로 이동시킨다(섹션은 항상 보이므로 별도 스크롤 불필요).
 */
function QuarantineBadge() {
  const msg = useMessages();
  const { data } = useQuarantinedTools();
  const setSettingsOpen = useUi((s) => s.setSettingsOpen);
  const count = data?.length ?? 0;
  if (count === 0) return null;
  return (
    <button
      onClick={() => setSettingsOpen(true)}
      title={msg.app.titleBar.quarantineTitle(count)}
      className="mx-2 flex items-center gap-1 rounded border border-danger/40 bg-danger/10 px-2 py-0.5 text-[11px] font-medium text-danger hover:bg-danger/20"
    >
      <ShieldAlert size={12} />
      <span>{msg.app.titleBar.quarantineBadge(count)}</span>
    </button>
  );
}

function MaxRestoreButton() {
  const msg = useMessages();
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void appWindow.isMaximized().then(setMaximized);
    void appWindow
      .onResized(() => void appWindow.isMaximized().then(setMaximized))
      .then((u) => {
        unlisten = u;
      });
    return () => unlisten?.();
  }, []);

  return (
    <CtlButton
      onClick={() => void appWindow.toggleMaximize()}
      title={maximized ? msg.app.windowControls.restore : msg.app.windowControls.maximize}
    >
      {maximized ? (
        <Glyph>
          <rect x="1" y="3" width="7" height="7" rx="0.5" />
          <path d="M3.2 3 V1.5 A0.5 0.5 0 0 1 3.7 1 H9.5 A0.5 0.5 0 0 1 10 1.5 V7.3 A0.5 0.5 0 0 1 9.5 7.8 H8" />
        </Glyph>
      ) : (
        <Glyph>
          <rect x="1" y="1" width="9" height="9" rx="0.5" />
        </Glyph>
      )}
    </CtlButton>
  );
}

function Glyph({ children }: { children: React.ReactNode }) {
  return (
    <svg
      width="11"
      height="11"
      viewBox="0 0 11 11"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.1"
      aria-hidden
    >
      {children}
    </svg>
  );
}

function CtlButton({
  onClick,
  title,
  danger,
  children,
}: {
  onClick: () => void;
  title: string;
  danger?: boolean;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      title={title}
      className={`flex h-full w-[44px] items-center justify-center text-fg-muted transition-colors ${
        danger
          ? "hover:bg-[#e81123] hover:text-white"
          : "hover:bg-raised hover:text-fg"
      }`}
    >
      {children}
    </button>
  );
}
