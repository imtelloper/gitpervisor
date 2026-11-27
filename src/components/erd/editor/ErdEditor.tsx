// ERD 편집기 진입점 — nexus EditorRoot 이식. 프로젝트 하나를 한 번 읽고, 낙관적 갱신 + 엔티티 IPC + 되돌리기 명령.
// 접점(props)은 DOCS/erd-design.md §8.2 — shell(ErdWorkspace)이 부른다. 바꾸면 그 문서의 "계약 변경 기록"에 남긴다.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ReactFlowProvider } from "@xyflow/react";
import { errorMessage, ipc } from "../../../lib/ipc";
import { computeLayout, type ErdTablePosition } from "../../../lib/erd/autoLayout";
import { computeAutoColors } from "../../../lib/erd/colors";
import { DEFAULT_RELATION_PRESET, RELATION_PRESETS } from "../../../lib/erd/presets";
import type {
  ErdColumn,
  ErdColumnCreate,
  ErdColumnOrder,
  ErdColumnPatch,
  ErdMemo,
  ErdMemoCreate,
  ErdMemoPatch,
  ErdProject,
  ErdProjectFull,
  ErdProjectPatch,
  ErdRelation,
  ErdRelationCreate,
  ErdRelationPatch,
  ErdTable,
  ErdTableCreate,
  ErdTablePatch,
  ErdViewMode,
} from "../../../lib/erd-types";
import { useUi, type ConfirmRequest } from "../../../stores/ui";
import { currentMessages, useMessages } from "../../../i18n/ui-language";
import EditorTopBar, { type SaveStatus } from "./EditorTopBar";
import EditorCanvas, { type DraggedNode } from "./EditorCanvas";
import EditorLeftToolbar from "./EditorLeftToolbar";
import ColumnEditor from "./ColumnEditor";
import SettingsModal from "./SettingsModal";
import ExportModal from "./ExportModal";
import EdgePopover from "./EdgePopover";
import { EditorProvider, type EditorDisplay } from "./EditorContext";
import { EditorToolProvider, type ToolMode } from "./EditorToolContext";
// React Flow 기본 CSS 를 먼저, 덮는 erd-editor.css 를 뒤에 — 이 lazy 청크에만 실린다(pdf.css 와 같은 방식).
import "@xyflow/react/dist/style.css";
import "./erd-editor.css";

export interface ErdEditorProps {
  projectId: string;
  /** "← ERD 목록" */
  onBack: () => void;
  /** 주어졌고 project.source 가 있을 때만 상단바에 "스키마 다시 읽기"를 보인다. 누르면 부른다 —
   *  shell 이 병합을 끝내면 key 를 바꿔 편집기를 다시 마운트한다(편집기는 다시 읽기를 직접 하지 않는다). */
  onResyncSchema?: () => void;
  /** 다시 읽기 진행 중 — 그 버튼 비활성·스피너 */
  resyncing?: boolean;
}

type HistoryCommand = { redo: () => void; undo: () => void };

/** 저장 실패 표식 — trackSave 는 실패를 상태·토스트로 알리고 던지지 않는다(호출부는 이 값이면 멈춘다). */
const FAILED = Symbol("erd-save-failed");
type Failed = typeof FAILED;

const toMap = <T extends { id: string }>(arr: T[]): Record<string, T> => Object.fromEntries(arr.map((x) => [x.id, x]));

const without = <T,>(rec: Record<string, T>, id: string): Record<string, T> => {
  const next = { ...rec };
  delete next[id];
  return next;
};

/** patch 의 키마다 이전 값을 모은다 — 되돌리기 명령의 역패치. */
function previousValues<P extends object>(prev: Required<P>, patch: P): P {
  const out: Partial<P> = {};
  // Object.keys 는 string[] 을 돌려준다 — patch 자신의 키라 keyof P 로 좁혀도 안전하다.
  for (const k of Object.keys(patch) as (keyof P)[]) out[k] = prev[k];
  // Patch 타입은 전부 선택 필드(Partial)라 Partial<P> 와 같다.
  return out as P;
}

const isPositionOnly = (patch: object) => {
  const keys = Object.keys(patch);
  return keys.length > 0 && keys.every((k) => k === "posX" || k === "posY");
};

const memoSnapshot = (m: ErdMemo): ErdMemoCreate => ({
  content: m.content,
  color: m.color,
  posX: m.posX,
  posY: m.posY,
  width: m.width,
  height: m.height,
});

function confirmAsync(req: Omit<ConfirmRequest, "onConfirm" | "onCancel">): Promise<boolean> {
  return new Promise((resolve) =>
    useUi.getState().askConfirm({ ...req, danger: true, onConfirm: () => resolve(true), onCancel: () => resolve(false) }),
  );
}

const isTypingTarget = (t: EventTarget | null) =>
  t instanceof HTMLElement && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable);

