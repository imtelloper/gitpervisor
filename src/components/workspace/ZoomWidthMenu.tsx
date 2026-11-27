import { Minimize2 } from "lucide-react";
import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";

import { useMessages } from "../../i18n/ui-language";
import { ZOOM_WIDTHS, type ZoomWidth } from "../../lib/zoom-width";

/** hover 팝오버 지연 닫기 — 트리거→팝오버로 건너뛰는 4px 공백에서 닫히지 않게 ms 유예.
 *  모아보기의 묶음 칩 드롭다운·자동배치 팝오버와 확대 폭 팝오버가 같은 로직을 쓴다. 언마운트 시 타이머 정리. */
export function useDelayedClose(close: () => void, ms = 150) {
  const timer = useRef<number | undefined>(undefined);
  const hold = () => window.clearTimeout(timer.current);
  const schedule = () => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(close, ms);
  };
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return { hold, schedule };
}

/**
 * 확대 폭 팝오버 — 확대 아이콘에 올리면 그 아래 우측 정렬로 뜬다. 고르면 그 칸을 그 폭으로 확대한다(이미 확대 중이면
 * 폭만 바꾼다). `active` = 지금 그 칸이 확대돼 있는 폭(아니면 null).
 * body 로 내보낸다 — 분할 칸의 호버 오버레이처럼 조상에 반투명·필터가 걸려 있으면 fixed 가 그 조상 기준으로 잡힌다.
 */
export function ZoomWidthMenu({
  right,
  top,
  active,
  onPick,
  onMouseEnter,
  onMouseLeave,
}: {
  right: number;
  top: number;
  active: ZoomWidth | null;
  onPick: (width: ZoomWidth) => void;
  onMouseEnter: () => void;
  onMouseLeave: () => void;
}) {
  const msg = useMessages();
  return createPortal(
    <div
      className="fixed z-50 flex items-center gap-1 rounded-md border border-edge bg-panel p-1 shadow-xl"
      style={{ right, top }}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
    >
      {ZOOM_WIDTHS.map(({ width, frac }) => (
        <button
          key={width}
          data-agg-zoom-width={width}
          title={msg.app.aggregate.zoomWidthTitle[width]}
          onClick={() => onPick(width)}
          className={`flex items-center gap-1.5 rounded px-1.5 py-1 text-[11px] ${
            active === width ? "bg-raised text-accent" : "text-fg-muted hover:bg-raised hover:text-fg"
          }`}
        >
          <svg width="16" height="11" viewBox="0 0 16 11" aria-hidden className="shrink-0">
            <rect x="0.5" y="0.5" width="15" height="10" rx="1.5" fill="none" stroke="currentColor" opacity="0.5" />
            <rect x="2" y="2" width={12 * frac} height="7" rx="0.5" fill="currentColor" />
          </svg>
          {msg.app.aggregate.zoomWidthLabel[width]}
        </button>
      ))}
    </div>,
    document.body,
  );
}

/** 확대 중인 칸 헤더 한가운데의 축소 버튼 — 오른쪽 끝 12px 아이콘 하나로는 지금이 확대 상태인지도,
 *  어디를 눌러 돌아가는지도 눈에 안 띄었다(2026-10-27 사용자 지적). 칸 테두리 강조와 짝이다. 헤더는 `relative` 여야 한다. */
export function UnzoomPill({ onClick, title }: { onClick: () => void; title: string }) {
  const msg = useMessages();
  return (
    <button
      onClick={onClick}
      title={title}
      data-agg-unzoom
      className="absolute left-1/2 top-1/2 z-10 flex -translate-x-1/2 -translate-y-1/2 items-center gap-1 whitespace-nowrap rounded-full bg-accent px-2.5 py-px text-[11px] font-medium text-on-accent shadow hover:brightness-110"
    >
      <Minimize2 size={11} />
      {msg.app.aggregate.zoomedPill}
    </button>
  );
}
