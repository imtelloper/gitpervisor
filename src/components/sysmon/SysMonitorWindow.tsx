import { AppWindow, Copy, FolderOpen, Search, Square } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";

import { useMessages } from "../../i18n/ui-language";
import { copyWithToast } from "../../lib/clipboard";
import { formatBytes } from "../../lib/format";
import { errorMessage, ipc } from "../../lib/ipc";
import type { ProcSortKey, ProcessSample } from "../../lib/ipc";
import { useProcessSnapshot, useSettings } from "../../queries";
import { useUi } from "../../stores/ui";
import { ConfirmHost } from "../common/ConfirmDialog";
import { PromptHost } from "../common/PromptDialog";
import { Toasts } from "../common/Toast";
import { FloatTitleBar } from "../FloatTitleBar";
import { DiskUsageView } from "./DiskUsageView";
import { FileLockButton } from "./FileLockButton";
import { HealthView } from "./HealthView";
import { NetworkView } from "./NetworkView";
import { ProgramsView } from "./ProgramsView";
import { ServicesView } from "./ServicesView";
import { ScheduledTasksView, StartupView } from "./StartupView";
import type { SysmonView } from "./prefs";
import { loadSysmonPrefs, saveSysmonPrefs, sysmonGotoFromStorage } from "./prefs";
import { SystemInfoView } from "./SystemInfoView";
import { TempLine, useProcTemps } from "./TempGauges";

// 부하 임계 색 — 타이틀바 SysMonitor의 Metric과 동일 규약(평상시/70%+/88%+).
function loadText(pct: number): string {
  return pct >= 88 ? "text-danger" : pct >= 70 ? "text-warn" : "text-fg-muted";
}
function loadBar(pct: number): string {
  return pct >= 88 ? "bg-danger" : pct >= 70 ? "bg-warn" : "bg-accent";
}
function gb(bytes: number): string {
  const v = bytes / 1024 ** 3;
  return v >= 100 ? v.toFixed(0) : v.toFixed(1);
}
/** 디스크 처리량 — 0이면 "—", 그 외 B/s·KB/s·MB/s. */
function bps(v: number | null | undefined): string {
  if (v == null || v === 0) return "—";
  return `${formatBytes(v)}/s`;
}

/** 헤더 totals 게이지 — SysMonitor Metric과 같은 스타일(라벨+%+바), 팝업용으로 폭만 넓게. */
function Gauge({
  label,
  pct,
  tip,
  below,
}: {
  label: string;
  pct: number | null;
  tip?: string;
  /** 바 아래 한 줄(CPU·GPU 온도) — 폭을 늘리지 않으려고 세로로 붙인다. */
  below?: ReactNode;
}) {
  const v = pct == null ? null : Math.max(0, Math.min(100, Math.round(pct)));
  return (
    <div title={tip} className="flex w-[86px] flex-col gap-[3px]">
      <div className="flex items-baseline justify-between leading-none">
        <span className="text-[10px] font-medium tracking-wide text-fg-dim">
          {label}
        </span>
        <span
          className={`font-mono text-[11px] tabular-nums ${
            v == null ? "text-fg-dim" : loadText(v)
          }`}
        >
          {v == null ? "--" : v}%
        </span>
      </div>
      <div className="h-[3px] w-full overflow-hidden rounded-full bg-edge">
        <div
          className={`h-full origin-left rounded-full transition-transform duration-500 ease-out ${
            v == null ? "" : loadBar(v)
          }`}
          style={{ transform: `scaleX(${(v ?? 0) / 100})` }}
        />
      </div>
      {below}
    </div>
  );
}

