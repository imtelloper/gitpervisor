import {
  CalendarDays,
  Clapperboard,
  Database,
  FilePenLine,
  FileSpreadsheet,
  FileText,
  FolderOpen,
  Grip,
  History,
  KanbanSquare,
  LayoutGrid,
  Link2,
  MapIcon,
  Monitor,
  MonitorOff,
  Network,
  PenTool,
  Presentation,
  RotateCcw,
  ScreenShare,
  Server,
  Star,
  StickyNote,
  Workflow,
  type LucideIcon,
} from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { useMessages } from "../i18n/ui-language";
import { isMac, isWindows } from "../lib/platform";
import { isRemoteFeatureVisible } from "../lib/remote-availability";
import { useOccludesWebview } from "../stores/occlusion";
import {
  FigvisorToolButton,
  FilmvisorToolButton,
  PdfvisorToolButton,
  useFigvisorAvailable,
  useFilmvisorAvailable,
  usePdfvisorAvailable,
} from "./launcher/BundledEditorTools";
import { CodeMapButton } from "./launcher/CodeMapTool";
import { DbToolButton, ErdToolButton } from "./launcher/DbErdTools";
import { DisplaySleepButton } from "./launcher/DisplaySleepTool";
import { FavoriteFilesButton } from "./launcher/FavoriteFilesTool";
import { HyperVButton, useHyperVAvailable } from "./launcher/HyperVTool";
import { NetworkConnectionsButton } from "./launcher/NetworkConnectionsTool";
import { OfficeAppButton, useOfficeApps } from "./launcher/OfficeAppTools";
import { UrlGroupsButton } from "./launcher/UrlGroupsTool";
import { PmButton } from "./pm/PmButton";
import {
  AggregateButton,
  FavoritesButton,
  GlobalMemoButton,
  RemoteButton,
  ReportButton,
  SshButton,
} from "./TitleBar";
import { PromptHistoryButton } from "./workspace/TermSessionControls";

/** 타이틀바 도구 — 화면 순서(전체 도구 그리드·즐겨찾기 설정)도 이 순서다. */
const TITLEBAR_TOOL_IDS = [
  "aggregate",
  "folder",
  "report",
  "history",
  "memo",
  "remote",
  "ssh",
  "pm",
  "urls",
  "files",
  "hyperv",
  "network",
  "displaySleep",
  "codeMap",
  "db",
  "erd",
  "figvisor",
  "filmvisor",
  "pdfvisor",
  "sheetvisor",
  "wordvisor",
  "deckvisor",
] as const;
export type TitleBarToolId = (typeof TITLEBAR_TOOL_IDS)[number];

/** 초기값 = 리포트 · 히스토리만 뺀 전부(사용자 지시 2026-12-07 — 둘은 매일 쓰지 않는다). */
const DEFAULT_PINS: TitleBarToolId[] = ["aggregate", "folder", "memo", "remote", "ssh", "pm"];
const PINS_KEY = "gp:titlebar-pins";
/** 즐겨찾기 설정 칸의 아이콘 — 각 버튼 컴포넌트의 아이콘과 같게 둔다. */
const TOOL_ICON: Record<TitleBarToolId, LucideIcon> = {
  aggregate: LayoutGrid,
  folder: FolderOpen,
  report: CalendarDays,
  history: History,
  memo: StickyNote,
  remote: ScreenShare,
  ssh: Server,
  pm: KanbanSquare,
  urls: Link2,
  files: Star,
  hyperv: Monitor,
  network: Network,
  displaySleep: MonitorOff,
  codeMap: MapIcon,
  db: Database,
  erd: Workflow,
  figvisor: PenTool,
  filmvisor: Clapperboard,
  pdfvisor: FilePenLine,
  sheetvisor: FileSpreadsheet,
  wordvisor: FileText,
  deckvisor: Presentation,
};

