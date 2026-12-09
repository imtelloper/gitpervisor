import { useQuery } from "@tanstack/react-query";
import { Activity, Copy, Globe, Pause, Play, Search, Square, Unplug } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";

import { useMessages } from "../../i18n/ui-language";
import { copyWithToast } from "../../lib/clipboard";
import { formatBytes } from "../../lib/format";
import { errorMessage, ipc, isIpcError } from "../../lib/ipc";
import type { NetConnection } from "../../lib/ipc";
import { isWindows } from "../../lib/platform";
import { useUi } from "../../stores/ui";
import {
  diffNetConnections,
  formatEndpoint,
  netCanClose,
  netIsPublicAddr,
  netRowVisible,
  netStateCounts,
  type NetFilter,
  type NetHostNames,
  type NetRow,
  type NetRowMark,
} from "./net-connections";
import { NetWhoisDialog } from "./NetWhoisDialog";
import { SortLabel, useTableSort } from "./sort-table";
import { useNetHostNames } from "./use-net-host-names";

const NET_QUERY_KEY = ["net-connections"] as const;
const REFRESH_MS = 2000;
// 연도는 뺀다 — 소켓은 대개 이번 부팅 안에서 생겼고, 열 폭(112px)에 날짜 · 시각이 다 들어가야 한다.
const CREATED_FMT = new Intl.DateTimeFormat(undefined, {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

const MARK_ROW: Record<Exclude<NetRowMark, null>, string> = {
  new: "bg-ok/20",
  changed: "bg-warn/20",
  removed: "bg-danger/20 text-fg-dim",
};

const NO_CONNECTIONS: NetConnection[] = [];

/** 원격 끝점 — 이름을 풀었으면 `이름:포트`. */
function remoteLabel(c: NetConnection, names: NetHostNames): string {
  const host = c.remoteAddr != null ? names.get(c.remoteAddr) : null;
  return host && c.remotePort != null ? `${host}:${c.remotePort}` : formatEndpoint(c.remoteAddr, c.remotePort, c.ipVersion);
}

function protocolLabel(c: NetConnection): string {
  const p = c.protocol === "tcp" ? "TCP" : "UDP";
  return c.ipVersion === 6 ? `${p}v6` : p;
}

interface RowMenu {
  x: number;
  y: number;
  row: NetRow;
}

/**
 * 리소스 모니터 [네트워크] 탭 — TCPView 처럼 이 PC의 TCP · UDP 엔드포인트를 프로세스와 함께 보이고, 2초마다 갱신하며
 * 새로 생긴 것(초록) · 상태가 바뀐 것(노랑) · 사라진 것(빨강)을 한 회차 동안 칠한다. 백엔드 pc_care/net_connections.rs.
 */
export function NetworkView() {
  const msg = useMessages();
  const t = msg.pccareNetwork;
  const [paused, setPaused] = useState(false);
  const [filter, setFilter] = useState<NetFilter>({
    query: "",
    tcp4: true,
    tcp6: true,
    udp4: true,
    udp6: true,
    establishedOnly: false,
  });
  const { data, error, dataUpdatedAt, refetch } = useQuery({
    queryKey: NET_QUERY_KEY,
    queryFn: ipc.netConnectionsList,
    refetchInterval: paused ? false : REFRESH_MS,
    retry: false,
  });

  // 회차마다 이전 회차와 비교한다. 데이터가 같으면 react-query 가 같은 참조를 돌려주므로 data 가 아니라
  // 받은 시각으로 회차를 센다 — 그래야 "방금 사라짐" 빨강이 다음 회차에 지워진다.
  const prevRef = useRef<NetConnection[] | null>(null);
  const [rows, setRows] = useState<NetRow[]>([]);
  useEffect(() => {
    if (!data) return;
    setRows(diffNetConnections(prevRef.current, data.connections));
    prevRef.current = data.connections;
  }, [data, dataUpdatedAt]);

  const [resolveNames, setResolveNames] = useState(false);
  const names = useNetHostNames(resolveNames, data?.connections ?? NO_CONNECTIONS);
  const visible = useMemo(
    () => rows.filter((r) => netRowVisible(r.c, filter, resolveNames ? names : undefined)),
    [rows, filter, names, resolveNames],
  );
  const shownNames: NetHostNames = resolveNames ? names : EMPTY_NAMES;
  const { sorted, sort, toggle } = useTableSort(
    "net",
    visible,
    {
      process: (r) => r.c.processName?.toLowerCase(),
      pid: (r) => r.c.pid,
      protocol: (r) => protocolLabel(r.c),
      local: (r) => r.c.localPort,
      remote: (r) => r.c.remoteAddr,
      state: (r) => r.c.state,
      module: (r) => r.c.module?.toLowerCase(),
      created: (r) => r.c.createdMs,
      sent: (r) => r.c.bytesSent,
      recv: (r) => r.c.bytesRecv,
    },
    { key: "process", dir: "asc" },
  );

  const hasModule = rows.some((r) => r.c.module);
  const hasCreated = rows.some((r) => r.c.createdMs != null);
  const traffic = data?.traffic ?? "off";
  const hasTraffic = traffic !== "off";
  const trafficTitle = traffic === "sinceCollectorStart" ? t.trafficSinceCollector : t.trafficSinceConnection;
  const [whoisAddr, setWhoisAddr] = useState<string | null>(null);
  const [trafficBusy, setTrafficBusy] = useState(false);
  const startTraffic = () => {
    const { pushToast } = useUi.getState();
    setTrafficBusy(true);
    ipc
      .netTrafficStart()
      .then(() => pushToast("success", t.trafficStarted))
      .catch((e: unknown) => pushToast("error", errorMessage(e)))
      .finally(() => {
        setTrafficBusy(false);
        void refetch();
      });
  };
  const stopTraffic = () => {
    ipc
      .netTrafficStop()
      .catch((e: unknown) => useUi.getState().pushToast("error", errorMessage(e)))
      .finally(() => void refetch());
  };
  const live = rows.filter((r) => r.mark !== "removed").map((r) => r.c);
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

  const toggleProto = (k: "tcp4" | "tcp6" | "udp4" | "udp6") => setFilter((f) => ({ ...f, [k]: !f[k] }));
  const actions = useNetActions(() => void refetch());

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-3 border-b border-edge bg-panel px-3 py-2">
        <div className="relative">
          <Search size={12} className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-fg-dim" />
          <input
            data-gpv="net-search"
            value={filter.query}
            onChange={(e) => setFilter((f) => ({ ...f, query: e.target.value }))}
            placeholder={t.searchPlaceholder}
            className="w-56 rounded border border-edge bg-base py-1 pl-6 pr-2 text-[11px] text-fg placeholder:text-fg-dim focus:border-accent focus:outline-none"
          />
        </div>
        <div className="flex items-center gap-1">
          {(
            [
              ["tcp4", "TCP"],
              ["tcp6", "TCPv6"],
              ["udp4", "UDP"],
              ["udp6", "UDPv6"],
            ] as const
          ).map(([k, label]) => (
            <button
              key={k}
              type="button"
              data-gpv={`net-proto-${k}`}
              aria-pressed={filter[k]}
              onClick={() => toggleProto(k)}
              className={`rounded border px-1.5 py-0.5 text-[10px] ${
                filter[k] ? "border-accent/60 bg-accent/15 text-accent" : "border-edge text-fg-dim hover:text-fg"
              }`}
            >
              {label}
            </button>
          ))}
        </div>
        <label title={t.establishedOnlyTitle} className="flex cursor-pointer items-center gap-1.5 text-[11px] text-fg-muted">
          <input
            type="checkbox"
            checked={filter.establishedOnly}
            onChange={(e) => setFilter((f) => ({ ...f, establishedOnly: e.target.checked }))}
          />
          {t.establishedOnly}
        </label>
        <label title={t.resolveNamesTitle} className="flex cursor-pointer items-center gap-1.5 text-[11px] text-fg-muted">
          <input data-gpv="net-resolve" type="checkbox" checked={resolveNames} onChange={(e) => setResolveNames(e.target.checked)} />
          {t.resolveNames}
        </label>
        {data?.trafficStartable ? (
          <button
            type="button"
            data-gpv="net-traffic-start"
            disabled={trafficBusy}
            onClick={startTraffic}
            title={t.trafficStartTitle}
            className="flex items-center gap-1 rounded border border-edge px-2 py-0.5 text-[11px] text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50"
          >
            <Activity size={11} />
            {trafficBusy ? t.trafficStarting : t.trafficStart}
          </button>
        ) : null}
        {traffic === "sinceCollectorStart" ? (
          <button
            type="button"
            data-gpv="net-traffic-stop"
            onClick={stopTraffic}
            className="flex items-center gap-1 rounded border border-edge px-2 py-0.5 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            <Activity size={11} className="text-ok" />
            {t.trafficStop}
          </button>
        ) : null}
        <div className="flex-1" />
        <span className="text-[10px] text-fg-dim">{t.legend}</span>
        <button
          type="button"
          data-gpv="net-pause"
          onClick={() => setPaused((p) => !p)}
          title={t.pauseTitle}
          className="flex items-center gap-1 rounded border border-edge px-2 py-0.5 text-[11px] text-fg-muted hover:bg-raised hover:text-fg"
        >
          {paused ? <Play size={11} /> : <Pause size={11} />}
          {paused ? t.resume : t.pause}
        </button>
      </div>

      {data?.note ? (
        <div className="shrink-0 border-b border-edge bg-warn/10 px-3 py-1 text-[11px] text-warn">{data.note}</div>
      ) : null}
      {error ? (
        <div className="shrink-0 border-b border-edge px-3 py-1.5 text-[11px] break-words text-danger">{errorMessage(error)}</div>
      ) : null}
      {data?.trafficError ? (
        <div data-gpv="net-traffic-error" className="shrink-0 border-b border-edge bg-warn/10 px-3 py-1 text-[11px] text-warn">
          {data.trafficError}
        </div>
      ) : null}

      {/* 최소 폭 아래로는 가로 스크롤 — table-fixed 는 폭 지정 없는 열(프로세스)을 0 까지 눌러 버린다(좁은 창에서 실제로 사라졌다). */}
      <div className="min-h-0 flex-1 overflow-auto">
        <table data-gpv="net-table" className={`w-full table-fixed border-collapse text-[11px] ${hasTraffic ? "min-w-[1120px]" : "min-w-[960px]"}`}>
          <thead className="sticky top-0 z-10 bg-panel">
            <tr className="border-b border-edge text-fg-dim">
              <th className="w-[15%] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.colProcess} k="process" sort={sort} onSort={toggle} />
              </th>
              <th className="w-[60px] px-2 py-1.5 text-right font-medium">
                <SortLabel label={t.colPid} k="pid" sort={sort} onSort={toggle} align="right" />
              </th>
              <th className="w-[64px] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.colProtocol} k="protocol" sort={sort} onSort={toggle} />
              </th>
              <th className="w-[18%] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.colLocal} k="local" sort={sort} onSort={toggle} />
              </th>
              <th className="w-[20%] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.colRemote} k="remote" sort={sort} onSort={toggle} />
              </th>
              <th className="w-[92px] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.colState} k="state" sort={sort} onSort={toggle} />
              </th>
              {hasModule ? (
                <th className="w-[11%] px-2 py-1.5 text-left font-medium" title={t.moduleTitle}>
                  <SortLabel label={t.colModule} k="module" sort={sort} onSort={toggle} />
                </th>
              ) : null}
              {hasCreated ? (
                <th className="w-[112px] px-2 py-1.5 text-left font-medium">
                  <SortLabel label={t.colCreated} k="created" sort={sort} onSort={toggle} />
                </th>
              ) : null}
              {hasTraffic ? (
                <>
                  <th className="w-[80px] px-2 py-1.5 text-right font-medium" title={trafficTitle}>
                    <SortLabel label={t.colSent} k="sent" sort={sort} onSort={toggle} align="right" />
                  </th>
                  <th className="w-[80px] px-2 py-1.5 text-right font-medium" title={trafficTitle}>
                    <SortLabel label={t.colRecv} k="recv" sort={sort} onSort={toggle} align="right" />
                  </th>
                </>
              ) : null}
            </tr>
          </thead>
          <tbody>
            {sorted.map((r) => (
              <NetConnectionRow
                key={r.key}
                row={r}
                stateLabel={r.c.state ? t.state[r.c.state] : ""}
                hasModule={hasModule}
                hasCreated={hasCreated}
                hasTraffic={hasTraffic}
                names={shownNames}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setMenu({ x: e.clientX, y: e.clientY, row: r });
                }}
              />
            ))}
          </tbody>
        </table>
        {!data && !error ? <div className="px-3 py-4 text-[11px] text-fg-dim">{t.loading}</div> : null}
        {data && sorted.length === 0 ? <div className="px-3 py-4 text-[11px] text-fg-dim">{t.empty}</div> : null}
      </div>

      <div className="flex shrink-0 items-center gap-3 border-t border-edge bg-panel px-3 py-1.5 text-[10px] text-fg-dim">
        <span data-gpv="net-summary">{t.summary(live.length, visible.filter((r) => r.mark !== "removed").length)}</span>
        {netStateCounts(live).map(([s, n]) => (
          <span key={s}>
            {t.state[s]}: {n.toLocaleString()}
          </span>
        ))}
      </div>

      {menu ? (
        <NetRowMenu
          menu={menu}
          closeSupported={data?.closeSupported ?? false}
          onDone={() => setMenu(null)}
          actions={actions}
          names={shownNames}
          onWhois={setWhoisAddr}
        />
      ) : null}
      {whoisAddr ? <NetWhoisDialog addr={whoisAddr} onClose={() => setWhoisAddr(null)} /> : null}
    </div>
  );
}