export default function ErdEditor({ projectId, onBack, onResyncSchema, resyncing }: ErdEditorProps) {
  const msg = useMessages().erdEditor;
  const rootRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLDivElement>(null);

  const [project, setProject] = useState<ErdProject | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [tables, setTables] = useState<Record<string, ErdTable>>({});
  const [tableOrder, setTableOrder] = useState<string[]>([]);
  const [relations, setRelations] = useState<Record<string, ErdRelation>>({});
  const [memos, setMemos] = useState<Record<string, ErdMemo>>({});
  const [memoOrder, setMemoOrder] = useState<string[]>([]);
  const [saveStatus, setSaveStatus] = useState<SaveStatus>("idle");
  const [editingColumn, setEditingColumn] = useState<{ tableId: string; columnId: string | null } | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [selectedEdge, setSelectedEdge] = useState<{ id: string; x: number; y: number } | null>(null);
  const [tool, setTool] = useState<ToolMode>("select");
  const [activePresetId, setActivePresetId] = useState<string>(DEFAULT_RELATION_PRESET.id);
  const [relationPick, setRelationPick] = useState<{ tableId: string } | null>(null);
  // UI 전용 토글(저장되지 않음). 기본 켜짐.
  const [showRelationInfo, setShowRelationInfo] = useState(true);
  // 자동 정렬 등 일괄 재배치 후 캔버스를 화면에 맞추도록 EditorCanvas 에 보내는 신호.
  const [fitSignal, setFitSignal] = useState(0);

  // ── 초기 로드: erdProjectGet 1회 ──
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setLoadError(null);
    ipc
      .erdProjectGet(projectId)
      .then((full) => {
        if (cancelled) return;
        const { tables: ts, relations: rs, memos: ms, ...proj } = full;
        setProject(proj);
        setTables(toMap(ts));
        setTableOrder(ts.map((t) => t.id));
        setRelations(toMap(rs));
        setMemos(toMap(ms));
        setMemoOrder(ms.map((m) => m.id));
      })
      .catch((e: unknown) => {
        if (!cancelled) setLoadError(currentMessages().erdEditor.editor.loadFailed(errorMessage(e)));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [projectId]);

  // 편집기가 지금 화면에 있고 포커스가 다른 화면(터미널 등)에 있지 않은가 — 모아보기 ERD 탭이 뒤로 가 invisible 이어도
  // 마운트는 남으므로 전역 키(되돌리기·Delete·Esc·V)는 이 판정을 통과할 때만 처리한다.
  const isActive = useCallback(() => {
    const root = rootRef.current;
    if (!root || !root.checkVisibility({ visibilityProperty: true })) return false;
    const a = document.activeElement;
    return a === null || a === document.body || root.contains(a);
  }, []);

  // ── 되돌리기/다시 실행 ── 스택은 ref 에 둔다: 명령이 IPC 를 부르므로 setState 업데이터 안에서 실행하면
  // StrictMode 의 이중 호출로 두 번 저장된다.
  const undoStackRef = useRef<HistoryCommand[]>([]);
  const redoStackRef = useRef<HistoryCommand[]>([]);
  const [, setHistoryTick] = useState(0);

  const pushHistory = useCallback((cmd: HistoryCommand) => {
    undoStackRef.current = [...undoStackRef.current, cmd].slice(-100);
    redoStackRef.current = [];
    setHistoryTick((n) => n + 1);
  }, []);

  const undo = useCallback(() => {
    const cmd = undoStackRef.current.pop();
    if (!cmd) return;
    cmd.undo();
    redoStackRef.current.push(cmd);
    setHistoryTick((n) => n + 1);
  }, []);

  const redo = useCallback(() => {
    const cmd = redoStackRef.current.pop();
    if (!cmd) return;
    cmd.redo();
    undoStackRef.current.push(cmd);
    setHistoryTick((n) => n + 1);
  }, []);

  const canUndo = undoStackRef.current.length > 0;
  const canRedo = redoStackRef.current.length > 0;

  // 전역 Ctrl/Cmd+Z · Ctrl+Y · Ctrl+Shift+Z · V(선택 도구) — 입력 필드에 타이핑 중일 때는 제외.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isTypingTarget(e.target) || !isActive()) return;
      const key = e.key.toLowerCase();
      if (!(e.metaKey || e.ctrlKey)) {
        if (key === "v" && !e.altKey && !e.shiftKey) setTool("select");
        return;
      }
      if (key === "z" && !e.shiftKey) {
        e.preventDefault();
        undo();
      } else if ((key === "z" && e.shiftKey) || key === "y") {
        e.preventDefault();
        redo();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [undo, redo, isActive]);

  const pendingSavesRef = useRef(0);
  const reportSaveError = useCallback((e: unknown) => {
    setSaveStatus("error");
    useUi.getState().pushToast("error", currentMessages().erdEditor.editor.saveFailedToast(errorMessage(e)));
  }, []);

  const trackSave = useCallback(
    async <T,>(p: Promise<T>): Promise<T | Failed> => {
      pendingSavesRef.current += 1;
      setSaveStatus("saving");
      try {
        const result = await p;
        pendingSavesRef.current -= 1;
        if (pendingSavesRef.current === 0) setSaveStatus("saved");
        return result;
      } catch (e) {
        pendingSavesRef.current -= 1;
        reportSaveError(e);
        return FAILED;
      }
    },
    [reportSaveError],
  );

  const tablesList = useMemo(() => tableOrder.flatMap((id) => (tables[id] ? [tables[id]] : [])), [tableOrder, tables]);
  const relationsList = useMemo(() => Object.values(relations), [relations]);
  const memosList = useMemo(() => memoOrder.flatMap((id) => (memos[id] ? [memos[id]] : [])), [memoOrder, memos]);

  // FK 컬럼 표시: nexus 관례대로 관계의 FROM 쪽을 FK 보유자로 본다(DB·DDL 가져오기가 그렇게 만든다).
  const fkColumnIds = useMemo(() => new Set(Object.values(relations).map((r) => r.fromColumnId)), [relations]);

  const toolState = useMemo(() => ({ tool, setTool, activePresetId, setActivePresetId }), [tool, activePresetId]);
  const activePreset = useMemo(
    () => RELATION_PRESETS.find((p) => p.id === activePresetId) ?? DEFAULT_RELATION_PRESET,
    [activePresetId],
  );

  const display: EditorDisplay = useMemo(
    () => ({
      viewMode: project?.viewMode ?? "BOTH",
      displayDomain: project?.displayDomain ?? false,
      displayType: project?.displayType ?? true,
      displayNull: project?.displayNull ?? false,
      displayDefault: project?.displayDefault ?? false,
      displayComment: project?.displayComment ?? false,
      showRelationInfo,
    }),
    [project, showRelationInfo],
  );

  const patchTableLocal = useCallback((tableId: string, fn: (t: ErdTable) => ErdTable) => {
    setTables((prev) => (prev[tableId] ? { ...prev, [tableId]: fn(prev[tableId]) } : prev));
  }, []);
  const appendColumnLocal = useCallback(
    (tableId: string, col: ErdColumn) => patchTableLocal(tableId, (t) => ({ ...t, columns: [...t.columns, col] })),
    [patchTableLocal],
  );
  const removeColumnLocal = useCallback(
    (tableId: string, columnId: string) =>
      patchTableLocal(tableId, (t) => ({ ...t, columns: t.columns.filter((c) => c.id !== columnId) })),
    [patchTableLocal],
  );

  // ── 테이블 ──
  const addTable = useCallback(
    async (at?: { posX: number; posY: number }) => {
      const created = await trackSave(ipc.erdTableCreate(projectId, at ?? {}));
      if (created === FAILED) return;
      setTables((prev) => ({ ...prev, [created.id]: created }));
      setTableOrder((prev) => [...prev, created.id]);
      // redo 때마다 백엔드가 새 id 를 발급하므로 currentId 가 바뀐다.
      let currentId = created.id;
      const snapshot: ErdTableCreate = { name: created.name, posX: created.posX, posY: created.posY, color: created.color };
      pushHistory({
        redo: () => {
          void trackSave(ipc.erdTableCreate(projectId, snapshot)).then((t) => {
            if (t === FAILED) return;
            currentId = t.id;
            setTables((prev) => ({ ...prev, [t.id]: t }));
            setTableOrder((prev) => [...prev, t.id]);
          });
        },
        undo: () => {
          const id = currentId;
          void trackSave(ipc.erdTableDelete(projectId, id));
          setTables((prev) => without(prev, id));
          setTableOrder((prev) => prev.filter((x) => x !== id));
        },
      });
    },
    [projectId, trackSave, pushHistory],
  );

  const updateTable = useCallback(
    async (tableId: string, patch: ErdTablePatch, { persist = true } = {}) => {
      const prevTable = tables[tableId];
      patchTableLocal(tableId, (t) => ({ ...t, ...patch }));
      if (!persist) return;
      if ((await trackSave(ipc.erdTableUpdate(projectId, tableId, patch))) === FAILED) return;
      // 위치만 바뀐 것은 드래그 start/stop 이 되돌리기로 묶는다 — 여기서는 이름·색·주석만.
      if (isPositionOnly(patch) || !prevTable) return;
      const oldPatch = previousValues<ErdTablePatch>(prevTable, patch);
      const apply = (p: ErdTablePatch) => {
        patchTableLocal(tableId, (t) => ({ ...t, ...p }));
        void trackSave(ipc.erdTableUpdate(projectId, tableId, p));
      };
      pushHistory({ redo: () => apply(patch), undo: () => apply(oldPatch) });
    },
    [projectId, tables, trackSave, pushHistory, patchTableLocal],
  );

  const changeTableColor = useCallback((tableId: string, color: string | null) => void updateTable(tableId, { color }), [updateTable]);
  const renameTable = useCallback((tableId: string, name: string) => void updateTable(tableId, { name }), [updateTable]);

  // 확인은 한 번만 — Delete 키·일괄 툴바·노드 툴바가 모두 이 길로 온다. 테이블 삭제는 되돌리기가 없다(nexus 와 같다).
  const deleteTables = useCallback(
    async (tableIds: string[]) => {
      if (tableIds.length === 0) return;
      const m = currentMessages().erdEditor.editor;
      const ok = await confirmAsync({
        title: m.deleteTableTitle,
        message: tableIds.length === 1 ? m.deleteTable(tables[tableIds[0]]?.name ?? "") : m.deleteTables(tableIds.length),
        confirmLabel: m.deleteConfirm,
      });
      if (!ok) return;
      for (const tableId of tableIds) {
        if ((await trackSave(ipc.erdTableDelete(projectId, tableId))) === FAILED) continue;
        setTables((prev) => without(prev, tableId));
        setTableOrder((prev) => prev.filter((id) => id !== tableId));
        setRelations((prev) => toMap(Object.values(prev).filter((r) => r.fromTableId !== tableId && r.toTableId !== tableId)));
      }
    },
    [projectId, tables, trackSave],
  );

  // ── 컬럼 ──
  const addColumn = useCallback(
    async (tableId: string) => {
      const created = await trackSave(ipc.erdColumnCreate(projectId, tableId, {}));
      if (created === FAILED) return;
      appendColumnLocal(tableId, created);
      let currentId = created.id;
      const snapshot: ErdColumnCreate = {
        name: created.name,
        type: created.type,
        domain: created.domain,
        isPrimaryKey: created.isPrimaryKey,
        isNullable: created.isNullable,
        defaultValue: created.defaultValue,
        comment: created.comment,
      };
      pushHistory({
        redo: () => {
          void trackSave(ipc.erdColumnCreate(projectId, tableId, snapshot)).then((c) => {
            if (c === FAILED) return;
            currentId = c.id;
            appendColumnLocal(tableId, c);
          });
        },
        undo: () => {
          const id = currentId;
          void trackSave(ipc.erdColumnDelete(projectId, id));
          removeColumnLocal(tableId, id);
        },
      });
    },
    [projectId, trackSave, pushHistory, appendColumnLocal, removeColumnLocal],
  );

  const updateColumn = useCallback(
    async (tableId: string, columnId: string, patch: ErdColumnPatch) => {
      const prevCol = tables[tableId]?.columns.find((c) => c.id === columnId);
      const applyLocal = (p: ErdColumnPatch) =>
        patchTableLocal(tableId, (t) => ({ ...t, columns: t.columns.map((c) => (c.id === columnId ? { ...c, ...p } : c)) }));
      applyLocal(patch);
      if ((await trackSave(ipc.erdColumnUpdate(projectId, columnId, patch))) === FAILED || !prevCol) return;
      const oldPatch = previousValues<ErdColumnPatch>(prevCol, patch);
      const apply = (p: ErdColumnPatch) => {
        applyLocal(p);
        void trackSave(ipc.erdColumnUpdate(projectId, columnId, p));
      };
      pushHistory({ redo: () => apply(patch), undo: () => apply(oldPatch) });
    },
    [projectId, tables, trackSave, pushHistory, patchTableLocal],
  );

  const deleteColumn = useCallback(
    async (tableId: string, columnId: string) => {
      const snap = tables[tableId]?.columns.find((c) => c.id === columnId);
      const m = currentMessages().erdEditor.editor;
      if (!(await confirmAsync({ title: m.deleteColumnTitle, message: m.deleteColumn, confirmLabel: m.deleteConfirm }))) return;
      if ((await trackSave(ipc.erdColumnDelete(projectId, columnId))) === FAILED) return;
      removeColumnLocal(tableId, columnId);
      setRelations((prev) => toMap(Object.values(prev).filter((r) => r.fromColumnId !== columnId && r.toColumnId !== columnId)));
      if (!snap) return;
      let currentId = columnId;
      const colSnapshot: ErdColumnCreate = {
        name: snap.name,
        type: snap.type,
        domain: snap.domain,
        isPrimaryKey: snap.isPrimaryKey,
        isNullable: snap.isNullable,
        defaultValue: snap.defaultValue,
        comment: snap.comment,
      };
      pushHistory({
        undo: () => {
          void trackSave(ipc.erdColumnCreate(projectId, tableId, colSnapshot)).then((c) => {
            if (c === FAILED) return;
            currentId = c.id;
            appendColumnLocal(tableId, c);
          });
        },
        redo: () => {
          const id = currentId;
          void trackSave(ipc.erdColumnDelete(projectId, id));
          removeColumnLocal(tableId, id);
        },
      });
    },
    [projectId, tables, trackSave, pushHistory, appendColumnLocal, removeColumnLocal],
  );

  // 컬럼을 임의 위치로 이동(행 드래그 / ▲▼ 공통). 전체 순서를 그대로 보낸다 — 요청 1건이고 되돌리기에서도
  // "무엇이 바뀌었나"를 다시 계산할 필요가 없어 항상 옳다.
  const reorderColumn = useCallback(
    (tableId: string, columnId: string, toIndex: number) => {
      const table = tables[tableId];
      if (!table) return;
      const before = table.columns;
      const fromIdx = before.findIndex((c) => c.id === columnId);
      if (fromIdx < 0 || toIndex < 0 || toIndex >= before.length || fromIdx === toIndex) return;

      const next = [...before];
      const [moved] = next.splice(fromIdx, 1);
      next.splice(toIndex, 0, moved);

      const apply = (cols: ErdColumn[]) => {
        const renumbered = cols.map((c, i) => ({ ...c, sortOrder: i }));
        patchTableLocal(tableId, (t) => ({ ...t, columns: renumbered }));
        const orders: ErdColumnOrder[] = renumbered.map((c, i) => ({ columnId: c.id, sortOrder: i }));
        void trackSave(ipc.erdColumnsReorder(projectId, tableId, orders));
      };

      apply(next);
      pushHistory({ redo: () => apply(next), undo: () => apply(before) });
    },
    [projectId, tables, trackSave, pushHistory, patchTableLocal],
  );

  const moveColumn = useCallback(
    (tableId: string, columnId: string, direction: -1 | 1) => {
      const idx = tables[tableId]?.columns.findIndex((c) => c.id === columnId) ?? -1;
      if (idx >= 0) reorderColumn(tableId, columnId, idx + direction);
    },
    [tables, reorderColumn],
  );

  // ── FK 컬럼 자동 정렬 ──
  // 타깃 테이블의 FK 컬럼들을 소스 테이블의 위치(Y) 순으로 정렬해 소스 순서와 FK 행 순서가 어긋나 생기는 "X자 교차"를
  // 막는다. 비-FK 컬럼은 상대 순서를 유지한 채 위로, FK 컬럼은 정렬된 순서로 아래로. 막 새 상태를 계산한 호출자
  // (드래그 종료 등)가 React 상태 갱신을 기다리지 않게 스냅샷을 받는다.
  const autoArrangeFKColumns = useCallback(
    (targetTableId: string, tablesSnap?: Record<string, ErdTable>, relationsSnap?: Record<string, ErdRelation>) => {
      const tSrc = tablesSnap ?? tables;
      const rSrc = relationsSnap ?? relations;
      const targetTable = tSrc[targetTableId];
      if (!targetTable) return;

      const pkIds = new Set(targetTable.columns.filter((c) => c.isPrimaryKey).map((c) => c.id));
      const fkSourceY = new Map<string, number>();
      for (const r of Object.values(rSrc)) {
        if (r.toTableId !== targetTableId) continue;
        // PK 컬럼은 옮기지 않는다 — DB·DDL 가져오기는 TO 쪽이 부모 PK 라, nexus 그대로면 복합 PK 를 참조받는
        // 부모 테이블을 여는 것만으로 PK 컬럼이 맨 아래로 밀려 저장된다.
        if (pkIds.has(r.toColumnId)) continue;
        const sourceTable = tSrc[r.fromTableId];
        if (!sourceTable) continue;
        // 같은 Y 의 두 소스가 안정적인 순서를 갖도록 X로 타이브레이크.
        fkSourceY.set(r.toColumnId, sourceTable.posY * 10000 + sourceTable.posX);
      }
      if (fkSourceY.size < 2) return;

      const fkCols = targetTable.columns.filter((c) => fkSourceY.has(c.id));
      const nonFkCols = targetTable.columns.filter((c) => !fkSourceY.has(c.id));
      const sortedFkCols = [...fkCols].sort((a, b) => (fkSourceY.get(a.id) ?? 0) - (fkSourceY.get(b.id) ?? 0));
      const newOrdered = [...nonFkCols, ...sortedFkCols];
      if (newOrdered.every((c, i) => c.id === targetTable.columns[i]?.id)) return;

      const renumbered = newOrdered.map((c, i) => ({ ...c, sortOrder: i }));
      patchTableLocal(targetTableId, (t) => ({ ...t, columns: renumbered }));

      // 순서가 실제로 바뀐 컬럼만 저장한다. 저장 상태 표시는 건드리지 않는다(nexus 와 같다) — 실패만 알린다.
      const changedOrders: ErdColumnOrder[] = [];
      renumbered.forEach((col, i) => {
        if (targetTable.columns.findIndex((c) => c.id === col.id) !== i) changedOrders.push({ columnId: col.id, sortOrder: i });
      });
      if (changedOrders.length > 0) ipc.erdColumnsReorder(projectId, targetTableId, changedOrders).catch(reportSaveError);
    },
    [projectId, tables, relations, patchTableLocal, reportSaveError],
  );

  // 테이블 T 를 옮기면 T 가 공급하는 모든 테이블의 FK 컬럼 순서가 바뀔 수 있다.
  const autoArrangeRecipientsOf = useCallback(
    (sourceTableId: string, tablesSnap?: Record<string, ErdTable>) => {
      const recipients = new Set<string>();
      for (const r of Object.values(relations)) if (r.fromTableId === sourceTableId) recipients.add(r.toTableId);
      recipients.forEach((tid) => autoArrangeFKColumns(tid, tablesSnap));
    },
    [relations, autoArrangeFKColumns],
  );

  // 마운트 시(그리고 FK 순서를 바꿀 만한 것이 바뀔 때마다) 들어오는 관계가 있는 모든 테이블을 정렬한다 — 드래그를
  // 기다리지 않고 렌더 직후 깨끗한 상태를 보장한다. autoArrangeFKColumns 의 "안 바뀜" 단락이 no-op 을 싸게 만든다.
  const arrangedSignatureRef = useRef("");
  useEffect(() => {
    if (loading) return;
    const sig = Object.values(relations)
      .map((r) => {
        const src = tables[r.fromTableId];
        return `${r.toTableId}:${r.fromTableId}:${src?.posY ?? 0}:${src?.posX ?? 0}`;
      })
      .sort()
      .join("|");
    if (sig === arrangedSignatureRef.current) return;
    arrangedSignatureRef.current = sig;
    const targets = new Set<string>();
    for (const r of Object.values(relations)) targets.add(r.toTableId);
    targets.forEach((tid) => autoArrangeFKColumns(tid));
  }, [tables, relations, loading, autoArrangeFKColumns]);

  // ── 관계 ──
  const createRelation = useCallback(
    async (input: ErdRelationCreate) => {
      const created = await trackSave(ipc.erdRelationCreate(projectId, input));
      if (created === FAILED) return;
      // 같은 관계를 돌려받은 경우(중복 생성)는 진짜 생성이 아니므로 되돌리기를 쌓지 않는다 — 쌓으면 사용자가
      // 만들지 않은 관계가 되돌리기로 지워진다.
      const existed = Boolean(relations[created.id]);
      setRelations((prev) => ({ ...prev, [created.id]: created }));
      // 새 FK 컬럼이 소스 테이블 Y 에 맞는 위치에 꽂히게 — 클로저는 생성 전 상태라 최신 관계 스냅샷을 넘긴다.
      autoArrangeFKColumns(created.toTableId, tables, { ...relations, [created.id]: created });
      if (existed) return;
      let currentId = created.id;
      pushHistory({
        redo: () => {
          void trackSave(ipc.erdRelationCreate(projectId, input)).then((r) => {
            if (r === FAILED) return;
            currentId = r.id;
            setRelations((prev) => ({ ...prev, [r.id]: r }));
          });
        },
        undo: () => {
          const id = currentId;
          void trackSave(ipc.erdRelationDelete(projectId, id));
          setRelations((prev) => without(prev, id));
        },
      });
    },
    [projectId, trackSave, pushHistory, tables, relations, autoArrangeFKColumns],
  );

  const deleteRelation = useCallback(
    async (relationId: string) => {
      const snap = relations[relationId];
      if ((await trackSave(ipc.erdRelationDelete(projectId, relationId))) === FAILED) return;
      setRelations((prev) => without(prev, relationId));
      if (!snap) return;
      let currentId = relationId;
      const input: ErdRelationCreate = {
        fromTableId: snap.fromTableId,
        fromColumnId: snap.fromColumnId,
        toTableId: snap.toTableId,
        toColumnId: snap.toColumnId,
        fromCount: snap.fromCount,
        fromOptional: snap.fromOptional,
        toCount: snap.toCount,
        toOptional: snap.toOptional,
        identifying: snap.identifying,
        label: snap.label,
      };
      pushHistory({
        undo: () => {
          void trackSave(ipc.erdRelationCreate(projectId, input)).then((r) => {
            if (r === FAILED) return;
            currentId = r.id;
            setRelations((prev) => ({ ...prev, [r.id]: r }));
          });
        },
        redo: () => {
          const id = currentId;
          void trackSave(ipc.erdRelationDelete(projectId, id));
          setRelations((prev) => without(prev, id));
        },
      });
    },
    [projectId, relations, trackSave, pushHistory],
  );

  const updateRelation = useCallback(
    async (relationId: string, patch: ErdRelationPatch) => {
      const prevRel = relations[relationId];
      const applyLocal = (p: ErdRelationPatch) =>
        setRelations((prev) => (prev[relationId] ? { ...prev, [relationId]: { ...prev[relationId], ...p } } : prev));
      applyLocal(patch);
      if ((await trackSave(ipc.erdRelationUpdate(projectId, relationId, patch))) === FAILED || !prevRel) return;
      const oldPatch = previousValues<ErdRelationPatch>(prevRel, patch);
      const apply = (p: ErdRelationPatch) => {
        applyLocal(p);
        void trackSave(ipc.erdRelationUpdate(projectId, relationId, p));
      };
      pushHistory({ redo: () => apply(patch), undo: () => apply(oldPatch) });
    },
    [projectId, relations, trackSave, pushHistory],
  );

  // 클릭-선택 관계 플로우의 재진입 가드 — 자식 테이블을 빠르게 두 번 누르면 컬럼 생성이 끝나기 전에 두 번 돌아
  // 같은 FK 컬럼 2개 + 관계 2개가 생긴다. ref 라 동기적으로 막는다.
  const relationPickInFlightRef = useRef(false);

  // 테이블 레벨 클릭-선택 관계 생성 — FK 컬럼은 활성 프리셋의 카디널리티에 따라 자식 쪽에 만든다.
  const pickRelationTable = useCallback(
    async (tableId: string) => {
      if (tool !== "relation") return;
      if (!relationPick) {
        setRelationPick({ tableId });
        return;
      }
      if (relationPick.tableId === tableId) return; // 같은 FROM 테이블 재클릭 무시
      if (relationPickInFlightRef.current) return;
      relationPickInFlightRef.current = true;
      const m = currentMessages().erdEditor.editor;
      const toastError = (text: string) => useUi.getState().pushToast("error", text);

      try {
        const fromTable = tables[relationPick.tableId];
        const toTable = tables[tableId];
        if (!fromTable || !toTable) {
          setRelationPick(null);
          return;
        }

        const { fromCount, fromOptional, toCount, toOptional } = activePreset;

        // M:N — 기존 PK 들을 잇고 정션 테이블은 사용자에게 맡긴다.
        if (fromCount === "MANY" && toCount === "MANY") {
          const fromPK = fromTable.columns.find((c) => c.isPrimaryKey);
          const toPK = toTable.columns.find((c) => c.isPrimaryKey);
          if (!fromPK || !toPK) {
            toastError(m.mnNeedsPk);
            setRelationPick(null);
            return;
          }
          await createRelation({
            fromTableId: fromTable.id,
            fromColumnId: fromPK.id,
            toTableId: toTable.id,
            toColumnId: toPK.id,
            fromCount,
            fromOptional,
            toCount,
            toOptional,
          });
          setRelationPick(null);
          setTool("select");
          return;
        }

        // 관례: FROM 이 부모(PK 쪽, ONE-필수), TO 가 선택된 카디널리티의 자식으로 FK 를 받는다.
        // FROM 도 단순하지 않으면 "더 가변적인" 쪽으로 폴백.
        const fkSide: "from" | "to" =
          toCount === "MANY" || toOptional ? "to" : fromCount === "MANY" || fromOptional ? "from" : "to";
        const fkTable = fkSide === "from" ? fromTable : toTable;
        const refTable = fkSide === "from" ? toTable : fromTable;

        const refPK = refTable.columns.find((c) => c.isPrimaryKey);
        if (!refPK) {
          toastError(m.noPk(refTable.name));
          setRelationPick(null);
          return;
        }

        const baseName = `${refTable.name.toLowerCase().replace(/[^a-z0-9_]/g, "_")}_id`;
        const existing = new Set(fkTable.columns.map((c) => c.name));
        let fkName = baseName;
        for (let suffix = 2; existing.has(fkName); suffix += 1) fkName = `${baseName}_${suffix}`;

        const created = await trackSave(
          ipc.erdColumnCreate(projectId, fkTable.id, {
            name: fkName,
            type: refPK.type,
            domain: refPK.domain,
            isPrimaryKey: false,
            isNullable: fkSide === "from" ? fromOptional : toOptional,
          }),
        );
        if (created === FAILED) {
          setRelationPick(null);
          return;
        }
        appendColumnLocal(fkTable.id, created);

        await createRelation({
          fromTableId: fromTable.id,
          fromColumnId: fkSide === "from" ? created.id : refPK.id,
          toTableId: toTable.id,
          toColumnId: fkSide === "to" ? created.id : refPK.id,
          fromCount,
          fromOptional,
          toCount,
          toOptional,
        });

        setRelationPick(null);
        setTool("select");
      } finally {
        relationPickInFlightRef.current = false;
      }
    },
    [projectId, tool, relationPick, tables, activePreset, createRelation, trackSave, appendColumnLocal],
  );

  // 관계 모드를 벗어나면 선택 상태 초기화.
  useEffect(() => {
    if (tool !== "relation") setRelationPick(null);
  }, [tool]);

  // Esc 는 진행 중인 선택을 취소(없으면 관계 모드 자체를 끝낸다).
  useEffect(() => {
    if (tool !== "relation") return undefined;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !isActive()) return;
      if (relationPick) setRelationPick(null);
      else setTool("select");
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [tool, relationPick, isActive]);

  // ── 메모 ──
  const addMemoLocal = useCallback((m: ErdMemo) => {
    setMemos((prev) => ({ ...prev, [m.id]: m }));
    setMemoOrder((prev) => [...prev, m.id]);
  }, []);
  const removeMemoLocal = useCallback((id: string) => {
    setMemos((prev) => without(prev, id));
    setMemoOrder((prev) => prev.filter((x) => x !== id));
  }, []);
  const addMemo = useCallback(
    async (at?: { posX: number; posY: number }) => {
      const created = await trackSave(ipc.erdMemoCreate(projectId, at ?? {}));
      if (created === FAILED) return;
      addMemoLocal(created);
      let currentId = created.id;
      const snapshot = memoSnapshot(created);
      pushHistory({
        redo: () => {
          void trackSave(ipc.erdMemoCreate(projectId, snapshot)).then((m) => {
            if (m === FAILED) return;
            currentId = m.id;
            addMemoLocal(m);
          });
        },
        undo: () => {
          const id = currentId;
          void trackSave(ipc.erdMemoDelete(projectId, id));
          removeMemoLocal(id);
        },
      });
    },
    [projectId, trackSave, pushHistory, addMemoLocal, removeMemoLocal],
  );

  const updateMemo = useCallback(
    async (memoId: string, patch: ErdMemoPatch, { persist = true } = {}) => {
      const prevMemo = memos[memoId];
      const applyLocal = (p: ErdMemoPatch) =>
        setMemos((prev) => (prev[memoId] ? { ...prev, [memoId]: { ...prev[memoId], ...p } } : prev));
      applyLocal(patch);
      if (!persist) return;
      if ((await trackSave(ipc.erdMemoUpdate(projectId, memoId, patch))) === FAILED || !prevMemo) return;
      if (isPositionOnly(patch)) return; // 드래그 start/stop 이 처리
      const oldPatch = previousValues<ErdMemoPatch>(prevMemo, patch);
      const apply = (p: ErdMemoPatch) => {
        applyLocal(p);
        void trackSave(ipc.erdMemoUpdate(projectId, memoId, p));
      };
      pushHistory({ redo: () => apply(patch), undo: () => apply(oldPatch) });
    },
    [projectId, memos, trackSave, pushHistory],
  );

  const deleteMemo = useCallback(
    async (memoId: string) => {
      const snap = memos[memoId];
      if ((await trackSave(ipc.erdMemoDelete(projectId, memoId))) === FAILED) return;
      removeMemoLocal(memoId);
      if (!snap) return;
      let currentId = memoId;
      const snapshot = memoSnapshot(snap);
      pushHistory({
        undo: () => {
          void trackSave(ipc.erdMemoCreate(projectId, snapshot)).then((m) => {
            if (m === FAILED) return;
            currentId = m.id;
            addMemoLocal(m);
          });
        },
        redo: () => {
          const id = currentId;
          void trackSave(ipc.erdMemoDelete(projectId, id));
          removeMemoLocal(id);
        },
      });
    },
    [projectId, memos, trackSave, pushHistory, addMemoLocal, removeMemoLocal],
  );

  const confirmDeleteMemo = useCallback(
    (memoId: string) => {
      const m = currentMessages().erdEditor.editor;
      void confirmAsync({ title: m.deleteMemoTitle, message: m.deleteMemo, confirmLabel: m.deleteConfirm }).then((ok) => {
        if (ok) void deleteMemo(memoId);
      });
    },
    [deleteMemo],
  );

  // ── 프로젝트 이름·설정 ──
  const renameProject = useCallback(
    async (name: string) => {
      if (name === project?.name) return;
      setProject((prev) => (prev ? { ...prev, name } : prev));
      await trackSave(ipc.erdProjectUpdate(projectId, { name }));
    },
    [projectId, project?.name, trackSave],
  );

  const saveSettings = useCallback(
    async (patch: ErdProjectPatch) => {
      setProject((prev) => {
        if (!prev) return prev;
        return {
          ...prev,
          name: patch.name ?? prev.name,
          description: patch.description !== undefined ? patch.description : prev.description,
          tag: patch.tag !== undefined ? patch.tag : prev.tag,
          viewMode: patch.viewMode ?? prev.viewMode,
          canvasWidth: patch.canvasWidth ?? prev.canvasWidth,
          canvasHeight: patch.canvasHeight ?? prev.canvasHeight,
          displayDomain: patch.displayDomain ?? prev.displayDomain,
          displayType: patch.displayType ?? prev.displayType,
          displayNull: patch.displayNull ?? prev.displayNull,
          displayDefault: patch.displayDefault ?? prev.displayDefault,
          displayComment: patch.displayComment ?? prev.displayComment,
        };
      });
      await trackSave(ipc.erdProjectUpdate(projectId, patch));
    },
    [projectId, trackSave],
  );

  // L/P 토글은 변경이 즉시 보이도록 컬럼 표시 플래그도 함께 뒤집는다(도메인 = 논리명, 타입 = 물리명).
  const setViewMode = useCallback(
    (v: ErdViewMode) => {
      if (!project || v === project.viewMode) return;
      const displayDomain = v === "LOGICAL" || v === "BOTH";
      const displayType = v === "PHYSICAL" || v === "BOTH";
      setProject((prev) => (prev ? { ...prev, viewMode: v, displayDomain, displayType } : prev));
      void trackSave(ipc.erdProjectUpdate(projectId, { viewMode: v, displayDomain, displayType }));
    },
    [projectId, project, trackSave],
  );

  // ── 드래그 위치 — 저장은 handleNodesChange 의 확정 이동이 이미 끝냈다. 여기서는 함께 움직인 노드 전부를
  //    되돌리기 항목 하나로 묶는다. ──
  const dragStartsRef = useRef<Record<string, { x: number; y: number }>>({});

  const onNodeDragStart = useCallback(
    (moved: DraggedNode[]) => {
      for (const { id, kind } of moved) {
        const src = kind === "table" ? tables[id] : memos[id];
        if (src) dragStartsRef.current[id] = { x: src.posX, y: src.posY };
      }
    },
    [tables, memos],
  );

  const onNodeDragStop = useCallback(
    (moved: DraggedNode[]) => {
      type XY = { x: number; y: number };
      type Row = { id: string; kind: "table" | "memo"; from: XY; to: XY };
      const rows: Row[] = [];
      for (const { id, kind } of moved) {
        const start = dragStartsRef.current[id];
        if (!start) continue;
        delete dragStartsRef.current[id];
        const cur = kind === "table" ? tables[id] : memos[id];
        if (!cur || (start.x === cur.posX && start.y === cur.posY)) continue;
        rows.push({ id, kind, from: start, to: { x: cur.posX, y: cur.posY } });
      }
      if (rows.length === 0) return;

      const tableRows = rows.filter((r) => r.kind === "table");
      const memoRows = rows.filter((r) => r.kind === "memo");
      const apply = (pick: "from" | "to") => {
        setTables((prev) => {
          const next = { ...prev };
          for (const r of tableRows) if (next[r.id]) next[r.id] = { ...next[r.id], posX: r[pick].x, posY: r[pick].y };
          return next;
        });
        setMemos((prev) => {
          const next = { ...prev };
          for (const r of memoRows) if (next[r.id]) next[r.id] = { ...next[r.id], posX: r[pick].x, posY: r[pick].y };
          return next;
        });
        const saves: Promise<unknown>[] = memoRows.map((r) => ipc.erdMemoUpdate(projectId, r.id, { posX: r[pick].x, posY: r[pick].y }));
        if (tableRows.length) {
          saves.push(
            ipc.erdTablesUpdate(
              projectId,
              tableRows.map((r) => ({ tableId: r.id, patch: { posX: r[pick].x, posY: r[pick].y } })),
            ),
          );
        }
        void trackSave(Promise.all(saves));
      };
      pushHistory({ redo: () => apply("to"), undo: () => apply("from") });

      // 소스 이동은 시각적 적층 위치를 바꿔 타깃의 FK 행 순서를 뒤집을 수 있다 — 공급받는 테이블을 다시 정렬.
      if (tableRows.length > 0) {
        const updatedTables: Record<string, ErdTable> = { ...tables };
        for (const r of tableRows) if (updatedTables[r.id]) updatedTables[r.id] = { ...updatedTables[r.id], posX: r.to.x, posY: r.to.y };
        tableRows.forEach((r) => autoArrangeRecipientsOf(r.id, updatedTables));
      }
    },
    [projectId, tables, memos, trackSave, pushHistory, autoArrangeRecipientsOf],
  );

  // ── 자동 정렬 ── 현재 표시 설정 기준 실제 렌더 폭으로 배치한다(엣지 라우팅도 같은 폭을 쓴다).
  const autoLayout = useCallback(() => {
    if (tablesList.length === 0) return;
    const positions = computeLayout(tablesList, relationsList, {
      displayType: display.displayType,
      displayDomain: display.displayDomain,
      displayNull: display.displayNull,
      displayDefault: display.displayDefault,
      displayComment: display.displayComment,
    });
    if (!positions.length) return;
    const prevPositions: ErdTablePosition[] = tablesList.map((t) => ({ tableId: t.id, posX: t.posX, posY: t.posY }));
    const apply = (pos: ErdTablePosition[]) => {
      setTables((prev) => {
        const next = { ...prev };
        for (const p of pos) if (next[p.tableId]) next[p.tableId] = { ...next[p.tableId], posX: p.posX, posY: p.posY };
        return next;
      });
      void trackSave(ipc.erdTablesUpdate(projectId, pos.map((p) => ({ tableId: p.tableId, patch: { posX: p.posX, posY: p.posY } }))));
      setFitSignal((n) => n + 1);
    };
    apply(positions);
    pushHistory({ redo: () => apply(positions), undo: () => apply(prevPositions) });
  }, [tablesList, relationsList, display, projectId, trackSave, pushHistory]);

  // ── 자동 색상 ── 이름 계열 → 관계 → 낱개 순으로 묶어 그룹별 색. 위치는 건드리지 않는다.
  const autoColorTables = useCallback(() => {
    if (tablesList.length === 0) return;
    const next = computeAutoColors(tablesList, relationsList);
    if (next.length === 0) return;
    const prev = next.map((n) => ({ id: n.id, color: tables[n.id]?.color ?? null }));
    const apply = (rows: { id: string; color: string | null }[]) => {
      setTables((cur) => {
        const out = { ...cur };
        for (const r of rows) if (out[r.id]) out[r.id] = { ...out[r.id], color: r.color };
        return out;
      });
      void trackSave(ipc.erdTablesUpdate(projectId, rows.map((r) => ({ tableId: r.id, patch: { color: r.color } }))));
    };
    apply(next);
    pushHistory({ redo: () => apply(next), undo: () => apply(prev) });
  }, [tablesList, relationsList, tables, projectId, trackSave, pushHistory]);

  // ── 캔버스 캡처(썸네일 / PNG 내보내기) ──
  const captureCanvasDataUrl = useCallback(async (pixelRatio: number): Promise<string> => {
    const flowRoot = canvasRef.current?.querySelector<HTMLElement>(".react-flow");
    if (!flowRoot) throw new Error(currentMessages().erdEditor.editor.captureFailed);
    const { toPng } = await import("html-to-image");
    const bg = getComputedStyle(document.documentElement).getPropertyValue("--color-base").trim() || "#ffffff";
    return toPng(flowRoot, {
      backgroundColor: bg,
      pixelRatio,
      cacheBust: true,
      filter: (node) =>
        !(node instanceof HTMLElement && (node.classList.contains("react-flow__minimap") || node.classList.contains("react-flow__controls"))),
    });
  }, []);

  const saveThumbnail = useCallback(
    async (dataUrl: string | null): Promise<string | null> => {
      const r = await trackSave(ipc.erdProjectUpdate(projectId, { thumbnail: dataUrl }));
      if (r === FAILED) throw new Error(currentMessages().erdEditor.topBar.saveFailed);
      setProject((prev) => (prev ? { ...prev, thumbnail: dataUrl } : prev));
      return dataUrl;
    },
    [projectId, trackSave],
  );

  // 썸네일은 용량을 아끼려 축소 캡처.
  const onCaptureThumbnail = useCallback(async () => {
    const dataUrl = await captureCanvasDataUrl(0.6);
    await saveThumbnail(dataUrl);
    return dataUrl;
  }, [captureCanvasDataUrl, saveThumbnail]);

  const onUploadThumbnailFile = useCallback(
    async (file: File) => {
      const m = currentMessages().erdEditor.settings;
      if (file.size > 3 * 1024 * 1024) throw new Error(m.tooLarge);
      const dataUrl = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result));
        reader.onerror = () => reject(new Error(m.readFailed(reader.error?.message ?? file.name)));
        reader.readAsDataURL(file);
      });
      await saveThumbnail(dataUrl);
      return dataUrl;
    },
    [saveThumbnail],
  );

  const onRemoveThumbnail = useCallback(async () => {
    await saveThumbnail(null);
  }, [saveThumbnail]);

  const confirmDeleteRelation = useCallback(
    async (relationId: string) => {
      const m = currentMessages().erdEditor.editor;
      if (!(await confirmAsync({ title: m.deleteRelationTitle, message: m.deleteRelation, confirmLabel: m.deleteConfirm }))) return;
      await deleteRelation(relationId);
      setSelectedEdge(null);
    },
    [deleteRelation],
  );

  // 내보내기용 전체 프로젝트 스냅샷
  const projectFull: ErdProjectFull | null = useMemo(
    () => (project ? { ...project, tables: tablesList, relations: relationsList, memos: memosList } : null),
    [project, tablesList, relationsList, memosList],
  );

  // 캔버스 콜백 — 비동기 액션의 실패는 trackSave 가 상태·토스트로 이미 알렸다.
  const onPickTable = useCallback((id: string) => void pickRelationTable(id), [pickRelationTable]);
  const onAddColumn = useCallback((id: string) => void addColumn(id), [addColumn]);
  const onEditColumn = useCallback((tableId: string, columnId: string | null) => setEditingColumn({ tableId, columnId }), []);
  const onPatchColumn = useCallback(
    (tableId: string, columnId: string, patch: ErdColumnPatch) => void updateColumn(tableId, columnId, patch),
    [updateColumn],
  );
  const onDeleteColumn = useCallback((tableId: string, columnId: string) => void deleteColumn(tableId, columnId), [deleteColumn]);
  const onDeleteTables = useCallback((ids: string[]) => void deleteTables(ids), [deleteTables]);
  const onConnect = useCallback((input: ErdRelationCreate) => void createRelation(input), [createRelation]);
  const onEdgeClick = useCallback((id: string, x: number, y: number) => setSelectedEdge({ id, x, y }), []);
  const onMove = useCallback(
    (tableId: string, x: number, y: number, commit: boolean) => void updateTable(tableId, { posX: x, posY: y }, { persist: commit }),
    [updateTable],
  );
  const onMoveMemo = useCallback(
    (memoId: string, x: number, y: number, commit: boolean) => void updateMemo(memoId, { posX: x, posY: y }, { persist: commit }),
    [updateMemo],
  );
  const onUpdateMemo = useCallback((memoId: string, patch: ErdMemoPatch) => void updateMemo(memoId, patch), [updateMemo]);
  const onDeleteMemo = useCallback((memoId: string) => void deleteMemo(memoId), [deleteMemo]);
  const onPlaceTable = useCallback((x: number, y: number) => void addTable({ posX: x, posY: y }), [addTable]);
  const onPlaceMemo = useCallback((x: number, y: number) => void addMemo({ posX: x, posY: y }), [addMemo]);
  const onAfterPlace = useCallback(() => setTool("select"), []);

  const editingTable = editingColumn ? tables[editingColumn.tableId] : undefined;
  const editingColumnData =
    editingTable && editingColumn?.columnId ? (editingTable.columns.find((c) => c.id === editingColumn.columnId) ?? null) : null;

  if (loading) {
    return (
      <div className="erdEditor" ref={rootRef}>
        <div className="erdEditor__loading">{msg.editor.loading}</div>
      </div>
    );
  }

  if (loadError || !project) {
    return (
      <div className="erdEditor" ref={rootRef}>
        <div className="erdEditor__error">
          <p>{loadError}</p>
          <button type="button" className="erdEditor__btn" onClick={onBack}>
            {msg.topBar.backToList}
          </button>
        </div>
      </div>
    );
  }

  const edge = selectedEdge ? relations[selectedEdge.id] : undefined;
  const edgeFromTable = edge ? tables[edge.fromTableId] : undefined;
  const edgeToTable = edge ? tables[edge.toTableId] : undefined;
  const edgeFromCol = edge && edgeFromTable?.columns.find((c) => c.id === edge.fromColumnId);
  const edgeToCol = edge && edgeToTable?.columns.find((c) => c.id === edge.toColumnId);

  return (
    <div className="erdEditor" ref={rootRef}>
      <EditorTopBar
        projectName={project.name}
        tableCount={tablesList.length}
        saveStatus={saveStatus}
        canUndo={canUndo}
        canRedo={canRedo}
        onBack={onBack}
        onUndo={undo}
        onRedo={redo}
        onRename={(name) => void renameProject(name)}
        onAddTable={() => {
          // 위치 없이 만들면 기본 (0,0) — 두 번째부터 정확히 겹쳐 안 보인다(nexus 도 그랬다). 빈 대각선 자리로 비켜 놓는다.
          const taken = new Set(Object.values(tables).map((t) => `${t.posX},${t.posY}`));
          let p = 0;
          while (taken.has(`${p},${p}`)) p += 40;
          void addTable({ posX: p, posY: p });
        }}
        onAutoLayout={autoLayout}
        onAutoColor={autoColorTables}
        onOpenSettings={() => setSettingsOpen(true)}
        onOpenExport={() => setExportOpen(true)}
        onResyncSchema={project.source ? onResyncSchema : undefined}
        resyncing={resyncing}
      />
      <EditorToolProvider value={toolState}>
        <div className="erdEditor__body">
          <EditorLeftToolbar
            viewMode={project.viewMode}
            onChangeViewMode={setViewMode}
            showRelationInfo={showRelationInfo}
            onToggleRelationInfo={() => setShowRelationInfo((v) => !v)}
            onAutoLayout={autoLayout}
            onAutoColor={autoColorTables}
          />
          {tool === "relation" && (
            <div className="erdEditor__relationHint" role="status">
              <span className="erdEditor__relationHintBadge">{activePreset.label}</span>
              {relationPick ? (
                <>
                  <span>
                    {msg.editor.relationParent} <b>{tables[relationPick.tableId]?.name ?? "?"}</b>
                  </span>
                  <span className="erdEditor__relationHintSep">→</span>
                  <span>{msg.editor.relationPickChild}</span>
                </>
              ) : (
                <span>{msg.editor.relationPickParent}</span>
              )}
              <span className="erdEditor__relationHintEsc">{msg.editor.relationEsc}</span>
            </div>
          )}
          <EditorProvider value={display}>
            <ReactFlowProvider>
              <EditorCanvas
                ref={canvasRef}
                tables={tablesList}
                relations={relationsList}
                memos={memosList}
                canvasWidth={project.canvasWidth}
                canvasHeight={project.canvasHeight}
                fitSignal={fitSignal}
                tool={tool}
                activePreset={activePreset}
                pickedTableId={relationPick?.tableId ?? null}
                fkColumnIds={fkColumnIds}
                isActive={isActive}
                onPickTable={onPickTable}
                onMove={onMove}
                onAddColumn={onAddColumn}
                onEditColumn={onEditColumn}
                onPatchColumn={onPatchColumn}
                onDeleteColumn={onDeleteColumn}
                onMoveColumn={moveColumn}
                onReorderColumn={reorderColumn}
                onRenameTable={renameTable}
                onChangeTableColor={changeTableColor}
                onDeleteTables={onDeleteTables}
                onConnect={onConnect}
                onEdgeClick={onEdgeClick}
                onPlaceTable={onPlaceTable}
                onPlaceMemo={onPlaceMemo}
                onNodeDragStart={onNodeDragStart}
                onNodeDragStop={onNodeDragStop}
                onMoveMemo={onMoveMemo}
                onUpdateMemo={onUpdateMemo}
                onConfirmDeleteMemo={confirmDeleteMemo}
                onDeleteMemo={onDeleteMemo}
                onAfterPlace={onAfterPlace}
              />
            </ReactFlowProvider>
          </EditorProvider>
        </div>
      </EditorToolProvider>

      {editingColumn && editingTable && (
        <ColumnEditor
          tableName={editingTable.name}
          column={editingColumnData}
          onClose={() => setEditingColumn(null)}
          onSave={async (data) => {
            if (editingColumn.columnId) {
              await updateColumn(editingTable.id, editingColumn.columnId, data);
            } else {
              const created = await trackSave(ipc.erdColumnCreate(projectId, editingTable.id, data));
              if (created !== FAILED) appendColumnLocal(editingTable.id, created);
            }
            setEditingColumn(null);
          }}
        />
      )}

      {exportOpen && projectFull && (
        <ExportModal project={projectFull} onCapturePng={() => captureCanvasDataUrl(1.6)} onClose={() => setExportOpen(false)} />
      )}

      {selectedEdge && edge && edgeFromTable && edgeToTable && edgeFromCol && edgeToCol && (
        <EdgePopover
          relation={edge}
          x={selectedEdge.x}
          y={selectedEdge.y}
          fromTableName={edgeFromTable.name}
          fromColumnName={edgeFromCol.name}
          toTableName={edgeToTable.name}
          toColumnName={edgeToCol.name}
          onClose={() => setSelectedEdge(null)}
          onSave={async (patch) => {
            await updateRelation(selectedEdge.id, patch);
            setSelectedEdge(null);
          }}
          onDelete={() => void confirmDeleteRelation(selectedEdge.id)}
        />
      )}

      {settingsOpen && (
        <SettingsModal
          settings={project}
          onClose={() => setSettingsOpen(false)}
          onSave={saveSettings}
          onCaptureThumbnail={onCaptureThumbnail}
          onUploadFile={onUploadThumbnailFile}
          onRemoveThumbnail={onRemoveThumbnail}
        />
      )}
    </div>
  );
}
