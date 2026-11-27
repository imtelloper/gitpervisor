// 상단바 — nexus EditorTopBar 이식 + 테이블 수·스키마 다시 읽기(DOCS/erd-design.md §1.2).

import { useState } from "react";
import { Download, LayoutGrid, Palette, RefreshCw, Redo2, Settings, Undo2 } from "lucide-react";
import { useMessages } from "../../../i18n/ui-language";

export type SaveStatus = "idle" | "saving" | "saved" | "error";

type Props = {
  projectName: string;
  tableCount: number;
  saveStatus: SaveStatus;
  canUndo: boolean;
  canRedo: boolean;
  onBack: () => void;
  onUndo: () => void;
  onRedo: () => void;
  onRename: (name: string) => void;
  onAddTable: () => void;
  onAutoLayout: () => void;
  onAutoColor: () => void;
  onOpenSettings: () => void;
  onOpenExport: () => void;
  /** 있을 때만 "스키마 다시 읽기" 버튼을 그린다. */
  onResyncSchema?: () => void;
  resyncing?: boolean;
};

export default function EditorTopBar({
  projectName,
  tableCount,
  saveStatus,
  canUndo,
  canRedo,
  onBack,
  onUndo,
  onRedo,
  onRename,
  onAddTable,
  onAutoLayout,
  onAutoColor,
  onOpenSettings,
  onOpenExport,
  onResyncSchema,
  resyncing,
}: Props) {
  const msg = useMessages().erdEditor.topBar;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(projectName);

  // 외부에서 프로젝트 이름이 바뀌면(설정 모달) 렌더 중에 draft 를 맞춘다.
  const [prevName, setPrevName] = useState(projectName);
  if (prevName !== projectName) {
    setPrevName(projectName);
    setDraft(projectName);
  }

  const commit = () => {
    setEditing(false);
    const trimmed = draft.trim();
    if (trimmed && trimmed !== projectName) onRename(trimmed);
    else setDraft(projectName);
  };

  const statusLabel =
    saveStatus === "saving" ? msg.saving : saveStatus === "saved" ? msg.saved : saveStatus === "error" ? msg.saveFailed : "";

  return (
    <header className="erdEditor__topBar">
      <div className="erdEditor__topLeft">
        <button type="button" className="erdEditor__topBack" onClick={onBack} aria-label={msg.backAria}>
          {msg.backToList}
        </button>
        <div className="erdEditor__topHistory">
          <button
            type="button"
            className="erdEditor__iconBtn erdEditor__iconBtn--history"
            onClick={onUndo}
            disabled={!canUndo}
            aria-label={msg.undo}
            title={msg.undo}
          >
            <Undo2 size={14} />
          </button>
          <button
            type="button"
            className="erdEditor__iconBtn erdEditor__iconBtn--history"
            onClick={onRedo}
            disabled={!canRedo}
            aria-label={msg.redo}
            title={msg.redo}
          >
            <Redo2 size={14} />
          </button>
        </div>
      </div>

      <div className="erdEditor__topTitleWrap">
        {editing ? (
          <input
            className="erdEditor__topTitleInput"
            autoFocus
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={commit}
            onKeyDown={(e) => {
              if (e.key === "Enter") commit();
              else if (e.key === "Escape") {
                setDraft(projectName);
                setEditing(false);
              }
            }}
          />
        ) : (
          <button type="button" className="erdEditor__topTitle" onDoubleClick={() => setEditing(true)} title={msg.renameHint}>
            {projectName}
          </button>
        )}
        <span className="erdEditor__topCount">{msg.tableCount(tableCount)}</span>
      </div>

      <div className="erdEditor__topRight">
        {statusLabel && <span className={`erdEditor__topStatus erdEditor__topStatus--${saveStatus}`}>{statusLabel}</span>}
        {onResyncSchema && (
          <button
            type="button"
            className="erdEditor__topResync"
            onClick={onResyncSchema}
            disabled={resyncing}
            title={msg.resyncTitle}
          >
            <RefreshCw size={13} className={resyncing ? "animate-spin" : undefined} />
            {msg.resync}
          </button>
        )}
        <button type="button" className="erdEditor__topAddBtn" onClick={onAddTable}>
          {msg.addTable}
        </button>
        <button type="button" className="erdEditor__iconBtn" onClick={onAutoLayout} aria-label={msg.autoLayout} title={msg.autoLayout}>
          <LayoutGrid size={15} />
        </button>
        <button type="button" className="erdEditor__iconBtn" onClick={onAutoColor} aria-label={msg.autoColor} title={msg.autoColor}>
          <Palette size={15} />
        </button>
        <button type="button" className="erdEditor__iconBtn" onClick={onOpenExport} aria-label={msg.exportTitle} title={msg.exportTitle}>
          <Download size={15} />
        </button>
        <button type="button" className="erdEditor__iconBtn" onClick={onOpenSettings} aria-label={msg.settings} title={msg.settings}>
          <Settings size={15} />
        </button>
      </div>
    </header>
  );
}