const EMPTY_NAMES: NetHostNames = new Map();

function NetConnectionRow({
  row,
  stateLabel,
  hasModule,
  hasCreated,
  hasTraffic,
  names,
  onContextMenu,
}: {
  row: NetRow;
  stateLabel: string;
  hasModule: boolean;
  hasCreated: boolean;
  hasTraffic: boolean;
  names: NetHostNames;
  onContextMenu: (e: ReactMouseEvent) => void;
}) {
  const c = row.c;
  const local = formatEndpoint(c.localAddr, c.localPort, c.ipVersion);
  const remoteIp = formatEndpoint(c.remoteAddr, c.remotePort, c.ipVersion);
  const remote = remoteLabel(c, names);
  return (
    <tr
      data-gpv="net-row"
      data-mark={row.mark ?? ""}
      onContextMenu={onContextMenu}
      className={`cursor-default border-b border-edge/50 ${row.mark ? MARK_ROW[row.mark] : "hover:bg-raised/50"}`}
    >
      <td className="truncate px-2 py-1 text-fg" title={c.processName ?? ""}>
        {c.processName ?? "—"}
      </td>
      <td className="px-2 py-1 text-right font-mono text-fg-dim tabular-nums">{c.pid ?? ""}</td>
      <td className="px-2 py-1 text-fg-muted">{protocolLabel(c)}</td>
      <td className="truncate px-2 py-1 font-mono" title={local}>
        {local}
      </td>
      <td className="truncate px-2 py-1 font-mono" title={remote === remoteIp ? remoteIp : `${remote}\n${remoteIp}`}>
        {remote}
      </td>
      <td className="truncate px-2 py-1 text-fg-muted">{stateLabel}</td>
      {hasModule ? (
        <td className="truncate px-2 py-1 text-fg-dim" title={c.module ?? ""}>
          {c.module ?? ""}
        </td>
      ) : null}
      {hasCreated ? (
        <td className="truncate px-2 py-1 text-fg-dim tabular-nums">
          {c.createdMs != null ? CREATED_FMT.format(c.createdMs) : ""}
        </td>
      ) : null}
      {hasTraffic ? (
        <>
          <td data-gpv="net-sent" className="px-2 py-1 text-right text-fg-muted tabular-nums">
            {c.bytesSent != null ? formatBytes(c.bytesSent) : ""}
          </td>
          <td data-gpv="net-recv" className="px-2 py-1 text-right text-fg-muted tabular-nums">
            {c.bytesRecv != null ? formatBytes(c.bytesRecv) : ""}
          </td>
        </>
      ) : null}
    </tr>
  );
}

