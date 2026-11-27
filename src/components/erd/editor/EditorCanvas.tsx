// 캔버스 — nexus EditorCanvas 이식. 노드·엣지 조립, 관계선 4-pass 라우팅, 줌아웃 제목, 일괄 툴바, 미니맵 앵커.

import { forwardRef, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Background,
  BackgroundVariant,
  Controls,
  MiniMap,
  NodeToolbar,
  Position,
  ReactFlow,
  SelectionMode,
  useReactFlow,
  useStore,
  ViewportPortal,
  type Connection,
  type Node,
  type NodeChange,
} from "@xyflow/react";
import { Palette, Trash2, X } from "lucide-react";
import TableNode, { type TableNodeType } from "./TableNode";
import MemoNode, { MEMO_COLORS, type MemoNodeType } from "./MemoNode";
import RelationEdge, { type RelationEdgeType } from "./RelationEdge";
import { COLOR_PALETTE, DEFAULT_TABLE_COLOR } from "../../../lib/erd/colors";
import { DEFAULT_RELATION_PRESET, type RelationPreset } from "../../../lib/erd/presets";
import { estimateTableWidth, tableHeight, DEFAULT_TABLE_W, TABLE_HEADER_PX, TABLE_ROW_PX } from "../../../lib/erd/tableWidth";
import type { ErdColumnPatch, ErdMemo, ErdMemoPatch, ErdRelation, ErdRelationCreate, ErdTable } from "../../../lib/erd-types";
import { useMessages } from "../../../i18n/ui-language";
import { useEditorDisplay } from "./EditorContext";
import type { ToolMode } from "./EditorToolContext";

type AnchorNodeType = Node<Record<string, never>, "anchor">;
type ErdNode = TableNodeType | MemoNodeType | AnchorNodeType;

export type DraggedNode = { id: string; kind: "table" | "memo" };

type Props = {
  tables: ErdTable[];
  relations: ErdRelation[];
  memos: ErdMemo[];
  canvasWidth: number;
  canvasHeight: number;
  /** 부모가 일괄 재배치(자동 정렬) 후 fitView 를 요청할 때 증가시키는 신호. */
  fitSignal: number;
  tool: ToolMode;
  activePreset: RelationPreset;
  pickedTableId: string | null;
  fkColumnIds: Set<string>;
  /** 편집기가 지금 화면에 보이는가 — 아니면 Delete 키 삭제를 무시한다(모아보기 탭이 뒤로 가도 마운트는 남는다). */
  isActive: () => boolean;
  onPickTable: (tableId: string) => void;
  /** commit=false 는 드래그 중(로컬만), true 는 확정된 이동(저장까지). */
  onMove: (tableId: string, x: number, y: number, commit: boolean) => void;
  onAddColumn: (tableId: string) => void;
  onEditColumn: (tableId: string, columnId: string | null) => void;
  onPatchColumn: (tableId: string, columnId: string, patch: ErdColumnPatch) => void;
  onDeleteColumn: (tableId: string, columnId: string) => void;
  onMoveColumn: (tableId: string, columnId: string, direction: -1 | 1) => void;
  onReorderColumn: (tableId: string, columnId: string, toIndex: number) => void;
  onRenameTable: (tableId: string, name: string) => void;
  onChangeTableColor: (tableId: string, color: string | null) => void;
  /** 확인(askConfirm)을 한 번 받고 지운다. */
  onDeleteTables: (tableIds: string[]) => void;
  onConnect: (input: ErdRelationCreate) => void;
  onEdgeClick: (relationId: string, x: number, y: number) => void;
  onPlaceTable: (x: number, y: number) => void;
  onPlaceMemo: (x: number, y: number) => void;
  onMoveMemo: (memoId: string, x: number, y: number, commit: boolean) => void;
  onUpdateMemo: (memoId: string, patch: ErdMemoPatch) => void;
  /** 메모의 × 버튼 — 확인을 받는다. */
  onConfirmDeleteMemo: (memoId: string) => void;
  /** Delete 키 — 확인 없이(nexus 동작). */
  onDeleteMemo: (memoId: string) => void;
  onAfterPlace: () => void;
  /** 드래그로 함께 움직인 노드 전부. 저장은 onMove/onMoveMemo 가 맡고, 여기서는 되돌리기용 스냅샷만 잡는다. */
  onNodeDragStart: (moved: DraggedNode[]) => void;
  onNodeDragStop: (moved: DraggedNode[]) => void;
};

// 보이지 않는 앵커 노드 — 캔버스 extent 모서리에 두어 MiniMap 의 bbox 가 항상 이동 가능한 영역 전체를 덮게 한다.
const AnchorNode = () => null;

/** ReactFlow 노드 배열 → 되돌리기 스냅샷 대상(테이블/메모)만 추린 목록. */
const toDragged = (nodes: ErdNode[]): DraggedNode[] => {
  const out: DraggedNode[] = [];
  for (const n of nodes) if (n.type === "table" || n.type === "memo") out.push({ id: n.id, kind: n.type });
  return out;
};

const nodeTypes = { table: TableNode, memo: MemoNode, anchor: AnchorNode };
const edgeTypes = { relation: RelationEdge };

