import { useMessages } from "../../i18n/ui-language";
import { useUi } from "../../stores/ui";
import { useReturnFocus } from "./PromptDialog";

/** 전역 확인 다이얼로그 호스트 — useUi.askConfirm 으로 띄운다 */
export function ConfirmHost() {
  const msg = useMessages();
  const confirm = useUi((s) => s.confirm);
  const closeConfirm = useUi((s) => s.closeConfirm);
  useReturnFocus(!!confirm);

  if (!confirm) return null;

  // 취소·배경 클릭 — onCancel이 있으면 알린다(닫기 확인은 취소를 알아야 다음 X에서 다시 묻는다).
  const cancel = () => {
    confirm.onCancel?.();
    closeConfirm();
  };

  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50"
      onClick={cancel}
    >
      <div
        className="w-100 rounded-lg border border-edge bg-panel p-4 shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="font-semibold">{confirm.title}</div>
        <div className="mt-2 break-words text-[13px] leading-5 text-fg-muted">
          {confirm.message}
        </div>
        {confirm.detail && (
          <pre className="mt-2 max-h-32 overflow-auto whitespace-pre-wrap break-words rounded border border-edge bg-raised px-2.5 py-2 font-mono text-[12px] leading-5 text-fg-dim">
            {confirm.detail}
          </pre>
        )}
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={cancel}
            className="rounded px-3 py-1.5 text-[13px] text-fg-muted hover:bg-raised"
          >
            {msg.shell.dialogButtons.cancel}
          </button>
          <button
            autoFocus
            onClick={() => {
              confirm.onConfirm();
              closeConfirm();
            }}
            className={`rounded px-3 py-1.5 text-[13px] font-medium ${
              confirm.danger
                ? "bg-danger text-white hover:bg-danger/80"
                : "bg-accent text-on-accent hover:bg-accent-hover"
            }`}
          >
            {confirm.confirmLabel ?? msg.shell.dialogButtons.confirm}
          </button>
        </div>
      </div>
    </div>
  );
}
