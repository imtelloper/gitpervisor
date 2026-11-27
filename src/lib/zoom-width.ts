// 확대 폭 — 세로는 늘 꽉 차고 폭만 고른다. 넓은 화면에서 "전체"면 Claude TUI 줄이 짧아 오른쪽이 텅 빈다
// (2026-11-06 사용자 지적). 1/3·1/2 는 나머지 칸을 남은 폭으로 줄여 나란히 둔다.
// 모아보기 셀(AggregateTerminals)과 분할 칸(PaneTree — 플로팅 창·워크스페이스 탭)이 같은 선택지를 쓴다.
export type ZoomWidth = "third" | "half" | "full";

export const ZOOM_WIDTHS: { width: ZoomWidth; frac: number }[] = [
  { width: "third", frac: 1 / 3 },
  { width: "half", frac: 1 / 2 },
  { width: "full", frac: 1 },
];

export const zoomWidthFrac = (width: ZoomWidth): number =>
  ZOOM_WIDTHS.find((z) => z.width === width)?.frac ?? 1;

/** 저장된 확대 폭 — 없거나 모르는 값이면 전체. 모아보기와 분할 칸은 키를 따로 쓴다(서로의 선택을 덮지 않게). */
export function readZoomWidth(key: string): ZoomWidth {
  const v = localStorage.getItem(key);
  return v === "third" || v === "half" ? v : "full";
}
