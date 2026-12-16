// 자체 화면 코덱(gsc1) 실행 하나를 뷰어 창에서 끌고 가는 쪽 — Worker(screen-codec.worker.ts)를 띄우고, 장마다 다음 장을 청하는 수를
// 정하고(당김 · pull), 실패하면 초기화 장 → 스칼라 판 → 동영상 모드(H.264) 순으로 물러난다. 계약: 설계서의 "gsc1 통합 계약" §1 · §5.
//
// 순수한 부분(요청 창 · 장 장부 · 사각형 좌표 · 실패 단계)은 tests/unit/screen-codec-client.test.ts 가 잰다. Worker 를 만드는 것은
// 부를 때뿐이라 node 에서 이 파일을 불러도 된다.
import type { ScreenCodecWorkerRequest, ScreenCodecWorkerResponse } from "./screen-codec.worker";

/** `Hello.screenCodecs` 에 싣는 이름 — Rust `gpv_screen_codec::SCREEN_CODEC_NAME`. */
export const REMOTE_SCREEN_CODEC_NAME = "gsc1";

// 요청 창(아직 그리지 않았는데 청해 둔 장 수) — 왕복이 긴 길에서 장 수가 1/RTT 로 묶이지 않게 한다. [가정 — 실측으로 고친다]
const REMOTE_SCREEN_WINDOW_MIN = 2;
const REMOTE_SCREEN_WINDOW_MAX = 5;
const REMOTE_SCREEN_WINDOW_FLAT_RTT_MS = 40;
const REMOTE_SCREEN_WINDOW_STEP_RTT_MS = 33;
// 없어졌을지 모르는 요청 · 초기화를 다시 보내는 간격(RemoteScreenRunLedger.repeatDue). 초기화는 화면 전체라 느린 길에서 아직 오는 중인
// 초기화 장을 또 청하지 않게 길게 둔다. [가정 — 실측 없음]
const REMOTE_SCREEN_REQUEST_REPEAT_MS = 1_000;
const REMOTE_SCREEN_RESET_REPEAT_MS = 5_000;

/**
 * 그린 장 하나마다 더 청해 둘 장 수 — RTT 40ms 아래면 2, 그 위로 33ms 마다 하나씩, 많아야 5. RTT 를 모르면 2.
 * 호스트의 화질 제어가 이 수에서 왕복의 범위를 거꾸로 읽는다(`screen_rate_control.rs` 의 `lag_floor_bounds`) — 바꾸면 같이 고친다.
 */
export function screenRequestWindow(rttMs: number | null): number {
  if (rttMs === null || !(rttMs >= REMOTE_SCREEN_WINDOW_FLAT_RTT_MS)) return REMOTE_SCREEN_WINDOW_MIN;
  const steps = 1 + Math.floor((rttMs - REMOTE_SCREEN_WINDOW_FLAT_RTT_MS) / REMOTE_SCREEN_WINDOW_STEP_RTT_MS);
  return Math.min(REMOTE_SCREEN_WINDOW_MAX, REMOTE_SCREEN_WINDOW_MIN + steps);
}

// 왕복의 최솟값을 보는 길이 — 지금 구간과 앞 구간, 그래서 10 ~ 20초다. [가정]
const REMOTE_SCREEN_RTT_SPAN_MS = 10_000;

/**
 * 요청 창을 정할 왕복 — 최근 10 ~ 20초의 **최솟값**(순수). Ping 의 답은 길에 쌓인 영상 뒤에서 기다리므로 막히면 왕복이 부풀고, 그 값으로 창을
 * 정하면 막힌 길에 장을 더 얹고 호스트가 재는 밀림도 가린다(모의: 2Mbps 에서 눈금이 올라가는 데 1.7초 → 8초).
 */
export class RemoteScreenRttFloor {
  private last: number | null = null;
  private spanMin: number | null = null;
  private previousMin: number | null = null;
  private spanStartedAtMs = 0;

  /** null = 지금은 모른다(끊김 의심) — 알던 값을 버리지 않는다. */
  note(rttMs: number | null, nowMs: number): void {
    if (rttMs === null) return;
    this.roll(nowMs);
    this.last = rttMs;
    this.spanMin = Math.min(this.spanMin ?? rttMs, rttMs);
  }

  current(nowMs: number): number | null {
    this.roll(nowMs);
    if (this.spanMin === null) return null;
    return this.previousMin === null ? this.spanMin : Math.min(this.spanMin, this.previousMin);
  }

  /** 왕복은 바뀔 때만 보고된다 — 소식이 없으면 마지막 값이 이어진 것이다. */
  private roll(nowMs: number): void {
    if (this.spanMin === null) {
      this.spanStartedAtMs = nowMs;
      return;
    }
    const passed = nowMs - this.spanStartedAtMs;
    if (passed < REMOTE_SCREEN_RTT_SPAN_MS) return;
    this.previousMin = passed < 2 * REMOTE_SCREEN_RTT_SPAN_MS ? this.spanMin : this.last;
    this.spanMin = this.last;
    this.spanStartedAtMs = nowMs;
  }
}

