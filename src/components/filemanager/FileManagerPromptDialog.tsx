import { useEffect, useRef, useState } from "react";

import { useMessages } from "../../i18n/ui-language";
import type { FmPromptRequest } from "../../lib/ipc";

/** 원격에 붙는 동안 묻는 것(호스트 키·비밀번호·패스프레이즈·2단계 코드). `message` 는 서버가 준 글이라 **텍스트로만** 그린다. */
export function FileManagerPromptDialog({
  request,
  onAnswer,
}: {
  request: FmPromptRequest;
  /** null = 취소 */
  onAnswer: (answer: string | null) => void;
}) {
  const t = useMessages().fileManager.prompt;
  const [value, setValue] = useState("");
  const inputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    setValue("");
    inputRef.current?.focus();
  }, [request.promptId]);

  const hostKey = request.kind === "hostKey";
  const title = hostKey ? t.hostKeyTitle : request.kind === "secret" ? t.secretTitle : t.textTitle;

  return (
    <div className="absolute inset-0 z-[60] flex items-center justify-center bg-black/50">
      <div
        role="dialog"
        aria-label={title}
        onKeyDown={(e) => {
          if (e.key === "Escape") onAnswer(null);
        }}
        className="w-[440px] max-w-[90%] rounded-lg border border-edge bg-panel p-4 shadow-xl"
      >
        <div className="font-semibold">{title}</div>
        <div className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-all font-mono text-[12px] leading-5 text-fg-muted">
          {request.message}
        </div>
        {!hostKey && (
          <input
            ref={inputRef}
            type={request.kind === "secret" ? "password" : "text"}
            aria-label={t.inputLabel}
            value={value}
            autoComplete="off"
            spellCheck={false}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") onAnswer(value);
            }}
            className="mt-3 w-full rounded border border-edge bg-base px-2 py-1 text-[13px] outline-none focus:border-accent"
          />
        )}
        <div className="mt-4 flex justify-end gap-2">
          <button onClick={() => onAnswer(hostKey ? "no" : null)} className="rounded px-3 py-1.5 text-[13px] text-fg-muted hover:bg-raised">
            {t.cancel}
          </button>
          <button
            autoFocus={hostKey}
            onClick={() => onAnswer(hostKey ? "yes" : value)}
            className="rounded bg-accent px-3 py-1.5 text-[13px] font-medium text-on-accent hover:bg-accent-hover"
          >
            {hostKey ? t.hostKeyTrust : t.ok}
          </button>
        </div>
      </div>
    </div>
  );
}
