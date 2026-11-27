// 컬럼 상세 편집 모달 — nexus ColumnEditor 이식. column = null 이면 새 컬럼.

import { useEffect, useState } from "react";
import { X } from "lucide-react";
import type { ErdColumn, ErdColumnCreate } from "../../../lib/erd-types";
import { useMessages } from "../../../i18n/ui-language";

// 타입 이름은 SQL 식별자라 번역하지 않는다.
const COMMON_TYPES = [
  "bigint",
  "int",
  "smallint",
  "varchar",
  "text",
  "char",
  "boolean",
  "date",
  "timestamp",
  "numeric",
  "double",
  "uuid",
  "json",
  "jsonb",
];

/** 새 컬럼·수정 둘 다 전 필드를 보낸다 — ErdColumnCreate 의 필수 필드만 고정한 모양이라 Patch 로도 그대로 쓰인다. */
export type ColumnEditorValue = Required<Omit<ErdColumnCreate, "sortOrder">>;

type Props = {
  tableName: string;
  column: ErdColumn | null;
  onClose: () => void;
  onSave: (data: ColumnEditorValue) => Promise<void>;
};

export default function ColumnEditor({ tableName, column, onClose, onSave }: Props) {
  const msg = useMessages().erdEditor.column;
  const [name, setName] = useState(column?.name ?? "");
  const [type, setType] = useState(column?.type ?? "varchar");
  const [domain, setDomain] = useState(column?.domain ?? "");
  const [isPrimaryKey, setIsPrimaryKey] = useState(column?.isPrimaryKey ?? false);
  const [isNullable, setIsNullable] = useState(column?.isNullable ?? true);
  const [defaultValue, setDefaultValue] = useState(column?.defaultValue ?? "");
  const [comment, setComment] = useState(column?.comment ?? "");
  const [pending, setPending] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setPending(true);
    try {
      await onSave({
        name: name.trim(),
        type: type.trim() || "varchar",
        domain: domain.trim() || null,
        isPrimaryKey,
        isNullable,
        defaultValue: defaultValue || null,
        comment: comment || null,
      });
    } finally {
      setPending(false);
    }
  };

  return (
    <div className="erdEditor__modalBackdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className="erdEditor__modal" onSubmit={(e) => void submit(e)} aria-modal="true" role="dialog">
        <header className="erdEditor__modalHeader">
          <h2 className="erdEditor__modalTitle">
            {column ? msg.editTitle : msg.newTitle}
            <span className="erdEditor__modalCtx">{tableName}</span>
          </h2>
          <button type="button" className="erdEditor__modalClose" onClick={onClose} aria-label={msg.close}>
            <X size={16} />
          </button>
        </header>

        <div className="erdEditor__modalBody">
          <div className="erdEditor__modalRow">
            <label className="erdEditor__field">
              <span>{msg.name}</span>
              <input
                value={name}
                onChange={(e) => setName(e.target.value)}
                autoFocus
                required
                maxLength={80}
                placeholder={msg.namePlaceholder}
                disabled={pending}
              />
            </label>
            <label className="erdEditor__field">
              <span>{msg.type}</span>
              <input
                value={type}
                onChange={(e) => setType(e.target.value)}
                list="erd-common-types"
                maxLength={80}
                placeholder="varchar"
                disabled={pending}
              />
              <datalist id="erd-common-types">
                {COMMON_TYPES.map((t) => (
                  <option key={t} value={t} />
                ))}
              </datalist>
            </label>
          </div>

          <label className="erdEditor__field">
            <span>{msg.domain}</span>
            <input
              value={domain}
              onChange={(e) => setDomain(e.target.value)}
              maxLength={80}
              placeholder={msg.domainPlaceholder}
              disabled={pending}
            />
          </label>

          <div className="erdEditor__modalRow">
            <label className="erdEditor__check">
              <input type="checkbox" checked={isPrimaryKey} onChange={(e) => setIsPrimaryKey(e.target.checked)} disabled={pending} />
              <span>{msg.primaryKey}</span>
            </label>
            <label className="erdEditor__check">
              <input type="checkbox" checked={!isNullable} onChange={(e) => setIsNullable(!e.target.checked)} disabled={pending} />
              <span>NOT NULL</span>
            </label>
          </div>

          <label className="erdEditor__field">
            <span>{msg.defaultValue}</span>
            <input
              value={defaultValue}
              onChange={(e) => setDefaultValue(e.target.value)}
              maxLength={160}
              placeholder={msg.defaultPlaceholder}
              disabled={pending}
            />
          </label>

          <label className="erdEditor__field">
            <span>{msg.comment}</span>
            <textarea
              value={comment}
              onChange={(e) => setComment(e.target.value)}
              rows={2}
              maxLength={500}
              placeholder={msg.commentPlaceholder}
              disabled={pending}
            />
          </label>
        </div>

        <footer className="erdEditor__modalFooter">
          <button type="button" className="erdEditor__btn" onClick={onClose} disabled={pending}>
            {msg.cancel}
          </button>
          <button type="submit" className="erdEditor__btn erdEditor__btn--primary" disabled={pending || !name.trim()}>
            {pending ? msg.saving : column ? msg.save : msg.add}
          </button>
        </footer>
      </form>
    </div>
  );
}