/** 한 세션(접속 하나)에서 n 번째 디코드 실패에 할 일. 1 = 초기화 장, 2 = SIMD 를 버리고 스칼라 판 Worker + 초기화 장, 그 뒤 = H.264 로. */
export type RemoteScreenFailurePlan = "reset" | "scalarWorker" | "videoMode";

export function planRemoteScreenFailure(failuresInSession: number): RemoteScreenFailurePlan {
  if (failuresInSession <= 1) return "reset";
  if (failuresInSession === 2) return "scalarWorker";
  return "videoMode";
}

/**
 * gsc 실행 하나의 장부(순수). `drawn` 은 그렸거나 **버린** 장의 누계다 — 호스트는 이 수로 몫을 내주므로 버린 장을 안 세면 요청이
 * 영영 모자라 화면이 멎는다. 실패 뒤로는 초기화 장(keyframe)이 올 때까지 버리고, 그 사이 Worker 에서 같이 실패해 나오는 장(이미 넣어
 * 둔 것)은 새 실패로 세지 않는다.
 */
export class RemoteScreenRunLedger {
  readonly runId: number;
  private drawn = 0;
  private nextSeq = 1;
  /** 받았는데 아직 그리거나 버리지 않은 장이 닿은 시각 — 앞이 가장 오래된 장이다. */
  private arrivedAtMs: number[] = [];
  private viewerMs = 0;
  /** 이 seq 보다 앞에 넣은 장의 실패는 같은 사고의 꼬리다. 초기화 장을 기다리는 동안은 무한대. */
  private failuresCountFromSeq = 1;
  private awaitingReset = true;
  private requestSentAtMs = Number.NEGATIVE_INFINITY;
  /** 이 실행에서 초기화를 청한 적이 없으면 null — 첫 장은 청하지 않아도 초기화 장이다. */
  private resetSentAtMs: number | null = null;

  constructor(runId: number) {
    this.runId = runId;
  }

  /** 받은 장 하나 — 풀 장이면 seq 를, 버릴 장이면 null 을 준다(버린 장은 부른 쪽이 `frameDone` 으로 센다). */
  submit(keyframe: boolean): number | null {
    if (this.awaitingReset && !keyframe) return null;
    const seq = this.nextSeq++;
    if (this.awaitingReset) {
      this.awaitingReset = false;
      this.failuresCountFromSeq = seq;
    }
    return seq;
  }

  /** 장이 닿았다(버릴 장도) — 장마다 `frameDone` 과 하나씩 짝이다. */
  received(nowMs: number): void {
    this.arrivedAtMs.push(nowMs);
  }

  /** 장 하나를 그렸거나 버렸다 — 지금 누계. */
  frameDone(nowMs: number): number {
    const arrivedAtMs = this.arrivedAtMs.shift();
    this.viewerMs = arrivedAtMs === undefined ? 0 : Math.max(0, Math.round(nowMs - arrivedAtMs));
    this.drawn += 1;
    return this.drawn;
  }

  /** 그 장이 풀리지 않았다 — 새 사고면 true(초기화 장을 청할 일), 이미 센 사고의 꼬리면 false. 어느 쪽이든 그 장도 `frameDone` 으로 센다. */
  failed(seq: number): boolean {
    if (this.awaitingReset || seq < this.failuresCountFromSeq) return false;
    this.awaitingReset = true;
    this.failuresCountFromSeq = Number.POSITIVE_INFINITY;
    return true;
  }

  /** 초기화 장을 기다리는 상태로 — Worker 를 갈아 끼웠다 · 그림이 사라졌다(WebGL 컨텍스트). */
  needReset(): void {
    this.awaitingReset = true;
    this.failuresCountFromSeq = Number.POSITIVE_INFINITY;
  }

  /** 지금 보낼 요청 — 누계라 겹치거나 늦게 닿아도 안전하다. */
  request(rttMs: number | null): { runId: number; drawn: number; upTo: number; viewerMs: number } {
    return { runId: this.runId, drawn: this.drawn, upTo: this.drawn + screenRequestWindow(rttMs), viewerMs: this.viewerMs };
  }

  noteRequestSent(nowMs: number): void {
    this.requestSentAtMs = nowMs;
  }

  noteResetSent(nowMs: number): void {
    this.resetSentAtMs = nowMs;
  }

