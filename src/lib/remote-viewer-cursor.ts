// 뷰어 창 canvas 의 커서 모양(DOCS/remote-rustdesk-adoption-design.md H · M) — 제어 세션에서 원격 모양(기본) · 화살표 · 작은 점.
// "원격 모양"은 호스트가 보낸 커서 모양(input-1 1단계)이고, 한 번도 안 왔으면(macOS · Wayland · 옛 호스트) 화살표다.
// DOM 을 쓰는 것은 `remoteCursorBlobUrl` 하나 — 나머지는 순수 함수다(검사: tests/remote/check-remote-frontend.mjs).

import type { RemoteCursorImage } from "./ipc";

export type RemoteViewerCursorShape = "remote" | "arrow" | "dot";

export const REMOTE_VIEWER_CURSOR_SHAPES: readonly RemoteViewerCursorShape[] = ["remote", "arrow", "dot"];

/**
 * 이 창의 웹 저장소에 적는다. 뷰어 창은 Windows · macOS 에서 시크릿 프로필이라(commands/remote.rs `isolate_remote_viewer_web_storage`)
 * 창이 닫히면 사라진다 — 같은 창의 탭 · 다시 접속 사이에서만 유지된다.
 */
const REMOTE_VIEWER_CURSOR_STORAGE_KEY = "gpv:remote-viewer-cursor";

/** Rust `CURSOR_SHAPE_SIDE_MAX` — 브라우저가 이보다 큰 CSS 커서를 무시한다. */
const REMOTE_CURSOR_SIDE_MAX = 128;
/** 호스트 net 이 픽셀을 보낸 id 를 기억하는 수(`HOST_CURSOR_SHAPE_IDS_REMEMBERED`)와 같다 — 그 안의 id 는 늘 여기 있다. */
export const REMOTE_CURSOR_CACHE_MAX = 64;

// 저장된 선택(화살표 · 점)은 그대로 — 없거나 모르는 값이면 원격 모양이다.
export function parseRemoteViewerCursorShape(raw: unknown): RemoteViewerCursorShape {
  return REMOTE_VIEWER_CURSOR_SHAPES.find((shape) => shape === raw) ?? "remote";
}

// 흰 테두리 + 검정 점 — 어두운 화면에서도 밝은 화면에서도 보인다. 핫스팟은 점의 가운데(5,5).
const REMOTE_VIEWER_DOT_SVG =
  "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><circle cx='5' cy='5' r='3.5' fill='black' stroke='white' stroke-width='1.2'/></svg>";

const REMOTE_VIEWER_DOT_CSS = `url("data:image/svg+xml,${encodeURIComponent(REMOTE_VIEWER_DOT_SVG)}") 5 5, crosshair`;

/**
 * 영상 속 커서가 필요한가(원격 도입 설계서 §10-P) — "원격 모양"이면 내 포인터가 곧 원격 커서라 그리지 않는다. 화살표 · 점에서는 영상
 * 속 커서가 원격 모양을 알려 주는 유일한 길이다. 보기 전용 세션은 이 값과 상관없이 그린다(뷰어 net · 호스트가 거른다).
 */
export function remoteViewerWantsVideoCursor(shape: RemoteViewerCursorShape): boolean {
  return shape !== "remote";
}

/**
 * canvas 의 `style.cursor` 값 — 화살표는 빈 문자열(브라우저 기본)이다. data: URL 이 안 먹으면 십자로 대신한다.
 * `remoteCss` = 호스트가 보낸 지금 모양의 CSS(`remoteCursorCss`) — 한 번도 안 왔으면 null 이고 화살표로 둔다.
 * `remoteHidden` = 원격 커서가 숨었다(`CursorShape.hidden`) — "원격 모양"은 영상에 커서가 없어 포인터마저 사라지면 조작할 수 없으니 점으로.
 */
export function remoteViewerCursorCss(shape: RemoteViewerCursorShape, remoteCss: string | null, remoteHidden: boolean): string {
  switch (shape) {
    case "remote":
      return remoteHidden ? REMOTE_VIEWER_DOT_CSS : (remoteCss ?? "");
    case "arrow":
      return "";
    case "dot":
      return REMOTE_VIEWER_DOT_CSS;
    default: {
      const unreachable: never = shape;
      return unreachable;
    }
  }
}

/** `url` 은 이 창이 만든 blob: URL 이다(호스트 데이터를 CSS 문자열에 넣지 않는다). 안 먹으면 브라우저 기본 커서로. */
export function remoteCursorCss(url: string, hotX: number, hotY: number): string {
  return `url("${url}") ${hotX} ${hotY}, auto`;
}

export interface DecodedRemoteCursor {
  width: number;
  height: number;
  hotX: number;
  hotY: number;
  rgba: Uint8ClampedArray<ArrayBuffer>;
}

const isSide = (value: number) => Number.isInteger(value) && value >= 1 && value <= REMOTE_CURSOR_SIDE_MAX;

