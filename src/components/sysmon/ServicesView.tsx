// 리소스 모니터 서비스 탭 — DOCS/pc-care-design.md §4.6.

import { Copy, Play, RefreshCw, RotateCw, Search, Settings2, Square, Tag, X } from "lucide-react";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, MouseEvent as ReactMouseEvent } from "react";

import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";

import type { Messages } from "../../i18n/messages";
import { useMessages } from "../../i18n/ui-language";
import { copyWithToast } from "../../lib/clipboard";
import { errorMessage, ipc, isIpcError } from "../../lib/ipc";
import type {
  ServiceAction,
  ServiceControlOutcome,
  ServiceInfo,
  ServiceStartType,
  ServiceStartTypeChoice,
  ServiceState,
} from "../../lib/ipc";
import { useUi } from "../../stores/ui";
import { loadServiceTags, saveServiceTags } from "./prefs";
import { allTags, applyTagEdit, commonTags, parseTagInput, rangeSelect } from "./service-selection";
import type { ServiceTags } from "./service-selection";
import { SortLabel, useTableSort } from "./sort-table";

type Text = Messages["pccareServices"];

function stateLabel(t: Text, s: ServiceState): string {
  switch (s) {
    case "running":
      return t.stateRunning;
    case "stopped":
      return t.stateStopped;
    case "startPending":
      return t.stateStartPending;
    case "stopPending":
      return t.stateStopPending;
    case "paused":
      return t.statePaused;
    case "unknown":
      return t.stateUnknown;
    default: {
      const never: never = s;
      return never;
    }
  }
}

function stateBadge(s: ServiceState): string {
  switch (s) {
    case "running":
      return "bg-ok/15 text-ok";
    case "startPending":
    case "stopPending":
    case "paused":
      return "bg-warn/15 text-warn";
    case "stopped":
    case "unknown":
      return "bg-raised text-fg-dim";
    default: {
      const never: never = s;
      return never;
    }
  }
}

function startTypeLabel(t: Text, s: ServiceStartType): string {
  switch (s) {
    case "auto":
      return t.startAuto;
    case "autoDelayed":
      return t.startAutoDelayed;
    case "manual":
      return t.startManual;
    case "disabled":
      return t.startDisabled;
    case "boot":
      return t.startBoot;
    case "system":
      return t.startSystem;
    case "unknown":
      return t.startUnknown;
    default: {
      const never: never = s;
      return never;
    }
  }
}

function actionLabel(t: Text, a: ServiceAction): string {
  switch (a) {
    case "start":
      return t.actionStart;
    case "stop":
      return t.actionStop;
    case "restart":
      return t.actionRestart;
    default: {
      const never: never = a;
      return never;
    }
  }
}

/** 이 동작을 걸 의미가 있는 서비스만 — 이미 멈춘 것을 "중지"하거나 도는 것을 "시작"해 개수만 부풀리지 않게. */
function applicable(list: readonly ServiceInfo[], action: ServiceAction): ServiceInfo[] {
  switch (action) {
    case "start":
      return list.filter((s) => s.state !== "running" && s.startType !== "disabled");
    case "stop":
      return list.filter((s) => s.canStop);
    case "restart":
      return list.filter((s) => s.canStop || (s.state === "stopped" && s.startType !== "disabled"));
    default: {
      const never: never = action;
      return never;
    }
  }
}

const START_CHOICES: ServiceStartTypeChoice[] = ["auto", "manual", "disabled"];
const BATCH_ACTIONS: { action: ServiceAction; icon: typeof Square; danger?: boolean }[] = [
  { action: "start", icon: Play },
  { action: "restart", icon: RotateCw },
  { action: "stop", icon: Square, danger: true },
];
const NO_TAGS: string[] = [];
/** 확인창·결과 토스트에 이름을 늘어놓는 한도 — 수백 개를 고르면 창이 화면 밖으로 넘친다. */
const LIST_LIMIT = 12;
const FAIL_LIMIT = 4;

interface RowMenu {
  x: number;
  y: number;
}

