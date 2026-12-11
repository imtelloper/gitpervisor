import { ensureMonacoTheme, monaco } from "../diff/monaco-setup";

import { Editor } from "@monaco-editor/react";
import { useQueryClient } from "@tanstack/react-query";
import { Columns2, Pencil, Play, Plus, Trash2, X } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { errorMessage, isSqlEngine } from "../../lib/ipc";
import { useDbEditTarget, useSettings, useTableMeta } from "../../queries";
import { isMod } from "../../lib/platform";
import { LIMIT_OPTIONS, useDb, useTabSession } from "../../stores/db";
import type { Pane, RowOrigin } from "../../stores/db";
import { useUi } from "../../stores/ui";
import { DbSidebar } from "./DbSidebar";
import { editText, RowEditDialog, rowKeyOf } from "./RowEditDialog";
import { registerSqlCompletion } from "./sql-completion";

// 다른 패널의 버튼·그리드를 누르면 먼저 그 패널로 포커스가 옮겨(DbPane 의 pointerdown 캡처) 아래 동작들은
// 늘 평면 필드(= 누른 패널의 탭)에 작용한다. 화면에 그리는 값만 tabId 로 읽는다.
function QueryEditor({ tabId }: { tabId: number }) {
  const msg = useMessages();
  const queryText = useTabSession(tabId, "queryText");
  const setTabQuery = useDb((s) => s.setTabQuery);
  const runQuery = useDb((s) => s.runQuery);
  const runExplain = useDb((s) => s.runExplain);
  const running = useTabSession(tabId, "running");
  const limit = useDb((s) => s.limit);
  const setLimit = useDb((s) => s.setLimit);
  const activeDatabase = useTabSession(tabId, "activeDatabase");
  const activeEngine = useTabSession(tabId, "activeEngine");
  const sql = isSqlEngine(activeEngine);
  const lang = sql ? "sql" : activeEngine === "redis" ? "plaintext" : "javascript";
  const dialect = sql ? "sql" : activeEngine === "redis" ? "redis" : "mongo-js";
  const { data: settings } = useSettings();
  const theme = ensureMonacoTheme(settings?.theme);
  const queryClient = useQueryClient();

  return (
    <div className="flex h-[210px] shrink-0 flex-col border-b border-edge">
      <div className="flex h-9 shrink-0 items-center gap-2 overflow-hidden border-b border-edge px-3">
        <span className="min-w-0 flex-1 truncate text-xs text-fg-dim">
          {activeDatabase
            ? `${dialect} · ${activeDatabase}`
            : msg.db.queryEditor.selectDbPrompt}
        </span>
        <label className="flex shrink-0 items-center gap-1 text-xs text-fg-dim">
          {msg.db.queryEditor.rowLimitLabel}
          <select
            value={limit}
            onChange={(e) => setLimit(Number(e.target.value))}
            title={msg.db.queryEditor.rowLimitTitle}
            className="rounded border border-edge bg-base px-1 py-0.5 text-fg outline-none focus:border-accent"
          >
            {LIMIT_OPTIONS.map((n) => (
              <option key={n} value={n}>
                {n === 0 ? msg.db.queryEditor.rowLimitAll : n}
              </option>
            ))}
          </select>
        </label>
        {activeEngine === "mssql" && (
          <button
            onClick={() => void runExplain()}
            disabled={running || !activeDatabase}
            title={msg.db.queryEditor.explainTitle}
            className="shrink-0 rounded border border-edge px-2 py-1 text-xs text-fg-muted hover:bg-raised hover:text-fg disabled:opacity-50"
          >
            {msg.db.queryEditor.explain}
          </button>
        )}
        <button
          onClick={() => void runQuery()}
          disabled={running || !activeDatabase}
          title={msg.db.queryEditor.runTitle}
          className="flex shrink-0 items-center gap-1.5 rounded bg-accent px-3 py-1 text-xs font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
        >
          <Play size={12} /> {msg.db.queryEditor.run}
          <span className="hidden font-mono opacity-70 min-[520px]:inline">F5</span>
        </button>
      </div>
      <div className="min-h-0 flex-1">
        <Editor
          // 탭마다 모델을 따로 둔다 — 탭을 오가도 실행 취소 기록·커서가 섞이지 않는다.
          path={queryTabUri(tabId)}
          language={lang}
          value={queryText}
          onChange={(v) => setTabQuery(tabId, v ?? "")}
          theme={theme}
          options={{
            minimap: { enabled: false },
            fontSize: 13,
            scrollBeyondLastLine: false,
            automaticLayout: true,
            lineNumbersMinChars: 3,
            fontFamily: '"Cascadia Code", Consolas, monospace',
            padding: { top: 8 },
          }}
          onMount={(editor) => {
            // addCommand 는 해제 수단이 없어 모듈 전역 레지스트리에 마운트마다 쌓인다(DiffViewer 와 같은 누수).
            const reg = editor.addAction({
              id: "gp.runQuery",
              label: msg.db.queryEditor.runQueryAction,
              keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter],
              run: () => void useDb.getState().runQuery(),
            });
            const completion = registerSqlCompletion(editor, queryClient);
            editor.onDidDispose(() => {
              reg.dispose();
              completion.dispose();
            });
          }}
          loading={<span className="text-xs text-fg-dim">{msg.db.queryEditor.editorLoading}</span>}
        />
      </div>
    </div>
  );
}