/** 정렬 가능한 컬럼 헤더 — 클릭 시 해당 지표 내림차순으로 전환. */
function SortHeader({
  label,
  k,
  active,
  onSort,
  className,
  disabled,
  disabledTip,
}: {
  label: string;
  k: ProcSortKey;
  active: boolean;
  onSort: (k: ProcSortKey) => void;
  className?: string;
  /** 이 지표를 측정할 수 없는 플랫폼 — 정렬해도 무의미하므로 클릭을 막는다 */
  disabled?: boolean;
  disabledTip?: string;
}) {
  const msg = useMessages();
  return (
    <th className={`px-2 py-1.5 font-medium ${className ?? ""}`}>
      <button
        type="button"
        disabled={disabled}
        onClick={() => onSort(k)}
        title={
          disabled
            ? (disabledTip ?? msg.sysmon.window.sortUnavailable(label))
            : msg.sysmon.window.sortBy(label)
        }
        className={`w-full text-right transition-colors ${
          disabled
            ? "cursor-default text-fg-dim/50"
            : `hover:text-fg ${active ? "text-accent" : "text-fg-dim"}`
        }`}
      >
        {label}
        {active && !disabled ? " ▾" : ""}
      </button>
    </th>
  );
}

/** 프로세스 아이콘 — exePath가 아이콘 캐시에 있으면 그림을, 없으면 기본 창 아이콘. */
function ProcIcon({ uri }: { uri: string | undefined }) {
  const [failed, setFailed] = useState(false);
  if (!uri || failed) {
    return <AppWindow size={14} className="shrink-0 text-fg-dim" />;
  }
  return (
    <img
      src={uri}
      alt=""
      width={16}
      height={16}
      className="shrink-0"
      style={{ width: 16, height: 16 }}
      onError={() => setFailed(true)}
    />
  );
}

function Row({
  p,
  grouped,
  icon,
  onKill,
  onMenu,
}: {
  p: ProcessSample;
  grouped: boolean;
  icon: string | undefined;
  onKill: (p: ProcessSample) => void;
  onMenu: (e: React.MouseEvent, p: ProcessSample) => void;
}) {
  const msg = useMessages();
  const cpu = Math.max(0, p.cpu);
  return (
    <tr
      className="group border-b border-edge/50 hover:bg-raised/50"
      onContextMenu={(e) => onMenu(e, p)}
    >
      <td className="max-w-0 px-2 py-1 text-fg" title={p.name}>
        <div className="flex items-center gap-1.5">
          <ProcIcon uri={icon} />
          <span className="min-w-0 flex-1 truncate">{p.name}</span>
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              onKill(p);
            }}
            title={msg.sysmon.window.killRowTitle}
            className="shrink-0 rounded p-0.5 text-fg-dim opacity-0 hover:bg-danger/20 hover:text-danger group-hover:opacity-100"
          >
            <Square size={11} className="fill-current" />
          </button>
        </div>
      </td>
      <td
        className="px-2 py-1 text-right font-mono text-fg-dim tabular-nums"
        title={
          grouped && (p.groupCount ?? 1) > 1
            ? msg.sysmon.window.groupedPidTitle(p.groupCount ?? 1)
            : undefined
        }
      >
        {p.pid}
        {grouped && (p.groupCount ?? 1) > 1 ? (
          <span className="ml-1 text-fg-muted">×{p.groupCount}</span>
        ) : null}
      </td>
      <td
        className={`px-2 py-1 text-right font-mono tabular-nums ${loadText(cpu)}`}
      >
        {cpu.toFixed(1)}%
      </td>
      <td className="px-2 py-1 text-right font-mono text-fg-muted tabular-nums">
        {formatBytes(p.ram)}
      </td>
      <td className="px-2 py-1 text-right font-mono text-fg-muted tabular-nums">
        {bps(p.diskBps)}
      </td>
      <td
        className={`px-2 py-1 text-right font-mono tabular-nums ${
          p.gpu == null ? "text-fg-dim" : loadText(p.gpu)
        }`}
      >
        {p.gpu == null ? "—" : `${p.gpu.toFixed(1)}%`}
      </td>
    </tr>
  );
}

interface RowMenu {
  x: number;
  y: number;
  p: ProcessSample;
}