export function ServicesView() {
  const msg = useMessages();
  const t = msg.pccareServices;
  const qc = useQueryClient();
  const askConfirm = useUi((s) => s.askConfirm);
  const askPrompt = useUi((s) => s.askPrompt);
  const pushToast = useUi((s) => s.pushToast);
  const [query, setQuery] = useState("");
  const [includeMicrosoft, setIncludeMicrosoft] = useState(false);
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [menu, setMenu] = useState<RowMenu | null>(null);
  const [tags, setTags] = useState<ServiceTags>(loadServiceTags);
  const [tagFilter, setTagFilter] = useState<string | null>(null);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());

  const queryKey = ["pccare-services", includeMicrosoft] as const;
  // 탭이 마운트된 동안만 폴링 — 탭을 떠나면 이 컴포넌트가 내려가 관찰자도 사라진다.
  const { data, error, isFetching } = useQuery({
    queryKey,
    queryFn: () => ipc.servicesList(includeMicrosoft),
    refetchInterval: 5000,
    retry: false,
    // 체크박스를 바꾸면 키가 바뀐다 — 새 목록이 올 때까지 이전 목록을 둬야 체크박스(data 로 그린다)와 표가 사라지지 않는다.
    placeholderData: keepPreviousData,
  });
  const refresh = () => void qc.invalidateQueries({ queryKey: ["pccare-services"] });

  const tagList = useMemo(() => allTags(tags), [tags]);
  // 마지막 서비스에서 태그를 떼면 그 필터는 더 고를 수 없다 — 빈 목록에 갇히지 않게 "전체"로 본다.
  const activeTag = tagFilter !== null && tagList.includes(tagFilter) ? tagFilter : null;

  const rows = useMemo(() => {
    const list = data?.services ?? [];
    const q = query.trim().toLowerCase();
    if (!q && activeTag === null) return list;
    return list.filter((s) => {
      const own = tags[s.name] ?? NO_TAGS;
      if (activeTag !== null && !own.includes(activeTag)) return false;
      return (
        !q ||
        s.displayName.toLowerCase().includes(q) ||
        s.name.toLowerCase().includes(q) ||
        (s.description ?? "").toLowerCase().includes(q) ||
        own.some((tag) => tag.toLowerCase().includes(q))
      );
    });
    // tags 를 의존성에 둔다 — 태그 열 정렬(useTableSort)은 rows 가 바뀔 때만 다시 정렬한다.
  }, [data, query, activeTag, tags]);
  const svcSort = useTableSort(
    "services",
    rows,
    {
      name: (r) => r.displayName,
      state: (r) => stateLabel(t, r.state),
      startType: (r) => startTypeLabel(t, r.startType),
      tags: (r) => (tags[r.name] ?? NO_TAGS).join(", "),
      pid: (r) => r.pid,
      description: (r) => r.description,
    },
    { key: "name", dir: "asc" },
  );
  const visible = svcSort.sorted;
  // 선택은 지금 보이는 것과의 교집합만 — 필터로 숨은 서비스가 일괄 실행에 딸려 가면 안 된다.
  const targets = useMemo(() => visible.filter((s) => selected.has(s.name)), [visible, selected]);

  // 행 핸들러는 memo 된 행에 한 번만 넘기므로 최신 값을 ref 로 읽는다(선택이 바뀔 때마다 수백 행을 다시 그리지 않게).
  const visibleNames = useRef<string[]>([]);
  visibleNames.current = useMemo(() => visible.map((s) => s.name), [visible]);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const anchor = useRef<string | null>(null);
  const drag = useRef<{ base: ReadonlySet<string>; anchor: string } | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const end = () => {
      drag.current = null;
    };
    window.addEventListener("mouseup", end);
    return () => window.removeEventListener("mouseup", end);
  }, []);

  const onRowMouseDown = useCallback((name: string, e: ReactMouseEvent) => {
    if (e.button !== 0) return;
    if (e.target instanceof Element && e.target.closest("button")) return;
    // 끄는 동안 글자 선택이 번지지 않게 — 대신 포커스를 직접 옮겨 Ctrl+A·Esc 가 이 목록에 오게 한다.
    e.preventDefault();
    listRef.current?.focus({ preventScroll: true });
    const additive = e.ctrlKey || e.metaKey;
    if (e.shiftKey) {
      const range = rangeSelect(visibleNames.current, anchor.current, name);
      setSelected(additive ? new Set([...selectedRef.current, ...range]) : new Set(range));
      return;
    }
    const base = new Set(additive ? selectedRef.current : []);
    anchor.current = name;
    if (additive && base.has(name)) {
      base.delete(name);
      setSelected(base);
      return;
    }
    drag.current = { base, anchor: name };
    setSelected(new Set([...base, name]));
  }, []);

  const onRowMouseEnter = useCallback((name: string, e: ReactMouseEvent) => {
    const d = drag.current;
    if (!d) return;
    // 창 밖에서 버튼을 놓으면 mouseup 이 안 올 수 있다 — 버튼이 이미 떨어졌으면 끌기는 끝난 것이다.
    if ((e.buttons & 1) === 0) {
      drag.current = null;
      return;
    }
    setSelected(new Set([...d.base, ...rangeSelect(visibleNames.current, d.anchor, name)]));
  }, []);

  const onRowContextMenu = useCallback((name: string, e: ReactMouseEvent) => {
    e.preventDefault();
    if (!selectedRef.current.has(name)) {
      anchor.current = name;
      setSelected(new Set([name]));
    }
    setMenu({ x: e.clientX, y: e.clientY });
  }, []);

  const onListKeyDown = (e: ReactKeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
      e.preventDefault();
      setSelected(new Set(visibleNames.current));
    } else if (e.key === "Escape") {
      setSelected(new Set());
      setMenu(null);
    }
  };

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

  // 관리자 권한이 필요하면 같은 호출을 elevate:true 로 다시 부를 수 있게 토스트에 버튼을 단다.
  const execute = (name: string, run: (elevate: boolean) => Promise<void>, done: string, elevate: boolean) => {
    setBusy(new Set([name]));
    run(elevate)
      .then(() => pushToast("success", done))
      .catch((e: unknown) => {
        if (!elevate && isIpcError(e) && e.code === "PERMISSION_DENIED") {
          pushToast(
            "error",
            e.message,
            { label: t.retryElevated, run: () => execute(name, run, done, true) },
            { durationMs: 15_000 },
          );
        } else {
          pushToast("error", errorMessage(e));
        }
      })
      .finally(() => {
        setBusy(new Set());
        refresh();
      });
  };

  const report = (list: ServiceInfo[], action: ServiceAction, outcomes: ServiceControlOutcome[], elevate: boolean) => {
    const label = actionLabel(t, action);
    const failures = outcomes.flatMap((o) => (o.error ? [{ name: o.name, error: o.error }] : []));
    if (failures.length === 0) {
      pushToast(
        "success",
        list.length === 1 ? t.controlDone(label, list[0].displayName) : t.batchDone(label, list.length),
      );
      return;
    }
    // 권한이 모자란 것만 모아 UAC 한 번으로 다시 — 이미 된 것까지 다시 돌리지 않는다.
    const denied = failures.filter((f) => f.error.code === "PERMISSION_DENIED").map((f) => f.name);
    const deniedList = list.filter((s) => denied.includes(s.name));
    const parts = failures.slice(0, FAIL_LIMIT).map((f) => f.error.message);
    if (failures.length > FAIL_LIMIT) parts.push(t.batchMore(failures.length - FAIL_LIMIT));
    if (outcomes.length > 1) parts.unshift(t.batchFailed(label, failures.length, outcomes.length));
    pushToast(
      "error",
      parts.join(" · "),
      !elevate && deniedList.length > 0
        ? { label: t.retryElevated, run: () => runBatch(deniedList, action, true) }
        : undefined,
      { durationMs: 15_000 },
    );
  };

  const runBatch = (list: ServiceInfo[], action: ServiceAction, elevate: boolean) => {
    const names = list.map((s) => s.name);
    setBusy(new Set(names));
    ipc
      .servicesControlBatch(names, action, elevate)
      .then((outcomes) => report(list, action, outcomes, elevate))
      .catch((e: unknown) => pushToast("error", errorMessage(e)))
      .finally(() => {
        setBusy(new Set());
        refresh();
      });
  };

  const control = (list: ServiceInfo[], action: ServiceAction) => {
    setMenu(null);
    const label = actionLabel(t, action);
    const warn = action === "start" ? "" : ` ${t.stopWarning}`;
    const shown = list.slice(0, LIST_LIMIT).map((s) => s.name);
    if (list.length > LIST_LIMIT) shown.push(t.batchMore(list.length - LIST_LIMIT));
    askConfirm({
      title: label,
      message:
        (list.length === 1 ? t.confirmControl(label, list[0].displayName) : t.confirmBatch(label, list.length)) + warn,
      detail: shown.join("\n"),
      confirmLabel: label,
      danger: action !== "start",
      onConfirm: () => runBatch(list, action, false),
    });
  };
  const controlRef = useRef(control);
  controlRef.current = control;
  const onRowAction = useCallback((s: ServiceInfo, action: ServiceAction) => controlRef.current([s], action), []);

  const setStartType = (s: ServiceInfo, choice: ServiceStartTypeChoice) => {
    setMenu(null);
    const label = startTypeLabel(t, choice);
    askConfirm({
      title: t.confirmStartTypeTitle,
      message:
        t.confirmStartType(s.displayName, label) +
        (choice === "disabled" ? ` ${t.disableWarning}` : ""),
      detail: s.name,
      confirmLabel: label,
      danger: choice === "disabled",
      onConfirm: () =>
        execute(
          s.name,
          (elevate) => ipc.serviceSetStartType(s.name, choice, elevate),
          t.startTypeDone(s.displayName, label),
          false,
        ),
    });
  };

  const editTags = (list: ServiceInfo[]) => {
    setMenu(null);
    const names = list.map((s) => s.name);
    const before = commonTags(tags, names);
    askPrompt({
      title: t.assignTagsTitle(names.length),
      label: t.assignTagsLabel,
      placeholder: t.assignTagsPlaceholder,
      defaultValue: before.join(", "),
      allowEmpty: true,
      onConfirm: (value) => {
        const next = applyTagEdit(tags, names, before, parseTagInput(value));
        try {
          saveServiceTags(next);
        } catch (e) {
          pushToast("error", t.tagsSaveFailed(errorMessage(e)));
          return;
        }
        setTags(next);
      },
    });
  };

  const controllable = data?.controlSupported ?? false;
  const anyBusy = busy.size > 0;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-3 border-b border-edge bg-panel px-3 py-2">
        <div className="relative">
          <Search
            size={12}
            className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-fg-dim"
          />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t.searchPlaceholder}
            className="w-44 rounded border border-edge bg-base py-1 pl-6 pr-2 text-[11px] text-fg placeholder:text-fg-dim focus:border-accent focus:outline-none"
          />
        </div>
        {data?.filtersMicrosoft ? (
          <label
            title={t.showMicrosoftTitle}
            className="flex cursor-pointer items-center gap-1.5 text-[11px] text-fg-muted"
          >
            <input
              type="checkbox"
              checked={includeMicrosoft}
              onChange={(e) => setIncludeMicrosoft(e.target.checked)}
            />
            {t.showMicrosoft}
          </label>
        ) : null}
        <div className="flex-1" />
        {data ? (
          <span className="text-[10px] text-fg-dim">
            {t.count(rows.length)}
            {data.hiddenMicrosoft > 0 ? ` · ${t.hiddenMicrosoft(data.hiddenMicrosoft)}` : ""}
          </span>
        ) : null}
        <button
          type="button"
          onClick={refresh}
          title={t.refresh}
          className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
        >
          <RefreshCw size={12} className={isFetching ? "animate-spin" : ""} />
        </button>
      </div>

      {tagList.length > 0 ? (
        <div className="flex shrink-0 flex-wrap items-center gap-1 border-b border-edge bg-panel px-3 py-1.5">
          <Tag size={11} className="mr-0.5 text-fg-dim" />
          {[null, ...tagList].map((tag) => (
            <button
              key={tag ?? ""}
              type="button"
              onClick={() => setTagFilter(tag === activeTag ? null : tag)}
              className={`rounded-full border px-2 py-px text-[10px] ${
                tag === activeTag
                  ? "border-accent bg-accent/20 text-accent"
                  : "border-edge text-fg-muted hover:bg-raised hover:text-fg"
              }`}
            >
              {tag ?? t.tagFilterAll}
            </button>
          ))}
        </div>
      ) : null}

      {/* 선택이 없어도 자리를 잡아 둔다 — 첫 클릭에 이 줄이 끼어들면 표가 한 줄 밀려, 누른 채인 커서 아래로
          윗행이 들어와(mouseenter) 끌기 선택이 두 행을 잡는다(2026-11-27 실측). */}
      <div
        className={`flex shrink-0 items-center gap-1 border-b border-edge px-3 py-1 text-[11px] ${
          targets.length > 0 ? "bg-accent/10" : "bg-panel"
        }`}
      >
        <span className={`mr-2 ${targets.length > 0 ? "text-fg" : "text-fg-dim"}`}>
          {t.selectedCount(targets.length)}
        </span>
        {controllable
          ? BATCH_ACTIONS.map(({ action, icon, danger }) => {
              const list = applicable(targets, action);
              return (
                <ToolbarButton
                  key={action}
                  icon={icon}
                  label={`${actionLabel(t, action)} ${list.length}`}
                  danger={danger}
                  disabled={anyBusy || list.length === 0}
                  onClick={() => control(list, action)}
                />
              );
            })
          : null}
        <ToolbarButton icon={Tag} label={t.assignTags} disabled={targets.length === 0} onClick={() => editTags(targets)} />
        <div className="flex-1" />
        <ToolbarButton
          icon={X}
          label={t.clearSelection}
          disabled={targets.length === 0}
          onClick={() => setSelected(new Set())}
        />
      </div>

      {data && !data.controlSupported && data.unsupportedReason ? (
        <div className="shrink-0 border-b border-edge px-3 py-1.5 text-[11px] text-fg-dim">
          {data.unsupportedReason}
        </div>
      ) : null}

      <div
        ref={listRef}
        tabIndex={0}
        onKeyDown={onListKeyDown}
        className="min-h-0 flex-1 overflow-y-auto focus:outline-none"
      >
        <table className="w-full table-fixed border-collapse text-[11px]">
          <thead className="sticky top-0 z-10 bg-panel">
            <tr className="border-b border-edge text-fg-dim">
              <th className="px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.columnName} k="name" sort={svcSort.sort} onSort={svcSort.toggle} />
              </th>
              <th className="w-[76px] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.columnState} k="state" sort={svcSort.sort} onSort={svcSort.toggle} />
              </th>
              <th className="w-[96px] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.columnStartType} k="startType" sort={svcSort.sort} onSort={svcSort.toggle} />
              </th>
              <th className="w-[110px] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.columnTags} k="tags" sort={svcSort.sort} onSort={svcSort.toggle} />
              </th>
              <th className="w-[56px] px-2 py-1.5 text-right font-medium">
                <SortLabel label="PID" k="pid" sort={svcSort.sort} onSort={svcSort.toggle} align="right" />
              </th>
              <th className="w-[28%] px-2 py-1.5 text-left font-medium">
                <SortLabel label={t.columnDescription} k="description" sort={svcSort.sort} onSort={svcSort.toggle} />
              </th>
              {controllable ? <th className="w-[68px]" /> : null}
            </tr>
          </thead>
          <tbody>
            {visible.map((s) => (
              <ServiceRow
                key={s.name}
                s={s}
                t={t}
                tags={tags[s.name] ?? NO_TAGS}
                selected={selected.has(s.name)}
                busy={busy.has(s.name)}
                anyBusy={anyBusy}
                controllable={controllable}
                onMouseDown={onRowMouseDown}
                onMouseEnter={onRowMouseEnter}
                onContextMenu={onRowContextMenu}
                onAction={onRowAction}
              />
            ))}
          </tbody>
        </table>
        {error ? (
          <div className="px-3 py-6 text-center text-xs text-fg-dim">
            {t.loadFailed(errorMessage(error))}
          </div>
        ) : !data ? (
          <div className="px-3 py-6 text-center text-xs text-fg-dim">{t.loading}</div>
        ) : rows.length === 0 ? (
          <div className="px-3 py-6 text-center text-xs text-fg-dim">
            {query || activeTag !== null ? t.noMatch : t.empty}
            {data.hiddenMicrosoft > 0 ? (
              <div className="mt-1">{t.hiddenMicrosoft(data.hiddenMicrosoft)}</div>
            ) : null}
          </div>
        ) : null}
      </div>

      {menu && targets.length > 0 ? (
        <div
          className="fixed z-50 min-w-44 rounded-md border border-edge bg-panel py-1 text-[12px] shadow-xl"
          style={{
            left: Math.min(menu.x, window.innerWidth - 190),
            top: Math.min(menu.y, window.innerHeight - 290),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          {controllable && !anyBusy ? (
            <>
              {BATCH_ACTIONS.map(({ action, icon, danger }) => {
                const list = applicable(targets, action);
                if (list.length === 0) return null;
                const label = actionLabel(t, action);
                return (
                  <MenuItem
                    key={action}
                    icon={icon}
                    label={targets.length === 1 ? label : `${label} (${list.length})`}
                    danger={danger}
                    onClick={() => control(list, action)}
                  />
                );
              })}
              {targets.length === 1 ? (
                <>
                  <div className="flex items-center gap-2 px-3 pb-0.5 pt-1.5 text-[10px] text-fg-dim">
                    <Settings2 size={11} />
                    {t.startTypeMenu}
                  </div>
                  {START_CHOICES.map((c) => (
                    <button
                      key={c}
                      type="button"
                      disabled={targets[0].startType === c}
                      onClick={() => setStartType(targets[0], c)}
                      className="flex w-full items-center px-3 py-1 pl-8 text-left text-fg-muted hover:bg-raised hover:text-fg disabled:pointer-events-none disabled:text-accent"
                    >
                      {startTypeLabel(t, c)}
                    </button>
                  ))}
                </>
              ) : null}
              <div className="my-1 border-t border-edge/60" />
            </>
          ) : null}
          <MenuItem icon={Tag} label={t.assignTags} onClick={() => editTags(targets)} />
          <MenuItem
            icon={Copy}
            label={t.copyName}
            onClick={() => {
              copyWithToast(targets.map((s) => s.name).join("\n"), t.nameCopied);
              setMenu(null);
            }}
          />
        </div>
      ) : null}
    </div>
  );
}