export function normalizeTitleBarPins(raw: unknown): TitleBarToolId[] {
  if (!Array.isArray(raw)) return DEFAULT_PINS;
  const ids = raw.filter((x): x is TitleBarToolId => TITLEBAR_TOOL_IDS.includes(x as TitleBarToolId));
  return [...new Set(ids)];
}

function readPins(): TitleBarToolId[] {
  const raw = localStorage.getItem(PINS_KEY);
  if (raw === null) return DEFAULT_PINS;
  try {
    return normalizeTitleBarPins(JSON.parse(raw));
  } catch {
    // 손상된 값 — 기본 배치로 되돌린다(다음 저장이 덮는다).
    return DEFAULT_PINS;
  }
}

/**
 * 메인 타이틀바 · 모아보기 창 헤더의 가운데 도구 줄. 핀한 도구는 줄에, 나머지는 끝의 [전체 도구] 그리드에 둔다.
 *
 * **핀하지 않은 도구도 늘 마운트돼 있다**(그리드가 닫히면 `hidden!` 으로 버튼만 숨긴다). 도구마다 팝오버 ·
 * 메뉴 상태를 자기 안에 들고 있고 그 팝오버는 버튼의 형제(fixed)라, 그리드에서 누른 뒤 그리드가 닫혀도 팝오버는
 * 남는다 — 언마운트하면 누르는 순간 같이 사라진다. e2e(48)도 숨은 리포트 버튼을 title 로 찾아 누른다.
 */
