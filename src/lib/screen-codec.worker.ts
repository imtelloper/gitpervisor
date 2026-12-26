// 원격 뷰어 창의 자체 화면 코덱(gsc1) 디코더 Worker — 부르는 쪽은 screen-codec-client.ts.
//
// **WASM 은 이 Worker 안에서만 올린다.** 릴리스의 문서 CSP 에는 'wasm-unsafe-eval' 이 없어 메인 스레드 · blob: · inline Worker 의 WASM
// 컴파일은 거절된다 — 같은 출처 파일로 만든 전용 Worker 만 자기 응답 헤더로 정책을 만들어 그 CSP 를 물려받지 않는다(Tauri 는 CSP 를 HTML
// 응답에만 붙인다). 어기면 릴리스에서만 조용히 죽는다: dev 창에는 CSP 가 없어 dev · 전체 e2e 로는 안 보인다. 메인 스레드에서 WASM 코덱을
// 부르던 AVIF 변환이 그렇게 v0.3.1 ~ v0.16.8 내내 설치본에서만 전부 실패했다(2026-11-25). 확인은 프로덕션 번들로 한다.
// WASM 은 scripts/build-screen-codec-wasm.mjs 가 크레이트(src-tauri/remote/screen-codec)에서 굽는다. C ABI 는 그 크레이트의 src/wasm_abi.rs.
//
// 선형 메모리는 자랄 수 있고, 자라면 앞서 얻은 `memory.buffer` 가 떨어져 나간다(길이 0). 그래서 뷰는 WASM 을 부른 **뒤에** 매번 새로 만든다.
//
// 큰 화면은 세로 기둥 여럿으로 부호화된다(크레이트의 screen_columns.rs) — Worker 하나가 기둥 하나를 맡고, 장은 통째로 받아 제 구간만 푼다.
// 기둥을 모아 한 번에 그리는 것은 부르는 쪽(screen-codec-client.ts 의 RemoteScreenColumnGather)이다.

import type { RemoteScreenWorkerFault } from "./remote-screen-fault.ts";

export type ScreenCodecWorkerRequest =
  /**
   * 새 실행의 디코더(기둥 `column` 만) — 앞 디코더는 닫는다. `scalar` = SIMD 판을 쓰지 않는다(Worker 하나에 한 번만 고른다).
   * `fault` = 개발 빌드의 결함 주입(remote-screen-fault.ts) — 릴리스는 싣지 않고, 이 Worker 의 그 처리도 번들에서 빠진다.
   * `pixelOrder` = `decoded.rgba` 의 바이트 순서(RemoteScreenPixelOrder).
   */
  | { kind: "open"; runId: number; streamHeader: ArrayBuffer; scalar: boolean; column: number; pixelOrder: RemoteScreenPixelOrder; fault?: RemoteScreenWorkerFault }
  | { kind: "frame"; runId: number; seq: number; tsMs: number; bytes: ArrayBuffer }
  /** 주 스레드가 다 올린 `decoded` 의 RGBA 버퍼를 돌려준다 — 길이가 같은 장이 오면 새로 잡지 않고 거기에 옮긴다. */
  | { kind: "recycle"; rgba: ArrayBuffer };

/**
 * 풀린 화소의 바이트 순서. "rgba" = R G B 255(2D 화가의 putImageData 가 그대로 받는다). "bgrx" = 디코더 캔버스의 바이트 그대로(B G R 0) —
 * WASM 이 RGBA 로 바꿔 한 벌 더 쓰지 않고 Worker 가 캔버스에서 바로 옮긴다. WebGL 화가가 셰이더에서 빨강 · 파랑을 바꿔 읽는다.
 */
export type RemoteScreenPixelOrder = "rgba" | "bgrx";

export type ScreenCodecWorkerResponse =
  | { kind: "opened"; runId: number; column: number; width: number; height: number; simd: boolean }
  /** rects = x, y, width, height 반복(화면 좌표). rgba = 그 사각형들의 화소(open 의 pixelOrder)를 차례로 이어 붙인 것(행 사이 빈틈 없음). 기둥이 그대로면 둘 다 비었다. */
  | { kind: "decoded"; runId: number; column: number; seq: number; tsMs: number; rects: Uint32Array; rgba: ArrayBuffer; width: number; height: number; decodeMs: number }
  /** 이 장을 풀지 못했다(디코더가 없거나 어긋났다) — 초기화 장을 청해야 한다. */
  | { kind: "failed"; runId: number; column: number; seq: number; error: string }
  /** 스트림 머리로 디코더를 만들지 못했다 — 이 실행의 장은 하나도 못 푼다. */
  | { kind: "openFailed"; runId: number; column: number; error: string }
  /** WASM 을 올리지 못했거나 WASM 이 멈췄다(trap) — 이 Worker 로는 더 못 푼다. */
  | { kind: "broken"; error: string; stage: "load" | "decode" };

