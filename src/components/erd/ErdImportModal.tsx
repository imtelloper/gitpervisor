import { CircleCheck, FileUp, Loader2 } from "lucide-react";
import { useMemo, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import { inferSchema } from "../../lib/erd/importInfer";
import type { ErdImportRequest } from "../../lib/erd-types";
import { errorMessage, ipc } from "../../lib/ipc";
import { useErd } from "../../stores/erd";
import { ErdButton, ErdError, ErdField, ErdModal, erdInputClass } from "./ErdModal";

type ParseState = { result: ErdImportRequest | null; error: string | null };

/** SQL DDL / ERD JSON 가져오기 — nexus ErdImportModal. 붙여넣기·파일 선택, 실시간 미리보기, 가져오면 편집기로. */
export function ErdImportModal({ onClose }: { onClose: () => void }) {
  const msg = useMessages();
  const t = msg.erd.import;
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [text, setText] = useState("");
  const [fileName, setFileName] = useState("");
  const [fileError, setFileError] = useState("");
  const [submitError, setSubmitError] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const parsed = useMemo<ParseState>(() => {
    if (!text.trim()) return { result: null, error: null };
    try {
      return { result: inferSchema(text), error: null };
    } catch (e) {
      return { result: null, error: e instanceof Error ? e.message : t.parseFallback };
    }
  }, [text, t]);

  const handleFileSelect = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const input = e.currentTarget;
    const file = input.files?.[0];
    if (!file) return;
    setFileError("");
    try {
      const content = await file.text();
      setFileName(file.name);
      setText(content);
    } catch (err) {
      setFileError(t.fileReadFailed(file.name, errorMessage(err)));
    } finally {
      input.value = "";
    }
  };

  const handleImport = async () => {
    if (!parsed.result || submitting) return;
    setSubmitting(true);
    setSubmitError("");
    try {
      const project = await ipc.erdProjectImport(parsed.result);
      onClose();
      useErd.getState().openRoute({ kind: "editor", projectId: project.id });
    } catch (e) {
      setSubmitError(t.failed(errorMessage(e)));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <ErdModal
      title={t.title}
      onClose={onClose}
      wide
      footer={
        <>
          <ErdButton onClick={onClose} disabled={submitting}>
            {msg.erd.common.cancel}
          </ErdButton>
          <ErdButton primary onClick={() => void handleImport()} disabled={!parsed.result || submitting}>
            {submitting && <Loader2 size={14} className="animate-spin" />}
            {submitting ? t.importing : t.submit}
          </ErdButton>
        </>
      }
    >
      <ErdField label={t.textLabel} htmlFor="erd-import-text" required hint={t.hint}>
        <textarea
          id="erd-import-text"
          className={`${erdInputClass} min-h-[220px] resize-y font-mono text-[12px]`}
          rows={12}
          placeholder={t.placeholder}
          value={text}
          spellCheck={false}
          onChange={(e) => setText(e.target.value)}
        />
      </ErdField>

      <ErdField label={t.fileLabel}>
        <div className="flex items-center gap-2">
          <button
            onClick={() => fileInputRef.current?.click()}
            className="inline-flex items-center gap-1.5 rounded border border-dashed border-edge px-3 py-1.5 text-[13px] text-fg-muted hover:border-accent hover:text-accent"
          >
            <FileUp size={15} />
            {t.fileButton}
          </button>
          {fileName && <span className="truncate text-[12px] text-fg-dim">{fileName}</span>}
          <input
            ref={fileInputRef}
            type="file"
            accept=".sql,.json,application/json,text/plain"
            className="hidden"
            aria-label={t.fileAria}
            onChange={(e) => void handleFileSelect(e)}
          />
        </div>
      </ErdField>

      <ErdError text={fileError || parsed.error || submitError} />

      {parsed.result && (
        <div role="status" className="flex items-center gap-2 rounded border border-add/40 bg-add/10 px-3 py-2 text-[13px]">
          <CircleCheck size={18} className="shrink-0 text-add" />
          <p>
            <span className="font-semibold">{parsed.result.project.name || t.previewDefaultName}</span>
            <span className="text-fg-dim">
              {t.previewStats(parsed.result.tables.length, parsed.result.relations.length)}
            </span>
          </p>
        </div>
      )}
    </ErdModal>
  );
}
