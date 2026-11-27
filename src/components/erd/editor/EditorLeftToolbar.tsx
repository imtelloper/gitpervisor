// 왼쪽 도구줄 — nexus EditorLeftToolbar 이식. 선택/영역/이동 · 테이블·메모 추가 · 자동 정렬/색상 · 관계 프리셋 · 호버 정보 · L/P 뷰.

import { memo } from "react";
import { Hand, Info, LayoutGrid, MousePointer2, Palette, SquareDashed, StickyNote, Table2 } from "lucide-react";
import type { ErdEndCount, ErdViewMode } from "../../../lib/erd-types";
import { RELATION_PRESETS } from "../../../lib/erd/presets";
import { useMessages } from "../../../i18n/ui-language";
import { useEditorTool, type ToolMode } from "./EditorToolContext";

type Props = {
  viewMode: ErdViewMode;
  onChangeViewMode: (v: ErdViewMode) => void;
  showRelationInfo: boolean;
  onToggleRelationInfo: () => void;
  onAutoLayout: () => void;
  onAutoColor: () => void;
};

const cn = (...xs: (string | false | undefined)[]) => xs.filter(Boolean).join(" ");

// 한쪽 끝 까마귀발 글리프 — 아이콘은 사용자가 "적용"하는 TO 쪽 카디널리티다(FROM 은 항상 부모 ONE-필수).
// viewBox 0 0 32 16, 연결선 y=8.
const IconRelationPreset = ({ count, optional }: { count: ErdEndCount; optional: boolean }) => {
  const s = { stroke: "currentColor", strokeWidth: 1.7, fill: "none" as const };
  const line = (toX: number) => <path d={`M2 8 H${toX}`} {...s} strokeLinecap="round" />;

  if (count === "ONE" && !optional) {
    return (
      <svg viewBox="0 0 32 16" width="28" height="16" aria-hidden>
        {line(20)}
        <g {...s} strokeLinecap="round">
          <path d="M22 3 V13" />
          <path d="M27 3 V13" />
        </g>
      </svg>
    );
  }
  if (count === "ONE" && optional) {
    return (
      <svg viewBox="0 0 32 16" width="28" height="16" aria-hidden>
        {line(15)}
        <g {...s} strokeLinecap="round">
          <circle cx="19" cy="8" r="3.2" />
          <path d="M27 3 V13" />
        </g>
      </svg>
    );
  }
  if (count === "MANY" && !optional) {
    return (
      <svg viewBox="0 0 32 16" width="28" height="16" aria-hidden>
        {line(19)}
        <g {...s} strokeLinecap="round" strokeLinejoin="round">
          <path d="M19 3 V13" />
          <path d="M19 8 L30 3" />
          <path d="M19 8 L30 13" />
          <path d="M19 8 L30 8" />
        </g>
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 32 16" width="28" height="16" aria-hidden>
      {line(14)}
      <g {...s} strokeLinecap="round" strokeLinejoin="round">
        <circle cx="17" cy="8" r="2.8" />
        <path d="M20 8 L30 3" />
        <path d="M20 8 L30 13" />
        <path d="M20 8 L30 8" />
      </g>
    </svg>
  );
};

/** L/P 토글 — 둘 다 켜짐 = BOTH, 하나만 = 그 모드, 둘 다 끄려 하면 남은 쪽으로. */
export function nextViewMode(current: ErdViewMode, toggle: "logical" | "physical"): ErdViewMode {
  const logical = (current === "LOGICAL" || current === "BOTH") !== (toggle === "logical");
  const physical = (current === "PHYSICAL" || current === "BOTH") !== (toggle === "physical");
  if (!logical && !physical) return toggle === "logical" ? "PHYSICAL" : "LOGICAL";
  return logical && physical ? "BOTH" : logical ? "LOGICAL" : "PHYSICAL";
}

function EditorLeftToolbarImpl({ viewMode, onChangeViewMode, showRelationInfo, onToggleRelationInfo, onAutoLayout, onAutoColor }: Props) {
  const msg = useMessages().erdEditor.tools;
  const { tool, setTool, activePresetId, setActivePresetId } = useEditorTool();
  const logicalOn = viewMode === "LOGICAL" || viewMode === "BOTH";
  const physicalOn = viewMode === "PHYSICAL" || viewMode === "BOTH";

  const modeBtn = (mode: ToolMode, title: string, icon: React.ReactNode) => (
    <button
      type="button"
      className={cn("erdEditor__toolBtn", tool === mode && "is-active")}
      onClick={() => setTool(mode)}
      title={title}
      aria-pressed={tool === mode}
    >
      {icon}
    </button>
  );

  return (
    <aside className="erdEditor__toolbar" aria-label={msg.aria}>
      {modeBtn("select", msg.select, <MousePointer2 size={17} />)}
      {modeBtn("marquee", msg.marquee, <SquareDashed size={17} />)}
      {modeBtn("pan", msg.pan, <Hand size={17} />)}

      <div className="erdEditor__toolDivider" />

      {modeBtn("addTable", msg.addTable, <Table2 size={17} />)}
      {modeBtn("addMemo", msg.addMemo, <StickyNote size={17} />)}

      <div className="erdEditor__toolDivider" />

      <button type="button" className="erdEditor__toolBtn" onClick={onAutoLayout} title={msg.autoLayout} aria-label={msg.autoLayout}>
        <LayoutGrid size={17} />
      </button>
      <button type="button" className="erdEditor__toolBtn" onClick={onAutoColor} title={msg.autoColor} aria-label={msg.autoColor}>
        <Palette size={17} />
      </button>

      <div className="erdEditor__toolDivider" />

      {RELATION_PRESETS.map((p) => (
        <button
          key={p.id}
          type="button"
          className={cn(
            "erdEditor__toolBtn",
            "erdEditor__toolBtn--preset",
            tool === "relation" && activePresetId === p.id && "is-active",
          )}
          onClick={() => {
            setActivePresetId(p.id);
            setTool("relation");
          }}
          title={msg.preset(p.label)}
          aria-pressed={tool === "relation" && activePresetId === p.id}
        >
          <IconRelationPreset count={p.toCount} optional={p.toOptional} />
        </button>
      ))}

      <div className="erdEditor__toolDivider" />

      <button
        type="button"
        className={cn("erdEditor__toolBtn", showRelationInfo && "is-active")}
        onClick={onToggleRelationInfo}
        title={showRelationInfo ? msg.relationInfoOn : msg.relationInfoOff}
        aria-pressed={showRelationInfo}
      >
        <Info size={17} />
      </button>

      <div className="erdEditor__toolDivider" />

      <button
        type="button"
        className={cn("erdEditor__toolBtn", "erdEditor__toolBtn--text", logicalOn && "is-active")}
        onClick={() => onChangeViewMode(nextViewMode(viewMode, "logical"))}
        title={msg.logical}
        aria-pressed={logicalOn}
      >
        L
      </button>
      <button
        type="button"
        className={cn("erdEditor__toolBtn", "erdEditor__toolBtn--text", physicalOn && "is-active")}
        onClick={() => onChangeViewMode(nextViewMode(viewMode, "physical"))}
        title={msg.physical}
        aria-pressed={physicalOn}
      >
        P
      </button>
    </aside>
  );
}

export default memo(EditorLeftToolbarImpl);