interface ScreenCodecExports {
  memory: WebAssembly.Memory;
  gsc_bytes_alloc(len: number): number;
  gsc_bytes_free(pointer: number, len: number): void;
  gsc_decoder_open(header: number, len: number, column: number): number;
  gsc_decoder_close(handle: number): void;
  gsc_decode(handle: number, frame: number, len: number): number;
  gsc_decode_rects(handle: number, frame: number, len: number): number;
  gsc_width(handle: number): number;
  gsc_height(handle: number): number;
  gsc_rects_pointer(handle: number): number;
  gsc_rects_count(handle: number): number;
  gsc_rgba_pointer(handle: number): number;
  gsc_rgba_len(handle: number): number;
  gsc_canvas_pointer(handle: number): number;
  gsc_canvas_len(handle: number): number;
  gsc_canvas_left(handle: number): number;
  gsc_canvas_stride(handle: number): number;
  gsc_error_pointer(handle: number): number;
  gsc_error_len(handle: number): number;
}

// 이 프로젝트의 tsconfig 는 DOM lib 만 쓴다 — Worker 전역 타입 대신 Window 와 겹치는 모양만 써서 lib 를 늘리지 않는다. 런타임은 DedicatedWorkerGlobalScope 다.
const replyToScreenCodecClient = (message: ScreenCodecWorkerResponse, transfer: Transferable[] = []) =>
  self.postMessage(message, { transfer });

let screenCodec: { exports: ScreenCodecExports; simd: boolean } | null = null;
let screenCodecLoading: Promise<{ exports: ScreenCodecExports; simd: boolean }> | null = null;
let screenDecoder: { runId: number; column: number; handle: number; pixelOrder: RemoteScreenPixelOrder } | null = null;
const screenCodecText = new TextDecoder();
// 돌려받은 RGBA 버퍼(길이가 다를 수 있다). 장마다 새 버퍼를 잡으면 1080p 전체 화면 8MB 에 약 2ms 가 들었다(0 으로 채우는 몫 · GC) — 같은 길이면 옮기기만 한다.
// 기둥 둘 · 첫 화면 띠처럼 길이가 번갈아도 맞는 것이 남게 둘을 든다.
const screenRgbaSpares: ArrayBuffer[] = [];
const SCREEN_RGBA_SPARES_MAX = 2;

