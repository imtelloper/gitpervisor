// 메모 노드 — nexus MemoNode 이식. 7색·더블클릭 작성·크기 조절.

import { memo, useEffect, useRef, useState } from "react";
import { NodeResizer, type Node, type NodeProps } from "@xyflow/react";
import { X } from "lucide-react";
import type { ErdMemo, ErdMemoPatch } from "../../../lib/erd-types";
import { useMessages } from "../../../i18n/ui-language";

export type MemoNodeData = {
  memo: ErdMemo;
  onUpdate: (memoId: string, patch: ErdMemoPatch) => void;
  onDelete: (memoId: string) => void;
};

export type MemoNodeType = Node<MemoNodeData, "memo">;

// 메모 배경은 사용자 데이터 색이라 테마를 따르지 않는다(글자는 css 에서 어두운 색 고정).
export const MEMO_COLORS = [
  "#f6e58d", // 노랑(기본)
  "#ffbe76", // 주황
  "#a1d6b2", // 초록
  "#9ad0f5", // 파랑
  "#d4a5e8", // 보라
  "#ff7979", // 빨강
  "#dfe4ea", // 회색
];

function MemoNodeImpl({ data, selected }: NodeProps<MemoNodeType>) {
  const { memo: m, onUpdate, onDelete } = data;
  const msg = useMessages().erdEditor.memo;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(m.content);
  const [colorOpen, setColorOpen] = useState(false);
  const colorRef = useRef<HTMLDivElement>(null);

  // 외부에서 메모 내용이 바뀌면(되돌리기 등) 렌더 중에 draft 를 맞춘다.
  const [prevContent, setPrevContent] = useState(m.content);
  if (prevContent !== m.content) {
    setPrevContent(m.content);
    setDraft(m.content);
  }

  useEffect(() => {
    if (!colorOpen) return undefined;
    const onClick = (e: MouseEvent) => {
      if (!(e.target instanceof globalThis.Node && colorRef.current?.contains(e.target))) setColorOpen(false);
    };
    document.addEventListener("mousedown", onClick);
    return () => document.removeEventListener("mousedown", onClick);
  }, [colorOpen]);

  const commit = () => {
    setEditing(false);
    if (draft !== m.content) onUpdate(m.id, { content: draft });
  };

  const bg = m.color ?? MEMO_COLORS[0];

  return (
    <div
      className={`erdEditor__memo ${selected ? "is-selected" : ""}`}
      style={{ background: bg, width: m.width, height: m.height }}
      onDoubleClick={() => setEditing(true)}
    >
      <NodeResizer
        minWidth={140}
        minHeight={80}
        isVisible={selected}
        handleClassName="erdEditor__memoResizeHandle"
        lineClassName="erdEditor__memoResizeLine"
        onResizeEnd={(_e, params) => {
          onUpdate(m.id, { width: Math.round(params.width), height: Math.round(params.height) });
        }}
      />

      <div className="erdEditor__memoActions">
        <div className="erdEditor__memoColorWrap" ref={colorRef}>
          <button
            type="button"
            className="erdEditor__memoActionBtn"
            onClick={(e) => {
              e.stopPropagation();
              setColorOpen((p) => !p);
            }}
            title={msg.changeColor}
            aria-label={msg.changeColor}
          >
            <span className="erdEditor__memoColorDot" style={{ background: bg }} />
          </button>
          {colorOpen && (
            <div className="erdEditor__memoColorPopover">
              {MEMO_COLORS.map((c) => (
                <button
                  key={c}
                  type="button"
                  className="erdEditor__memoColorChip"
                  style={{ background: c }}
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdate(m.id, { color: c });
                    setColorOpen(false);
                  }}
                  aria-label={msg.pickColor(c)}
                />
              ))}
            </div>
          )}
        </div>
        <button
          type="button"
          className="erdEditor__memoActionBtn"
          onClick={(e) => {
            e.stopPropagation();
            onDelete(m.id);
          }}
          title={msg.delete}
          aria-label={msg.delete}
        >
          <X size={13} />
        </button>
      </div>

      {editing ? (
        <textarea
          className="erdEditor__memoTextarea nodrag"
          autoFocus
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              setDraft(m.content);
              setEditing(false);
            }
          }}
          placeholder={msg.placeholder}
        />
      ) : (
        <div className="erdEditor__memoContent">{m.content || <span className="erdEditor__memoEmpty">{msg.empty}</span>}</div>
      )}
    </div>
  );
}

export default memo(MemoNodeImpl);
