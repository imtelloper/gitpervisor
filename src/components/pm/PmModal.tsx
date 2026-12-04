import { ExternalLink, X } from "lucide-react";
import { useRef } from "react";

import { useMessages } from "../../i18n/ui-language";
import { openPmWindow } from "../../lib/floating";
import { useDragSize } from "../../lib/use-panel-width";
import { useOccludesWebview } from "../../stores/occlusion";
import { useUi } from "../../stores/ui";
import { PmWorkspace } from "./PmWorkspace";

/** 타이틀바(h-8 = 32px) 바로 아래. 메모장 팝오버가 버튼 rect.bottom + 6 으로 잡는 자리와 같다. */
const PM_MODAL_TOP = 38;

/**
 * 프로젝트(작업 관리) 모달 — 껍데기는 GlobalMemoPopover 와 같다(fixed + 백드롭 + 크기 기억 + webview 점유).
 * 닫아도 잃는 것이 없다: 변경은 그 자리에서 저장되고, 설명의 디바운스 입력은 상세가 언마운트될 때 flush 된다(PmTaskDescription).
 */
export default function PmModal() {
  const msg = useMessages();
  const setPmOpen = useUi((s) => s.setPmOpen);
  const close = () => setPmOpen(false);
  const { size, startResize } = useDragSize("gp:pm-size", { w: 1280, h: 800 }, { w: 760, h: 480 });
  useOccludesWebview(true);
  // 누름과 뗌이 **둘 다** 백드롭일 때만 닫는다 — 행을 끌다 모달 밖에서 놓으면 click 이 백드롭에 떨어져 닫혀 버린다.
  const downOnBackdrop = useRef(false);
  const w = `min(${size.w}px, 100vw - 24px)`;

  return (
    <>
      <div
        className="fixed inset-0 z-40 bg-black/25"
        onMouseDown={(e) => {
          downOnBackdrop.current = e.target === e.currentTarget;
        }}
        onMouseUp={(e) => {
          if (downOnBackdrop.current && e.target === e.currentTarget) close();
          downOnBackdrop.current = false;
        }}
      />
      <div
        data-gpv="pm-modal"
        // transform 으로 가운데 두지 않는다 — transform 이 있으면 안의 fixed 메뉴 · 드래그 고스트가 뷰포트가 아니라
        // 이 상자를 기준으로 놓여 엉뚱한 자리에 뜬다. cursor-auto · select-text 는 타이틀바(<header>) 상속을 끊는다.
        className="fixed z-50 flex cursor-auto flex-col overflow-hidden rounded-lg border border-edge bg-panel shadow-2xl select-text"
        style={{
          left: `calc((100vw - ${w}) / 2)`,
          top: PM_MODAL_TOP,
          width: w,
          height: size.h,
          maxHeight: `calc(100vh - ${PM_MODAL_TOP}px - 12px)`,
        }}
      >
        <div className="flex h-9 shrink-0 items-center gap-2 border-b border-edge px-3">
          <span className="text-[13px] font-semibold text-fg">{msg.pm.modal.title}</span>
          <div className="flex-1" />
          <button
            data-gpv="pm-open-window"
            onClick={() => {
              openPmWindow();
              close();
            }}
            title={msg.pm.modal.openInWindowTitle}
            className="flex items-center gap-1 rounded px-2 py-1 text-[12px] text-fg-muted hover:bg-raised hover:text-fg"
          >
            <ExternalLink size={13} /> {msg.pm.modal.openInWindow}
          </button>
          <button
            data-gpv="pm-modal-close"
            onClick={close}
            title={msg.pm.modal.close}
            aria-label={msg.pm.modal.close}
            className="rounded p-1 text-fg-muted hover:bg-raised hover:text-fg"
          >
            <X size={15} />
          </button>
        </div>
        <div className="min-h-0 flex-1">
          <PmWorkspace onEscapeEmpty={close} />
        </div>
        {/* 크기 조절 — 좌·하·좌하단(가운데 정렬이라 왼쪽을 끌면 양쪽이 같이 넓어진다, useDragSize). */}
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "x");
          }}
          className="absolute bottom-0 left-0 top-0 z-10 w-1.5 cursor-col-resize hover:bg-accent/50"
        />
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "y");
          }}
          className="absolute bottom-0 left-0 z-10 h-1.5 w-full cursor-row-resize hover:bg-accent/50"
        />
        <div
          onMouseDown={(e) => {
            e.stopPropagation();
            startResize(e, "both");
          }}
          className="absolute bottom-0 left-0 z-20 size-3 cursor-nesw-resize hover:bg-accent/40"
        />
      </div>
    </>
  );
}