interface NetActions {
  closeConnection: (c: NetConnection) => void;
  killProcess: (c: NetConnection) => void;
}

function useNetActions(refresh: () => void): NetActions {
  const msg = useMessages();
  const t = msg.pccareNetwork;
  const w = msg.sysmon.window;

  const runClose = (c: NetConnection, elevate: boolean) => {
    const { pushToast } = useUi.getState();
    if (c.remoteAddr == null || c.remotePort == null) return;
    ipc
      .netConnectionClose(c.localAddr, c.localPort, c.remoteAddr, c.remotePort, elevate)
      .then(() => pushToast("success", t.closeDone))
      .catch((e: unknown) => {
        if (!elevate && isIpcError(e) && e.code === "PERMISSION_DENIED") {
          pushToast("error", e.message, { label: t.retryElevated, run: () => runClose(c, true) }, { durationMs: 15_000 });
        } else {
          pushToast("error", errorMessage(e));
        }
      })
      .finally(refresh);
  };

  const closeConnection = (c: NetConnection) => {
    useUi.getState().askConfirm({
      title: t.closeConfirmTitle,
      message: t.closeConfirm(
        c.processName ?? String(c.pid ?? "?"),
        formatEndpoint(c.localAddr, c.localPort, c.ipVersion),
        formatEndpoint(c.remoteAddr, c.remotePort, c.ipVersion),
      ),
      detail: t.closeConfirmDetail,
      confirmLabel: t.closeConnection,
      danger: true,
      onConfirm: () => runClose(c, false),
    });
  };

  const killProcess = (c: NetConnection) => {
    const { pushToast, askConfirm } = useUi.getState();
    if (c.pid == null) return pushToast("info", t.noPid);
    const pid = c.pid;
    const label = `${c.processName ?? "?"} (${pid})`;
    askConfirm({
      title: w.kill,
      message: w.killConfirm(label, ""),
      confirmLabel: w.kill,
      danger: true,
      onConfirm: () => {
        ipc
          .killProcesses([pid])
          .then((r) => {
            if (r.killed > 0) pushToast("success", w.killDone(label, ""));
            else if (r.skipped.length > 0) pushToast("info", w.killOnlySelf);
            else pushToast("error", w.killFailed);
          })
          .catch((e: unknown) => pushToast("error", errorMessage(e)))
          .finally(refresh);
      },
    });
  };

  return { closeConnection, killProcess };
}