const queryTabUri = (id: number) => `inmemory://gp-db-query/${id}`;

/** 쿼리 탭 줄 — 테이블·프로시저를 누르면 탭이 하나씩 생긴다(사용자 요청 2026-11-19: SSMS 처럼). */
function QueryTabs({ pane }: { pane: Pane }) {
  const msg = useMessages();
  const allTabs = useDb((s) => s.tabs);
  const tabs = useMemo(() => allTabs.filter((t) => t.pane === pane), [allTabs, pane]);
  const visibleId = useDb((s) => s.paneTabs[pane]);
  const split = useDb((s) => s.paneTabs[1] !== null);
  const focused = useDb((s) => s.focusedPane === pane);
  const switchTab = useDb((s) => s.switchTab);
  const closeTab = useDb((s) => s.closeTab);
  const newTab = useDb((s) => s.newTab);
  const splitTab = useDb((s) => s.splitTab);
  const splitLabel = pane === 0 ? msg.db.queryEditor.splitRight : msg.db.queryEditor.moveLeft;

  return (
    <div className="flex h-8 shrink-0 items-stretch border-b border-edge bg-panel text-xs">
      <div className="flex min-w-0 flex-1 items-stretch overflow-x-auto">
      {tabs.map((t) => {
        const label = t.title ?? msg.db.queryEditor.untitledTab(t.id);
        const active = t.id === visibleId;
        return (
          <div
            key={t.id}
            data-db-query-tab={t.id}
            onClick={() => switchTab(t.id)}
            onAuxClick={(e) => e.button === 1 && closeTab(t.id)}
            title={label}
            className={`group flex max-w-[220px] shrink-0 cursor-pointer items-center gap-1 border-r border-t-2 border-r-edge pl-3 pr-1 ${
              active ? "bg-base text-fg" : "text-fg-muted hover:bg-raised hover:text-fg"
            } ${active && focused && split ? "border-t-accent" : "border-t-transparent"}`}
          >
            <span className="min-w-0 truncate">{label}</span>
            <button
              onClick={(e) => {
                e.stopPropagation();
                closeTab(t.id);
              }}
              title={msg.db.queryEditor.closeTab}
              aria-label={msg.db.queryEditor.closeTab}
              className={`rounded p-0.5 hover:bg-raised hover:text-fg ${active ? "" : "opacity-0 group-hover:opacity-100"}`}
            >
              <X size={11} />
            </button>
          </div>
        );
      })}
      <button
        onClick={() => newTab(pane)}
        title={msg.db.queryEditor.newTab}
        aria-label={msg.db.queryEditor.newTab}
        className="shrink-0 px-2 text-fg-dim hover:bg-raised hover:text-fg"
      >
        <Plus size={13} />
      </button>
      </div>
      <button
        onClick={() => visibleId !== null && splitTab(visibleId)}
        title={splitLabel}
        aria-label={splitLabel}
        data-db-split-pane={pane}
        className="shrink-0 border-l border-edge px-2 text-fg-dim hover:bg-raised hover:text-fg"
      >
        <Columns2 size={13} />
      </button>
    </div>
  );
}

/** "2020-01-02T03:04:05.123Z" → "2020-01-02 03:04:05" (저장된 UTC 그대로, 가독성만). */
function trimIso(iso: string): string {
  const m = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}:\d{2})/.exec(iso);
  return m ? `${m[1]} ${m[2]}` : iso;
}

/** relaxed 확장 JSON 단일 키 래퍼($oid·$date·$numberDecimal 등)를 읽기 좋은 값으로 푼다. */
function unwrapExtjson(
  v: Record<string, unknown>,
): { text: string; kind: "id" | "date" | "num"; title?: string } | null {
  const keys = Object.keys(v);
  if (keys.length !== 1) return null;
  const k = keys[0];
  const inner = v[k];
  switch (k) {
    case "$oid":
      return typeof inner === "string" ? { text: inner, kind: "id" } : null;
    case "$date": {
      if (typeof inner === "string")
        return { text: trimIso(inner), kind: "date", title: inner };
      // 범위 밖 날짜: {"$date":{"$numberLong":"ms"}}
      if (inner && typeof inner === "object" && "$numberLong" in inner) {
        const ms = Number((inner as Record<string, unknown>).$numberLong);
        if (!Number.isNaN(ms)) {
          const iso = new Date(ms).toISOString();
          return { text: trimIso(iso), kind: "date", title: iso };
        }
      }
      return null;
    }
    case "$numberDecimal":
    case "$numberLong":
    case "$numberInt":
      return typeof inner === "string" ? { text: inner, kind: "num" } : null;
    default:
      return null;
  }
}