async function fetchScreenCodecWasm(url: URL): Promise<ArrayBuffer> {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url.pathname}: HTTP ${response.status}`);
  return response.arrayBuffer();
}

// instantiateStreaming 을 쓰지 않는다 — 자산 응답의 MIME 이 application/wasm 이 아닌 웹뷰(서빙 경로)에서 그것만 거절된다.
async function loadScreenCodec(scalar: boolean): Promise<{ exports: ScreenCodecExports; simd: boolean }> {
  let bytes: ArrayBuffer | null = null;
  // 빠른 판부터 — relaxed-simd 는 Chromium(WebView2)에 있고 WebKit 에는 없을 수 있다. gsc3 을 푸는 시간이 그 판에서 4분의 1쯤 짧다.
  const simdBuilds = scalar ? [] : [new URL("./screen-codec-wasm/gsc-relaxed.wasm", import.meta.url), new URL("./screen-codec-wasm/gsc-simd.wasm", import.meta.url)];
  for (const url of simdBuilds) {
    const simdBytes = await fetchScreenCodecWasm(url);
    if (!WebAssembly.validate(simdBytes)) continue;
    bytes = simdBytes;
    break;
  }
  const simd = bytes !== null;
  bytes ??= await fetchScreenCodecWasm(new URL("./screen-codec-wasm/gsc-scalar.wasm", import.meta.url));
  const { instance } = await WebAssembly.instantiate(bytes, {});
  return { exports: instance.exports as unknown as ScreenCodecExports, simd };
}

function screenCodecError(exports: ScreenCodecExports, handle: number): string {
  const len = exports.gsc_error_len(handle);
  return screenCodecText.decode(new Uint8Array(exports.memory.buffer, exports.gsc_error_pointer(handle), len)) || "decode failed without a reason";
}

/** `bytes` 를 WASM 메모리에 놓고 `use` 를 부른 뒤 놓는다. */
function withScreenCodecBytes<T>(exports: ScreenCodecExports, bytes: ArrayBuffer, use: (pointer: number, len: number) => T): T {
  const len = bytes.byteLength;
  // 길이 0 도 할당자에 넘긴다 — Rust 의 빈 Box 는 0 이 아닌 매달린 주소라 그대로 돌려주면 된다.
  const pointer = exports.gsc_bytes_alloc(len);
  try {
    new Uint8Array(exports.memory.buffer, pointer, len).set(new Uint8Array(bytes));
    return use(pointer, len);
  } finally {
    exports.gsc_bytes_free(pointer, len);
  }
}

/** 돌려받은 버퍼 중 길이가 `byteLength` 인 것, 없으면 새 버퍼. */
function takeScreenPixelBuffer(byteLength: number): ArrayBuffer {
  const spareAt = screenRgbaSpares.findIndex((spare) => spare.byteLength === byteLength);
  return spareAt >= 0 ? screenRgbaSpares.splice(spareAt, 1)[0] : new ArrayBuffer(byteLength);
}

/**
 * "bgrx": 사각형들의 화소를 디코더 캔버스(기둥 하나, 행 간격 = 기둥 폭)에서 바이트 그대로 옮긴다. 기둥 폭 전체인 사각형은 캔버스에서 이어져 있어
 * 한 번에 옮긴다(동영상 장). 사각형이 캔버스 밖이면 null — WASM 의 결함이 남의 메모리를 넘기게 두지 않는다.
 */
function copyScreenCanvasPixels(exports: ScreenCodecExports, handle: number, rects: Uint32Array): ArrayBuffer | null {
  const [left, stride, pixels] = [exports.gsc_canvas_left(handle), exports.gsc_canvas_stride(handle), exports.gsc_canvas_len(handle)];
  const canvas = new Uint8Array(exports.memory.buffer, exports.gsc_canvas_pointer(handle), pixels * 4);
  let byteLength = 0;
  for (let i = 0; i < rects.length; i += 4) {
    const [x, y, w, h] = [rects[i], rects[i + 1], rects[i + 2], rects[i + 3]];
    if (x < left || x - left + w > stride || (y + h) * stride > pixels) return null;
    byteLength += w * h * 4;
  }
  const out = new Uint8Array(takeScreenPixelBuffer(byteLength));
  let at = 0;
  for (let i = 0; i < rects.length; i += 4) {
    const [x, y, w, h] = [rects[i], rects[i + 1], rects[i + 2], rects[i + 3]];
    if (w === stride) {
      out.set(canvas.subarray(y * stride * 4, (y + h) * stride * 4), at);
      at += w * h * 4;
      continue;
    }
    for (let row = y; row < y + h; row++) {
      const start = (row * stride + x - left) * 4;
      out.set(canvas.subarray(start, start + w * 4), at);
      at += w * 4;
    }
  }
  return out.buffer;
}

function closeScreenDecoder(exports: ScreenCodecExports): void {
  if (screenDecoder) exports.gsc_decoder_close(screenDecoder.handle);
  screenDecoder = null;
}

function decodeScreenFrame(exports: ScreenCodecExports, request: Extract<ScreenCodecWorkerRequest, { kind: "frame" }>): void {
  const decoder = screenDecoder;
  if (!decoder || decoder.runId !== request.runId) {
    // 기둥 번호를 모른다(열지 못했다) — 모으는 쪽은 Worker 마다 답 하나를 기다리므로 번호는 무엇이든 된다.
    replyToScreenCodecClient({ kind: "failed", runId: request.runId, column: decoder?.column ?? 0, seq: request.seq, error: `no decoder is open for run ${request.runId}` });
    return;
  }
  const started = performance.now();
  const bgrx = decoder.pixelOrder === "bgrx";
  const ok = withScreenCodecBytes(exports, request.bytes, (pointer, len) =>
    bgrx ? exports.gsc_decode_rects(decoder.handle, pointer, len) : exports.gsc_decode(decoder.handle, pointer, len),
  );
  if (ok !== 1) {
    replyToScreenCodecClient({ kind: "failed", runId: request.runId, column: decoder.column, seq: request.seq, error: screenCodecError(exports, decoder.handle) });
    return;
  }
  // 복사해서 넘긴다 — WASM 메모리의 뷰는 다음 호출에서 바뀌고, 메모리 자체는 넘길(transfer) 수 없다.
  const rects = new Uint32Array(exports.memory.buffer, exports.gsc_rects_pointer(decoder.handle), exports.gsc_rects_count(decoder.handle) * 4).slice();
  let rgba: ArrayBuffer;
  if (bgrx) {
    const copied = copyScreenCanvasPixels(exports, decoder.handle, rects);
    if (!copied) {
      replyToScreenCodecClient({ kind: "failed", runId: request.runId, column: decoder.column, seq: request.seq, error: `column ${decoder.column}: decoded rects fall outside the decoder canvas` });
      return;
    }
    rgba = copied;
  } else {
    const pixels = new Uint8Array(exports.memory.buffer, exports.gsc_rgba_pointer(decoder.handle), exports.gsc_rgba_len(decoder.handle));
    rgba = takeScreenPixelBuffer(pixels.byteLength);
    new Uint8Array(rgba).set(pixels);
  }
  replyToScreenCodecClient(
    {
      kind: "decoded",
      runId: request.runId,
      column: decoder.column,
      seq: request.seq,
      tsMs: request.tsMs,
      rects,
      rgba,
      width: exports.gsc_width(decoder.handle),
      height: exports.gsc_height(decoder.handle),
      decodeMs: performance.now() - started,
    },
    [rects.buffer, rgba],
  );
}

// 메시지는 받은 순서대로 푼다 — 첫 open 이 WASM 을 올리는 동안 온 장은 그 뒤에 줄을 선다.
let screenCodecQueue: Promise<void> = Promise.resolve();
/** 개발 빌드의 결함 주입 — 마지막 open 이 실어 온 것 · 그 open 이 스칼라 판을 청했나 · 이 Worker 가 받은 장의 수(1부터). */
let screenCodecFault: RemoteScreenWorkerFault | null = null;
let screenCodecFaultScalar = false;
let screenCodecFaultFrames = 0;

/** 개발 빌드 전용: 이 장에서 할 일 — "skip" 은 답하지 않는다(멎음). trap 은 던진다(아래 catch 가 WASM 멈춤과 같이 다룬다). */
async function applyScreenCodecFrameFault(): Promise<"skip" | null> {
  const fault = screenCodecFault;
  if (!fault) return null;
  screenCodecFaultFrames += 1;
  if (fault.kind === "slow") await new Promise((done) => setTimeout(done, fault.ms));
  if (fault.kind === "stall" && screenCodecFaultFrames >= fault.at) return "skip";
  if (fault.kind === "trap" && screenCodecFaultFrames === fault.at) throw new WebAssembly.RuntimeError(`unreachable (fault injection trap@${fault.at})`);
  return null;
}

self.onmessage = (e: MessageEvent<ScreenCodecWorkerRequest>) => {
  const request = e.data;
  // WASM 과 상관없는 일이라 줄을 세우지 않는다. 빈 버퍼(장이 그대로였다)는 쓸모가 없다. 가장 오래된 것을 버린다.
  if (request.kind === "recycle") {
    if (request.rgba.byteLength > 0) screenRgbaSpares.push(request.rgba);
    if (screenRgbaSpares.length > SCREEN_RGBA_SPARES_MAX) screenRgbaSpares.shift();
    return;
  }
  screenCodecQueue = screenCodecQueue.then(async () => {
    if (import.meta.env?.DEV && request.kind === "open") {
      screenCodecFault = request.fault ?? null;
      screenCodecFaultScalar = request.scalar;
    }
    try {
      if (import.meta.env?.DEV && !screenCodec && screenCodecFault?.kind === "load" && !(screenCodecFault.simdOnly && screenCodecFaultScalar)) {
        throw new Error(`fault injection ${screenCodecFault.simdOnly ? "loadSimd" : "load"}`);
      }
      screenCodecLoading ??= loadScreenCodec(request.kind === "open" && request.scalar);
      screenCodec ??= await screenCodecLoading;
    } catch (err) {
      replyToScreenCodecClient({ kind: "broken", error: err instanceof Error ? `${err.name}: ${err.message}` : String(err), stage: "load" });
      return;
    }
    const { exports, simd } = screenCodec;
    try {
      if (request.kind === "frame") {
        if (import.meta.env?.DEV && (await applyScreenCodecFrameFault()) === "skip") return;
        decodeScreenFrame(exports, request);
        return;
      }
      closeScreenDecoder(exports);
      const { runId, column } = request;
      const handle = withScreenCodecBytes(exports, request.streamHeader, (pointer, len) => exports.gsc_decoder_open(pointer, len, column));
      if (handle === 0) {
        replyToScreenCodecClient({ kind: "openFailed", runId, column, error: `run ${runId}: the stream header does not open a decoder for column ${column}` });
        return;
      }
      screenDecoder = { runId, column, handle, pixelOrder: request.pixelOrder };
      replyToScreenCodecClient({ kind: "opened", runId, column, width: exports.gsc_width(handle), height: exports.gsc_height(handle), simd });
    } catch (err) {
      // 디코더는 어떤 바이트에도 패닉하지 않게 짰다 — 그래도 멈췄으면 할당자 상태를 믿을 수 없으니 Worker 째 버린다.
      replyToScreenCodecClient({ kind: "broken", error: err instanceof Error ? `${err.name}: ${err.message}` : String(err), stage: "decode" });
    }
  });
};
