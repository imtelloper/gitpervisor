import { X } from "lucide-react";
import { useEffect } from "react";

import { useMessages } from "../../i18n/ui-language";

// ERD 목록의 모달 6개(nexus erd-modal) 공통 틀 — 배경 클릭·Esc 닫기, 머리말, 본문, 바닥 버튼 줄.

export function ErdModal({
  title,
  onClose,
  wide,
  escDisabled,
  footer,
  children,
}: {
  title: React.ReactNode;
  onClose: () => void;
  /** 가져오기·비교처럼 내용이 넓은 모달 */
  wide?: boolean;
  /** 안쪽 입력이 Esc 를 먼저 쓰는 동안(인라인 이름 변경 등) 닫지 않는다. */
  escDisabled?: boolean;
  footer: React.ReactNode;
  children: React.ReactNode;
}) {
  const msg = useMessages();
  useEffect(() => {
    if (escDisabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, escDisabled]);

  return (
    <div className="fixed inset-0 z-[55] flex items-center justify-center bg-black/50 p-4" onClick={onClose}>
      <div
        role="dialog"
        aria-modal="true"
        className={`flex max-h-[90vh] w-full flex-col rounded-lg border border-edge bg-panel shadow-xl ${
          wide ? "max-w-[720px]" : "max-w-[520px]"
        }`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-edge px-5 py-3">
          <h2 className="flex items-center gap-1.5 text-[15px] font-semibold">{title}</h2>
          <button
            onClick={onClose}
            aria-label={msg.erd.common.close}
            className="rounded p-1 text-fg-dim hover:bg-raised hover:text-fg"
          >
            <X size={18} />
          </button>
        </div>
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-auto px-5 py-4">{children}</div>
        <div className="flex justify-end gap-2 border-t border-edge px-5 py-3">{footer}</div>
      </div>
    </div>
  );
}

export function ErdField({
  label,
  htmlFor,
  required,
  optional,
  hint,
  children,
}: {
  label: string;
  htmlFor?: string;
  required?: boolean;
  optional?: boolean;
  hint?: string;
  children: React.ReactNode;
}) {
  const msg = useMessages();
  return (
    <div className="flex min-w-0 flex-1 flex-col gap-1.5">
      <label htmlFor={htmlFor} className="text-[12px] font-medium text-fg-muted">
        {label} {required && <span className="text-danger">*</span>}
        {optional && <span className="font-normal text-fg-dim">{msg.erd.common.optional}</span>}
      </label>
      {children}
      {hint && <p className="text-[11px] text-fg-dim">{hint}</p>}
    </div>
  );
}

export const erdInputClass =
  "w-full rounded border border-edge bg-raised px-2.5 py-1.5 text-[13px] outline-none focus:border-accent";

export function ErdError({ text }: { text: string }) {
  if (!text) return null;
  return (
    <p role="alert" className="rounded border border-danger/40 bg-danger/10 px-3 py-2 text-[12px] text-danger">
      {text}
    </p>
  );
}

export function ErdButton({
  primary,
  danger,
  disabled,
  onClick,
  children,
}: {
  primary?: boolean;
  danger?: boolean;
  disabled?: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  const tone = primary
    ? "bg-accent font-medium text-on-accent hover:bg-accent-hover"
    : danger
      ? "bg-danger font-medium text-white hover:opacity-90"
      : "text-fg-muted hover:bg-raised hover:text-fg";
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      className={`inline-flex items-center gap-1.5 rounded px-3 py-1.5 text-[13px] disabled:opacity-50 ${tone}`}
    >
      {children}
    </button>
  );
}