// 다중 선택된 테이블용 일괄 툴바. NodeToolbar 는 nodeId 배열을 받아 선택 bbox 위에 하나만 띄운다.
function BulkTableToolbar({
  tableIds,
  onChangeColor,
  onDelete,
}: {
  tableIds: string[];
  onChangeColor: (tableId: string, color: string | null) => void;
  onDelete: (tableIds: string[]) => void;
}) {
  const msg = useMessages().erdEditor.table;
  const [colorOpen, setColorOpen] = useState(false);
  const colorRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!colorOpen) return undefined;
    const onClick = (e: MouseEvent) => {
      if (!(e.target instanceof globalThis.Node && colorRef.current?.contains(e.target))) setColorOpen(false);
    };
    document.addEventListener("mousedown", onClick);
    return () => document.removeEventListener("mousedown", onClick);
  }, [colorOpen]);

  const applyColor = (color: string | null) => {
    tableIds.forEach((id) => onChangeColor(id, color));
    setColorOpen(false);
  };

  return (
    <NodeToolbar nodeId={tableIds} isVisible position={Position.Top} align="center" offset={10} className="erdEditor__tableToolbar">
      <span className="erdEditor__tableToolbarCount">{msg.bulkCount(tableIds.length)}</span>
      <div className="erdEditor__colorWrap" ref={colorRef}>
        <button
          type="button"
          className="erdEditor__tableToolbarBtn"
          onClick={() => setColorOpen((p) => !p)}
          aria-label={msg.bulkColor}
          title={msg.bulkColor}
        >
          <Palette size={14} />
        </button>
        {colorOpen && (
          <div className="erdEditor__colorPopover">
            {COLOR_PALETTE.map((c) => (
              <button
                key={c}
                type="button"
                className="erdEditor__colorChip"
                style={{ background: c }}
                onClick={() => applyColor(c)}
                aria-label={msg.pickColor(c)}
              />
            ))}
            <button
              type="button"
              className="erdEditor__colorChip erdEditor__colorChip--clear"
              onClick={() => applyColor(null)}
              aria-label={msg.resetColor}
              title={msg.resetColor}
            >
              <X size={12} />
            </button>
          </div>
        )}
      </div>
      <button
        type="button"
        className="erdEditor__tableToolbarBtn erdEditor__tableToolbarBtn--danger"
        onClick={() => onDelete(tableIds)}
        aria-label={msg.bulkDelete}
        title={msg.bulkDelete}
      >
        <Trash2 size={14} />
      </button>
    </NodeToolbar>
  );
}

// 줌아웃 대형 제목 오버레이. 이 줌 아래에서는 헤더 안 제목이 화면상 ~9px 밑으로 떨어져 읽을 수 없으므로
// 각 테이블 위에 테이블 폭에 맞춘 라벨과 색 틴트를 띄운다.
const ZOOM_TITLE_THRESHOLD = 0.55;

// 라벨 폭 단위(폰트 1px 기준) — 캔버스 measureText 로 실제 렌더 폰트를 실측한다. 글자폭 휴리스틱은 이름 구성에
// 따라 7~25% 헐렁해져 "테이블 양 끝에 맞춤"이 안 된다. 웹폰트 로드 뒤 값만 캐시한다(로드 전은 폴백 폰트 기준).
let titleCtx: CanvasRenderingContext2D | null = null;
const titleUnitCache = new Map<string, number>();
const titleUnits = (name: string): number => {
  const cached = titleUnitCache.get(name);
  if (cached !== undefined) return cached;
  if (!titleCtx) titleCtx = document.createElement("canvas").getContext("2d");
  if (!titleCtx) return Math.max(name.length * 0.72, 1);
  // .erdEditor__zoomTitle 과 같은 굵기·패밀리·자간(크기는 100px 기준 정규화).
  titleCtx.font = `800 100px ${getComputedStyle(document.body).fontFamily}`;
  titleCtx.letterSpacing = "-2px"; // -0.02em @100px
  const u = Math.max(titleCtx.measureText(name).width / 100, 1);
  if (document.fonts.status === "loaded") titleUnitCache.set(name, u);
  return u;
};

function ZoomTitleOverlay({ tables, widthOf }: { tables: ErdTable[]; widthOf: (tableId: string) => number }) {
  // 셀렉터가 zoom 만 반환하므로 패닝(translate 변경)은 이 오버레이를 리렌더하지 않는다.
  const zoom = useStore((s) => s.transform[2]);
  // 웹폰트 로드 완료 시 한 번 다시 그린다 — 로드 전 폴백 폰트로 잰 라벨 크기를 교정.
  const [, setFontsReady] = useState(false);
  useEffect(() => {
    let mounted = true;
    void document.fonts.ready.then(() => {
      if (mounted) setFontsReady(true);
    });
    return () => {
      mounted = false;
    };
  }, []);
  if (zoom >= ZOOM_TITLE_THRESHOLD) return null;
  return (
    <ViewportPortal>
      {tables.map((t) => {
        const w = widthOf(t.id);
        const h = tableHeight(t.columns.length);
        const color = t.color ?? DEFAULT_TABLE_COLOR;
        // 이름 전체가 자기 테이블 폭(99%)에 꽉 차는 크기 — 옆 테이블을 침범하지 않고 말줄임 없이 끝까지 보인다.
        const fontSize = (w * 0.99) / titleUnits(t.name);
        return (
          <div
            key={t.id}
            className="erdEditor__zoomTint"
            style={{
              transform: `translate(${t.posX}px, ${t.posY}px)`,
              width: w,
              height: h,
              background: `color-mix(in srgb, ${color} 38%, transparent)`,
            }}
          >
            {/* SVG textLength 로 폭을 강제한다 — 캔버스 측정과 실제 렌더 폰트가 수 % 어긋나도 자간으로 흡수된다. */}
            <svg className="erdEditor__zoomTitle" style={{ height: fontSize * 1.2 }} aria-hidden>
              <text x="50%" y={fontSize * 0.95} textAnchor="middle" textLength={w * 0.99} lengthAdjust="spacingAndGlyphs" style={{ fontSize }}>
                {t.name}
              </text>
            </svg>
          </div>
        );
      })}
    </ViewportPortal>
  );
}