  /**
   * 요청 · 초기화를 한 번 더 보낼 때인가. 창 → 뷰어 net 의 대기열이 차 있으면 보낸 것이 없어진다(BUSY) — 걸린 장을 다 그린 뒤의 마지막
   * 요청이 없어지면 다음 장이 영영 오지 않고, 초기화 요청이 없어지면 오는 장을 다 버리며 그림이 멎는다. 누계라 다시 보내도 해가 없다
   * (호스트는 바뀐 것이 없으면 도우미에 넘기지 않는다).
   */
  repeatDue(nowMs: number): { request: boolean; reset: boolean } {
    return {
      request: nowMs - this.requestSentAtMs >= REMOTE_SCREEN_REQUEST_REPEAT_MS,
      reset: this.awaitingReset && this.resetSentAtMs !== null && nowMs - this.resetSentAtMs >= REMOTE_SCREEN_RESET_REPEAT_MS,
    };
  }
}

/** 사각형 하나를 텍스처 · canvas 에 올리는 자리 — `byteOffset` 은 rgba 안의 시작(그 사각형의 첫 행). */
export interface RemoteScreenRectUpload {
  x: number;
  y: number;
  width: number;
  height: number;
  byteOffset: number;
}

/**
 * Worker 가 돌려준 사각형 목록(x, y, w, h 반복)과 이어 붙인 RGBA → 올릴 자리들. 화면 밖으로 나가거나 바이트 수가 맞지 않으면 null —
 * 부른 쪽이 디코드 실패로 다룬다(WASM 의 결함이 남의 메모리를 읽게 두지 않는다).
 */
export function remoteScreenRectUploads(rects: Uint32Array, rgbaBytes: number, width: number, height: number): RemoteScreenRectUpload[] | null {
  if (rects.length % 4 !== 0) return null;
  const uploads: RemoteScreenRectUpload[] = [];
  let byteOffset = 0;
  for (let i = 0; i < rects.length; i += 4) {
    const [x, y, w, h] = [rects[i], rects[i + 1], rects[i + 2], rects[i + 3]];
    if (w === 0 || h === 0 || x + w > width || y + h > height) return null;
    uploads.push({ x, y, width: w, height: h, byteOffset });
    byteOffset += w * h * 4;
  }
  return byteOffset === rgbaBytes ? uploads : null;
}

/** 이 웹뷰가 화면 코덱을 돌릴 수 있는가 — 접속 전에 묻는다(Hello 에 gsc1 을 실을지). */
export function remoteScreenCodecAvailable(): boolean {
  return typeof Worker === "function" && typeof WebAssembly === "object" && typeof WebAssembly.instantiate === "function";
}

export type RemoteScreenCodecWorkerEvent = Exclude<ScreenCodecWorkerResponse, { kind: "broken" }>;

/** Worker 하나 — 고른 판(SIMD · 스칼라)은 Worker 가 사는 동안 그대로다. `onBroken` 뒤로는 아무것도 오지 않는다. */
export class RemoteScreenCodecWorker {
  readonly scalar: boolean;
  private worker: Worker | null;

  constructor(scalar: boolean, onEvent: (event: RemoteScreenCodecWorkerEvent) => void, onBroken: (why: string) => void) {
    this.scalar = scalar;
    // `new URL(..., import.meta.url)` 꼴이어야 Vite 가 Worker 를 같은 출처의 별도 파일로 낸다 — blob: · inline 이면 문서 CSP 를
    // 물려받아 릴리스에서 WASM 컴파일이 막힌다(avif-worker-client.ts 머리 주석).
    const worker = new Worker(new URL("./screen-codec.worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<ScreenCodecWorkerResponse>) => {
      if (this.worker !== worker) return;
      if (e.data.kind === "broken") {
        this.terminate();
        onBroken(e.data.error);
        return;
      }
      onEvent(e.data);
    };
    // 스크립트 로드 실패 · 처리 안 된 예외 — 넣어 둔 장이 영영 안 나오지 않게 부른 쪽이 Worker 째 갈아 끼운다.
    worker.onerror = (e) => {
      if (this.worker !== worker) return;
      this.terminate();
      onBroken(e.message || "screen codec worker failed");
    };
    this.worker = worker;
  }

  open(runId: number, streamHeader: Uint8Array): void {
    const copy = streamHeader.slice().buffer;
    this.post({ kind: "open", runId, streamHeader: copy, scalar: this.scalar }, [copy]);
  }

  /** `frame` 은 복사해서 넘긴다 — Channel 메시지의 버퍼를 넘기면(transfer) 부른 쪽의 바이트 셈이 그 길이를 잃는다. */
  decode(runId: number, seq: number, tsMs: number, frame: Uint8Array): void {
    const bytes = frame.slice().buffer;
    this.post({ kind: "frame", runId, seq, tsMs, bytes }, [bytes]);
  }

  terminate(): void {
    this.worker?.terminate();
    this.worker = null;
  }

  private post(request: ScreenCodecWorkerRequest, transfer: Transferable[]): void {
    this.worker?.postMessage(request, transfer);
  }
}
