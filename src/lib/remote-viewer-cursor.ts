// 뷰어 창 canvas 의 커서 모양(DOCS/remote-rustdesk-adoption-design.md H · input-1 0단계) — 제어 세션에서 화살표(기본) 또는 작은 점.
// 원격 커서 모양 채널(1단계)이 오기 전의 뷰어 쪽 선택이다. 순수 함수만 둔다(검사: tests/remote/check-remote-frontend.mjs).

export type RemoteViewerCursorShape = "arrow" | "dot";

export const REMOTE_VIEWER_CURSOR_SHAPES: readonly RemoteViewerCursorShape[] = ["arrow", "dot"];

/**
 * 이 창의 웹 저장소에 적는다. 뷰어 창은 Windows · macOS 에서 시크릿 프로필이라(commands/remote.rs `isolate_remote_viewer_web_storage`)
 * 창이 닫히면 사라진다 — 같은 창의 탭 · 다시 접속 사이에서만 유지된다.
 */
const REMOTE_VIEWER_CURSOR_STORAGE_KEY = "gpv:remote-viewer-cursor";

export function parseRemoteViewerCursorShape(raw: unknown): RemoteViewerCursorShape {
  return REMOTE_VIEWER_CURSOR_SHAPES.find((shape) => shape === raw) ?? "arrow";
}

// 흰 테두리 + 검정 점 — 어두운 화면에서도 밝은 화면에서도 보인다. 핫스팟은 점의 가운데(5,5).
const REMOTE_VIEWER_DOT_SVG =
  "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><circle cx='5' cy='5' r='3.5' fill='black' stroke='white' stroke-width='1.2'/></svg>";

/** canvas 의 `style.cursor` 값 — 화살표는 빈 문자열(브라우저 기본)이다. data: URL 이 안 먹으면 십자로 대신한다. */
export function remoteViewerCursorCss(shape: RemoteViewerCursorShape): string {
  switch (shape) {
    case "arrow":
      return "";
    case "dot":
      return `url("data:image/svg+xml,${encodeURIComponent(REMOTE_VIEWER_DOT_SVG)}") 5 5, crosshair`;
    default: {
      const unreachable: never = shape;
      return unreachable;
    }
  }
}

export function loadRemoteViewerCursorShape(): RemoteViewerCursorShape {
  try {
    return parseRemoteViewerCursorShape(window.localStorage.getItem(REMOTE_VIEWER_CURSOR_STORAGE_KEY));
  } catch (e) {
    console.warn(`[remote-viewer] cursor shape not readable, using the arrow: ${e instanceof Error ? e.message : String(e)}`);
    return "arrow";
  }
}

export function saveRemoteViewerCursorShape(shape: RemoteViewerCursorShape): void {
  try {
    window.localStorage.setItem(REMOTE_VIEWER_CURSOR_STORAGE_KEY, shape);
  } catch (e) {
    console.warn(`[remote-viewer] cursor shape not saved: ${e instanceof Error ? e.message : String(e)}`);
  }
}
