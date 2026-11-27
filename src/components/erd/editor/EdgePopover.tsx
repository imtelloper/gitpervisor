// 관계 팝오버 — 관계선 클릭 위치에 뜬다(nexus EdgePopover 이식). FROM/TO 카디널리티·식별·레이블·삭제.

import { useEffect, useState } from "react";
import { X } from "lucide-react";
import type { ErdEndCount, ErdRelation, ErdRelationPatch } from "../../../lib/erd-types";
import { useMessages } from "../../../i18n/ui-language";

type Props = {
  relation: ErdRelation;
  x: number;
  y: number;
  fromTableName: string;
  fromColumnName: string;
  toTableName: string;
  toColumnName: string;
  onClose: () => void;
  onSave: (patch: ErdRelationPatch) => Promise<void>;
  /** 확인은 부모가 받는다(askConfirm) — 여기서는 요청만. */
  onDelete: () => void;
};

export default function EdgePopover({
  relation,
  x,
  y,
  fromTableName,
  fromColumnName,
  toTableName,
  toColumnName,
  onClose,
  onSave,
  onDelete,
}: Props) {
  const msg = useMessages().erdEditor.edge;
  const [fromCount, setFromCount] = useState<ErdEndCount>(relation.fromCount);
  const [fromOptional, setFromOptional] = useState(relation.fromOptional);
  const [toCount, setToCount] = useState<ErdEndCount>(relation.toCount);
  const [toOptional, setToOptional] = useState(relation.toOptional);
  const [identifying, setIdentifying] = useState(relation.identifying);
  const [label, setLabel] = useState(relation.label ?? "");
  const [pending, setPending] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const commit = async () => {
    setPending(true);
    try {
      await onSave({ fromCount, fromOptional, toCount, toOptional, identifying, label: label.trim() || null });
    } finally {
      setPending(false);
    }
  };

  // 뷰포트 안쪽으로 대략 제한한다.
  const left = Math.min(x, window.innerWidth - 290);
  const top = Math.min(y, window.innerHeight - 320);

  return (
    <>
      <div className="erdEditor__edgePopBackdrop" onMouseDown={onClose} />
      <div className="erdEditor__edgePop" style={{ left, top }} onMouseDown={(e) => e.stopPropagation()}>
        <div className="erdEditor__edgePopHead">
          <span className="erdEditor__edgePopHeadLabel">{msg.popTitle}</span>
          <button type="button" className="erdEditor__edgePopClose" onClick={onClose} aria-label={msg.close}>
            <X size={14} />
          </button>
        </div>

        <div className="erdEditor__edgePopBody">
          <div className="erdEditor__edgePopRefs">
            <div>
              <strong>{fromTableName}</strong>.{fromColumnName}
            </div>
            <div className="erdEditor__edgePopArrow">↕</div>
            <div>
              <strong>{toTableName}</strong>.{toColumnName}
            </div>
          </div>

          <EndpointEditor
            label={msg.from}
            count={fromCount}
            optional={fromOptional}
            onCount={setFromCount}
            onOptional={setFromOptional}
            disabled={pending}
          />
          <EndpointEditor
            label={msg.to}
            count={toCount}
            optional={toOptional}
            onCount={setToCount}
            onOptional={setToOptional}
            disabled={pending}
          />

          <label className="erdEditor__edgePopCheck">
            <input
              type="checkbox"
              checked={identifying}
              onChange={(e) => setIdentifying(e.target.checked)}
              disabled={pending}
            />
            <span>{msg.identifyingCheck}</span>
          </label>

          <label className="erdEditor__edgePopField">
            <span>{msg.label}</span>
            <input
              type="text"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder={msg.labelPlaceholder}
              maxLength={60}
              disabled={pending}
            />
          </label>
        </div>

        <div className="erdEditor__edgePopFoot">
          <button type="button" className="erdEditor__edgePopBtnDanger" onClick={onDelete} disabled={pending}>
            {msg.delete}
          </button>
          <button type="button" className="erdEditor__edgePopBtn" onClick={() => void commit()} disabled={pending}>
            {pending ? msg.saving : msg.done}
          </button>
        </div>
      </div>
    </>
  );
}

function EndpointEditor({
  label,
  count,
  optional,
  onCount,
  onOptional,
  disabled,
}: {
  label: string;
  count: ErdEndCount;
  optional: boolean;
  onCount: (v: ErdEndCount) => void;
  onOptional: (v: boolean) => void;
  disabled?: boolean;
}) {
  const msg = useMessages().erdEditor.edge;
  return (
    <div className="erdEditor__edgePopEnd">
      <span className="erdEditor__edgePopEndLabel">{label}</span>
      <div className="erdEditor__edgePopEndRow">
        <label className="erdEditor__edgePopRadio">
          <input type="radio" checked={count === "ONE"} onChange={() => onCount("ONE")} disabled={disabled} />
          <span>{msg.one}</span>
        </label>
        <label className="erdEditor__edgePopRadio">
          <input type="radio" checked={count === "MANY"} onChange={() => onCount("MANY")} disabled={disabled} />
          <span>{msg.many}</span>
        </label>
        <label className="erdEditor__edgePopRadio">
          <input type="checkbox" checked={optional} onChange={(e) => onOptional(e.target.checked)} disabled={disabled} />
          <span>{msg.optional}</span>
        </label>
      </div>
    </div>
  );
}
