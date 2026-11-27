// 테이블 노드 — nexus TableNode 이식. 헤더 44px·행 29px 는 lib/erd/tableWidth.ts 높이 모델과 맞물린다(erd-editor.css).

import { memo, useEffect, useRef, useState } from "react";
import { Handle, NodeToolbar, Position, type Node, type NodeProps } from "@xyflow/react";
import { ArrowDown, ArrowUp, GripVertical, Pencil, Plus, Trash2, X } from "lucide-react";
import type { ErdColumnPatch, ErdTable } from "../../../lib/erd-types";
import { COLOR_PALETTE, DEFAULT_TABLE_COLOR } from "../../../lib/erd/colors";
import { useMessages } from "../../../i18n/ui-language";
import { useEditorDisplay } from "./EditorContext";
import type { ToolMode } from "./EditorToolContext";

type EditingField = "name" | "type" | "default" | "comment";

export type TableNodeData = {
  table: ErdTable;
  tool: ToolMode;
  isPicked: boolean;
  /** 현재 선택된 테이블 노드 수 — 2개 이상이면 개별 툴바는 캔버스의 일괄 툴바에 양보한다. */
  selectedTableCount: number;
  fkColumnIds: Set<string>;
  onPickTable: (tableId: string) => void;
  onAddColumn: (tableId: string) => void;
  onEditColumn: (tableId: string, columnId: string | null) => void;
  onPatchColumn: (tableId: string, columnId: string, patch: ErdColumnPatch) => void;
  onDeleteColumn: (tableId: string, columnId: string) => void;
  onMoveColumn: (tableId: string, columnId: string, direction: -1 | 1) => void;
  onReorderColumn: (tableId: string, columnId: string, toIndex: number) => void;
  onRenameTable: (tableId: string, name: string) => void;
  onChangeColor: (tableId: string, color: string | null) => void;
  onDeleteTable: (tableId: string) => void;
};

export type TableNodeType = Node<TableNodeData, "table">;

const KeyIcon = () => (
  <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden>
    <circle cx="4.5" cy="8" r="3" fill="none" stroke="currentColor" strokeWidth="1.6" />
    <path d="M7.5 8 H14 M11 8 V10.5 M13 8 V10.5" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" fill="none" />
  </svg>
);

/** Enter = 확정(blur), Escape = 원래 값으로 되돌리고 blur. 인라인 셀 편집 입력 넷이 공유한다. */
function inlineKeyDown(original: string) {
  return (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") e.currentTarget.blur();
    else if (e.key === "Escape") {
      e.currentTarget.value = original;
      e.currentTarget.blur();
    }
  };
}