/**
 * 리소스 모니터 팝업 창(라벨 "sysmon", 태스크 05) — 프로세스별 CPU/RAM/디스크/GPU + 아이콘,
 * 작업 끝내기(확인 모달), 우클릭 메뉴(파일 위치·복사), 검색. 정렬·"프로그램별" 토글은
 * gp:sysmon localStorage에 영속. 폴링은 틱당 sys_process_snapshot 1개(totals 포함 배치).
 * 아이콘은 exePath 키로 세션 캐시(경로당 1회 get_process_icons).
 */
export function SysMonitorWindow() {
  const msg = useMessages();
  // 이 창에도 저장된 테마 적용(FloatingTerminal과 동일 패턴) — 로드 전엔 main.tsx의
  // localStorage 선적용 값이 유지된다.
  const { data: settings } = useSettings();
  useEffect(() => {
    if (settings?.theme) document.documentElement.dataset.theme = settings.theme;
  }, [settings?.theme]);

  // 부팅 시 1회 localStorage에서 초기값을 읽는다 — 타이틀바가 클릭 직전 써둔
  // sortBy/view 핸드오프(SSD 클릭 → 디스크 분석 뷰).
  const [prefs] = useState(loadSysmonPrefs);
  const [sortBy, setSortBy] = useState<ProcSortKey>(prefs.sortBy);
  const [groupByName, setGroupByName] = useState(prefs.groupByName);
  const [view, setView] = useState<SysmonView>(prefs.view);
  useEffect(() => {
    saveSysmonPrefs({ sortBy, groupByName, view });
  }, [sortBy, groupByName, view]);
  // 이미 떠 있을 때 기능 모음 [네트워크 연결] 같은 바로가기가 탭을 바꾼다(prefs.ts requestSysmonView).
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      const next = sysmonGotoFromStorage(e);
      if (next) setView(next);
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);

  // 디스크 뷰에선 프로세스 스냅샷 폴링을 끈다(관측 비용 0 — 디스크 설계 §3.4).
  const { data, dataUpdatedAt } = useProcessSnapshot(
    sortBy,
    groupByName,
    view === "proc",
  );

  const totals = data?.totals;
  const temps = useProcTemps(view === "proc");
  // GPU를 못 읽는 플랫폼(macOS/Linux)에선 전 행이 null이라 GPU 정렬이 무의미하다.
  const gpuSupported = !totals || totals.gpu != null;
  // 이전 버전이 localStorage에 눌러앉힌 sortBy:"gpu"를 자가복구한다 — 그대로 두면 재오픈
  // 때마다 계속 무의미한 정렬로 뜬다.
  useEffect(() => {
    if (totals && totals.gpu == null && sortBy === "gpu") setSortBy("cpu");
  }, [totals, sortBy]);

  // 첫 표본은 CPU 델타 기준점이라 전부 0%다. macOS는 프로세스별 CPU가 3번째 표본에서야
  // 값이 나온다(실측) — 2틱에서 힌트를 지우면 0.0%뿐인 표를 정상 데이터처럼 보여주게 된다.
  // 그래서 "실제로 0이 아닌 CPU를 한 번이라도 봤을 때" 또는 3틱 경과 시 힌트를 지운다.
  const ticks = useRef(0);
  const [measuring, setMeasuring] = useState(true);
  useEffect(() => {
    if (!dataUpdatedAt) return;
    ticks.current += 1;
    const sawCpu = (data?.processes ?? []).some((p) => p.cpu > 0);
    if (sawCpu || ticks.current >= 3) setMeasuring(false);
  }, [dataUpdatedAt, data]);

  const allRows = useMemo(() => data?.processes ?? [], [data]);

  // ── 검색 필터 (프론트, 이름 부분일치) ──
  const [query, setQuery] = useState("");
  const rows = useMemo(() => {
    const q = query.trim().toLowerCase();
    return q ? allRows.filter((p) => p.name.toLowerCase().includes(q)) : allRows;
  }, [allRows, query]);
  const rest = data ? Math.max(0, data.totalCount - allRows.length) : 0;

  // ── 아이콘 캐시 (exePath → dataURI). 세션 지속, 경로당 1회만 백엔드 요청 ──
  const [icons, setIcons] = useState<Record<string, string>>({});
  const iconReqRef = useRef<Set<string>>(new Set()); // 요청 중/완료한 경로(중복 요청 방지)
  useEffect(() => {
    const missing = allRows
      .map((p) => p.exePath)
      .filter((p): p is string => !!p && !iconReqRef.current.has(p));
    if (missing.length === 0) return;
    for (const p of missing) iconReqRef.current.add(p);
    void ipc
      .getProcessIcons(missing)
      .then((map) => {
        if (Object.keys(map).length) setIcons((prev) => ({ ...prev, ...map }));
      })
      .catch(() => {
        // 실패한 경로는 다시 시도할 수 있게 요청 집합에서 해제
        for (const p of missing) iconReqRef.current.delete(p);
      });
  }, [allRows]);

  // ── 작업 끝내기 (확인 모달 재사용 — 이 창의 useUi 인스턴스) ──
  const askConfirm = useUi((s) => s.askConfirm);
  const pushToast = useUi((s) => s.pushToast);
  const killProc = (p: ProcessSample) => {
    const pids = p.groupPids ?? [p.pid];
    const label =
      pids.length > 1 ? msg.sysmon.window.killTargetGroup(p.name, pids.length) : p.name;
    // 그룹 종료는 "같은 실행 파일명"만으로 묶인다. macOS의 공용 XPC 서비스
    // (com.apple.WebKit.WebContent 등)는 여러 앱이 같은 이름·같은 경로로 돌아 앱 경계를
    // 넘어 함께 잡힐 수 있다 — 대상 pid를 그대로 보여 사용자가 판단하게 한다.
    const blast =
      pids.length > 1
        ? msg.sysmon.window.killBlastRadius(
            pids.slice(0, 12).join(", "),
            Math.max(0, pids.length - 12),
          )
        : "";
    askConfirm({
      title: msg.sysmon.window.kill,
      message: msg.sysmon.window.killConfirm(label, blast),
      confirmLabel: msg.sysmon.window.kill,
      danger: true,
      onConfirm: () => {
        void ipc
          .killProcesses(pids)
          .then((r) => {
            const skipped = r.skipped.length
              ? msg.sysmon.window.killSkippedSelf(r.skipped.length)
              : "";
            if (r.failed.length === 0 && r.killed > 0) {
              pushToast("success", msg.sysmon.window.killDone(label, skipped));
            } else if (r.killed > 0) {
              pushToast(
                "info",
                msg.sysmon.window.killPartial(r.killed, r.failed.length, skipped),
              );
            } else if (r.skipped.length > 0) {
              pushToast("info", msg.sysmon.window.killOnlySelf);
            } else {
              pushToast("error", msg.sysmon.window.killFailed);
            }
          })
          .catch((e) => pushToast("error", errorMessage(e)));
      },
    });
  };

  // ── 우클릭 메뉴 ──
  const [menu, setMenu] = useState<RowMenu | null>(null);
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
  const openMenu = (e: React.MouseEvent, p: ProcessSample) => {
    e.preventDefault();
    setMenu({ x: e.clientX, y: e.clientY, p });
  };
  const copy = (text: string, ok: string) => {
    copyWithToast(text, ok);
    setMenu(null);
  };
  const revealExe = (p: ProcessSample) => {
    setMenu(null);
    if (!p.exePath) {
      pushToast("info", msg.sysmon.window.exePathUnknown);
      return;
    }
    void ipc.revealPath(p.exePath).catch((e) => pushToast("error", errorMessage(e)));
  };

  return (
    <div className="flex h-screen flex-col bg-base text-fg select-none">
      <FloatTitleBar title={msg.sysmon.window.title} badge={msg.sysmon.window.badge} />

      {/* 뷰 전환 탭 — 프로세스 목록 ⇄ 디스크 용량 분석(disk-usage 설계 §3.4)
          ⇄ 시스템 정보(태스크 31 §3.3) */}
      <div className="flex shrink-0 flex-wrap items-center gap-0.5 border-b border-edge bg-panel px-2">
        {(
          [
            ["proc", msg.sysmon.window.tabProcesses],
            ["disk", msg.sysmon.window.tabDisk],
            ["startup", msg.sysmon.window.tabStartup],
            ["tasks", msg.sysmon.window.tabTasks],
            ["services", msg.sysmon.window.tabServices],
            ["net", msg.sysmon.window.tabNetwork],
            ["programs", msg.sysmon.window.tabPrograms],
            ["health", msg.sysmon.window.tabHealth],
            ["info", msg.sysmon.window.tabSystemInfo],
          ] as const
        ).map(([k, label]) => (
          <button
            key={k}
            type="button"
            onClick={() => setView(k)}
            className={`-mb-px border-b-2 px-3 py-1.5 text-[11px] transition-colors ${
              view === k
                ? "border-accent text-accent"
                : "border-transparent text-fg-dim hover:text-fg"
            }`}
          >
            {label}
          </button>
        ))}
      </div>

      {view === "disk" ? <DiskUsageView /> : null}
      {view === "startup" ? <StartupView /> : null}
      {view === "tasks" ? <ScheduledTasksView /> : null}
      {view === "services" ? <ServicesView /> : null}
      {view === "net" ? <NetworkView /> : null}
      {view === "programs" ? <ProgramsView /> : null}
      {view === "health" ? <HealthView /> : null}
      {view === "info" ? <SystemInfoView /> : null}

      {/* ── 프로세스 뷰 ── */}
      {view === "proc" ? (
        <>
      {/* 헤더: 전체 사용률 게이지 + 검색 + 프로그램별 토글 */}
      <div className="flex shrink-0 items-center gap-4 border-b border-edge bg-panel px-3 py-2.5">
        <Gauge
          label="CPU"
          pct={totals?.cpu ?? null}
          tip={msg.sysmon.window.cpuTipTotal}
          below={<TempLine reading={temps.cpu} />}
        />
        <Gauge
          label="GPU"
          below={<TempLine reading={temps.gpu} />}
          pct={totals?.gpu ?? null}
          tip={
            totals && totals.gpu == null
              ? msg.sysmon.window.gpuUnreadable
              : msg.sysmon.window.gpuTip3d
          }
        />
        <Gauge
          label="RAM"
          pct={totals?.ram ?? null}
          tip={
            totals
              ? msg.sysmon.common.memoryTip(gb(totals.ramUsed), gb(totals.ramTotal))
              : msg.sysmon.common.memory
          }
        />
        {measuring ? (
          <span className="text-[10px] text-fg-dim">{msg.sysmon.common.measuring}</span>
        ) : null}
        <div className="flex-1" />
        <FileLockButton />
        <div className="relative">
          <Search
            size={12}
            className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-fg-dim"
          />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={msg.sysmon.window.searchPlaceholder}
            className="w-32 rounded border border-edge bg-base py-1 pl-6 pr-2 text-[11px] text-fg placeholder:text-fg-dim focus:border-accent focus:outline-none"
          />
        </div>
        <button
          type="button"
          onClick={() => setGroupByName((v) => !v)}
          title={msg.sysmon.window.groupByNameTitle}
          className={`shrink-0 whitespace-nowrap rounded border px-2 py-1 text-[11px] transition-colors ${
            groupByName
              ? "border-accent bg-accent/15 text-accent"
              : "border-edge text-fg-muted hover:bg-raised hover:text-fg"
          }`}
        >
          {msg.sysmon.window.groupByName}
        </button>
      </div>

      {/* 프로세스 테이블 — 컬럼 헤더 클릭으로 정렬 전환 */}
      <div className="min-h-0 flex-1 overflow-y-auto">
        <table className="w-full table-fixed border-collapse text-[11px]">
          <thead className="sticky top-0 z-10 bg-panel">
            <tr className="border-b border-edge text-fg-dim">
              <th className="px-2 py-1.5 text-left font-medium">
                {msg.sysmon.common.columnName}
              </th>
              <th className="w-[72px] px-2 py-1.5 text-right font-medium">
                PID
              </th>
              <SortHeader
                label="CPU"
                k="cpu"
                active={sortBy === "cpu"}
                onSort={setSortBy}
                className="w-[58px]"
              />
              <SortHeader
                label="RAM"
                k="ram"
                active={sortBy === "ram"}
                onSort={setSortBy}
                className="w-[76px]"
              />
              <SortHeader
                label={msg.sysmon.window.columnDisk}
                k="disk"
                active={sortBy === "disk"}
                onSort={setSortBy}
                className="w-[82px]"
              />
              <SortHeader
                label="GPU"
                k="gpu"
                active={sortBy === "gpu"}
                onSort={setSortBy}
                className="w-[62px]"
                disabled={!gpuSupported}
                disabledTip={msg.sysmon.common.gpuUnsupported}
              />
            </tr>
          </thead>
          <tbody>
            {rows.map((p) => (
              <Row
                key={`${p.name}:${p.pid}`}
                p={p}
                grouped={groupByName}
                icon={p.exePath ? icons[p.exePath] : undefined}
                onKill={killProc}
                onMenu={openMenu}
              />
            ))}
          </tbody>
        </table>
        {!data ? (
          <div className="px-3 py-6 text-center text-xs text-fg-dim">
            {msg.sysmon.common.measuring}
          </div>
        ) : rows.length === 0 && query ? (
          // 검색은 백엔드가 이미 Top-N으로 자른 목록만 훑는다. 전체 프로세스를 뒤진 것처럼
          // 단정하면 거짓말이 된다(macOS는 1400개 중 200개만 내려온다) — 범위를 밝힌다.
          <div className="px-3 py-6 text-center text-xs text-fg-dim">
            {msg.sysmon.window.noMatch(allRows.length, query)}
            {rest > 0 ? (
              <div className="mt-1">{msg.sysmon.window.restOutsideSearch(rest)}</div>
            ) : null}
          </div>
        ) : null}
      </div>

      {/* 푸터: 절단된 나머지 행 수 */}
      {rest > 0 && !query ? (
        <div className="shrink-0 border-t border-edge bg-panel px-3 py-1.5 text-right text-[10px] text-fg-dim">
          {msg.sysmon.window.restFooter(rest)}
        </div>
      ) : null}
        </>
      ) : null}

      {/* 우클릭 메뉴 */}
      {menu ? (
        <div
          className="fixed z-50 min-w-44 rounded-md border border-edge bg-panel py-1 text-[12px] shadow-xl"
          style={{
            left: Math.min(menu.x, window.innerWidth - 190),
            top: Math.min(menu.y, window.innerHeight - 160),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <MenuItem
            icon={Square}
            label={msg.sysmon.window.kill}
            danger
            onClick={() => {
              const p = menu.p;
              setMenu(null);
              killProc(p);
            }}
          />
          <MenuItem
            icon={FolderOpen}
            label={msg.sysmon.window.revealExe}
            onClick={() => revealExe(menu.p)}
          />
          <div className="my-1 border-t border-edge/60" />
          <MenuItem
            icon={Copy}
            label={msg.sysmon.window.copyPid}
            onClick={() => copy(String(menu.p.pid), msg.sysmon.window.pidCopied)}
          />
          {menu.p.exePath ? (
            <MenuItem
              icon={Copy}
              label={msg.sysmon.window.copyPath}
              onClick={() => copy(menu.p.exePath!, msg.sysmon.window.pathCopied)}
            />
          ) : null}
        </div>
      ) : null}

      {/* 이 창 전용 useUi 인스턴스 — 확인 모달·토스트 호스트를 여기 마운트해 재사용 */}
      <ConfirmHost />
      <PromptHost />
      <Toasts />
    </div>
  );
}

function MenuItem({
  icon: Icon,
  label,
  danger,
  onClick,
}: {
  icon: typeof Square;
  label: string;
  danger?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      onClick={onClick}
      className={`flex w-full items-center gap-2 px-3 py-1.5 text-left ${
        danger
          ? "text-danger hover:bg-danger/15"
          : "text-fg-muted hover:bg-raised hover:text-fg"
      }`}
    >
      <Icon size={13} className="shrink-0" />
      {label}
    </button>
  );
}