const EditorCanvas = forwardRef<HTMLDivElement, Props>(function EditorCanvas(
  {
    tables,
    relations,
    memos,
    canvasWidth,
    canvasHeight,
    fitSignal,
    tool,
    activePreset,
    pickedTableId,
    fkColumnIds,
    isActive,
    onPickTable,
    onMove,
    onAddColumn,
    onEditColumn,
    onPatchColumn,
    onDeleteColumn,
    onMoveColumn,
    onReorderColumn,
    onRenameTable,
    onChangeTableColor,
    onDeleteTables,
    onConnect,
    onEdgeClick,
    onPlaceTable,
    onPlaceMemo,
    onMoveMemo,
    onUpdateMemo,
    onConfirmDeleteMemo,
    onDeleteMemo,
    onAfterPlace,
    onNodeDragStart,
    onNodeDragStop,
  },
  ref,
) {
  const msg = useMessages().erdEditor.table;
  const { screenToFlowPosition, fitView } = useReactFlow<ErdNode, RelationEdgeType>();
  const display = useEditorDisplay();

  const memoIds = useMemo(() => new Set(memos.map((m) => m.id)), [memos]);

  const widthOpts = useMemo(
    () => ({
      displayType: display.displayType,
      displayNull: display.displayNull,
      displayDefault: display.displayDefault,
      displayComment: display.displayComment,
      displayDomain: display.displayDomain,
    }),
    [display.displayType, display.displayNull, display.displayDefault, display.displayComment, display.displayDomain],
  );

  // 테이블별 렌더 너비(상한 추정) — 노드 너비와 모든 엣지 라우팅 수학이 공유한다.
  const widthByTable = useMemo(() => new Map(tables.map((t) => [t.id, estimateTableWidth(t, widthOpts)])), [tables, widthOpts]);
  const twOf = useCallback((tableId: string) => widthByTable.get(tableId) ?? DEFAULT_TABLE_W, [widthByTable]);

  // 패닝 가능 영역 — 콘텐츠 전체 + 넉넉한 여백(PAD). 가장자리 테이블도 화면 가운데까지 끌어올 수 있게 하고,
  // 최소한 설정된 캔버스 크기는 보장한다. 미니맵 앵커도 같은 범위를 써서 실제 이동 가능한 영역만큼만 보인다.
  const extent = useMemo(() => {
    const PAD = 1200;
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    const grow = (x: number, y: number, w: number, h: number) => {
      minX = Math.min(minX, x);
      minY = Math.min(minY, y);
      maxX = Math.max(maxX, x + w);
      maxY = Math.max(maxY, y + h);
    };
    for (const t of tables) grow(t.posX, t.posY, twOf(t.id), tableHeight(t.columns.length));
    for (const m of memos) grow(m.posX, m.posY, m.width, m.height);
    const halfW = canvasWidth / 2;
    const halfH = canvasHeight / 2;
    if (!Number.isFinite(minX)) return { minX: -halfW, minY: -halfH, maxX: halfW, maxY: halfH };
    return {
      minX: Math.min(minX - PAD, -halfW),
      minY: Math.min(minY - PAD, -halfH),
      maxX: Math.max(maxX + PAD, halfW),
      maxY: Math.max(maxY + PAD, halfH),
    };
  }, [tables, memos, canvasWidth, canvasHeight, twOf]);

  // 일괄 재배치(자동 정렬) 후 테이블을 화면에 맞춘다. id 는 ref 로 읽어 일반 드래그가 fitView 를 일으키지 않게 한다.
  const tableIdsRef = useRef<string[]>([]);
  useEffect(() => {
    tableIdsRef.current = tables.map((t) => t.id);
  }, [tables]);
  useEffect(() => {
    if (!fitSignal) return undefined; // 초기 마운트 건너뜀
    const timer = setTimeout(() => {
      void fitView({ padding: 0.2, duration: 600, maxZoom: 1.1, nodes: tableIdsRef.current.map((id) => ({ id })) });
    }, 80);
    return () => clearTimeout(timer);
  }, [fitSignal, fitView]);

  // ReactFlow 가 올려보내는 선택 변경을 담는 로컬 상태. nodes 는 tables 에서 매 렌더 재생성되는 완전 제어 방식이라
  // 이 미러링이 없으면 테이블을 옮기거나 컬럼을 편집하는 순간 node.selected 가 초기화된다(선택 링·툴바가 사라짐).
  const [selectedNodeIds, setSelectedNodeIds] = useState<Set<string>>(new Set());

  const selectedTableIds = useMemo(() => tables.filter((t) => selectedNodeIds.has(t.id)).map((t) => t.id), [tables, selectedNodeIds]);

  const onDeleteOneTable = useCallback((tableId: string) => onDeleteTables([tableId]), [onDeleteTables]);

  const nodes: ErdNode[] = useMemo(() => {
    const draggable = tool !== "pan";
    // 너비/높이는 라우팅 수학과 같은 추정을 써서 노드 박스·핸들·엣지 앵커가 일치한다.
    const tableNodes: TableNodeType[] = tables.map((t) => ({
      id: t.id,
      type: "table",
      position: { x: t.posX, y: t.posY },
      width: twOf(t.id),
      height: tableHeight(t.columns.length),
      data: {
        table: t,
        tool,
        isPicked: pickedTableId === t.id,
        selectedTableCount: selectedTableIds.length,
        fkColumnIds,
        onPickTable,
        onAddColumn,
        onEditColumn,
        onPatchColumn,
        onDeleteColumn,
        onMoveColumn,
        onReorderColumn,
        onRenameTable,
        onChangeColor: onChangeTableColor,
        onDeleteTable: onDeleteOneTable,
      },
      draggable,
      selected: selectedNodeIds.has(t.id),
    }));
    const memoNodes: MemoNodeType[] = memos.map((m) => ({
      id: m.id,
      type: "memo",
      position: { x: m.posX, y: m.posY },
      width: m.width,
      height: m.height,
      data: { memo: m, onUpdate: onUpdateMemo, onDelete: onConfirmDeleteMemo },
      draggable,
      selected: selectedNodeIds.has(m.id),
    }));
    const anchor = (id: string, x: number, y: number): AnchorNodeType => ({
      id,
      type: "anchor",
      position: { x, y },
      width: 1,
      height: 1,
      data: {},
      draggable: false,
      selectable: false,
      focusable: false,
    });
    return [anchor("__anchor_tl", extent.minX, extent.minY), anchor("__anchor_br", extent.maxX, extent.maxY), ...tableNodes, ...memoNodes];
  }, [
    tables,
    memos,
    extent,
    tool,
    pickedTableId,
    fkColumnIds,
    twOf,
    onPickTable,
    onAddColumn,
    onEditColumn,
    onPatchColumn,
    onDeleteColumn,
    onMoveColumn,
    onReorderColumn,
    onRenameTable,
    onChangeTableColor,
    onDeleteOneTable,
    onUpdateMemo,
    onConfirmDeleteMemo,
    selectedNodeIds,
    selectedTableIds,
  ]);

  const edges: RelationEdgeType[] = useMemo(() => {
    const tableMap = new Map(tables.map((t) => [t.id, t]));
    // 형제 그룹핑은 각 엣지가 실제로 쓰는 핸들 기준(같은 컬럼이라도 다른 면으로 나가면 핸들을 공유하지 않음).
    const signedIndex = (group: string[], id: string) => group.indexOf(id) - (group.length - 1) / 2;
    // 실제 세로 중심 — 큰 테이블을 ~80px 로 보면 모든 상대가 "아래"로 읽혀 엣지가 바닥으로 빠진다.
    const centerY = (t: ErdTable | undefined) => (t?.posY ?? 0) + (t ? tableHeight(t.columns.length) / 2 : 80);
    const colYCache = new Map<string, number>();
    const colXCache = new Map<string, number>();
    const columnYOf = (tableId: string, columnId: string) => {
      const key = `${tableId}:${columnId}`;
      const cached = colYCache.get(key);
      if (cached !== undefined) return cached;
      const t = tableMap.get(tableId);
      if (!t) return 0;
      const idx = t.columns.findIndex((c) => c.id === columnId);
      const y = (t.posY ?? 0) + TABLE_HEADER_PX + (idx < 0 ? 0 : idx) * TABLE_ROW_PX + TABLE_ROW_PX / 2;
      colYCache.set(key, y);
      return y;
    };
    const columnXOf = (tableId: string) => {
      const cached = colXCache.get(tableId);
      if (cached !== undefined) return cached;
      const t = tableMap.get(tableId);
      const x = (t?.posX ?? 0) + twOf(tableId) / 2;
      colXCache.set(tableId, x);
      return x;
    };

    // 직선화(최단 경로): 두 테이블이 가로로 떨어져 있고 한 테이블의 세로 범위가 상대 컬럼 행을 포함하면 그 앵커를
    // 변을 따라 행으로 미끄러뜨려 엣지를 한 줄 직선으로 만든다. 자식 FK 컬럼에 까마귀발을 고정하려고 TARGET(부모)
    // 쪽을 미끄러뜨리는 걸 우선한다.
    const SLIDE_PAD = 36; // 미끄러진 앵커가 둥근 모서리에 닿지 않게
    const sideSpanContains = (tableId: string, y: number) => {
      const t = tableMap.get(tableId);
      if (!t) return false;
      const top = t.posY ?? 0;
      const h = tableHeight(t.columns.length);
      return y >= top + SLIDE_PAD && y <= top + h - SLIDE_PAD;
    };

    // 1차: 각 엣지의 핸들 결정. 가로로 확실히 떨어진 테이블은 항상 좌↔우, 상/하 라우팅은 X가 겹칠 때만.
    type EdgePlan = {
      r: ErdRelation;
      sourceHandle: string;
      targetHandle: string;
      straighten?: "source" | "target";
      targetYAbs?: number;
    };
    const plans: EdgePlan[] = relations.map((r) => {
      const fromTable = tableMap.get(r.fromTableId);
      const toTable = tableMap.get(r.toTableId);
      const fromCenterX = (fromTable?.posX ?? 0) + twOf(r.fromTableId) / 2;
      const fromCenterY = centerY(fromTable);
      const toCenterX = (toTable?.posX ?? 0) + twOf(r.toTableId) / 2;
      const toCenterY = centerY(toTable);
      const dx = Math.abs(toCenterX - fromCenterX);
      const dy = Math.abs(toCenterY - fromCenterY);
      // 앵커 슬라이딩은 가로 간격이 필요하다 — X가 겹치면 수평선이 테이블을 관통.
      const fromX = fromTable?.posX ?? 0;
      const toX = toTable?.posX ?? 0;
      const xDisjoint =
        !!fromTable && !!toTable && (fromX + twOf(r.fromTableId) < toX || toX + twOf(r.toTableId) < fromX);
      let straighten: "source" | "target" | undefined;
      let targetYAbs: number | undefined;
      if (xDisjoint && toTable) {
        const srcColY = columnYOf(r.fromTableId, r.fromColumnId);
        const tgtColY = columnYOf(r.toTableId, r.toColumnId);
        if (Math.abs(srcColY - tgtColY) < 1) {
          // 이미 같은 높이 — 자연히 직선
        } else if (sideSpanContains(r.toTableId, srcColY)) {
          straighten = "target";
        } else if (sideSpanContains(r.fromTableId, tgtColY)) {
          straighten = "source";
        } else {
          // 상대 행이 테이블 위/아래 밖 — 슬라이드를 변 끝으로 클램프(굴곡은 한 번 남지만 훨씬 짧다).
          const top = (toTable.posY ?? 0) + SLIDE_PAD;
          const bottom = (toTable.posY ?? 0) + tableHeight(toTable.columns.length) - SLIDE_PAD;
          targetYAbs = Math.min(Math.max(srcColY, top), bottom);
        }
      }
      const useVertical = !xDisjoint && dy > dx;
      let sourceHandle: string;
      let targetHandle: string;
      if (useVertical) {
        const targetIsBelow = toCenterY > fromCenterY;
        sourceHandle = targetIsBelow ? "s-table-b" : "s-table-t";
        targetHandle = targetIsBelow ? "t-table-t" : "t-table-b";
      } else {
        const targetIsLeft = toCenterX < fromCenterX;
        sourceHandle = `s-${r.fromColumnId}-${targetIsLeft ? "l" : "r"}`;
        targetHandle = `t-${r.toColumnId}-${targetIsLeft ? "r" : "l"}`;
      }
      return { r, sourceHandle, targetHandle, straighten, targetYAbs };
    });

    // 1.5차: 미끄러진 앵커 충돌 해소. 완전 직선 앵커는 고정, 클램프된 것만 아래로 비켜 준다.
    {
      type Spot = { y: number; plan?: EdgePlan };
      const bySide = new Map<string, Spot[]>();
      const push = (key: string, spot: Spot) => {
        const arr = bySide.get(key);
        if (arr) arr.push(spot);
        else bySide.set(key, [spot]);
      };
      for (const p of plans) {
        const side = p.targetHandle.endsWith("-l") ? "L" : p.targetHandle.endsWith("-r") ? "R" : null;
        if (!side) continue;
        const key = `${p.r.toTableId}::${side}`;
        if (p.straighten === "target") push(key, { y: columnYOf(p.r.fromTableId, p.r.fromColumnId) });
        else if (p.targetYAbs !== undefined) push(key, { y: p.targetYAbs, plan: p });
      }
      const MIN_GAP = 16;
      for (const spots of bySide.values()) {
        // 동률이면 고정(직선) 지점 먼저 → 움직일 수 있는 것이 그 옆으로 비킨다.
        spots.sort((a, b) => a.y - b.y || (a.plan ? 1 : -1) - (b.plan ? 1 : -1));
        let last = -Infinity;
        for (const s of spots) {
          let y = s.y;
          if (s.plan) {
            y = Math.max(y, last + MIN_GAP);
            s.plan.targetYAbs = y;
          }
          last = Math.max(last, y);
        }
      }
    }

    // 2차: (테이블, 실제 핸들)로 그룹핑. 미끄러진 끝은 컬럼 핸들에 앉지 않으므로 슬롯을 차지하지 않는다.
    const bySourceHandle = new Map<string, string[]>();
    const byTargetHandle = new Map<string, string[]>();
    const pushTo = (map: Map<string, string[]>, key: string, id: string) => {
      const arr = map.get(key);
      if (arr) arr.push(id);
      else map.set(key, [id]);
    };
    for (const p of plans) {
      if (p.straighten !== "source") pushTo(bySourceHandle, `${p.r.fromTableId}::${p.sourceHandle}`, p.r.id);
      if (p.straighten !== "target" && p.targetYAbs === undefined) pushTo(byTargetHandle, `${p.r.toTableId}::${p.targetHandle}`, p.r.id);
    }

    // 3차: 각 형제 그룹을 선이 향하는 곳 기준으로 정렬 — 형제 간 교차 방지.
    const planById = new Map(plans.map((p) => [p.r.id, p] as const));
    const sortGroup = (group: string[], axis: "x" | "y", endpoint: "target" | "source") => {
      group.sort((aId, bId) => {
        const aP = planById.get(aId);
        const bP = planById.get(bId);
        if (!aP || !bP) return 0;
        const aTbl = tableMap.get(endpoint === "target" ? aP.r.toTableId : aP.r.fromTableId);
        const bTbl = tableMap.get(endpoint === "target" ? bP.r.toTableId : bP.r.fromTableId);
        const aV = aTbl?.[axis === "x" ? "posX" : "posY"] ?? 0;
        const bV = bTbl?.[axis === "x" ? "posX" : "posY"] ?? 0;
        return aV - bV;
      });
    };
    for (const [key, group] of bySourceHandle) sortGroup(group, key.split("::")[1].startsWith("s-table-") ? "x" : "y", "target");
    for (const [key, group] of byTargetHandle) sortGroup(group, key.split("::")[1].startsWith("t-table-") ? "x" : "y", "source");

    // 4차: 코리도 레인 배정 — 평행 구간이 같은 선으로 붕괴하지 않게.
    //   수평 흐름: 굴곡 엣지마다 두 테이블 사이 빈 BAND 안에 수직 구간 하나. 서로 다른 테이블의 엣지가 한 BAND 를
    //   공유할 수 있어 레인은 BAND 단위로 배정한다.
    //   수직 흐름: 한 변은 물리적으로 하나라 (tableId, side) 단위로 모아 비율과 레인을 함께 공유한다.
    type Band = { left: number; right: number; items: { id: string; sortY: number }[] };
    const bands = new Map<string, Band>();
    const verticalSideGroups = new Map<string, string[]>(); // `${tableId}::T|B`
    const addToVSide = (tableId: string, side: "T" | "B", edgeId: string) => {
      const key = `${tableId}::${side}`;
      const arr = verticalSideGroups.get(key);
      if (!arr) verticalSideGroups.set(key, [edgeId]);
      else if (!arr.includes(edgeId)) arr.push(edgeId);
    };
    for (const p of plans) {
      const fromTable = tableMap.get(p.r.fromTableId);
      const toTable = tableMap.get(p.r.toTableId);
      if (!fromTable || !toTable) continue;
      if (p.sourceHandle.startsWith("s-table-")) {
        addToVSide(p.r.fromTableId, p.sourceHandle.endsWith("-b") ? "B" : "T", p.r.id);
        addToVSide(p.r.toTableId, p.targetHandle.endsWith("-b") ? "B" : "T", p.r.id);
      } else {
        // 수평 흐름: 직선 엣지는 수직 구간이 없다. 나머지는 두 테이블 사이 BAND 에 합류.
        if (p.straighten) continue;
        const fromX = fromTable.posX ?? 0;
        const toX = toTable.posX ?? 0;
        let left: number;
        let right: number;
        if (fromX + twOf(p.r.fromTableId) <= toX) {
          left = fromX + twOf(p.r.fromTableId);
          right = toX;
        } else if (toX + twOf(p.r.toTableId) <= fromX) {
          left = toX + twOf(p.r.toTableId);
          right = fromX;
        } else {
          continue; // X 겹침인데 수평 — 기본 중점 굴곡
        }
        const key = `${Math.round(left)}:${Math.round(right)}`;
        let band = bands.get(key);
        if (!band) {
          band = { left, right, items: [] };
          bands.set(key, band);
        }
        band.items.push({ id: p.r.id, sortY: columnYOf(p.r.fromTableId, p.r.fromColumnId) });
      }
    }
    // BAND 안 레인 순서는 소스 행 순서를 따라 시각적 위→아래와 맞춘다.
    const bendXByEdge = new Map<string, number>();
    for (const band of bands.values()) {
      const n = band.items.length;
      band.items.sort((a, b) => a.sortY - b.sortY || (a.id < b.id ? -1 : 1));
      const width = band.right - band.left;
      const stride = n > 1 ? Math.min(28, Math.max(10, (width - 40) / (n - 1))) : 0;
      const center = (band.left + band.right) / 2;
      band.items.forEach((it, i) => bendXByEdge.set(it.id, center + (i - (n - 1) / 2) * stride));
    }
    // 수직 side 그룹을 각 엣지의 반대쪽 끝 위치로 정렬(가장 왼쪽 목적지 → 가장 왼쪽 레인).
    for (const [key, arr] of verticalSideGroups) {
      const tableId = key.split("::")[0];
      arr.sort((aId, bId) => {
        const aP = planById.get(aId);
        const bP = planById.get(bId);
        if (!aP || !bP) return 0;
        const aOther = aP.r.fromTableId === tableId ? aP.r.toTableId : aP.r.fromTableId;
        const bOther = bP.r.fromTableId === tableId ? bP.r.toTableId : bP.r.fromTableId;
        return columnXOf(aOther) - columnXOf(bOther);
      });
    }
    // 수직 흐름 레인: 두 side 그룹 중 더 큰 쪽을 고른다(둘 다 쓰면 이중 시프트).
    const corridorLaneByEdge = new Map<string, number>();
    for (const p of plans) {
      if (!p.sourceHandle.startsWith("s-table-")) continue;
      const sGroup = verticalSideGroups.get(`${p.r.fromTableId}::${p.sourceHandle.endsWith("-b") ? "B" : "T"}`);
      const tGroup = verticalSideGroups.get(`${p.r.toTableId}::${p.targetHandle.endsWith("-b") ? "B" : "T"}`);
      const pick = (sGroup?.length ?? 0) >= (tGroup?.length ?? 0) ? sGroup : tGroup;
      if (!pick || pick.length < 2) continue;
      corridorLaneByEdge.set(p.r.id, pick.indexOf(p.r.id) - (pick.length - 1) / 2);
    }

    return plans.map(({ r, sourceHandle, targetHandle, straighten, targetYAbs }): RelationEdgeType => {
      const fromTable = tableMap.get(r.fromTableId);
      const toTable = tableMap.get(r.toTableId);
      const sGroup = bySourceHandle.get(`${r.fromTableId}::${sourceHandle}`) ?? [r.id];
      const tGroup = byTargetHandle.get(`${r.toTableId}::${targetHandle}`) ?? [r.id];
      // 미끄러진 끝은 핸들 그룹에서 빠졌으므로 부채꼴 분산하지 않는다.
      const sourceOffsetIndex = straighten === "source" ? 0 : signedIndex(sGroup, r.id);
      const targetOffsetIndex = straighten === "target" || targetYAbs !== undefined ? 0 : signedIndex(tGroup, r.id);
      // [0,1] 비율 — 테이블 레벨(T/B) 핸들은 source/target 부착이 같은 물리 변을 공유하므로 verticalSideGroups 로 통합 분산.
      const sRatioGroup = sourceHandle.startsWith("s-table-")
        ? (verticalSideGroups.get(`${r.fromTableId}::${sourceHandle.endsWith("-b") ? "B" : "T"}`) ?? [r.id])
        : sGroup;
      const tRatioGroup = targetHandle.startsWith("t-table-")
        ? (verticalSideGroups.get(`${r.toTableId}::${targetHandle.endsWith("-b") ? "B" : "T"}`) ?? [r.id])
        : tGroup;
      const lane = corridorLaneByEdge.get(r.id);
      return {
        id: r.id,
        source: r.fromTableId,
        target: r.toTableId,
        sourceHandle,
        targetHandle,
        type: "relation",
        data: {
          fromCount: r.fromCount,
          fromOptional: r.fromOptional,
          toCount: r.toCount,
          toOptional: r.toOptional,
          identifying: r.identifying,
          label: r.label,
          fromTableName: fromTable?.name,
          fromColumnName: fromTable?.columns.find((c) => c.id === r.fromColumnId)?.name,
          toTableName: toTable?.name,
          toColumnName: toTable?.columns.find((c) => c.id === r.toColumnId)?.name,
          sourceOffsetIndex,
          targetOffsetIndex,
          sourceEdgeRatio: (sRatioGroup.indexOf(r.id) + 0.5) / sRatioGroup.length,
          targetEdgeRatio: (tRatioGroup.indexOf(r.id) + 0.5) / tRatioGroup.length,
          corridorLane: lane ?? 0,
          corridorAxis: lane === undefined ? undefined : "x",
          straighten,
          targetYAbs,
          bendX: bendXByEdge.get(r.id),
          onEdgeClick,
        },
      };
    });
  }, [relations, tables, onEdgeClick, twOf]);

  const handleNodesChange = useCallback(
    (changes: NodeChange<ErdNode>[]) => {
      for (const c of changes) {
        if (c.type === "position" && c.position) {
          // 위치 변경이 지나가는 유일한 길목이라 저장 판단을 여기서 한다 — 드래그 중(dragging === true)만 로컬,
          // 나머지는 전부 확정 저장. 노드 드래그·다중 선택 드래그·선택 사각형 드래그·방향키 이동이 각각 다른 콜백을
          // 타므로 콜백마다 저장을 붙이면 반드시 하나가 샌다.
          const commit = c.dragging !== true;
          if (memoIds.has(c.id)) onMoveMemo(c.id, c.position.x, c.position.y, commit);
          else if (!c.id.startsWith("__anchor")) onMove(c.id, c.position.x, c.position.y, commit);
        }
      }
      // 선택 변경을 로컬 상태에 반영(제어형 nodes 라 필수 — 위 주석). 지워진 테이블은 selectedTableIds 가
      // tables 로 걸러지므로 유령 선택이 남지 않는다.
      const selectChanges = changes.filter((c) => c.type === "select");
      if (selectChanges.length) {
        setSelectedNodeIds((prev) => {
          const next = new Set(prev);
          for (const c of selectChanges) {
            if (c.type === "select" && c.selected) next.add(c.id);
            else next.delete(c.id);
          }
          return next;
        });
      }
    },
    [onMove, onMoveMemo, memoIds],
  );

  // Delete/Backspace 키 삭제는 여기서 직접 처리하고 ReactFlow 의 remove 변경은 막는다(false). nexus 처럼 remove 변경을
  // 받으면 테이블에 물린 관계선 remove 가 함께 와서, 테이블 삭제 확인을 취소해도 관계는 이미 지워진다. 테이블에 물린
  // 관계는 백엔드가 테이블과 함께 지운다. 관계선은 선택 상태를 반영하지 않으므로(nexus 와 같다) 키로 지울 대상이 아니다.
  const handleBeforeDelete = useCallback(
    async ({ nodes: doomed }: { nodes: ErdNode[]; edges: RelationEdgeType[] }) => {
      if (!isActive()) return false;
      const tableIds: string[] = [];
      for (const n of doomed) {
        if (n.type === "memo") onDeleteMemo(n.id);
        else if (n.type === "table") tableIds.push(n.id);
      }
      if (tableIds.length) onDeleteTables(tableIds);
      return false;
    },
    [onDeleteMemo, onDeleteTables, isActive],
  );

  const handleConnect = useCallback(
    (conn: Connection) => {
      if (!conn.source || !conn.target || !conn.sourceHandle || !conn.targetHandle) return;
      if (conn.source === conn.target) return;
      // 메모에서 시작된 드래그가 기술적으로 연결을 만들 수 있다 — 차단.
      if (memoIds.has(conn.source) || memoIds.has(conn.target)) return;
      // 테이블 레벨 핸들(`s-table-*`/`t-table-*`)에서의 드래그 생성은 컬럼이 정해지지 않으므로 거부.
      if (conn.sourceHandle.startsWith("s-table-") || conn.targetHandle.startsWith("t-table-")) return;
      const fromColumnId = conn.sourceHandle.replace(/^s-/, "").replace(/-[lr]$/, "");
      const toColumnId = conn.targetHandle.replace(/^t-/, "").replace(/-[lr]$/, "");
      const preset = tool === "relation" ? activePreset : DEFAULT_RELATION_PRESET;
      onConnect({
        fromTableId: conn.source,
        fromColumnId,
        toTableId: conn.target,
        toColumnId,
        fromCount: preset.fromCount,
        fromOptional: preset.fromOptional,
        toCount: preset.toCount,
        toOptional: preset.toOptional,
      });
    },
    [onConnect, tool, activePreset, memoIds],
  );

  const handlePaneClick = useCallback(
    (event: React.MouseEvent) => {
      if (tool !== "addTable" && tool !== "addMemo") return;
      const pos = screenToFlowPosition({ x: event.clientX, y: event.clientY });
      if (tool === "addTable") onPlaceTable(pos.x, pos.y);
      else onPlaceMemo(pos.x, pos.y);
      onAfterPlace();
    },
    [tool, screenToFlowPosition, onPlaceTable, onPlaceMemo, onAfterPlace],
  );

  const isPan = tool === "pan";
  const isPlacing = tool === "addTable" || tool === "addMemo";
  // select/marquee 모드에서는 좌클릭 드래그가 선택, 팬은 휠/가운데·오른쪽 버튼. 전용 팬 도구는 어떤 버튼이든 팬.
  const allowMarqueeDrag = tool === "select" || tool === "marquee";
  const cursor = isPlacing || tool === "relation" ? "crosshair" : isPan ? "grab" : "default";

  const fitNodes = useMemo(() => [...tables.map((t) => ({ id: t.id })), ...memos.map((m) => ({ id: m.id }))], [tables, memos]);

  return (
    <div ref={ref} className="erdEditor__canvas" style={{ cursor }}>
      <ReactFlow<ErdNode, RelationEdgeType>
        nodes={nodes}
        edges={edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        onNodesChange={handleNodesChange}
        onBeforeDelete={handleBeforeDelete}
        onConnect={handleConnect}
        onPaneClick={handlePaneClick}
        // 3번째 인자가 함께 끌린 노드 전부다 — 2번째(잡은 노드)만 쓰면 다중 선택 드래그의 나머지가 되돌리기에 안 잡힌다.
        onNodeDragStart={(_e, _node, dragged) => onNodeDragStart(toDragged(dragged))}
        onNodeDragStop={(_e, _node, dragged) => onNodeDragStop(toDragged(dragged))}
        // 선택 사각형을 끌면 onNodeDrag* 대신 이쪽이 불린다.
        onSelectionDragStart={(_e, dragged) => onNodeDragStart(toDragged(dragged))}
        onSelectionDragStop={(_e, dragged) => onNodeDragStop(toDragged(dragged))}
        nodesConnectable={!isPan && !isPlacing}
        nodesDraggable={!isPan}
        elementsSelectable={!isPan}
        panOnDrag={isPan ? true : allowMarqueeDrag ? [1, 2] : true}
        selectionOnDrag={allowMarqueeDrag}
        selectionMode={SelectionMode.Partial}
        multiSelectionKeyCode={["Shift", "Meta", "Control"]}
        deleteKeyCode={["Delete", "Backspace"]}
        fitView
        fitViewOptions={{ padding: 0.3, maxZoom: 1.1, nodes: fitNodes }}
        // 큰 다이어그램(90개 테이블)도 fitView 로 전체를 담을 만큼 낮게.
        minZoom={0.05}
        maxZoom={2}
        translateExtent={[
          [extent.minX, extent.minY],
          [extent.maxX, extent.maxY],
        ]}
        proOptions={{ hideAttribution: true }}
      >
        <Background variant={BackgroundVariant.Dots} gap={20} size={1} color="var(--erd-grid)" />
        <MiniMap<ErdNode>
          maskColor="var(--erd-mask)"
          nodeColor={(node) => {
            if (node.type === "memo") return node.data.memo.color ?? MEMO_COLORS[0];
            if (node.type === "table") return node.data.table.color ?? DEFAULT_TABLE_COLOR;
            return "transparent";
          }}
          nodeStrokeColor={(node) => (node.type === "anchor" ? "transparent" : "var(--color-fg)")}
          nodeStrokeWidth={2}
          nodeBorderRadius={3}
          pannable
          zoomable
          ariaLabel={msg.minimap}
          style={{ background: "var(--color-panel)", border: "1px solid var(--color-edge)" }}
        />
        <Controls showInteractive={false} style={{ background: "var(--color-panel)", border: "1px solid var(--color-edge)" }} />
        <ZoomTitleOverlay tables={tables} widthOf={twOf} />
        {selectedTableIds.length >= 2 && (
          <BulkTableToolbar tableIds={selectedTableIds} onChangeColor={onChangeTableColor} onDelete={onDeleteTables} />
        )}
      </ReactFlow>
    </div>
  );
});

export default EditorCanvas;
