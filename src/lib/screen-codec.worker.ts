// 원격 뷰어 창의 자체 화면 코덱(gsc1) 디코더 Worker — 부르는 쪽은 screen-codec-client.ts.
//
// **WASM 은 이 Worker 안에서만 올린다.** 릴리스의 문서 CSP 에는 'wasm-unsafe-eval' 이 없어 메인 스레드 · blob: · inline Worker 의 WASM
// 컴파일은 거절된다 — 같은 출처 파일로 만든 전용 Worker 만 그 CSP 를 물려받지 않는다(avif-encode.worker.ts 와 같은 이유, 2026-11-25 사고).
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
   */
  | { kind: "open"; runId: number; streamHeader: ArrayBuffer; scalar: boolean; column: number; fault?: RemoteScreenWorkerFault }
  | { kind: "frame"; runId: number; seq: number; tsMs: number; bytes: ArrayBuffer };

export type ScreenCodecWorkerResponse =
  | { kind: "opened"; runId: number; column: number; width: number; height: number; simd: boolean }
  /** rects = x, y, width, height 반복(화면 좌표). rgba = 그 사각형들의 RGBA 를 차례로 이어 붙인 것(행 사이 빈틈 없음). 기둥이 그대로면 둘 다 비었다. */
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
  gsc_width(handle: number): number;
  gsc_height(handle: number): number;
  gsc_rects_pointer(handle: number): number;
  gsc_rects_count(handle: number): number;
  gsc_rgba_pointer(handle: number): number;
  gsc_rgba_len(handle: number): number;
  gsc_error_pointer(handle: number): number;
  gsc_error_len(handle: number): number;
}

// 이 프로젝트의 tsconfig 는 DOM lib 만 쓴다 — avif-encode.worker.ts 처럼 Window 와 겹치는 모양만 쓴다. 런타임은 DedicatedWorkerGlobalScope 다.
const replyToScreenCodecClient = (message: ScreenCodecWorkerResponse, transfer: Transferable[] = []) =>
  self.postMessage(message, { transfer });

let screenCodec: { exports: ScreenCodecExports; simd: boolean } | null = null;
let screenCodecLoading: Promise<{ exports: ScreenCodecExports; simd: boolean }> | null = null;
let screenDecoder: { runId: number; column: number; handle: number } | null = null;
const screenCodecText = new TextDecoder();

async function fetchScreenCodecWasm(url: URL): Promise<ArrayBuffer> {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url.pathname}: HTTP ${response.status}`);
  return response.arrayBuffer();
}

// instantiateStreaming 을 쓰지 않는다 — 자산 응답의 MIME 이 application/wasm 이 아닌 웹뷰(서빙 경로)에서 그것만 거절된다.
async function loadScreenCodec(scalar: boolean): Promise<{ exports: ScreenCodecExports; simd: boolean }> {
  let bytes: ArrayBuffer | null = null;
  if (!scalar) {
    const simdBytes = await fetchScreenCodecWasm(new URL("./screen-codec-wasm/gsc-simd.wasm", import.meta.url));
    if (WebAssembly.validate(simdBytes)) bytes = simdBytes;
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
  const ok = withScreenCodecBytes(exports, request.bytes, (pointer, len) => exports.gsc_decode(decoder.handle, pointer, len));
  if (ok !== 1) {
    replyToScreenCodecClient({ kind: "failed", runId: request.runId, column: decoder.column, seq: request.seq, error: screenCodecError(exports, decoder.handle) });
    return;
  }
  // 복사해서 넘긴다 — WASM 메모리의 뷰는 다음 호출에서 바뀌고, 메모리 자체는 넘길(transfer) 수 없다.
  const rects = new Uint32Array(exports.memory.buffer, exports.gsc_rects_pointer(decoder.handle), exports.gsc_rects_count(decoder.handle) * 4).slice();
  const rgba = new Uint8Array(exports.memory.buffer, exports.gsc_rgba_pointer(decoder.handle), exports.gsc_rgba_len(decoder.handle)).slice().buffer;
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
      screenDecoder = { runId, column, handle };
      replyToScreenCodecClient({ kind: "opened", runId, column, width: exports.gsc_width(handle), height: exports.gsc_height(handle), simd });
    } catch (err) {
      // 디코더는 어떤 바이트에도 패닉하지 않게 짰다 — 그래도 멈췄으면 할당자 상태를 믿을 수 없으니 Worker 째 버린다.
      replyToScreenCodecClient({ kind: "broken", error: err instanceof Error ? `${err.name}: ${err.message}` : String(err), stage: "decode" });
    }
  });
};