// memo: 5초 폴링·선택·호버가 수백 행을 통째로 다시 그리지 않게 — react-query 가 안 바뀐 서비스 객체의 참조를 지켜 준다.
const ServiceRow = memo(function ServiceRow({
  s,
  t,
  tags,
  selected,
  busy,
  anyBusy,
  controllable,
  onMouseDown,
  onMouseEnter,
  onContextMenu,
  onAction,
}: {
  s: ServiceInfo;
  t: Text;
  tags: string[];
  selected: boolean;
  busy: boolean;
  anyBusy: boolean;
  controllable: boolean;
  onMouseDown: (name: string, e: ReactMouseEvent) => void;
  onMouseEnter: (name: string, e: ReactMouseEvent) => void;
  onContextMenu: (name: string, e: ReactMouseEvent) => void;
  onAction: (s: ServiceInfo, action: ServiceAction) => void;
}) {
  return (
    <tr
      aria-selected={selected}
      className={`group cursor-default select-none border-b border-edge/50 ${
        selected ? "bg-accent/15" : "hover:bg-raised/50"
      }`}
      onMouseDown={(e) => onMouseDown(s.name, e)}
      onMouseEnter={(e) => onMouseEnter(s.name, e)}
      onContextMenu={(e) => onContextMenu(s.name, e)}
    >
      <td className="max-w-0 px-2 py-1" title={s.binaryPath ?? s.name}>
        <div className="truncate text-fg">{s.displayName}</div>
        {s.displayName !== s.name ? <div className="truncate text-[10px] text-fg-dim">{s.name}</div> : null}
      </td>
      <td className="px-2 py-1">
        <span className={`rounded px-1.5 py-px text-[10px] ${stateBadge(s.state)}`}>{stateLabel(t, s.state)}</span>
      </td>
      <td className="truncate px-2 py-1 text-fg-muted">{startTypeLabel(t, s.startType)}</td>
      <td className="max-w-0 px-2 py-1" title={tags.join(", ")}>
        <div className="flex gap-0.5 overflow-hidden">
          {tags.map((tag) => (
            <span key={tag} className="shrink-0 rounded-full bg-accent/15 px-1.5 text-[10px] text-accent">
              {tag}
            </span>
          ))}
        </div>
      </td>
      <td className="px-2 py-1 text-right font-mono text-fg-dim tabular-nums">{s.pid ?? ""}</td>
      <td className="max-w-0 truncate px-2 py-1 text-fg-dim" title={s.description ?? ""}>
        {s.description ?? ""}
      </td>
      {controllable ? (
        <td className="px-1 py-1">
          <div className={`flex justify-end gap-0.5 ${busy ? "opacity-40" : "opacity-0 group-hover:opacity-100"}`}>
            {s.state === "stopped" && s.startType !== "disabled" ? (
              <RowButton icon={Play} title={t.actionStart} disabled={anyBusy} onClick={() => onAction(s, "start")} />
            ) : null}
            {s.canStop ? (
              <>
                <RowButton
                  icon={RotateCw}
                  title={t.actionRestart}
                  disabled={anyBusy}
                  onClick={() => onAction(s, "restart")}
                />
                <RowButton
                  icon={Square}
                  title={t.actionStop}
                  danger
                  disabled={anyBusy}
                  onClick={() => onAction(s, "stop")}
                />
              </>
            ) : null}
          </div>
        </td>
      ) : null}
    </tr>
  );
});

