import { type RefObject, useEffect } from "react";

import { errorMessage, ipc } from "../../lib/ipc";
import { useUi } from "../../stores/ui";

/** 더블클릭 한 번에 같은 링크가 두 번 열리지 않게 — 페이지가 클릭 한 번으로 여러 개를 쏟아 내는 것도 같이 막는다. */
const MIN_GAP_MS = 500;

/** 방금 **페이지 안을** 눌렀는가. 이 창의 `navigator.userActivation` 만 보면 안 된다 — 파일 트리에서 HTML 을 누른 것으로도 5초쯤 켜져
 *  있어, 열리자마자 페이지가 스스로 보낸 요청이 통과한다(2026-12-28 실측). 보낸 쪽 상태가 실려 오는 Chromium(WebView2)에서는 그것만
 *  믿고, 안 실린 메시지는 거절한다. WebKit(macOS · Linux)에는 이 기능이 없어 이 창의 상태로 대신한다 — 그 5초 구멍이 남는다. */
function pressedInsidePreview(e: MessageEvent<unknown> & { userActivation?: UserActivation | null }): boolean {
  if ("userActivation" in MessageEvent.prototype) return e.userActivation?.isActive === true;
  return navigator.userActivation?.isActive === true;
}

/**
 * 프리뷰 iframe 안에서 누른 외부 링크를 OS 기본 브라우저로 연다.
 *
 * 프리뷰는 팝업이 막힌 샌드박스이고(DOCS/browser-preview-hardening-design.md §3.2) 앱 CSP 가 외부 사이트를 frame 에 못 띄우게 해,
 * 그냥 두면 링크를 눌러도 빈 칸만 남는다. 출처가 달라 iframe 안의 클릭은 볼 수 없으므로 프리뷰 서버가 HTML 끝에 붙인 스크립트가
 * 알려 준다(`commands/preview.rs` LINK_BRIDGE). 페이지는 같은 메시지를 스스로 보낼 수도 있다 — 그래서 사용자가 누른 때만 연다
 * (`pressedInsidePreview`). 스킴은 Rust 가 다시 검사한다.
 */
export function usePreviewExternalLinks(iframeRef: RefObject<HTMLIFrameElement | null>) {
  useEffect(() => {
    let openedAt = -Infinity;
    const onMessage = (e: MessageEvent<unknown>) => {
      const frame = iframeRef.current?.contentWindow;
      if (!frame || e.source !== frame) return;
      const data = e.data;
      if (typeof data !== "object" || data === null || !("type" in data) || !("url" in data)) return;
      if (data.type !== "gpv-preview-external-link" || typeof data.url !== "string") return;
      if (!pressedInsidePreview(e) || e.timeStamp - openedAt < MIN_GAP_MS) return;
      openedAt = e.timeStamp;
      ipc.openExternalUrl(data.url).catch((err) => useUi.getState().pushToast("error", errorMessage(err)));
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [iframeRef]);
}