function renderCell(v: unknown) {
  if (v === null || v === undefined)
    return <span className="text-fg-dim">null</span>;
  if (typeof v === "object") {
    const u = unwrapExtjson(v as Record<string, unknown>);
    if (u) {
      const cls =
        u.kind === "date" ? "text-add" : u.kind === "num" ? "text-mod" : "";
      return (
        <span className={cls} title={u.title}>
          {u.text}
        </span>
      );
    }
    return <span className="text-mod">{JSON.stringify(v)}</span>;
  }
  if (typeof v === "boolean")
    return <span className="text-add">{String(v)}</span>;
  if (typeof v === "number") return <span className="text-mod">{v}</span>;
  return <span>{String(v)}</span>;
}

/** 셀의 표시 문자열 — 컬럼 너비 측정용(renderCell과 동일한 텍스트). */
function cellText(v: unknown): string {
  if (v === null || v === undefined) return "null";
  if (typeof v === "object") {
    const u = unwrapExtjson(v as Record<string, unknown>);
    return u ? u.text : JSON.stringify(v);
  }
  return String(v);
}

let measureCanvas: HTMLCanvasElement | null = null;
// 셀 폰트(ui-monospace)가 캔버스 폴백 폰트보다 넓을 수 있어 약간 키운다(잘림 방지).
const FONT_SAFETY = 1.1;
/** 컬럼명 + 모든 셀 텍스트의 최대 폭(px)으로 적정 너비 계산(패딩 여유 + 최소/최대 클램프). */
function measureColWidth(name: string, values: unknown[]): number {
  if (!measureCanvas) measureCanvas = document.createElement("canvas");
  const ctx = measureCanvas.getContext("2d");
  if (!ctx) return 160;
  ctx.font = "12px ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";
  let max = ctx.measureText(name).width + 8; // 헤더 + 핸들 여백
  for (const v of values) {
    const w = ctx.measureText(cellText(v)).width;
    if (w > max) max = w;
  }
  // 안전 계수 + 좌우 패딩(px-2 = 16px) 여유
  return Math.min(600, Math.max(56, Math.ceil(max * FONT_SAFETY) + 22));
}

function Center({ children, danger }: { children: React.ReactNode; danger?: boolean }) {
  return (
    <div
      className={`flex h-full items-center justify-center px-6 text-center text-[13px] ${
        danger ? "text-danger" : "text-fg-dim"
      }`}
    >
      {children}
    </div>
  );
}

function GridMenuItem({
  icon,
  label,
  danger,
  disabled,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  danger?: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      className={`flex w-full items-center gap-2 px-3 py-1.5 text-left enabled:hover:bg-raised disabled:opacity-40 ${
        danger ? "text-danger" : "text-fg-muted enabled:hover:text-fg"
      }`}
    >
      <span className="shrink-0">{icon}</span>
      <span className="min-w-0 flex-1 truncate">{label}</span>
    </button>
  );
}