function RowButton({
  icon: Icon,
  title,
  danger,
  disabled,
  onClick,
}: {
  icon: typeof Square;
  title: string;
  danger?: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      title={title}
      disabled={disabled}
      onClick={onClick}
      className={`rounded p-0.5 text-fg-dim disabled:pointer-events-none ${
        danger ? "hover:bg-danger/20 hover:text-danger" : "hover:bg-raised hover:text-fg"
      }`}
    >
      <Icon size={11} className={danger ? "fill-current" : ""} />
    </button>
  );
}

function ToolbarButton({
  icon: Icon,
  label,
  danger,
  disabled,
  onClick,
}: {
  icon: typeof Square;
  label: string;
  danger?: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={`flex items-center gap-1 rounded px-1.5 py-0.5 disabled:pointer-events-none disabled:opacity-40 ${
        danger ? "text-danger hover:bg-danger/15" : "text-fg-muted hover:bg-raised hover:text-fg"
      }`}
    >
      <Icon size={11} className={danger ? "fill-current" : ""} />
      {label}
    </button>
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
      type="button"
      onClick={onClick}
      className={`flex w-full items-center gap-2 px-3 py-1.5 text-left ${
        danger ? "text-danger hover:bg-danger/15" : "text-fg-muted hover:bg-raised hover:text-fg"
      }`}
    >
      <Icon size={13} className="shrink-0" />
      {label}
    </button>
  );
}
