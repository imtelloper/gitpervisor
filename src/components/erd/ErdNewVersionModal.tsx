import { GitBranchPlus, Loader2 } from "lucide-react";
import { useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { ErdProjectSummary } from "../../lib/erd-types";
import { errorMessage, ipc } from "../../lib/ipc";
import { useErd } from "../../stores/erd";
import { ErdButton, ErdError, ErdField, ErdModal, erdInputClass } from "./ErdModal";

/** 버전 문자열의 마지막 숫자 세그먼트를 +1 (예: 2.7.1 → 2.7.2).
 *  증가시킬 숫자가 없으면 빈 문자열 — 사용자가 원본과 다른 값을 직접 입력하게 한다. */
function bumpVersion(v: string | null): string {
  if (!v) return "";
  const m = v.match(/^(.*?)(\d+)(\D*)$/);
  if (!m) return "";
  return `${m[1]}${parseInt(m[2], 10) + 1}${m[3]}`;
}

/** 새 버전 만들기 — nexus ErdNewVersionModal. 만든 뒤 곧바로 편집기로(델타 수정). */
export function ErdNewVersionModal({
  base,
  onClose,
  onSaved,
}: {
  base: ErdProjectSummary;
  onClose: () => void;
  onSaved: () => void;
}) {
  const msg = useMessages();
  const t = msg.erd.newVersion;
  const [version, setVersion] = useState(bumpVersion(base.version));
  const [name, setName] = useState(base.name);
  const [error, setError] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const handleSubmit = async () => {
    if (submitting) return;
    const v = version.trim();
    if (!v) {
      setError(t.versionRequired);
      return;
    }
    setError("");
    setSubmitting(true);
    try {
      const created = await ipc.erdProjectNewVersion(base.id, { version: v, name: name.trim() || null });
      onSaved();
      onClose();
      useErd.getState().openRoute({ kind: "editor", projectId: created.id });
    } catch (e) {
      setError(t.failed(errorMessage(e)));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <ErdModal
      title={t.title}
      onClose={onClose}
      footer={
        <>
          <ErdButton onClick={onClose} disabled={submitting}>
            {msg.erd.common.cancel}
          </ErdButton>
          <ErdButton primary onClick={() => void handleSubmit()} disabled={submitting}>
            {submitting && <Loader2 size={14} className="animate-spin" />}
            {submitting ? t.creating : t.submit}
          </ErdButton>
        </>
      }
    >
      <div className="flex items-center gap-2 rounded border border-edge bg-raised px-3 py-2 text-[13px]">
        <GitBranchPlus size={18} className="shrink-0 text-accent" />
        <div>
          <span className="font-semibold">{base.name}</span>
          {base.version && <span className="text-fg-dim"> · {base.version}</span>}
          <span className="text-fg-dim">{t.copies}</span>
        </div>
      </div>
      <ErdField label={t.version} htmlFor="erd-newver-version" required hint={t.inheritHint(base.productLineName)}>
        <input
          id="erd-newver-version"
          className={erdInputClass}
          placeholder={t.versionPlaceholder}
          value={version}
          autoFocus
          onChange={(e) => setVersion(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void handleSubmit();
          }}
        />
      </ErdField>
      <ErdField label={t.name} htmlFor="erd-newver-name" optional>
        <input
          id="erd-newver-name"
          className={erdInputClass}
          placeholder={t.namePlaceholder}
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
      </ErdField>
      <ErdError text={error} />
    </ErdModal>
  );
}
