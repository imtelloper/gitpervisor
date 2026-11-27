import { Loader2 } from "lucide-react";
import { useEffect, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { ErdProductLine, ErdProjectSummary } from "../../lib/erd-types";
import { errorMessage, ipc } from "../../lib/ipc";
import { useErd } from "../../stores/erd";
import { ErdButton, ErdError, ErdField, ErdModal, erdInputClass } from "./ErdModal";

/** 만들기(= "ERD 추가" 중 빈 ERD) / 설정 — nexus ErdProjectFormModal. 만들면 곧바로 편집기로 간다. */
export function ErdProjectFormModal({
  project,
  onClose,
  onSaved,
}: {
  /** null 이면 새로 만든다 */
  project: ErdProjectSummary | null;
  onClose: () => void;
  onSaved: () => void;
}) {
  const msg = useMessages();
  const t = msg.erd.form;
  const isEdit = project !== null;
  const [name, setName] = useState(project?.name ?? "");
  const [description, setDescription] = useState(project?.description ?? "");
  const [productLineId, setProductLineId] = useState(project?.productLineId ?? "");
  const [version, setVersion] = useState(project?.version ?? "");
  const [productLines, setProductLines] = useState<ErdProductLine[]>([]);
  const [error, setError] = useState("");
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    ipc
      .erdProductLinesList()
      .then(setProductLines)
      .catch((e) => setError(t.productLinesFailed(errorMessage(e))));
  }, [t]);

  const handleSubmit = async () => {
    if (submitting) return;
    const trimmedName = name.trim();
    if (!trimmedName) {
      setError(t.nameRequired);
      return;
    }
    setError("");
    setSubmitting(true);
    const payload = {
      name: trimmedName,
      description: description.trim() || null,
      productLineId: productLineId || null,
      version: version.trim() || null,
    };
    try {
      if (project) {
        await ipc.erdProjectUpdate(project.id, payload);
        onSaved();
        onClose();
      } else {
        const created = await ipc.erdProjectCreate(payload);
        onClose();
        useErd.getState().openRoute({ kind: "editor", projectId: created.id });
      }
    } catch (e) {
      setError(t.failed(errorMessage(e)));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <ErdModal
      title={isEdit ? t.titleEdit : t.titleCreate}
      onClose={onClose}
      footer={
        <>
          <ErdButton onClick={onClose} disabled={submitting}>
            {msg.erd.common.cancel}
          </ErdButton>
          <ErdButton primary onClick={() => void handleSubmit()} disabled={submitting}>
            {submitting && <Loader2 size={14} className="animate-spin" />}
            {submitting ? t.saving : isEdit ? t.save : t.create}
          </ErdButton>
        </>
      }
    >
      <ErdField label={t.name} htmlFor="erd-project-name" required>
        <input
          id="erd-project-name"
          className={erdInputClass}
          placeholder={t.namePlaceholder}
          value={name}
          autoFocus
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void handleSubmit();
          }}
        />
      </ErdField>
      <ErdField label={t.description} htmlFor="erd-project-desc" optional>
        <textarea
          id="erd-project-desc"
          className={`${erdInputClass} min-h-[72px] resize-y`}
          rows={3}
          placeholder={t.descriptionPlaceholder}
          value={description}
          onChange={(e) => setDescription(e.target.value)}
        />
      </ErdField>
      <div className="flex flex-col gap-1.5">
        <div className="flex gap-3">
          <ErdField label={t.productLine} htmlFor="erd-project-pl" optional>
            <select
              id="erd-project-pl"
              className={erdInputClass}
              value={productLineId}
              onChange={(e) => setProductLineId(e.target.value)}
            >
              <option value="">{msg.erd.common.uncategorized}</option>
              {productLines.map((pl) => (
                <option key={pl.id} value={pl.id}>
                  {pl.name}
                </option>
              ))}
            </select>
          </ErdField>
          <ErdField label={t.version} htmlFor="erd-project-version" optional>
            <input
              id="erd-project-version"
              className={erdInputClass}
              placeholder={t.versionPlaceholder}
              value={version}
              onChange={(e) => setVersion(e.target.value)}
            />
          </ErdField>
        </div>
        <p className="text-[11px] text-fg-dim">{t.hint}</p>
      </div>
      <ErdError text={error} />
    </ErdModal>
  );
}
