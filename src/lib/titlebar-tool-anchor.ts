/**
 * 타이틀바 도구의 팝오버가 붙을 자리.
 *
 * 기능 모음 그리드 안의 도구는 **[전체 도구] 버튼**을 기준으로 삼는다 — 그리드는 칸을 누르는 캡처 단계에서 닫히고
 * 그 렌더가 도구의 onClick 보다 먼저 반영돼, 제 버튼은 그때 이미 `display: none` 이라 rect 가 (0, 0)이다
 * (2026-12-07: URL 묶음 · 즐겨찾는 파일 팝오버가 화면 왼쪽 위 밖으로 떴다). 줄에 핀한 도구는 제 버튼 그대로.
 */
export function titleBarToolAnchorRect(btn: HTMLElement | null): DOMRect | undefined {
  const launcher = btn
    ?.closest('[data-gpv="titlebar-launcher-panel"]')
    ?.parentElement?.querySelector('[data-gpv="titlebar-launcher"]');
  return (launcher ?? btn)?.getBoundingClientRect();
}