function TableNode({ data, selected }: NodeProps<TableNodeType>) {
  const {
    table,
    tool,
    isPicked,
    selectedTableCount,
    fkColumnIds,
    onPickTable,
    onAddColumn,
    onEditColumn,
    onPatchColumn,
    onDeleteColumn,
    onMoveColumn,
    onReorderColumn,
    onRenameTable,
    onChangeColor,
    onDeleteTable,
  } = data;
  const msg = useMessages().erdEditor.table;
  const display = useEditorDisplay();
  const isRelationMode = tool === "relation";

  const [editing, setEditing] = useState<{ columnId: string; field: EditingField } | null>(null);

  const startEdit = (columnId: string, field: EditingField) => {
    if (isRelationMode) return;
    setEditing({ columnId, field });
  };

  const commitEdit = (columnId: string, field: EditingField, raw: string, original: string) => {
    setEditing(null);
    const next = field === "comment" ? raw : raw.trim();
    if (next === original) return;
    const patch: ErdColumnPatch =
      field === "name"
        ? { name: next || original }
        : field === "type"
          ? { type: next || original }
          : field === "default"
            ? { defaultValue: next || null }
            : { comment: next || null };
    onPatchColumn(table.id, columnId, patch);
  };

  const handleCardClick = (e: React.MouseEvent) => {
    if (!isRelationMode) return;
    // 직접 동작 보존: 플로팅 툴바(포털이지만 React 트리로 이벤트가 올라온다)·색상 팝오버·컬럼 액션·행 드래그 핸들·제목 입력·연결 핸들.
    if (
      e.target instanceof Element &&
      e.target.closest(
        ".erdEditor__tableToolbar, .erdEditor__colorWrap, .erdEditor__colActions, .erdEditor__colDragHandle, .erdEditor__tableTitleInput, .erdEditor__handle",
      )
    ) {
      return;
    }
    e.stopPropagation();
    onPickTable(table.id);
  };

  // ── 행 드래그 재정렬 ──
  // ⠿ 핸들에서 pointer-capture 드래그. 삽입 인덱스는 커서 Y 를 행 컨테이너의 화면(rect) 기준으로 나눠 구하므로
  // 어떤 캔버스 줌에서도 정확하다.
  const colsRef = useRef<HTMLDivElement>(null);
  const [rowDrag, setRowDrag] = useState<{ columnId: string; fromIdx: number; insIdx: number } | null>(null);

  const startRowDrag = (e: React.PointerEvent<HTMLElement>, columnId: string, fromIdx: number) => {
    if (isRelationMode) return;
    e.preventDefault();
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    setRowDrag({ columnId, fromIdx, insIdx: fromIdx });
  };

  const moveRowDrag = (e: React.PointerEvent) => {
    if (!rowDrag || !colsRef.current) return;
    const rect = colsRef.current.getBoundingClientRect();
    const n = Math.max(table.columns.length, 1);
    const rowH = rect.height / n;
    const ins = Math.max(0, Math.min(n, Math.round((e.clientY - rect.top) / rowH)));
    if (ins !== rowDrag.insIdx) setRowDrag((p) => (p ? { ...p, insIdx: ins } : p));
  };

  const endRowDrag = () => {
    if (!rowDrag) return;
    const { columnId, fromIdx, insIdx } = rowDrag;
    setRowDrag(null);
    // 삽입 인덱스는 경계(0..n)를 센다 — 끌던 행을 먼저 빼면 그 아래 경계는 하나씩 당겨진다.
    const to = insIdx > fromIdx ? insIdx - 1 : insIdx;
    if (to !== fromIdx) onReorderColumn(table.id, columnId, to);
  };

  const [renaming, setRenaming] = useState(false);
  const [draft, setDraft] = useState(table.name);
  const [colorOpen, setColorOpen] = useState(false);
  const colorRef = useRef<HTMLDivElement>(null);

  // 외부에서 테이블 이름이 바뀌면(되돌리기 등) 렌더 중에 draft 를 맞춘다.
  const [prevName, setPrevName] = useState(table.name);
  if (prevName !== table.name) {
    setPrevName(table.name);
    setDraft(table.name);
  }

  useEffect(() => {
    if (!colorOpen) return undefined;
    const onClick = (e: MouseEvent) => {
      if (!(e.target instanceof globalThis.Node && colorRef.current?.contains(e.target))) setColorOpen(false);
    };
    document.addEventListener("mousedown", onClick);
    return () => document.removeEventListener("mousedown", onClick);
  }, [colorOpen]);

  const commitRename = () => {
    setRenaming(false);
    const trimmed = draft.trim();
    if (trimmed && trimmed !== table.name) onRenameTable(table.id, trimmed);
    else setDraft(table.name);
  };

  // 표시 플래그는 viewMode 와 독립 — viewMode 는 초기 선호만 정하고 설정 모달 체크박스로 항목별로 덮는다.
  const showType = display.displayType;
  const showDomain = display.displayDomain;
  const headerColor = table.color ?? DEFAULT_TABLE_COLOR;

  return (
    <div
      className={`erdEditor__table${selected ? " is-selected" : ""}${isRelationMode ? " is-pickable" : ""}${
        isPicked ? " is-pick-source" : ""
      }`}
      onClick={handleCardClick}
    >
      {/* 수직 흐름 라우팅용 테이블 레벨 핸들(컬럼 레벨 좌/우 대신 상/하 부착). */}
      <Handle type="target" position={Position.Top} id="t-table-t" className="erdEditor__handle erdEditor__handle--table" />
      <Handle type="source" position={Position.Top} id="s-table-t" className="erdEditor__handle erdEditor__handle--table" />
      <Handle type="target" position={Position.Bottom} id="t-table-b" className="erdEditor__handle erdEditor__handle--table" />
      <Handle type="source" position={Position.Bottom} id="s-table-b" className="erdEditor__handle erdEditor__handle--table" />
      {/* 플로팅 액션 툴바 — 선택 중에만 노드 위에 포털로 뜬다. 헤더에 상시 버튼을 두지 않아 제목 폭과 높이 모델을 지킨다. */}
      <NodeToolbar
        isVisible={!!selected && !isRelationMode && selectedTableCount <= 1}
        position={Position.Top}
        align="end"
        offset={10}
        className="erdEditor__tableToolbar"
      >
        <button
          type="button"
          className="erdEditor__tableToolbarBtn"
          onClick={() => onAddColumn(table.id)}
          aria-label={msg.addColumn}
          title={msg.addColumn}
        >
          <Plus size={14} />
        </button>
        <div className="erdEditor__colorWrap" ref={colorRef}>
          <button
            type="button"
            className="erdEditor__tableToolbarBtn"
            onClick={() => setColorOpen((p) => !p)}
            aria-label={msg.changeColor}
            title={msg.changeColor}
          >
            <span className="erdEditor__colorSwatch" style={{ background: headerColor }} />
          </button>
          {colorOpen && (
            <div className="erdEditor__colorPopover">
              {COLOR_PALETTE.map((c) => (
                <button
                  key={c}
                  type="button"
                  className="erdEditor__colorChip"
                  style={{ background: c }}
                  onClick={() => {
                    onChangeColor(table.id, c);
                    setColorOpen(false);
                  }}
                  aria-label={msg.pickColor(c)}
                />
              ))}
              <button
                type="button"
                className="erdEditor__colorChip erdEditor__colorChip--clear"
                onClick={() => {
                  onChangeColor(table.id, null);
                  setColorOpen(false);
                }}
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
          onClick={() => onDeleteTable(table.id)}
          aria-label={msg.deleteTable}
          title={msg.deleteTable}
        >
          <Trash2 size={14} />
        </button>
      </NodeToolbar>
      <div className="erdEditor__tableHeader" style={{ background: headerColor }}>
        {renaming ? (
          <input
            className="erdEditor__tableTitleInput nodrag"
            autoFocus
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={commitRename}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitRename();
              else if (e.key === "Escape") {
                setDraft(table.name);
                setRenaming(false);
              }
            }}
          />
        ) : (
          <button
            type="button"
            className="erdEditor__tableTitle"
            onDoubleClick={() => setRenaming(true)}
            title={msg.renameHint}
          >
            {table.name}
          </button>
        )}
        {display.displayComment && table.comment && (
          <span className="erdEditor__tableComment" title={table.comment}>
            {table.comment}
          </span>
        )}
      </div>

      <div className="erdEditor__tableCols" ref={colsRef}>
        {rowDrag && (
          <div
            className="erdEditor__colDropLine"
            // 비율로 두면 행 높이 상수를 몰라도 항상 행 경계에 정확히 붙는다.
            style={{ top: `${(rowDrag.insIdx / Math.max(table.columns.length, 1)) * 100}%` }}
          />
        )}
        {table.columns.length === 0 && <div className="erdEditor__tableColEmpty">{msg.emptyColumns}</div>}
        {table.columns.map((c, idx) => {
          const isFK = fkColumnIds.has(c.id);
          const typeText = showDomain && c.domain ? c.domain : showType ? c.type : "";
          const isEditingField = (field: EditingField) => editing?.columnId === c.id && editing.field === field;
          const editTitle = isRelationMode ? "" : msg.editHint;
          return (
            <div
              key={c.id}
              className={`erdEditor__tableCol${c.isPrimaryKey ? " is-pk-row" : ""}${isFK ? " is-fk-row" : ""}${
                rowDrag?.columnId === c.id ? " is-drag-source" : ""
              }`}
            >
              <button
                type="button"
                className="erdEditor__colDragHandle nodrag"
                onPointerDown={(e) => startRowDrag(e, c.id, idx)}
                onPointerMove={moveRowDrag}
                onPointerUp={endRowDrag}
                onPointerCancel={() => setRowDrag(null)}
                onClick={(e) => e.stopPropagation()}
                aria-label={msg.dragReorder}
                title={msg.dragReorder}
              >
                <GripVertical size={11} />
              </button>
              <Handle type="target" position={Position.Left} id={`t-${c.id}-l`} className="erdEditor__handle erdEditor__handle--target" />
              <Handle
                type="source"
                position={Position.Left}
                id={`s-${c.id}-l`}
                className="erdEditor__handle erdEditor__handle--source erdEditor__handle--left"
              />
              <button
                type="button"
                className={`erdEditor__colKey${c.isPrimaryKey ? " is-pk" : ""}${isFK ? " is-fk" : ""}`}
                onClick={(e) => {
                  e.stopPropagation();
                  if (!isRelationMode) onPatchColumn(table.id, c.id, { isPrimaryKey: !c.isPrimaryKey });
                }}
                aria-label={c.isPrimaryKey ? msg.pkUnsetAria : msg.pkSetAria}
                title={isRelationMode ? "" : c.isPrimaryKey ? msg.pkUnset : msg.pkSet}
                disabled={isRelationMode}
              >
                {(c.isPrimaryKey || isFK) && <KeyIcon />}
              </button>
              {isEditingField("name") ? (
                <input
                  type="text"
                  autoFocus
                  className="erdEditor__colName erdEditor__colInput nodrag"
                  defaultValue={c.name}
                  onBlur={(e) => commitEdit(c.id, "name", e.currentTarget.value, c.name)}
                  onKeyDown={inlineKeyDown(c.name)}
                  onClick={(e) => e.stopPropagation()}
                />
              ) : (
                <button
                  type="button"
                  className="erdEditor__colName"
                  onClick={() => {
                    if (isRelationMode) onPickTable(table.id);
                  }}
                  onDoubleClick={(e) => {
                    e.stopPropagation();
                    startEdit(c.id, "name");
                  }}
                  title={isRelationMode ? msg.pickThisTable : msg.renameHint}
                >
                  {c.name}
                </button>
              )}
              {isEditingField("type") ? (
                <input
                  type="text"
                  autoFocus
                  className="erdEditor__colType erdEditor__colInput nodrag"
                  defaultValue={c.type}
                  placeholder={msg.typePlaceholder}
                  onBlur={(e) => commitEdit(c.id, "type", e.currentTarget.value, c.type)}
                  onKeyDown={inlineKeyDown(c.type)}
                  onClick={(e) => e.stopPropagation()}
                />
              ) : (
                <span
                  className="erdEditor__colType"
                  onDoubleClick={() => startEdit(c.id, "type")}
                  title={isRelationMode ? "" : msg.editType}
                >
                  {typeText}
                  {showType && showDomain && c.domain && c.type && c.domain !== c.type && (
                    <span className="erdEditor__colTypeSep"> · {c.type}</span>
                  )}
                </span>
              )}
              {display.displayNull && (
                <button
                  type="button"
                  className={`erdEditor__colNull ${c.isNullable ? "is-null" : "is-not-null"}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    if (!isRelationMode) onPatchColumn(table.id, c.id, { isNullable: !c.isNullable });
                  }}
                  title={isRelationMode ? "" : msg.toggleNull}
                  disabled={isRelationMode}
                >
                  {c.isNullable ? "NULL" : "NOT NULL"}
                </button>
              )}
              {display.displayDefault &&
                (isEditingField("default") ? (
                  <input
                    type="text"
                    autoFocus
                    className="erdEditor__colDefault erdEditor__colInput nodrag"
                    defaultValue={c.defaultValue ?? ""}
                    placeholder={msg.defaultPlaceholder}
                    onBlur={(e) => commitEdit(c.id, "default", e.currentTarget.value, c.defaultValue ?? "")}
                    onKeyDown={inlineKeyDown(c.defaultValue ?? "")}
                    onClick={(e) => e.stopPropagation()}
                  />
                ) : (
                  <span
                    className={`erdEditor__colDefault${c.defaultValue ? "" : " is-empty"}`}
                    onDoubleClick={() => startEdit(c.id, "default")}
                    title={editTitle || (c.defaultValue ?? "")}
                  >
                    {c.defaultValue ? c.defaultValue : msg.addDefault}
                  </span>
                ))}
              {display.displayComment &&
                (isEditingField("comment") ? (
                  <input
                    type="text"
                    autoFocus
                    className="erdEditor__colComment erdEditor__colInput nodrag"
                    defaultValue={c.comment ?? ""}
                    placeholder={msg.commentPlaceholder}
                    onBlur={(e) => commitEdit(c.id, "comment", e.currentTarget.value, c.comment ?? "")}
                    onKeyDown={inlineKeyDown(c.comment ?? "")}
                    onClick={(e) => e.stopPropagation()}
                  />
                ) : (
                  <span
                    className={`erdEditor__colComment${c.comment ? "" : " is-empty"}`}
                    onDoubleClick={() => startEdit(c.id, "comment")}
                    title={editTitle || (c.comment ?? "")}
                  >
                    {c.comment || msg.addComment}
                  </span>
                ))}
              <div className="erdEditor__colActions">
                <button
                  type="button"
                  className="erdEditor__colReorder"
                  onClick={(e) => {
                    e.stopPropagation();
                    onMoveColumn(table.id, c.id, -1);
                  }}
                  disabled={idx === 0}
                  aria-label={msg.moveUp}
                  title={msg.moveUp}
                >
                  <ArrowUp size={12} />
                </button>
                <button
                  type="button"
                  className="erdEditor__colReorder"
                  onClick={(e) => {
                    e.stopPropagation();
                    onMoveColumn(table.id, c.id, 1);
                  }}
                  disabled={idx === table.columns.length - 1}
                  aria-label={msg.moveDown}
                  title={msg.moveDown}
                >
                  <ArrowDown size={12} />
                </button>
                <button
                  type="button"
                  className="erdEditor__colReorder"
                  onClick={(e) => {
                    e.stopPropagation();
                    onEditColumn(table.id, c.id);
                  }}
                  aria-label={msg.editColumn}
                  title={msg.editColumn}
                >
                  <Pencil size={12} />
                </button>
                <button
                  type="button"
                  className="erdEditor__colDelete"
                  onClick={(e) => {
                    e.stopPropagation();
                    onDeleteColumn(table.id, c.id);
                  }}
                  aria-label={msg.deleteColumn}
                  title={msg.deleteColumn}
                >
                  <X size={12} />
                </button>
              </div>
              <Handle type="source" position={Position.Right} id={`s-${c.id}-r`} className="erdEditor__handle erdEditor__handle--source" />
              <Handle
                type="target"
                position={Position.Right}
                id={`t-${c.id}-r`}
                className="erdEditor__handle erdEditor__handle--target erdEditor__handle--right"
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}

export default memo(TableNode);
