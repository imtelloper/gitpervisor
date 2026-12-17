import type { RemoteDisplayThumbnail } from "./ipc";

/** Rust `DISPLAY_THUMBNAIL_MAX_WIDTH` · `_HEIGHT` 와 같다 — 넘는 그림은 원격 PC 가 보내지 않았어야 한다. */
const REMOTE_DISPLAY_THUMBNAIL_MAX_WIDTH = 256;
const REMOTE_DISPLAY_THUMBNAIL_MAX_HEIGHT = 160;

/** 카드에 그릴 축소 화면 — RGBA(알파 255). */
export interface DecodedRemoteDisplayThumbnail {
  width: number;
  height: number;
  rgba: Uint8ClampedArray<ArrayBuffer>;
}

/** 한 모니터 카드의 그림 상태. `loading` = 청했고 아직 답이 없다, `none` = 원격 PC 가 잡지 못했다 · 옛 원격 PC 라 답이 없다. */
export type RemoteDisplayThumbnailState = { kind: "loading" } | { kind: "none" } | { kind: "image"; image: DecodedRemoteDisplayThumbnail };

/** 원격 PC 의 RGB base64 → RGBA. 뷰어 net 이 이미 봤지만 창도 다시 본다 — 크기 · 길이 · base64 가 하나라도 틀리면 null. */
export function decodeRemoteDisplayThumbnail(image: RemoteDisplayThumbnail): DecodedRemoteDisplayThumbnail | null {
  const { w, h, rgb } = image;
  const side = (value: number, max: number) => Number.isInteger(value) && value >= 1 && value <= max;
  if (!side(w, REMOTE_DISPLAY_THUMBNAIL_MAX_WIDTH) || !side(h, REMOTE_DISPLAY_THUMBNAIL_MAX_HEIGHT)) return null;
  const expected = w * h * 3;
  if (typeof rgb !== "string" || rgb.length !== Math.ceil(expected / 3) * 4) return null;
  let binary: string;
  try {
    binary = atob(rgb);
  } catch {
    // base64 가 아니다 — null 로 버리고 카드는 모양만 그린다
    return null;
  }
  if (binary.length !== expected) return null;
  const rgba = new Uint8ClampedArray(w * h * 4);
  for (let pixel = 0; pixel < w * h; pixel++) {
    rgba[pixel * 4] = binary.charCodeAt(pixel * 3);
    rgba[pixel * 4 + 1] = binary.charCodeAt(pixel * 3 + 1);
    rgba[pixel * 4 + 2] = binary.charCodeAt(pixel * 3 + 2);
    rgba[pixel * 4 + 3] = 255;
  }
  return { width: w, height: h, rgba };
}

/** 지금 영상(뷰어 canvas)을 카드 크기로 줄인 한 장 — 잡는 모니터는 원격 PC 가 따로 찍지 않는다. 아직 그린 것이 없으면 null. */
export function shrinkRemoteVideoFrame(video: HTMLCanvasElement): DecodedRemoteDisplayThumbnail | null {
  if (video.width === 0 || video.height === 0) return null;
  const scale = Math.min(REMOTE_DISPLAY_THUMBNAIL_MAX_WIDTH / video.width, REMOTE_DISPLAY_THUMBNAIL_MAX_HEIGHT / video.height, 1);
  const width = Math.max(1, Math.round(video.width * scale));
  const height = Math.max(1, Math.round(video.height * scale));
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d");
  if (!context) return null;
  context.drawImage(video, 0, 0, width, height);
  return { width, height, rgba: new Uint8ClampedArray(context.getImageData(0, 0, width, height).data) };
}

/**
 * 카드를 열 때의 그림 상태 — 보는 모니터는 방금 줄인 영상, 나머지는 기다림. 지난번 그림은 새 답이 올 때까지 그대로 둔다(원격 PC 가
 * 3초 안의 거듭된 요청을 버리므로 다시 열자마자 빈 카드가 되지 않게).
 */
export function remoteDisplayThumbnailsOnOpen(
  previous: ReadonlyMap<number, RemoteDisplayThumbnailState>,
  displayIds: readonly number[],
  showingId: number,
  showingFrame: DecodedRemoteDisplayThumbnail | null,
): Map<number, RemoteDisplayThumbnailState> {
  const next = new Map<number, RemoteDisplayThumbnailState>();
  for (const id of displayIds) {
    const before = previous.get(id);
    next.set(id, before?.kind === "image" ? before : { kind: "loading" });
  }
  next.set(showingId, showingFrame ? { kind: "image", image: showingFrame } : { kind: "none" });
  return next;
}

/** 답이 끝내 오지 않은 카드(옛 원격 PC · 잡을 수 없는 모니터)의 기다림을 끝낸다. 바뀐 것이 없으면 같은 Map 을 돌려준다. */
export function remoteDisplayThumbnailsGiveUp(states: ReadonlyMap<number, RemoteDisplayThumbnailState>): ReadonlyMap<number, RemoteDisplayThumbnailState> {
  if (![...states.values()].some((state) => state.kind === "loading")) return states;
  return new Map([...states].map(([id, state]) => [id, state.kind === "loading" ? { kind: "none" } : state]));
}
