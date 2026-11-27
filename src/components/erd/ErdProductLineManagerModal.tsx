import { Check, GripVertical, Loader2, Pencil, Plus, Trash2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { ErdProductLine } from "../../lib/erd-types";
import { errorMessage, ipc } from "../../lib/ipc";
import { ErdButton, ErdError, ErdModal, erdInputClass } from "./ErdModal";

/** 제품군 추가·이름 변경·삭제·드래그 순서 — nexus ErdProductLineManagerModal. */
export function ErdProductLineManagerModal({ onClose, onChanged }: { onClose: () => void; onChanged: () => void }) {
  const msg = useMessages();
  const t = msg.erd.productLines;
  const [lines, setLines] = useState<ErdProductLine[]>([]);
  const [loading, setLoading] = useState(true);
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editName, setEditName] = useState("");
  const [confirmingId, setConfirmingId] = useState<string | null>(null);
  const [error, setError] = useState("");
  const savingRef = useRef(false); // 인라인 저장 이중 호출 방지 (onBlur + 저장 버튼)
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [overIndex, setOverIndex] = useState<number | null>(null);

  const load = useCallback(async () => {
    try {
      setLines(await ipc.erdProductLinesList());
    } catch (e) {
      setError(t.loadFailed(errorMessage(e)));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void load();
  }, [load]);

  const refresh = () => {
    void load();
    onChanged();
  };

  const handleAdd = async () => {
    const name = newName.trim();
    if (!name || busy) return;
    setBusy(true);
    setError("");
    try {
      const res = await ipc.erdProductLineCreate({ name });
      // 같은 이름이면 백엔드가 기존 것을 돌려준다.
      const existed = lines.some((l) => l.id === res.id);
      setError(existed ? t.alreadyExists : "");
      if (!existed) setNewName("");
      refresh();
    } catch (e) {
      setError(t.addFailed(errorMessage(e)));
    } finally {
      setBusy(false);
    }
  };

  const startEdit = (pl: ErdProductLine) => {
    setConfirmingId(null);
    setEditingId(pl.id);
    setEditName(pl.name);
  };

  const saveEdit = async (pl: ErdProductLine) => {
    const name = editName.trim();
    setEditingId(null);
    if (!name || name === pl.name || savingRef.current) return;
    savingRef.current = true;
    setError("");
    try {
      await ipc.erdProductLineUpdate(pl.id, { name });
      refresh();
    } catch (e) {
      setError(t.renameFailed(errorMessage(e)));
      void load();
    } finally {
      savingRef.current = false;
    }
  };

  const handleDelete = async (pl: ErdProductLine) => {
    setConfirmingId(null);
    setError("");
    try {
      await ipc.erdProductLineDelete(pl.id);
      refresh();
    } catch (e) {
      setError(t.deleteFailed(errorMessage(e)));
    }
  };

  // 드래그로 순서 변경 → 낙관적 반영 후 sortOrder 일괄 저장
  const onDropAt = (to: number) => {
    const from = dragIndex;
    setDragIndex(null);
    setOverIndex(null);
    if (from === null || from === to) return;
    const next = [...lines];
    const [moved] = next.splice(from, 1);
    next.splice(to, 0, moved);
    setLines(next);
    setError("");
    ipc
      .erdProductLinesReorder(next.map((pl, i) => ({ productLineId: pl.id, sortOrder: i })))
      .then(onChanged)
      .catch((e) => {
        setError(t.reorderFailed(errorMessage(e)));
        void load();
      });
  };

  const iconBtn = "rounded p-1 text-fg-dim hover:bg-raised hover:text-fg";

  return (
    <ErdModal
      title={t.title}
      onClose={onClose}
      escDisabled={!!editingId || !!confirmingId}
      footer={<ErdButton onClick={onClose}>{msg.erd.common.close}</ErdButton>}
    >
      <div className="flex gap-2">
        <input
          className={erdInputClass}
          placeholder={t.newPlaceholder}
          value={newName}
          onChange={(e) => setNewName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void handleAdd();
          }}
        />
        <ErdButton primary onClick={() => void handleAdd()} disabled={busy || !newName.trim()}>
          {busy ? <Loader2 size={14} className="animate-spin" /> : <Plus size={14} />}
          {t.add}
        </ErdButton>
      </div>

      <ErdError text={error} />

      {loading ? (
        <div role="status" className="flex items-center gap-2 py-4 text-[13px] text-fg-dim">
          <Loader2 size={14} className="animate-spin" />
          {msg.erd.common.loading}
        </div>
      ) : lines.length === 0 ? (
        <p className="py-4 text-center text-[13px] text-fg-dim">{t.empty}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {lines.map((pl, idx) => (
            <li
              key={pl.id}
              className={`rounded border ${
                overIndex === idx && dragIndex !== null && dragIndex !== idx
                  ? "border-accent"
                  : "border-edge"
              } ${dragIndex === idx ? "opacity-50" : ""}`}
              draggable={editingId !== pl.id && confirmingId !== pl.id}
              onDragStart={() => setDragIndex(idx)}
              onDragOver={(e) => {
                e.preventDefault();
                if (overIndex !== idx) setOverIndex(idx);
              }}
              onDrop={(e) => {
                e.preventDefault();
                onDropAt(idx);
              }}
              onDragEnd={() => {
                setDragIndex(null);
                setOverIndex(null);
              }}
            >
              <div className="flex items-center gap-2 px-2 py-1.5">
                <span title={t.dragHint} className="cursor-grab text-fg-dim">
                  <GripVertical size={15} />
                </span>
                {editingId === pl.id ? (
                  <input
                    className={`${erdInputClass} py-1`}
                    value={editName}
                    autoFocus
                    onChange={(e) => setEditName(e.target.value)}
                    onBlur={() => void saveEdit(pl)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void saveEdit(pl);
                      else if (e.key === "Escape") setEditingId(null);
                    }}
                  />
                ) : (
                  <span className="min-w-0 flex-1 truncate text-[13px]">{pl.name}</span>
                )}
                <span title={t.countTitle} className="shrink-0 rounded bg-raised px-1.5 py-0.5 text-[11px] text-fg-dim">
                  {t.count(pl.erdCount)}
                </span>
                {editingId === pl.id ? (
                  <button
                    title={t.save}
                    className={iconBtn}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => void saveEdit(pl)}
                  >
                    <Check size={15} />
                  </button>
                ) : (
                  <button title={t.rename} className={iconBtn} onClick={() => startEdit(pl)}>
                    <Pencil size={14} />
                  </button>
                )}
                {editingId !== pl.id && (
                  <button
                    title={t.delete}
                    className="rounded p-1 text-fg-dim hover:bg-danger/15 hover:text-danger"
                    onClick={() => setConfirmingId(pl.id)}
                  >
                    <Trash2 size={14} />
                  </button>
                )}
              </div>
              {confirmingId === pl.id && (
                <div className="flex items-center justify-between gap-2 border-t border-edge bg-danger/10 px-3 py-2 text-[12px]">
                  <span>{pl.erdCount > 0 ? t.confirmUsed(pl.erdCount) : t.confirmPlain}</span>
                  <div className="flex shrink-0 gap-1">
                    <ErdButton danger onClick={() => void handleDelete(pl)}>
                      {t.delete}
                    </ErdButton>
                    <ErdButton onClick={() => setConfirmingId(null)}>{msg.erd.common.cancel}</ErdButton>
                  </div>
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
    </ErdModal>
  );
}