/**
 * 뷰어 net 이 이미 거른 것을 한 번 더 거른다 — 창에 그리는 픽셀은 호스트가 보낸 것이다. 크기 · 핫스팟 · base64 · 길이(w×h×4)가
 * 하나라도 틀리면 null.
 */
export function decodeRemoteCursorImage(image: RemoteCursorImage): DecodedRemoteCursor | null {
  const { w, h, hotX, hotY, rgba } = image;
  if (!isSide(w) || !isSide(h) || !Number.isInteger(hotX) || !Number.isInteger(hotY) || hotX < 0 || hotY < 0 || hotX >= w || hotY >= h) {
    return null;
  }
  const expected = w * h * 4;
  if (typeof rgba !== "string" || rgba.length !== Math.ceil(expected / 3) * 4) return null;
  let binary: string;
  try {
    binary = atob(rgba);
  } catch {
    // base64 가 아니다 — 아래에서 null 로 버린다(로그는 부르는 쪽이 남긴다)
    return null;
  }
  if (binary.length !== expected) return null;
  const pixels = new Uint8ClampedArray(expected);
  for (let i = 0; i < expected; i++) pixels[i] = binary.charCodeAt(i);
  return { width: w, height: h, hotX, hotY, rgba: pixels };
}

/** RGBA → canvas → PNG blob URL. 다 쓴 URL 은 `RemoteCursorCssCache` 가 놓는다. */
export function remoteCursorBlobUrl(cursor: DecodedRemoteCursor): Promise<string> {
  const canvas = document.createElement("canvas");
  canvas.width = cursor.width;
  canvas.height = cursor.height;
  const context = canvas.getContext("2d");
  if (!context) return Promise.reject(new Error(`no 2d context for a ${cursor.width}x${cursor.height} cursor`));
  context.putImageData(new ImageData(cursor.rgba, cursor.width, cursor.height), 0, 0);
  return new Promise((resolve, reject) =>
    canvas.toBlob(
      (blob) => (blob ? resolve(URL.createObjectURL(blob)) : reject(new Error(`a ${cursor.width}x${cursor.height} cursor did not encode`))),
      "image/png",
    ),
  );
}

/**
 * 커서 id → CSS. 오래 안 쓴 것부터 버리고(`REMOTE_CURSOR_CACHE_MAX`), 버리거나 닫을 때 blob URL 을 놓는다. 접속 시도마다 하나 —
 * 새 세션의 호스트는 id 를 처음부터 다시 센다.
 */
export class RemoteCursorCssCache {
  private readonly entries = new Map<number, { url: string; css: string }>();
  private disposed = false;
  // 매개변수 속성을 쓰지 않는다 — 검사 스크립트가 node 의 타입 지우기만으로 이 파일을 읽는다
  private readonly revoke: (url: string) => void;
  private readonly capacity: number;

  constructor(revoke: (url: string) => void, capacity = REMOTE_CURSOR_CACHE_MAX) {
    this.revoke = revoke;
    this.capacity = capacity;
  }

  /** 그 id 의 CSS — 있으면 가장 최근 것으로 옮긴다. */
  use(id: number): string | null {
    const entry = this.entries.get(id);
    if (!entry) return null;
    this.entries.delete(id);
    this.entries.set(id, entry);
    return entry.css;
  }

  /** 새 모양을 넣고 그 CSS 를 낸다. 닫힌 뒤에 온 URL(늦게 끝난 인코딩)은 곧바로 놓고 null. */
  put(id: number, url: string, hotX: number, hotY: number): string | null {
    if (this.disposed) {
      this.revoke(url);
      return null;
    }
    const replaced = this.entries.get(id);
    if (replaced) {
      this.entries.delete(id);
      this.revoke(replaced.url);
    }
    const css = remoteCursorCss(url, hotX, hotY);
    this.entries.set(id, { url, css });
    for (const [oldestId, oldest] of this.entries) {
      if (this.entries.size <= this.capacity) break;
      this.entries.delete(oldestId);
      this.revoke(oldest.url);
    }
    return css;
  }

  dispose(): void {
    this.disposed = true;
    for (const { url } of this.entries.values()) this.revoke(url);
    this.entries.clear();
  }
}

export function loadRemoteViewerCursorShape(): RemoteViewerCursorShape {
  try {
    return parseRemoteViewerCursorShape(window.localStorage.getItem(REMOTE_VIEWER_CURSOR_STORAGE_KEY));
  } catch (e) {
    console.warn(`[remote-viewer] cursor shape not readable, using the remote shape: ${e instanceof Error ? e.message : String(e)}`);
    return "remote";
  }
}

export function saveRemoteViewerCursorShape(shape: RemoteViewerCursorShape): void {
  try {
    window.localStorage.setItem(REMOTE_VIEWER_CURSOR_STORAGE_KEY, shape);
  } catch (e) {
    console.warn(`[remote-viewer] cursor shape not saved: ${e instanceof Error ? e.message : String(e)}`);
  }
}
