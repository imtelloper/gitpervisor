import {
  ChevronDown,
  ChevronRight,
  Cog,
  Columns3,
  Database,
  KeyRound,
  ListTree,
  Loader2,
  Pencil,
  Plus,
  ShieldCheck,
  Table2,
  Trash2,
  Unplug,
  Workflow,
  Zap,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { IconType } from "react-icons";
import { DiMsqlServer } from "react-icons/di";
import { SiMongodb, SiPostgresql, SiRedis, SiSqlite } from "react-icons/si";
import { TbBrandMysql } from "react-icons/tb";

import { useMessages } from "../../i18n/ui-language";
import type { DbConnection, DbEngine, IndexInfo } from "../../lib/ipc";
import { isSqlEngine } from "../../lib/ipc";
import { usePanelWidth } from "../../lib/use-panel-width";
import {
  useDbConnections,
  useDbDatabases,
  useDbProcedures,
  useDbTableCounts,
  useDbTables,
  useDropDbTables,
  useTableMeta,
} from "../../queries";
import { dbKey, useDb } from "../../stores/db";
import { useErd } from "../../stores/erd";
import { useUi } from "../../stores/ui";
import { ResizeHandle } from "../common/ResizeHandle";
import { MenuItem } from "../workspace/TerminalPane";
import { IndexIcon, IndexPropertiesDialog, indexSummary, indexTooltip } from "./IndexPropertiesDialog";

/** 테이블 행 클릭·우클릭 — 선택은 DB 노드 하나 안에서만 모인다(다른 DB 테이블과 섞어 지우지 않게). */
interface TablePick {
  selected: boolean;
  onPick: (e: React.MouseEvent) => void;
  onMenu: (e: React.MouseEvent) => void;
}

/** 연결 목록에서 엔진을 아이콘만으로 가른다 — 전부 같은 원통이라 헷갈렸다(사용자 요청 2026-12-04).
 *  색은 브랜드 색을 다크 배경에서 읽히게 밝힌 값. Record 라 엔진이 늘면 컴파일러가 빈칸을 잡는다. */
const ENGINE_ICON: Record<DbEngine, { Icon: IconType; color: string; size?: number }> = {
  postgres: { Icon: SiPostgresql, color: "#6C9BD2" },
  mysql: { Icon: TbBrandMysql, color: "#F29111" },
  sqlite: { Icon: SiSqlite, color: "#5FB0E0" },
  mssql: { Icon: DiMsqlServer, color: "#E0524F", size: 17 },
  mongodb: { Icon: SiMongodb, color: "#47A248" },
  redis: { Icon: SiRedis, color: "#FF4438" },
};

function EngineIcon({ engine }: { engine: DbEngine }) {
  const { Icon, color, size = 13 } = ENGINE_ICON[engine];
  // 크기가 다른 아이콘도 행 높이·글자 정렬은 13px 칸에 맞춘다.
  return (
    <span className="flex h-[13px] w-[13px] shrink-0 items-center justify-center">
      <Icon size={size} color={color} className="shrink-0" />
    </span>
  );
}

/** 테이블 이름 오른쪽 행 수 — 숫자가 없으면(뷰·Redis 키·통계 없음) 아무것도 안 그린다. */
function RowCount({ count }: { count: number | undefined }) {
  const msg = useMessages();
  if (count === undefined) return null;
  return (
    <span title={msg.db.sidebar.rowCountTitle(count)} className="ml-auto shrink-0 pl-2 text-[11px] tabular-nums text-fg-dim">
      {count.toLocaleString()}
    </span>
  );
}

function MetaRow({
  pad,
  title,
  children,
}: {
  pad: number;
  title?: string;
  children: React.ReactNode;
}) {
  return (
    <div
      style={{ paddingLeft: pad }}
      title={title}
      className="flex items-center gap-1.5 whitespace-nowrap py-0.5 pr-2 text-[12px]"
    >
      {children}
    </div>
  );
}

/** 컬럼/키/인덱스 하위 그룹 — 접을 수 있음. */
function MetaSection({
  pad,
  icon,
  label,
  count,
  children,
}: {
  pad: number;
  icon: React.ReactNode;
  label: string;
  count: number;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <div
        onClick={() => setOpen((o) => !o)}
        style={{ paddingLeft: pad }}
        className="flex cursor-pointer items-center gap-1 whitespace-nowrap py-0.5 pr-2 text-fg-dim hover:bg-raised"
      >
        {open ? (
          <ChevronDown size={11} className="shrink-0" />
        ) : (
          <ChevronRight size={11} className="shrink-0" />
        )}
        {icon}
        <span>
          {label} ({count})
        </span>
      </div>
      {open && children}
    </>
  );
}

/** SQL 테이블 노드 — 펼치면 컬럼/키/인덱스(오브젝트 탐색기). 이름 클릭 = 데이터 미리보기. */
function SqlTableNode({
  connId,
  database,
  coll,
  engine,
  pick,
  count,
}: {
  connId: string;
  database: string;
  coll: string;
  engine: DbEngine;
  pick: TablePick;
  count: number | undefined;
}) {
  const msg = useMessages();
  const [open, setOpen] = useState(false);
  const openCollection = useDb((s) => s.openCollection);
  const { data: meta, isLoading } = useTableMeta(connId, database, coll, open);
  const [indexProps, setIndexProps] = useState<IndexInfo | null>(null);
  return (
    <>
      <div
        style={{ paddingLeft: 28 }}
        onContextMenu={pick.onMenu}
        className={`flex select-none items-center gap-1 whitespace-nowrap py-0.5 pr-2 ${
          pick.selected ? "bg-accent/25" : "hover:bg-raised"
        }`}
      >
        <button
          onClick={() => setOpen((o) => !o)}
          title={msg.db.sidebar.columnsKeysIndexes}
          className="shrink-0 text-fg-dim hover:text-fg"
        >
          {open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
        </button>
        <div
          onClick={(e) => {
            pick.onPick(e);
            // Ctrl·Shift 클릭은 고르기만 한다 — 고를 때마다 미리보기 탭이 열리면 여러 개를 고를 수 없다.
            if (!e.ctrlKey && !e.metaKey && !e.shiftKey) void openCollection(connId, database, coll, engine);
          }}
          title={msg.db.sidebar.tablePreviewTitle(coll)}
          className={`flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 ${count === 0 ? "text-fg-dim opacity-60" : ""}`}
        >
          <Table2 size={13} className="shrink-0 text-fg-dim" />
          <span className="truncate">{coll}</span>
          <RowCount count={count} />
        </div>
      </div>
      {open &&
        (isLoading ? (
          <div style={{ paddingLeft: 48 }} className="py-0.5 text-xs text-fg-dim">
            …
          </div>
        ) : meta ? (
          <>
            <MetaSection
              pad={46}
              icon={<Columns3 size={12} className="shrink-0 text-fg-dim" />}
              label="Columns"
              count={meta.columns.length}
            >
              {meta.columns.map((c) => (
                <MetaRow key={c.name} pad={66} title={`${c.name} ${c.typeName}`}>
                  {c.pk && <KeyRound size={11} className="shrink-0 text-mod" />}
                  <span className={c.pk ? "text-fg" : ""}>{c.name}</span>
                  <span className="text-fg-dim">{c.typeName}</span>
                  {!c.nullable && (
                    <span className="text-[10px] text-fg-dim">NOT NULL</span>
                  )}
                </MetaRow>
              ))}
            </MetaSection>
            <MetaSection
              pad={46}
              icon={<KeyRound size={12} className="shrink-0 text-fg-dim" />}
              label="Keys"
              count={meta.keys.length}
            >
              {meta.keys.length === 0 ? (
                <MetaRow pad={66}>
                  <span className="text-fg-dim">{msg.db.sidebar.none}</span>
                </MetaRow>
              ) : (
                meta.keys.map((k) => (
                  <MetaRow key={k.name} pad={66} title={k.name}>
                    <span className="text-mod">
                      {k.kind === "PRIMARY KEY"
                        ? "PK"
                        : k.kind === "FOREIGN KEY"
                          ? "FK"
                          : "UQ"}
                    </span>
                    <span>{k.columns.join(", ")}</span>
                    {k.references && (
                      <span className="text-fg-dim">→ {k.references}</span>
                    )}
                  </MetaRow>
                ))
              )}
            </MetaSection>
            <MetaSection
              pad={46}
              icon={<ListTree size={12} className="shrink-0 text-fg-dim" />}
              label="Indexes"
              count={meta.indexes.length}
            >
              {meta.indexes.length === 0 ? (
                <MetaRow pad={66}>
                  <span className="text-fg-dim">{msg.db.sidebar.none}</span>
                </MetaRow>
              ) : (
                meta.indexes.map((i) => (
                  <button
                    key={i.name}
                    type="button"
                    onClick={() => setIndexProps(i)}
                    style={{ paddingLeft: 66 }}
                    title={indexTooltip(msg.db.indexProps, i)}
                    className="flex min-w-full items-center gap-1.5 whitespace-nowrap py-0.5 pr-2 text-left text-[12px] hover:bg-raised"
                  >
                    <IndexIcon index={i} />
                    <span className={i.disabled ? "text-fg-dim line-through" : ""}>{i.name}</span>
                    <span className="text-[11px] text-fg-dim">({indexSummary(msg.db.indexProps, i)})</span>
                  </button>
                ))
              )}
            </MetaSection>
            <MetaSection
              pad={46}
              icon={<ShieldCheck size={12} className="shrink-0 text-fg-dim" />}
              label="Constraints"
              count={meta.constraints.length}
            >
              {meta.constraints.length === 0 ? (
                <MetaRow pad={66}>
                  <span className="text-fg-dim">{msg.db.sidebar.none}</span>
                </MetaRow>
              ) : (
                meta.constraints.map((c) => (
                  <MetaRow
                    key={c.name}
                    pad={66}
                    title={`${c.name}: ${c.definition}`}
                  >
                    <span className="text-mod">
                      {c.kind === "DEFAULT" ? "DF" : "CK"}
                    </span>
                    {c.column && <span>{c.column}</span>}
                    <span className="truncate text-fg-dim">{c.definition}</span>
                  </MetaRow>
                ))
              )}
            </MetaSection>
            <MetaSection
              pad={46}
              icon={<Zap size={12} className="shrink-0 text-fg-dim" />}
              label="Triggers"
              count={meta.triggers.length}
            >
              {meta.triggers.length === 0 ? (
                <MetaRow pad={66}>
                  <span className="text-fg-dim">{msg.db.sidebar.none}</span>
                </MetaRow>
              ) : (
                meta.triggers.map((t) => (
                  <MetaRow key={t.name} pad={66} title={t.name}>
                    <span className={t.disabled ? "text-fg-dim line-through" : ""}>
                      {t.name}
                    </span>
                    <span className="text-[10px] text-fg-dim">{t.events}</span>
                  </MetaRow>
                ))
              )}
            </MetaSection>
          </>
        ) : null)}
      {indexProps && meta && (
        <IndexPropertiesDialog
          connId={connId}
          database={database}
          engine={engine}
          table={coll}
          index={indexProps}
          meta={meta}
          onClose={() => setIndexProps(null)}
        />
      )}
    </>
  );
}

function CollNode({
  connId,
  database,
  coll,
  engine,
  pick,
  count,
}: {
  connId: string;
  database: string;
  coll: string;
  engine: DbEngine;
  pick: TablePick;
  count: number | undefined;
}) {
  const openCollection = useDb((s) => s.openCollection);
  // SQL 엔진은 테이블을 펼쳐 컬럼/키/인덱스 표시. Mongo 컬렉션·Redis 키는 단순 리프(클릭=미리보기).
  if (isSqlEngine(engine)) {
    return (
      <SqlTableNode
        connId={connId}
        database={database}
        coll={coll}
        engine={engine}
        pick={pick}
        count={count}
      />
    );
  }
  return (
    <div
      onClick={() => void openCollection(connId, database, coll, engine)}
      style={{ paddingLeft: 42 }}
      title={coll}
      className={`flex cursor-pointer items-center gap-1.5 whitespace-nowrap py-0.5 pr-2 hover:bg-raised ${count === 0 ? "text-fg-dim opacity-60" : ""}`}
    >
      <Table2 size={13} className="shrink-0 text-fg-dim" />
      <span className="truncate">{coll}</span>
      <RowCount count={count} />
    </div>
  );
}

function DatabaseNode({
  connId,
  connName,
  database,
  engine,
}: {
  connId: string;
  connName: string;
  database: string;
  engine: DbEngine;
}) {
  const msg = useMessages();
  const expanded = useDb((s) => s.expandedDbs.includes(dbKey(connId, database)));
  const toggleDb = useDb((s) => s.toggleDb);
  const { data: tables, isLoading } = useDbTables(connId, database, expanded);
  const { data: counts } = useDbTableCounts(connId, database, expanded);
  const dropTables = useDropDbTables(connId, database);
  const [sel, setSel] = useState<Set<string>>(() => new Set());
  const anchor = useRef<string | null>(null);
  // tables = 테이블 우클릭(삭제), db = DB 행 우클릭(ERD 보기·추가)
  const [menu, setMenu] = useState<{ x: number; y: number; kind: "tables" | "db" } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);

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

  const pickOf = (coll: string): TablePick => ({
    selected: sel.has(coll),
    onPick: (e) => {
      const list = tables ?? [];
      if (e.shiftKey && anchor.current && list.includes(anchor.current)) {
        const [a, b] = [list.indexOf(anchor.current), list.indexOf(coll)].sort((x, y) => x - y);
        setSel(new Set(list.slice(a, b + 1)));
        return;
      }
      anchor.current = coll;
      if (e.ctrlKey || e.metaKey) {
        setSel((prev) => {
          const next = new Set(prev);
          if (!next.delete(coll)) next.add(coll);
          return next;
        });
      } else setSel(new Set([coll]));
    },
    onMenu: (e) => {
      e.preventDefault();
      // 선택 밖을 우클릭하면 그 하나만 — 탐색기와 같은 규칙.
      if (!sel.has(coll)) {
        anchor.current = coll;
        setSel(new Set([coll]));
      }
      setMenu({ x: e.clientX, y: e.clientY, kind: "tables" });
    },
  });

  const openErd = (mode: "view" | "add") => {
    setMenu(null);
    void useErd.getState().openFromDb({ id: connId, name: connName }, database, mode);
  };

  const confirmDrop = () => {
    setMenu(null);
    // 목록 순서로 — 사라진 테이블(다른 곳에서 지움)은 뺀다.
    const targets = (tables ?? []).filter((t) => sel.has(t));
    if (!targets.length) return;
    const t = msg.db.sidebar;
    useUi.getState().askConfirm({
      title: t.dropTablesTitle(targets.length),
      message: t.dropTablesMessage,
      detail: [database, ...targets.map((x) => `  ${x}`)].join("\n"),
      confirmLabel: t.dropTablesConfirm,
      danger: true,
      onConfirm: () => dropTables.mutate(targets, { onSuccess: () => setSel(new Set()) }),
    });
  };

  return (
    <>
      <div
        onClick={() => toggleDb(connId, database, engine)}
        // ERD 는 테이블·FK 가 있는 SQL 엔진만 — Mongo·Redis 는 메뉴 자체를 띄우지 않는다.
        onContextMenu={
          isSqlEngine(engine)
            ? (e) => {
                e.preventDefault();
                setMenu({ x: e.clientX, y: e.clientY, kind: "db" });
              }
            : undefined
        }
        style={{ paddingLeft: 24 }}
        className="flex cursor-pointer items-center gap-1 whitespace-nowrap py-0.5 pr-2 hover:bg-raised"
      >
        {expanded ? (
          <ChevronDown size={13} className="shrink-0 text-fg-dim" />
        ) : (
          <ChevronRight size={13} className="shrink-0 text-fg-dim" />
        )}
        <Database size={12} className="shrink-0 text-fg-dim" />
        <span>{database}</span>
      </div>
      {expanded &&
        (isLoading ? (
          <div style={{ paddingLeft: 42 }} className="py-0.5 text-xs text-fg-dim">
            …
          </div>
        ) : (
          tables?.map((t) => (
            <CollNode
              key={t}
              connId={connId}
              database={database}
              coll={t}
              engine={engine}
              pick={pickOf(t)}
              count={counts?.[t]}
            />
          ))
        ))}
      {menu && (
        <div
          ref={menuRef}
          style={{ left: Math.min(menu.x, window.innerWidth - 220), top: Math.min(menu.y, window.innerHeight - (menu.kind === "db" ? 76 : 48)) }}
          className="fixed z-50 min-w-[180px] rounded border border-edge bg-panel py-1 text-[12px] shadow-lg"
        >
          {menu.kind === "db" ? (
            <>
              <MenuItem icon={<Workflow size={13} />} label={msg.erd.entry.dbMenuView} onClick={() => openErd("view")} />
              <MenuItem icon={<Plus size={13} />} label={msg.erd.entry.dbMenuAdd} onClick={() => openErd("add")} />
            </>
          ) : (
            <MenuItem
              icon={<Trash2 size={13} />}
              label={msg.db.sidebar.dropTables(sel.size)}
              danger
              onClick={confirmDrop}
            />
          )}
        </div>
      )}
      {expanded && isSqlEngine(engine) && (
        <ProceduresGroup connId={connId} database={database} />
      )}
    </>
  );
}

/** 저장 프로시저 그룹 — 펼치면 목록, 클릭하면 EXEC 템플릿 생성. */
function ProceduresGroup({
  connId,
  database,
}: {
  connId: string;
  database: string;
}) {
  const msg = useMessages();
  const [open, setOpen] = useState(false);
  const { data: procs, isLoading } = useDbProcedures(connId, database, open);
  const openProc = useDb((s) => s.openProc);
  return (
    <>
      <div
        onClick={() => setOpen((o) => !o)}
        style={{ paddingLeft: 28 }}
        className="flex cursor-pointer items-center gap-1 whitespace-nowrap py-0.5 pr-2 text-fg-dim hover:bg-raised"
      >
        {open ? (
          <ChevronDown size={12} className="shrink-0" />
        ) : (
          <ChevronRight size={12} className="shrink-0" />
        )}
        <Cog size={12} className="shrink-0" />
        <span>
          {procs
            ? msg.db.sidebar.proceduresWithCount(procs.length)
            : msg.db.sidebar.procedures}
        </span>
      </div>
      {open &&
        (isLoading ? (
          <div style={{ paddingLeft: 46 }} className="py-0.5 text-xs text-fg-dim">
            …
          </div>
        ) : procs && procs.length === 0 ? (
          <div style={{ paddingLeft: 46 }} className="py-0.5 text-xs text-fg-dim">
            {msg.db.sidebar.none}
          </div>
        ) : (
          procs?.map((p) => (
            <div
              key={p}
              onClick={() => void openProc(connId, database, p)}
              style={{ paddingLeft: 46 }}
              title={msg.db.sidebar.procExecTitle(p)}
              className="flex cursor-pointer items-center gap-1.5 whitespace-nowrap py-0.5 pr-2 hover:bg-raised"
            >
              <Cog size={13} className="shrink-0 text-fg-dim" />
              <span className="truncate">{p}</span>
            </div>
          ))
        ))}
    </>
  );
}

function ConnNode({ conn }: { conn: DbConnection }) {
  const msg = useMessages();
  const expanded = useDb((s) => s.expandedConns.includes(conn.id));
  const connecting = useDb((s) => s.connectingIds.includes(conn.id));
  const connected = useDb((s) => s.connectedIds.includes(conn.id));
  const toggleConn = useDb((s) => s.toggleConn);
  const openDialog = useDb((s) => s.openDialog);
  const disconnect = useDb((s) => s.disconnect);
  const { data: databases, isLoading } = useDbDatabases(
    conn.id,
    expanded && connected,
  );

  return (
    <>
      <div
        onClick={() => void toggleConn(conn.id, conn.engine)}
        title={`${conn.host}:${conn.port}`}
        className="group flex cursor-pointer items-center gap-1.5 whitespace-nowrap px-2 py-1 hover:bg-raised"
      >
        {expanded ? (
          <ChevronDown size={13} className="shrink-0 text-fg-dim" />
        ) : (
          <ChevronRight size={13} className="shrink-0 text-fg-dim" />
        )}
        <EngineIcon engine={conn.engine} />
        <span className="font-medium">{conn.name}</span>
        {connecting && <Loader2 size={12} className="animate-spin text-fg-dim" />}
        {connected && !connecting && (
          <span className="h-1.5 w-1.5 rounded-full bg-ok" title={msg.db.sidebar.connected} />
        )}
        <div className="ml-auto flex items-center opacity-0 group-hover:opacity-100">
          {connected && (
            <button
              onClick={(e) => {
                e.stopPropagation();
                void disconnect(conn.id);
              }}
              title={msg.db.sidebar.disconnect}
              className="rounded p-0.5 text-fg-dim hover:bg-edge hover:text-fg"
            >
              <Unplug size={12} />
            </button>
          )}
          <button
            onClick={(e) => {
              e.stopPropagation();
              openDialog(conn);
            }}
            title={msg.db.sidebar.editConnection}
            className="rounded p-0.5 text-fg-dim hover:bg-edge hover:text-fg"
          >
            <Pencil size={12} />
          </button>
        </div>
      </div>
      {expanded &&
        connected &&
        (isLoading ? (
          <div style={{ paddingLeft: 24 }} className="py-0.5 text-xs text-fg-dim">
            {msg.db.sidebar.loadingDatabases}
          </div>
        ) : (
          databases?.map((db) => (
            <DatabaseNode
              key={db}
              connId={conn.id}
              connName={conn.name}
              database={db}
              engine={conn.engine}
            />
          ))
        ))}
    </>
  );
}

export function DbSidebar() {
  const msg = useMessages();
  const { data: connections } = useDbConnections();
  const openDialog = useDb((s) => s.openDialog);
  const { width, startResize } = usePanelWidth("gp:db-sidebar-width", 260, 180, 480);

  return (
    <aside
      style={{ width }}
      className="relative flex h-full shrink-0 flex-col border-r border-edge bg-panel"
    >
      <div className="flex items-center justify-between px-3 pb-1 pt-3">
        <span className="text-[11px] font-semibold tracking-widest text-fg-dim">
          CONNECTIONS
        </span>
        <button
          onClick={() => openDialog("new")}
          title={msg.db.sidebar.addConnection}
          className="rounded p-0.5 text-fg-dim hover:bg-raised hover:text-fg"
        >
          <Plus size={14} />
        </button>
      </div>

      <div className="min-h-0 flex-1 overflow-auto text-[13px]">
        {connections?.map((c) => <ConnNode key={c.id} conn={c} />)}
        {connections && connections.length === 0 && (
          <div className="px-3 py-4 text-xs leading-5 text-fg-dim">
            {msg.db.sidebar.emptyLine1}
            <br />
            {msg.db.sidebar.emptyLine2}
          </div>
        )}
      </div>

      <ResizeHandle onMouseDown={startResize} />
    </aside>
  );
}