function ResultGrid({ tabId }: { tabId: number }) {
  const msg = useMessages();
  const g = msg.db.resultGrid;
  const result = useTabSession(tabId, "result");
  const error = useTabSession(tabId, "resultError");
  const running = useTabSession(tabId, "running");
  const limit = useDb((s) => s.limit);
  const source = useTabSession(tabId, "resultSource");
  const updateRow = useDb((s) => s.updateRow);
  const deleteRow = useDb((s) => s.deleteRow);
  const askConfirm = useUi((s) => s.askConfirm);
  const [edit, setEdit] = useState<{
    row: number;
    col: number;
    value: string;
    initial: string;
  } | null>(null);
  const [insertOpen, setInsertOpen] = useState(false);
  const [rowDialog, setRowDialog] = useState<RowOrigin | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; row: number } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  // 행 편집 대상(테이블·키)은 결과를 낸 쿼리로 백엔드가 판정한다 — 단일 테이블 + 키 컬럼이 결과에 다 있을 때만.
  const sqlResult = !!result && !!source && isSqlEngine(source.engine);
  const colNames = useMemo(() => result?.columns.map((c) => c.name) ?? [], [result?.columns]);
  const targetQ = useDbEditTarget(
    source?.connId ?? "",
    source?.database ?? "",
    source?.query ?? "",
    colNames,
    sqlResult && colNames.length > 0,
  );
  const editTable = targetQ.data?.table ?? null;
  const keyCols = targetQ.data?.key.length ? targetQ.data.key : null;
  const tableRefusal = targetQ.error
    ? errorMessage(targetQ.error)
    : (targetQ.data?.refusal ?? g.editCheckPending);

  // 콘텐츠 맞춤 자동 너비 — 결과가 바뀔 때만 재계산.
  // ponytail: 앞 1000행만 잰다(10만 행 × 열 수만큼 measureText 하면 초 단위로 멈춘다) — 뒤쪽 긴 값은 잘려 보이고 드래그로 넓힌다.
  const autoWidths = useMemo(() => {
    const w: Record<string, number> = {};
    if (result) {
      const sample = result.rows.slice(0, 1000);
      result.columns.forEach((c, j) => {
        w[c.name] = measureColWidth(
          c.name,
          sample.map((r) => r[j]),
        );
      });
    }
    return w;
  }, [result]);

  // 보이는 행만 그린다 — 10만 행을 통째로 DOM 에 올리면 창이 멈춘다. 셀은 한 줄(truncate)이라 행 높이가 같고,
  // 그 높이는 짐작하지 않고 그려진 첫 행에서 잰다(글꼴·배율이 바뀌어도 위아래 여백이 어긋나지 않게).
  const [scrollTop, setScrollTop] = useState(0);
  const [rowH, setRowH] = useState(26);
  const firstRowRef = useRef<HTMLTableRowElement>(null);
  // 실행 중엔 표가 내려갔다 새로 뜨며 scrollTop 0 에서 시작한다 — 옛 위치가 남으면 빈 여백만 보인다.
  useEffect(() => setScrollTop(0), [result]);
  useLayoutEffect(() => {
    const h = firstRowRef.current?.getBoundingClientRect().height;
    if (h && Math.abs(h - rowH) > 0.5) setRowH(h);
  });

  // 드래그로 덮어쓴 너비 — 결과가 바뀌면 초기화
  const [overrides, setOverrides] = useState<Record<string, number>>({});
  useEffect(() => setOverrides({}), [result]);

  useEffect(() => {
    if (!menu) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent ? e.key === "Escape" : !menuRef.current?.contains(e.target as Node)) setMenu(null);
    };
    // 캡처 단계 — 그리드·에디터가 전파를 끊어도 바깥 클릭으로 닫힌다.
    window.addEventListener("pointerdown", close, true);
    window.addEventListener("keydown", close, true);
    return () => {
      window.removeEventListener("pointerdown", close, true);
      window.removeEventListener("keydown", close, true);
    };
  }, [menu]);

  if (running) return <Center>{g.running}</Center>;
  if (error) return <Center danger>{error}</Center>;
  if (!result) return <Center>{g.emptyPrompt}</Center>;
  if (result.rows.length === 0) return <Center>{g.noResults}</Center>;

  const widthOf = (name: string) => overrides[name] ?? autoWidths[name] ?? 160;
  const rowTarget = (i: number) =>
    editTable && keyCols ? rowKeyOf(result, keyCols, i, g) : { refusal: tableRefusal };
  const editable = !!editTable && !!keyCols;
  const idxColW = editable ? 64 : 44;
  const total = idxColW + result.columns.reduce((s, c) => s + widthOf(c.name), 0);
  const OVERSCAN = 20;
  const first = Math.max(0, Math.floor(scrollTop / rowH) - OVERSCAN);
  // 보이는 높이는 창 높이로 넉넉히 잡는다 — 결과 칸은 창보다 작으니 몇 줄 더 그릴 뿐이다.
  const last = Math.min(result.rows.length, Math.ceil((scrollTop + window.innerHeight) / rowH) + OVERSCAN);

  const confirmDelete = (row: number) => {
    const rt = rowTarget(row);
    if (!editTable || "refusal" in rt) return;
    const origin = { result, row };
    askConfirm({
      title: g.deleteRowTitle,
      message: g.deleteRowMessage,
      detail: [editTable, ...rt.key.map((k) => `  ${k.col} = ${cellText(k.value)}`)].join("\n"),
      confirmLabel: g.deleteRowConfirm,
      danger: true,
      onConfirm: () => void deleteRow(origin, editTable, rt.key),
    });
  };

  const commitEdit = () => {
    if (!edit) return;
    const cur = edit;
    setEdit(null);
    const rt = rowTarget(cur.row);
    const col = result.columns[cur.col]?.name;
    if (cur.value === cur.initial || !editTable || !col || "refusal" in rt) return;
    void updateRow({ result, row: cur.row }, editTable, rt.key, [{ col, value: cur.value }]);
  };

  const menuTarget = menu ? rowTarget(menu.row) : null;
  const menuRefusal = menuTarget && "refusal" in menuTarget ? menuTarget.refusal : null;
  const dialogKey = rowDialog && keyCols ? rowKeyOf(rowDialog.result, keyCols, rowDialog.row, g) : null;

  // 헤더 경계 드래그 → 해당 컬럼 너비 조절
  const startResize = (e: React.MouseEvent, name: string) => {
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startW = widthOf(name);
    const onMove = (ev: MouseEvent) =>
      setOverrides((o) => ({
        ...o,
        [name]: Math.max(48, startW + (ev.clientX - startX)),
      }));
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
  };

  // 더블클릭 → 최대값에 맞춰 자동 너비(수동 덮어쓰기 해제)
  const autoFit = (name: string) =>
    setOverrides((o) => {
      const n = { ...o };
      delete n[name];
      return n;
    });

  return (
    <div className="flex h-full flex-col">
      <div
        className="min-h-0 flex-1 overflow-auto"
        onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
      >
        <table
          className="table-fixed border-collapse text-[12px]"
          style={{ width: total }}
        >
          <colgroup>
            <col style={{ width: idxColW }} />
            {result.columns.map((c, j) => (
              <col key={j} style={{ width: widthOf(c.name) }} />
            ))}
          </colgroup>
          <thead className="sticky top-0 z-10">
            <tr className="bg-panel">
              <th className="border-b border-r border-edge px-2 py-1 text-left font-medium text-fg-dim">
                #
              </th>
              {result.columns.map((c, j) => (
                <th
                  key={j}
                  className="relative border-b border-r border-edge px-2 py-1 text-left font-medium text-fg-muted"
                >
                  <span className="block truncate" title={c.name}>
                    {c.name}
                  </span>
                  <div
                    onMouseDown={(e) => startResize(e, c.name)}
                    onDoubleClick={() => autoFit(c.name)}
                    title={g.columnResizeTitle}
                    className="absolute right-0 top-0 z-10 h-full w-1.5 cursor-col-resize hover:bg-accent"
                  />
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {first > 0 && <tr style={{ height: first * rowH }}><td colSpan={result.columns.length + 1} /></tr>}
            {result.rows.slice(first, last).map((row, k) => {
              const i = first + k;
              const rowOk = editable && !("refusal" in rowTarget(i));
              return (
                <tr
                  key={i}
                  ref={k === 0 ? firstRowRef : undefined}
                  onContextMenu={
                    sqlResult
                      ? (e) => {
                          e.preventDefault();
                          setEdit(null);
                          setMenu({ x: e.clientX, y: e.clientY, row: i });
                        }
                      : undefined
                  }
                  className={`group ${menu?.row === i ? "bg-accent/15" : "hover:bg-raised/40"}`}
                >
                  <td className="border-b border-r border-edge px-2 py-1 text-fg-dim">
                    <div className="flex items-center gap-1">
                      {rowOk && (
                        <button
                          onClick={() => confirmDelete(i)}
                          title={g.deleteRowTooltip}
                          className="text-fg-dim opacity-0 hover:text-danger group-hover:opacity-100"
                        >
                          <Trash2 size={12} />
                        </button>
                      )}
                      {i + 1}
                    </div>
                  </td>
                  {row.map((cell, j) => {
                    const colName = result.columns[j]?.name ?? "";
                    const cellEditable = rowOk && !keyCols?.includes(colName);
                    const isEditing = edit?.row === i && edit?.col === j;
                    return (
                      <td
                        key={j}
                        onDoubleClick={
                          cellEditable
                            ? () => {
                                const text = editText(cell);
                                // 한 줄 입력칸은 줄바꿈을 지운다 — 여러 줄 값은 행 수정 창(textarea)에서.
                                if (/[\r\n]/.test(text)) setRowDialog({ result, row: i });
                                else setEdit({ row: i, col: j, value: text, initial: text });
                              }
                            : undefined
                        }
                        title={cellEditable ? g.cellEditTitle : undefined}
                        className={`truncate border-b border-r border-edge px-2 py-1 align-top font-mono ${
                          cellEditable ? "cursor-text" : ""
                        }`}
                      >
                        {isEditing ? (
                          <input
                            autoFocus
                            value={edit.value}
                            placeholder={cell === null || cell === undefined ? "NULL" : undefined}
                            onChange={(e) => setEdit({ ...edit, value: e.target.value })}
                            onKeyDown={(e) => {
                              if (e.key === "Enter") commitEdit();
                              else if (e.key === "Escape") setEdit(null);
                            }}
                            onBlur={() => setEdit(null)}
                            className="w-full bg-base px-0.5 text-fg outline outline-1 outline-accent"
                          />
                        ) : (
                          renderCell(cell)
                        )}
                      </td>
                    );
                  })}
                </tr>
              );
            })}
            {last < result.rows.length && (
              <tr style={{ height: (result.rows.length - last) * rowH }}>
                <td colSpan={result.columns.length + 1} />
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="shrink-0 border-t border-edge bg-panel px-3 py-1 text-[11px] text-fg-dim">
        {result.rowCount} docs · {result.columns.length} fields
        {limit > 0 && result.rowCount >= limit && (
          <span className="ml-2 text-mod">
            {g.limitReached(limit)}
          </span>
        )}
        {editable && <span className="ml-2 text-fg-dim">{g.cellEditHint}</span>}
        {editTable && (
          <button
            onClick={() => setInsertOpen(true)}
            className="ml-2 rounded border border-edge px-1.5 align-middle hover:bg-raised hover:text-fg"
          >
            <Plus size={11} className="inline" /> {g.addRow}
          </button>
        )}
      </div>
      {menu && (
        <div
          ref={menuRef}
          style={{ left: Math.min(menu.x, window.innerWidth - 300), top: Math.min(menu.y, window.innerHeight - 140) }}
          className="fixed z-50 w-max min-w-[180px] max-w-[300px] rounded border border-edge bg-panel py-1 text-[12px] shadow-lg"
        >
          <GridMenuItem
            icon={<Pencil size={13} />}
            label={g.editRow}
            disabled={!!menuRefusal}
            onClick={() => {
              setMenu(null);
              setRowDialog({ result, row: menu.row });
            }}
          />
          <GridMenuItem
            icon={<Trash2 size={13} />}
            label={g.deleteRowTitle}
            danger
            disabled={!!menuRefusal}
            onClick={() => {
              setMenu(null);
              confirmDelete(menu.row);
            }}
          />
          {menuRefusal && (
            <div className="mt-1 border-t border-edge px-3 pb-1 pt-1.5 text-[11px] leading-snug text-fg-dim">
              {menuRefusal}
            </div>
          )}
        </div>
      )}
      {rowDialog && editTable && keyCols && dialogKey && "key" in dialogKey && (
        <RowEditDialog
          table={editTable}
          origin={rowDialog}
          keyCols={keyCols}
          keyValues={dialogKey.key}
          onClose={() => setRowDialog(null)}
        />
      )}
      {insertOpen && editTable && <InsertRowDialog table={editTable} onClose={() => setInsertOpen(false)} />}
    </div>
  );
}

/** 행 추가 폼 — non-identity 컬럼 입력. 비우면 nullable/기본값 컬럼은 생략. */
function InsertRowDialog({ table, onClose }: { table: string; onClose: () => void }) {
  const msg = useMessages();
  const source = useDb((s) => s.resultSource);
  const insertRow = useDb((s) => s.insertRow);
  const { data: meta } = useTableMeta(source?.connId ?? "", source?.database ?? "", table, !!source);
  const [vals, setVals] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const cols = (meta?.columns ?? []).filter((c) => !c.identity);

  const submit = async () => {
    const values = cols
      .filter((c) => {
        const v = vals[c.name];
        // 비웠고 NULL/기본값이 가능하면 생략
        return !((v === undefined || v === "") && (c.nullable || c.hasDefault));
      })
      .map((c) => ({ col: c.name, value: vals[c.name] ?? "" }));
    setBusy(true);
    try {
      await insertRow(table, values);
      onClose();
    } catch {
      /* 토스트로 안내 — 폼 유지 */
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        className="max-h-[80vh] w-[440px] overflow-auto rounded-lg border border-edge bg-panel p-5 shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-3 font-semibold">{msg.db.insertRowDialog.title(table)}</div>
        <div className="space-y-2 text-[13px]">
          {!meta && <div className="text-fg-dim">{msg.db.insertRowDialog.loadingColumns}</div>}
          {cols.map((c) => {
            const required = !c.nullable && !c.hasDefault;
            return (
              <label key={c.name} className="block">
                <div className="mb-0.5 flex items-center gap-1 text-[12px] text-fg-muted">
                  <span className={c.pk ? "text-mod" : ""}>{c.name}</span>
                  <span className="text-fg-dim">{c.typeName}</span>
                  {required && <span className="text-danger">*</span>}
                  {c.hasDefault && <span className="text-fg-dim">{msg.db.insertRowDialog.hasDefault}</span>}
                </div>
                <input
                  value={vals[c.name] ?? ""}
                  onChange={(e) =>
                    setVals((v) => ({ ...v, [c.name]: e.target.value }))
                  }
                  placeholder={
                    c.nullable
                      ? msg.db.insertRowDialog.emptyMeansNull
                      : c.hasDefault
                        ? msg.db.insertRowDialog.emptyMeansDefault
                        : ""
                  }
                  className="w-full rounded border border-edge bg-base px-2 py-1 font-mono outline-none focus:border-accent"
                />
              </label>
            );
          })}
        </div>
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded px-3 py-1.5 text-fg-muted hover:bg-raised"
          >
            {msg.db.insertRowDialog.cancel}
          </button>
          <button
            onClick={() => void submit()}
            disabled={busy || !meta}
            className="rounded bg-accent px-3 py-1.5 font-medium text-on-accent hover:bg-accent-hover disabled:opacity-50"
          >
            {busy ? msg.db.insertRowDialog.adding : msg.db.insertRowDialog.add}
          </button>
        </div>
      </div>
    </div>
  );
}

/** DB 모드 워크스페이스 — 좌: 연결/스키마 트리 / 우: 쿼리 에디터 + 결과 그리드 (M6 §17). */
interface PlanNode {
  op: string;
  rows: string;
  cost: string;
  object: string | null;
  children: PlanNode[];
}

/** SQL Server ShowPlan XML → 연산자 트리. 기본 네임스페이스를 제거해 querySelector로 다룬다. */
function parsePlan(xml: string): PlanNode[] {
  // 따옴표를 \x22 로 쓴다 — i18n 소스 스캐너(tests/e2e/lib/i18n-scan.mjs)가 정규식 속 `"`를 문자열 시작으로 읽어
  // 이 아래 주석을 코드로 오인한다.
  const clean = xml.replace(/xmlns(:\w+)?=\x22[^\x22]*\x22/g, "");
  const doc = new DOMParser().parseFromString(clean, "application/xml");
  const childRelOps = (el: Element): Element[] =>
    [...el.querySelectorAll("RelOp")].filter(
      (r) => r.parentElement?.closest("RelOp") === el,
    );
  const toNode = (relop: Element): PlanNode => {
    const objEl = [...relop.querySelectorAll("Object")].find(
      (o) => o.closest("RelOp") === relop,
    );
    const obj = objEl
      ? [objEl.getAttribute("Table"), objEl.getAttribute("Index")]
          .filter(Boolean)
          .map((s) => (s ?? "").replace(/[[\]]/g, ""))
          .join(".")
      : null;
    return {
      op: relop.getAttribute("PhysicalOp") ?? "?",
      rows: relop.getAttribute("EstimateRows") ?? "",
      cost: relop.getAttribute("EstimatedTotalSubtreeCost") ?? "",
      object: obj || null,
      children: childRelOps(relop).map(toNode),
    };
  };
  return [...doc.querySelectorAll("RelOp")]
    .filter((r) => r.parentElement?.closest("RelOp") == null)
    .map(toNode);
}

/** 연산자 박스 — 이름·대상·예상행·상대비용 막대(SSMS식). */
function PlanBox({ node, total }: { node: PlanNode; total: number }) {
  const cost = parseFloat(node.cost);
  const pct =
    total > 0 && !Number.isNaN(cost) ? Math.round((cost / total) * 100) : null;
  const rows = Math.round(parseFloat(node.rows) || 0);
  return (
    <div className="my-1 w-[152px] shrink-0 rounded border border-edge bg-panel px-2 py-1.5 text-[11px] shadow-sm">
      <div className="truncate font-medium text-fg" title={node.op}>
        {node.op}
      </div>
      {node.object && (
        <div
          className="truncate font-mono text-[10px] text-fg-dim"
          title={node.object}
        >
          {node.object}
        </div>
      )}
      <div className="mt-0.5 text-fg-dim">
        rows {rows}
        {pct != null && <span className="text-mod"> · {pct}%</span>}
      </div>
      {pct != null && (
        <div className="mt-1 h-1 w-full overflow-hidden rounded bg-edge">
          <div className="h-1 rounded bg-accent" style={{ width: `${pct}%` }} />
        </div>
      )}
    </div>
  );
}

/** 재귀 트리 — 부모는 왼쪽, 자식은 오른쪽(데이터 흐름 오른쪽→왼쪽). 연결선은 CSS로. */
function PlanTreeNode({
  node,
  total,
  root,
}: {
  node: PlanNode;
  total: number;
  root?: boolean;
}) {
  return (
    <div
      className={`flex items-center ${
        root
          ? ""
          : "relative before:absolute before:left-[-16px] before:top-1/2 before:w-4 before:border-t before:border-edge"
      }`}
    >
      <PlanBox node={node} total={total} />
      {node.children.length > 0 && (
        <div className="ml-4 flex flex-col justify-center border-l border-edge">
          {node.children.map((c, i) => (
            <PlanTreeNode key={i} node={c} total={total} />
          ))}
        </div>
      )}
    </div>
  );
}

function PlanView({ tabId }: { tabId: number }) {
  const msg = useMessages();
  const xml = useTabSession(tabId, "planXml");
  const closePlan = useDb((s) => s.closePlan);
  const nodes = useMemo(() => (xml ? parsePlan(xml) : []), [xml]);
  const total = nodes.reduce((m, n) => Math.max(m, parseFloat(n.cost) || 0), 0);
  return (
    <div className="flex h-full flex-col">
      <div className="flex h-8 shrink-0 items-center gap-2 overflow-hidden border-b border-edge px-3 text-xs text-fg-dim">
        <span className="shrink-0">{msg.db.planView.title}</span>
        <span className="min-w-0 flex-1 truncate text-[11px]">{msg.db.planView.dataFlow}</span>
        <button
          onClick={closePlan}
          className="shrink-0 rounded px-2 py-0.5 hover:bg-raised hover:text-fg"
        >
          {msg.db.planView.backToResults}
        </button>
      </div>
      <div className="min-h-0 flex-1 overflow-auto p-3">
        {nodes.length ? (
          nodes.map((n, i) => (
            <PlanTreeNode key={i} node={n} total={total} root />
          ))
        ) : (
          <Center>{msg.db.planView.cannotDisplay}</Center>
        )}
      </div>
    </div>
  );
}

function ResultArea({ tabId }: { tabId: number }) {
  const planXml = useTabSession(tabId, "planXml");
  return planXml ? <PlanView tabId={tabId} /> : <ResultGrid tabId={tabId} />;
}

function DbPane({ pane }: { pane: Pane }) {
  const tabId = useDb((s) => s.paneTabs[pane]);
  const focusPane = useDb((s) => s.focusPane);
  if (tabId === null) return null;
  return (
    <div
      data-db-pane={pane}
      // 캡처 단계 — 클릭·키보드 포커스가 자식 동작보다 먼저 이 패널의 탭을 활성으로 만든다.
      onPointerDownCapture={() => focusPane(pane)}
      onFocusCapture={() => focusPane(pane)}
      className={`flex min-w-0 flex-1 flex-col ${pane === 1 ? "border-l border-edge" : ""}`}
    >
      <QueryTabs pane={pane} />
      <QueryEditor tabId={tabId} />
      <div className="min-h-0 flex-1">
        <ResultArea tabId={tabId} />
      </div>
    </div>
  );
}

export function DbWorkspace() {
  const rootRef = useRef<HTMLDivElement>(null);
  const tabs = useDb((s) => s.tabs);
  const split = useDb((s) => s.paneTabs[1] !== null);

  // 닫힌 탭의 Monaco 모델을 버린다(에디터는 지금 탭 모델만 언마운트 때 치운다). 여기 두는 까닭: 자식인 Editor 의
  // 모델 교체 effect 가 먼저 돈 뒤라, 방금 닫은 활성 탭 모델이 아직 에디터에 붙은 채로 버려지지 않는다.
  useEffect(() => {
    const live = new Set(tabs.map((t) => queryTabUri(t.id)));
    for (const m of monaco.editor.getModels()) {
      const uri = m.uri.toString();
      if (uri.startsWith("inmemory://gp-db-query/") && !live.has(uri)) m.dispose();
    }
  }, [tabs]);

  // F5 = 쿼리 실행(Ctrl+Enter 와 같다), Ctrl+W = 보고 있는 쿼리 탭 닫기. 캡처 단계에서 먹어야 Monaco·전역 단축키
  // (KeyboardShortcuts 의 F5 전체 새로고침·Ctrl+W 뷰어 탭 닫기)·웹뷰 새로고침으로 새지 않는다.
  // DB 화면 안에 포커스가 있거나, 포커스가 body 로 빠졌는데 이 화면이 보일 때만.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const f5 = e.key === "F5" && !e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey;
      const closeKey = e.key.toLowerCase() === "w" && isMod(e) && !e.shiftKey && !e.altKey;
      if (!f5 && !closeKey) return;
      const root = rootRef.current;
      const target = e.target instanceof Node ? e.target : null;
      const inside = !!root && !!target && root.contains(target);
      if (!root || (!inside && !(target === document.body && root.checkVisibility()))) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      // 행 수정·추가 창이 열려 있으면 결과를 갈아엎거나 탭을 닫지 않는다.
      if (e.repeat || (target instanceof Element && target.closest("[aria-modal=true]"))) return;
      const db = useDb.getState();
      if (closeKey) db.closeTab(db.activeTabId);
      else if (!db.running) void db.runQuery();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  return (
    <div ref={rootRef} className="flex h-full min-w-0">
      <DbSidebar />
      {/* ponytail: 분할은 좌우 반반 고정 — 비율 끌기는 필요해지면 ResizeHandle 로. */}
      <div className="flex min-w-0 flex-1 bg-base">
        <DbPane pane={0} />
        {split && <DbPane pane={1} />}
      </div>
    </div>
  );
}