export function TitleBarTools({ withAggregate, dataGpv }: { withAggregate: boolean; dataGpv: string }) {
  const msg = useMessages();
  const [pins, setPins] = useState(readPins);
  const [open, setOpen] = useState(false);
  /** 즐겨찾기 설정 중의 초안(누른 순서) — null 이면 그리드 보기. */
  const [draft, setDraft] = useState<TitleBarToolId[] | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  useOccludesWebview(open);
  const hypervAvailable = useHyperVAvailable();
  const figvisorAvailable = useFigvisorAvailable();
  const filmvisorAvailable = useFilmvisorAvailable();
  const pdfvisorAvailable = usePdfvisorAvailable();
  const officeApps = useOfficeApps();

  // 다른 창(메인 ↔ 모아보기)에서 저장하면 따라간다 — storage 이벤트는 저장한 창이 아닌 쪽에만 온다.
  useEffect(() => {
    const onStorage = (e: StorageEvent) => e.key === PINS_KEY && setPins(readPins());
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);

  useEffect(() => {
    if (!open) {
      setDraft(null);
      return;
    }
    // 전파를 막는 대신 위치로 가른다 — 숨은 도구의 팝오버(메모장 등)도 이 안에 있어, 막으면 그 안의 window 리스너가 죽는다.
    // contains 가 아니라 composedPath 인 이유: [즐겨찾기 설정]처럼 누른 버튼이 리렌더로 이미 DOM 에서 빠졌을 수 있다.
    const close = (e: MouseEvent) => {
      if (rootRef.current && !e.composedPath().includes(rootRef.current)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  // 모아보기 창(withAggregate=false)에는 코드 지도가 없다 — 그 창의 selectedProjectId 는 창을 연 순간 localStorage 에서
  // 읽은 값이라 메인 창의 선택을 따라가지 않는다("지금 프로젝트"가 아니다, code-map-design §7).
  const available = TITLEBAR_TOOL_IDS.filter(
    (id) => (withAggregate || (id !== "aggregate" && id !== "codeMap")) && (isRemoteFeatureVisible() || id !== "remote") && (hypervAvailable || id !== "hyperv") && (figvisorAvailable || id !== "figvisor") && (filmvisorAvailable || id !== "filmvisor") && (pdfvisorAvailable || id !== "pdfvisor") && ((id !== "sheetvisor" && id !== "wordvisor" && id !== "deckvisor") || officeApps.includes(id)) && (isMac || isWindows || id !== "displaySleep"),
  );
  const t = msg.app.titleBar;
  const label: Record<TitleBarToolId, string> = {
    aggregate: t.aggregateButton,
    folder: t.favoritesButton,
    report: t.reportButton,
    history: msg.git.termSession.history,
    memo: t.memoButton,
    remote: msg.remote.button,
    ssh: msg.ssh.button,
    pm: msg.pm.button,
    urls: t.urlGroupsButton,
    files: t.favoriteFilesButton,
    hyperv: t.hypervButton,
    network: t.networkButton,
    displaySleep: t.displaySleepButton,
    codeMap: msg.codeMap.name,
    db: msg.app.aggregate.dbTab,
    erd: msg.erd.entry.tab,
    figvisor: msg.figvisor.name,
    filmvisor: msg.filmvisor.name,
    pdfvisor: msg.pdfvisor.name,
    ...msg.officeApp.names,
  };
  const render = (id: TitleBarToolId, className?: string): ReactNode => {
    switch (id) {
      case "aggregate": return <AggregateButton className={className} />;
      case "folder": return <FavoritesButton className={className} />;
      case "report": return <ReportButton className={className} />;
      case "history": return <PromptHistoryButton className={className} />;
      case "memo": return <GlobalMemoButton className={className} />;
      case "remote": return <RemoteButton className={className} />;
      case "ssh": return <SshButton className={className} />;
      case "pm": return <PmButton className={className} />;
      case "urls": return <UrlGroupsButton className={className} />;
      case "files": return <FavoriteFilesButton className={className} />;
      case "hyperv": return <HyperVButton className={className} />;
      case "network": return <NetworkConnectionsButton className={className} />;
      case "displaySleep": return <DisplaySleepButton className={className} />;
      case "codeMap": return <CodeMapButton className={className} />;
      case "db": return <DbToolButton className={className} />;
      case "erd": return <ErdToolButton className={className} />;
      case "figvisor": return <FigvisorToolButton className={className} />;
      case "filmvisor": return <FilmvisorToolButton className={className} />;
      case "pdfvisor": return <PdfvisorToolButton className={className} />;
      case "sheetvisor":
      case "wordvisor":
      case "deckvisor": return <OfficeAppButton tool={id} className={className} />;
      default: {
        const never: never = id;
        return never;
      }
    }
  };

  const pinned = pins.filter((id) => available.includes(id));
  const unpinned = available.filter((id) => !pins.includes(id));
  const gridVisible = open && draft === null;
  // 그리드 칸: 큰 아이콘 위 · 이름 아래, 배지(메모 수 · 원격 점 · 기한 지남)는 오른쪽 위 모서리로.
  // 폭 84px = 가장 긴 한국어 이름("즐겨찾는 파일", 약 69px)이 한 줄에 드는 폭 — 76px 일 때 "일"만 떨어졌다.
  // 그래도 넘치는 이름은 낱말 중간이 아니라 띄어쓰기에서 고르게 나눈다(break-keep · text-balance).
  const tileClass = gridVisible
    ? "relative h-16 w-[84px] flex-col justify-center px-1 text-[11px] leading-tight break-keep text-balance [&>svg]:mb-1 [&>svg]:h-5 [&>svg]:w-5 [&>span]:absolute [&>span]:right-1.5 [&>span]:top-1.5"
    : "hidden!";

  const toggleDraft = (id: TitleBarToolId) =>
    setDraft((d) => (d === null ? d : d.includes(id) ? d.filter((x) => x !== id) : [...d, id]));
  const save = () => {
    if (draft === null) return;
    // 이 창에 없는 도구(모아보기 창의 [모아보기])의 핀은 그대로 둔다 — 빼면 다른 창에서 사라진다.
    const next = [...pins.filter((id) => !available.includes(id)), ...draft];
    localStorage.setItem(PINS_KEY, JSON.stringify(next));
    setPins(next);
    setOpen(false);
  };

  return (
    <div data-gpv={dataGpv} className="flex h-full items-center pl-2.5">
      {pinned.map((id) => (
        <span key={id} className="contents">{render(id)}</span>
      ))}
      <div ref={rootRef} className="relative mr-2.5 flex items-center">
        <button
          data-gpv="titlebar-launcher"
          onClick={() => setOpen((v) => !v)}
          title={t.launcherTitle}
          aria-label={t.launcherTitle}
          className={`flex items-center rounded px-1 py-0.5 ${
            open ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
          }`}
        >
          <Grip size={12} />
        </button>
        <div
          data-gpv="titlebar-launcher-panel"
          // 버튼 아래 가운데 — 음수 margin(폭의 절반)으로 맞춘다. translate 는 쓰지 마라: transform 이 걸린 조상은
          // 안에 숨은 도구들의 fixed 팝오버 기준이 돼 팝오버가 엉뚱한 데 뜬다.
          className={
            open
              ? "absolute left-1/2 top-7 z-50 -ml-[187px] w-[374px] cursor-auto rounded-lg border border-edge bg-panel p-3 text-fg shadow-xl"
              : "absolute right-0 top-7"
          }
        >
          {gridVisible && unpinned.length === 0 && (
            <div className="px-1 pb-2 text-[11px] text-fg-dim">{t.launcherAllPinned}</div>
          )}
          <div
            // 칸을 누르면(좌·우클릭) 그 도구가 제 일을 하고 그리드는 닫힌다. 캡처 단계인 이유: 폴더 버튼은 감싼 div 가 클릭 전파를 막는다.
            onClickCapture={() => setOpen(false)}
            onContextMenuCapture={() => setOpen(false)}
            className={gridVisible ? "flex flex-wrap justify-center gap-1" : "contents"}
          >
            {unpinned.map((id) => (
              <span key={id} className="contents">{render(id, tileClass)}</span>
            ))}
          </div>

          {gridVisible && (
            <div className="mt-2 flex justify-center">
              <button
                data-gpv="titlebar-launcher-edit"
                onClick={() => setDraft(pinned)}
                className="rounded-full border border-edge px-3 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
              >
                {t.launcherEdit}
              </button>
            </div>
          )}

          {open && draft !== null && (
            <div data-gpv="titlebar-launcher-editor">
              <div className="text-[12px] font-semibold">{t.launcherEditHeading}</div>
              <div className="mt-0.5 text-[11px] text-fg-dim">{t.launcherEditHint}</div>
              <div className="mt-3 grid grid-cols-4 gap-1.5">
                {available.map((id) => {
                  const order = draft.indexOf(id);
                  const Icon = TOOL_ICON[id];
                  return (
                    <button
                      key={id}
                      data-gpv={`titlebar-pin-${id}`}
                      onClick={() => toggleDraft(id)}
                      className={`relative flex h-16 flex-col items-center justify-center gap-1.5 rounded-md border text-[11px] ${
                        order >= 0
                          ? "border-accent/40 bg-accent/10 text-fg"
                          : "border-dashed border-edge text-fg-muted hover:bg-raised"
                      }`}
                    >
                      {order >= 0 && (
                        <span className="absolute -left-1 -top-1 flex h-4 w-4 items-center justify-center rounded-full bg-accent text-[9px] font-semibold text-on-accent">
                          {order + 1}
                        </span>
                      )}
                      <Icon size={18} />
                      {label[id]}
                    </button>
                  );
                })}
              </div>
              <div className="mt-3 flex justify-center">
                <button
                  onClick={() => setDraft(DEFAULT_PINS.filter((id) => available.includes(id)))}
                  className="flex items-center gap-1 rounded-full border border-edge px-3 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
                >
                  {t.launcherReset} <RotateCcw size={11} />
                </button>
              </div>
              <div className="mt-3 flex justify-end gap-2 border-t border-edge pt-3">
                <button
                  onClick={() => setDraft(null)}
                  className="rounded border border-edge px-3 py-1 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
                >
                  {t.launcherCancel}
                </button>
                <button
                  data-gpv="titlebar-launcher-save"
                  onClick={save}
                  className="rounded bg-accent px-3 py-1 text-[11px] font-semibold text-on-accent hover:opacity-90"
                >
                  {t.launcherSave}
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