function NetRowMenu({
  menu,
  closeSupported,
  onDone,
  actions,
  names,
  onWhois,
}: {
  menu: RowMenu;
  closeSupported: boolean;
  onDone: () => void;
  actions: NetActions;
  names: NetHostNames;
  onWhois: (addr: string) => void;
}) {
  const t = useMessages().pccareNetwork;
  const c = menu.row.c;
  const canClose = netCanClose(c, closeSupported, isWindows) && menu.row.mark !== "removed";
  const remote = formatEndpoint(c.remoteAddr, c.remotePort, c.ipVersion);
  const whoisOk = netIsPublicAddr(c.remoteAddr);
  const rowText = [
    c.processName ?? "",
    c.pid ?? "",
    protocolLabel(c),
    formatEndpoint(c.localAddr, c.localPort, c.ipVersion),
    remoteLabel(c, names),
    c.state ? t.state[c.state] : "",
    c.module ?? "",
  ].join("\t");
  const item = (icon: typeof Copy, label: string, run: () => void, danger = false, disabled = false, title?: string) => {
    const Icon = icon;
    return (
      <button
        type="button"
        disabled={disabled}
        title={title}
        onClick={() => {
          onDone();
          run();
        }}
        className={`flex w-full items-center gap-2 px-3 py-1.5 text-left disabled:opacity-40 ${
          danger ? "text-danger hover:bg-danger/15" : "text-fg-muted hover:bg-raised hover:text-fg"
        }`}
      >
        <Icon size={13} className="shrink-0" />
        {label}
      </button>
    );
  };
  const closeHint = !closeSupported
    ? undefined
    : c.protocol === "tcp" && c.state === "established" && isWindows && c.ipVersion === 6
      ? t.closeIpv6Windows
      : t.closeOnlyEstablished;
  return (
    <div
      data-gpv="net-menu"
      className="fixed z-50 min-w-48 rounded-md border border-edge bg-panel py-1 text-[12px] shadow-xl"
      style={{ left: Math.min(menu.x, window.innerWidth - 210), top: Math.min(menu.y, window.innerHeight - 215) }}
      onClick={(e) => e.stopPropagation()}
    >
      {closeSupported
        ? item(Unplug, t.closeConnection, () => actions.closeConnection(c), true, !canClose, canClose ? undefined : closeHint)
        : null}
      {item(Square, t.killProcess, () => actions.killProcess(c), true, c.pid == null || menu.row.mark === "removed")}
      <div className="my-1 border-t border-edge/60" />
      {item(Copy, t.copyRow, () => copyWithToast(rowText, t.copied))}
      {c.remoteAddr ? item(Copy, t.copyRemote, () => copyWithToast(remote, t.copied)) : null}
      {c.remoteAddr ? (
        <>
          <div className="my-1 border-t border-edge/60" />
          {item(Globe, t.whois, () => c.remoteAddr && onWhois(c.remoteAddr), false, !whoisOk, whoisOk ? undefined : t.whoisOnlyPublic)}
        </>
      ) : null}
    </div>
  );
}
