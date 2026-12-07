// Office 확대 — 도구 줄의 − · % · + · [맞춤] 과 뷰어 영역 Ctrl+휠(DOCS/office-viewer-design.md「⑤ › 찾기 · 확대」).
// 배율 단계 계산은 lib/office-find.ts 의 officeZoomStep. 무엇을 100% 로 보는지(폭 맞춤 · 원래 크기)는 각 뷰어가 정한다.

import { Minus, Plus } from "lucide-react";
import { useEffect, useRef, type RefObject } from "react";

import { useMessages } from "../../i18n/ui-language";
import { TBtn } from "../diff/ImageView";

export function OfficeZoomControls({
  pct,
  onZoom,
  onFit,
  fitTitle,
}: {
  pct: number;
  onZoom(dir: 1 | -1): void;
  onFit(): void;
  fitTitle: string;
}) {
  const t = useMessages().office.zoom;
  return (
    <div data-office-zoom className="flex shrink-0 items-center gap-0.5 text-fg-dim" role="group" aria-label={t.level}>
      <TBtn data-office-zoom-out label={t.zoomOut} onClick={() => onZoom(-1)}>
        <Minus size={13} />
      </TBtn>
      <span data-office-zoom-pct className="w-10 text-center tabular-nums">
        {`${Math.round(pct)}%`}
      </span>
      <TBtn data-office-zoom-in label={t.zoomIn} onClick={() => onZoom(1)}>
        <Plus size={13} />
      </TBtn>
      <button data-office-zoom-fit title={fitTitle} onClick={onFit} className="rounded px-1.5 py-0.5 hover:bg-raised hover:text-fg">
        {t.fit}
      </button>
    </div>
  );
}

// 휠 한 노치(deltaY 100)마다 한 단계 — 터치패드는 작은 delta 를 잔뜩 보내므로 쌓아서 센다.
const OFFICE_WHEEL_NOTCH = 100;

/**
 * 뷰어 영역에서 Ctrl(⌘)+휠 → onStep. 브라우저 페이지 확대를 막아야 해서 passive 가 아닌 네이티브 리스너를 단다(React onWheel 은 passive).
 * ready: 뷰어 루트는 문서를 읽은 뒤에야 생긴다 — 그때 다시 단다.
 */
export function useOfficeCtrlWheelZoom(ref: RefObject<HTMLElement | null>, ready: boolean, onStep: (dir: 1 | -1) => void) {
  const stepRef = useRef(onStep);
  stepRef.current = onStep;
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let acc = 0;
    const onWheel = (e: WheelEvent) => {
      if (!(e.ctrlKey || e.metaKey)) return; // 일반 휠은 네이티브 스크롤
      e.preventDefault();
      acc += e.deltaMode === WheelEvent.DOM_DELTA_LINE ? e.deltaY * 40 : e.deltaY;
      while (Math.abs(acc) >= OFFICE_WHEEL_NOTCH) {
        const dir: 1 | -1 = acc < 0 ? 1 : -1;
        acc += dir * OFFICE_WHEEL_NOTCH;
        stepRef.current(dir);
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [ref, ready]);
}
