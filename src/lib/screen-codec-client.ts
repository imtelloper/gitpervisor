// 자체 화면 코덱(gsc1) 실행 하나를 뷰어 창에서 끌고 가는 쪽 — Worker(screen-codec.worker.ts)를 띄우고, 장마다 다음 장을 청하는 수를
// 정하고(당김 · pull), 실패하면 초기화 장 → 스칼라 판 → 새 Worker → 새 캡쳐 실행 → 끝 순으로 물러난다(planRemoteScreenRecovery). 계약: 설계서의 "gsc1 통합 계약" §1 · §5.
//
// 순수한 부분(요청 창 · 장 장부 · 사각형 좌표 · 기둥 수 · 기둥 답 모으기 · 실패 단계)은 tests/unit/screen-codec-client.test.ts 가 잰다. Worker 를 만드는 것은
// 부를 때뿐이라 node 에서 이 파일을 불러도 된다.
import type { RemoteScreenWorkerFault } from "./remote-screen-fault.ts";
import type { RemoteScreenPixelOrder, ScreenCodecWorkerRequest, ScreenCodecWorkerResponse } from "./screen-codec.worker";

/** `Hello.screenCodecs` 에 싣는 이름 — Rust `gpv_screen_codec::SCREEN_CODEC_NAME`. */
export const REMOTE_SCREEN_CODEC_NAME = "gsc1";
/** 동영상 프로필의 이름 — Rust `gpv_screen_codec::SCREEN_CODEC_VIDEO_NAME`. 디코더는 같다(스트림 머리가 프로필을 말한다). */
export const REMOTE_SCREEN_CODEC_VIDEO_NAME = "gsc2";
/** 큰 블록 프로필의 이름 — Rust `gpv_screen_codec::SCREEN_CODEC_LARGE_BLOCK_NAME`. */
export const REMOTE_SCREEN_CODEC_LARGE_BLOCK_NAME = "gsc3";
const REMOTE_SCREEN_CODEC_NAMES = [REMOTE_SCREEN_CODEC_NAME, REMOTE_SCREEN_CODEC_VIDEO_NAME, REMOTE_SCREEN_CODEC_LARGE_BLOCK_NAME] as const;
export type RemoteScreenCodecName = (typeof REMOTE_SCREEN_CODEC_NAMES)[number];

/** 이 창의 디코더가 푸는 화면 코덱 이름인가 — 뷰어 net 이 알리는 이름(viewer.rs `VIEWER_SCREEN_CODECS` — 출하 빌드는 gsc3 을 뺀다)은 이 안에 있다. */
export function isRemoteScreenCodecName(name: string | null | undefined): name is RemoteScreenCodecName {
  return REMOTE_SCREEN_CODEC_NAMES.some((known) => known === name);
}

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

/**
 * 실패 하나에 할 일(DOCS/remote-screen-codec-design.md §5.4). reset = 초기화 장, scalarWorker = SIMD 를 버리고 스칼라 판 Worker + 초기화,
 * freshWorker = 같은 판으로 Worker 를 새로 + 초기화, newRun = 호스트에 새 캡쳐 실행을 청한다, giveUp · giveUpLoad = 이 디코더로는 끝(부른 쪽이
 * H.264 안전망 · 접속 끝 · 보조 창 실패를 고른다).
 */
export type RemoteScreenRecoveryStep = "reset" | "scalarWorker" | "freshWorker" | "newRun" | "giveUp" | "giveUpLoad";
/** 사다리가 가르는 실패 종류 — decode = 장 하나를 못 풂, open = 스트림 머리로 못 엶, stall = Worker 멎음, load = WASM 을 못 올림, trap = 풀던 중 Worker 가 멈춤. */
export type RemoteScreenRecoveryKind = "decode" | "open" | "stall" | "load" | "trap";

/** 깨끗한 60초 — 마지막 실패 뒤 이만큼 실패가 없고 그 사이 한 장이라도 그렸으면 사다리를 처음부터. 시간 창("60초에 n번")이 아닌 이유는
 *  4K · 2Mbps 에서 초기화 장 하나가 10초라 그렇게 세면 고장 난 세션이 끝까지 못 가서다. [가정 — 실측 없음] */
export const REMOTE_SCREEN_CLEAN_RESET_MS = 60_000;
/** 사다리의 끝 — 이 번째 실패면 그만둔다. */
const REMOTE_SCREEN_RECOVERY_LAST_STREAK = 6;

/**
 * 실패 하나의 단계(순수). `streak` = 깨끗한 60초로 비우는 횟수(이번 것 포함), `scalar` = 이미 스칼라 판, `budgetAllowed` = 회복 예산
 * (planRemoteVideoRecovery — 30초에 5번)이 남았나, `newRunTriedRecently` = 새 실행을 30초 안에 청했나.
 * 1 → 초기화(멎음 · trap 은 Worker 가 못 쓰게 됐으니 새 Worker 로), 2 → 스칼라, 3 · 4 → 새 Worker(예산이 없으면 새 실행), 5 → 새 실행, 6 → 끝.
 * 새 실행 뒤 30초 안에 또 실패하면 몇 번째든 끝이다. 적재 실패는 다시 해도 같으니 SIMD 면 곧바로 스칼라, 스칼라면 곧바로 끝.
 */
export function planRemoteScreenRecovery(s: {
  kind: RemoteScreenRecoveryKind;
  streak: number;
  scalar: boolean;
  budgetAllowed: boolean;
  newRunTriedRecently: boolean;
}): RemoteScreenRecoveryStep {
  if (s.kind === "load") return s.scalar ? "giveUpLoad" : "scalarWorker";
  if (s.streak <= 1) return s.kind === "decode" || s.kind === "open" ? "reset" : "freshWorker";
  if (s.streak === 2) return s.scalar ? "freshWorker" : "scalarWorker";
  if (s.newRunTriedRecently || s.streak >= REMOTE_SCREEN_RECOVERY_LAST_STREAK) return "giveUp";
  return s.streak <= 4 && s.budgetAllowed ? "freshWorker" : "newRun";
}

/** 깨끗한 60초로 비우는 실패 횟수(순수 — 시각은 부르는 쪽이 넣는다). */
export class RemoteScreenFailureStreak {
  private streak = 0;
  private lastFailureAtMs = 0;
  private drewSinceFailure = false;

  /** 실패 하나 — 이번 것을 포함한 횟수. */
  failed(nowMs: number): number {
    if (this.streak > 0 && this.drewSinceFailure && nowMs - this.lastFailureAtMs >= REMOTE_SCREEN_CLEAN_RESET_MS) this.streak = 0;
    this.streak += 1;
    this.lastFailureAtMs = nowMs;
    this.drewSinceFailure = false;
    return this.streak;
  }

  drew(): void {
    this.drewSinceFailure = true;
  }
}

/**
 * 앱 로그에 남기는 실패 종류(src-tauri/src/remote_viewer_screen_log.rs 의 `RemoteScreenCodecFailureKind`). load · trap · script 는 Worker 가
 * 멈춘 갈래(`RemoteScreenWorkerBreak`), stall 은 넣은 장이 기한 안에 안 나온 것, 나머지는 장 · 머리 하나를 못 푼 것이다.
 */
export type RemoteScreenCodecFailureKind = "checksum" | "sequence" | "corrupt" | "needsReset" | "open" | "stall" | "load" | "trap" | "script" | "canvas";

export function remoteScreenRecoveryKind(failure: RemoteScreenCodecFailureKind): RemoteScreenRecoveryKind {
  switch (failure) {
    case "checksum":
    case "sequence":
    case "corrupt":
    case "needsReset":
    case "canvas":
      return "decode";
    case "open":
    case "stall":
    case "load":
    case "trap":
      return failure;
    // Worker 스크립트 오류도 그 Worker 는 못 쓴다 — trap 과 같이 새 Worker 부터
    case "script":
      return "trap";
    default: {
      const unreachable: never = failure;
      return unreachable;
    }
  }
}

/** 끝에 보이는 요약(문구 2a) — 이 접속에서 센 것. `error` = 확인값 · 순서 · 멎음이 아닌 실패 전부. */
export interface RemoteScreenFailureSummary {
  checksum: number;
  sequence: number;
  stalled: number;
  error: number;
  scalar: boolean;
}

/** 이 디코더로는 더 못 푼다 — `loadDetail` 이 있으면 WASM 적재 실패(다시 설치 안내), 없으면 되풀이한 실패. */
export interface RemoteScreenGiveUp {
  summary: RemoteScreenFailureSummary;
  loadDetail: string | null;
}
/** Worker 가 멈춘 갈래 — WASM 을 못 올림 · 풀던 중 멈춤(trap · 메모리) · 스크립트 오류(Worker onerror). */
export type RemoteScreenWorkerBreak = "load" | "trap" | "script";

/** 장 하나를 못 푼 사유(디코더 문구)의 종류 — 문구는 screen-codec 크레이트의 `difference.rs` · `lib.rs` 가 낸다. */
export function remoteScreenDecodeFailureKind(error: string): RemoteScreenCodecFailureKind {
  if (error.includes("reconstruction hash mismatch")) return "checksum";
  if (error.includes("sequence gap")) return "sequence";
  if (error.includes("waiting for a reset frame")) return "needsReset";
  return "corrupt";
}

/** 화면 코덱 사건 — 앱 로그 한 줄(`[screen-codec] viewer …`)이 된다. 사건 때만 보낸다(장마다 보내지 않는다). Rust `RemoteViewerScreenEvent`. */
export type RemoteScreenCodecLogEvent =
  | {
      kind: "decodeFailed";
      failure: RemoteScreenCodecFailureKind;
      /** 깨끗한 60초로 비우는 실패 횟수(planRemoteScreenRecovery 의 streak). */
      count: number;
      step: RemoteScreenRecoveryStep;
      runId: number;
      seq: number | null;
      /** 그때 돌던 WASM 판 — 아직 안 열렸으면 null. */
      simd: boolean | null;
      detail: string;
    }
  | { kind: "pictureLost"; runId: number }
  | { kind: "gaveUp"; count: number; then: "h264" | "endSession" | "viewFailed" };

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

// 호스트는 실행의 첫 화면을 가로 띠 이만큼으로 나눠 낸다(Rust `gpv_remote_core::wire::SCREEN_FIRST_SCREEN_STRIPS` — 같이 고친다).
export const REMOTE_SCREEN_FIRST_SCREEN_STRIPS = 4;
// 첫 장이 풀린 뒤 나머지 띠를 기다리는 상한. 빠른 길에서는 띠가 다 와서 한 번에 그려져 아래가 검게 번쩍이지 않고, 느린 길에서는 이만큼 뒤
// 위쪽부터 보인다. 띠가 하나라도 그대로라 빠지면(아래 띠가 통째로 검정) 이만큼 늦게 그려진다. [가정 — 링크 모의의 다 보임은 이 값을 넣고 쟀다]
export const REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS = 60;

/**
 * 실행의 첫 장들을 모아 그리는 장부(순수, 실행 하나에 하나). 띠 수만큼 풀렸거나 첫 장이 풀린 뒤 `REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS` 가
 * 지나면 그때까지 모은 것을 한 번에 내고, 그 뒤로는 오는 대로 낸다. 뷰어는 어느 장이 띠인지 모른다 — 실행의 첫 장들이면 모은다.
 * 다음 장 요청은 이 장부와 상관없이 풀린 즉시 나가야 한다(부른 쪽 몫).
 */
export class RemoteScreenFirstScreenGather<T> {
  private held: T[] = [];
  private firstAtMs: number | null = null;
  private gathering = true;

  /** 풀린 장 하나 — 지금 그릴 것들(순서대로). 빈 배열이면 미뤘다. */
  decoded(item: T, nowMs: number): T[] {
    if (!this.gathering) return [item];
    this.held.push(item);
    this.firstAtMs ??= nowMs;
    return this.held.length >= REMOTE_SCREEN_FIRST_SCREEN_STRIPS ? this.release() : [];
  }

  /** 모은 것을 낼 시각 — 미룬 것이 없으면 null. */
  dueAtMs(): number | null {
    return this.gathering && this.firstAtMs !== null ? this.firstAtMs + REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS : null;
  }

  /** 때가 됐으면 모은 것 전부, 아니면 빈 배열. */
  tick(nowMs: number): T[] {
    const due = this.dueAtMs();
    return due !== null && nowMs >= due ? this.release() : [];
  }

  /** 그림을 잃었다(실패 · Worker 교체 · 컨텍스트) — 모은 것은 그리지 않고 버리고, 뒤로는 오는 대로 낸다(초기화 장은 나뉘어 오지 않는다). */
  discard(): void {
    this.held = [];
    this.gathering = false;
  }

  private release(): T[] {
    const out = this.held;
    this.held = [];
    this.gathering = false;
    return out;
  }
}

/** 사각형 하나를 텍스처 · canvas 에 올리는 자리 — 화소는 `rgba` 의 `byteOffset` 부터(그 사각형의 첫 행, 바이트 순서는 Worker 를 연 `pixelOrder`). `rgba` 는 기둥 Worker 하나가 보낸 버퍼다. */
export interface RemoteScreenRectUpload {
  x: number;
  y: number;
  width: number;
  height: number;
  rgba: ArrayBuffer;
  byteOffset: number;
}

/**
 * Worker 가 돌려준 사각형 목록(x, y, w, h 반복)과 이어 붙인 RGBA → 올릴 자리들. 화면 밖으로 나가거나 바이트 수가 맞지 않으면 null —
 * 부른 쪽이 디코드 실패로 다룬다(WASM 의 결함이 남의 메모리를 읽게 두지 않는다).
 */
export function remoteScreenRectUploads(rects: Uint32Array, rgba: ArrayBuffer, width: number, height: number): RemoteScreenRectUpload[] | null {
  if (rects.length % 4 !== 0) return null;
  const uploads: RemoteScreenRectUpload[] = [];
  let byteOffset = 0;
  for (let i = 0; i < rects.length; i += 4) {
    const [x, y, w, h] = [rects[i], rects[i + 1], rects[i + 2], rects[i + 3]];
    if (w === 0 || h === 0 || x + w > width || y + h > height) return null;
    uploads.push({ x, y, width: w, height: h, rgba, byteOffset });
    byteOffset += w * h * 4;
  }
  return byteOffset === rgba.byteLength ? uploads : null;
}

// 크레이트 screen_columns.rs 의 SCREEN_COLUMNS_MAX 와 스트림 머리 모양(`GSC1` · 폭 u16 · 높이 u16 · 기둥 수 u8, `GSC2` 는 그 뒤에 프로필 바이트,
// `GSC3` 은 높이에서 끝난다 — 늘 기둥 하나다).
const REMOTE_SCREEN_COLUMNS_MAX = 4;
const REMOTE_SCREEN_HEADER_COLUMNS_AT = 8;
const REMOTE_SCREEN_ONE_COLUMN_MAGIC = "GSC3";

/** 스트림 머리의 기둥 수(1 ~ 4) — 그만큼 Worker 를 띄운다. 읽을 수 없으면 null(Worker 하나가 열기를 거절해 실패로 이어진다). */
export function remoteScreenColumnCount(streamHeader: Uint8Array): number | null {
  if (String.fromCharCode(...streamHeader.subarray(0, 4)) === REMOTE_SCREEN_ONE_COLUMN_MAGIC) return 1;
  const columns = streamHeader[REMOTE_SCREEN_HEADER_COLUMNS_AT];
  return columns !== undefined && columns >= 1 && columns <= REMOTE_SCREEN_COLUMNS_MAX ? columns : null;
}

/** 기둥 Worker 들의 답을 모은 것 — 실행 하나에 한 벌. 장은 기둥이 다 답해야 한 번에 그린다. */
export type RemoteScreenCodecWorkerEvent =
  | { kind: "opened"; runId: number; width: number; height: number; simd: boolean }
  | { kind: "openFailed"; runId: number; error: string }
  | { kind: "failed"; runId: number; seq: number; error: string }
  /** `buffers` = 기둥마다 `uploads` 가 가리키는 RGBA 버퍼(기둥 번호 자리) — 다 그린 뒤 `RemoteScreenCodecWorkers.recycle` 로 돌려준다. */
  | { kind: "decoded"; runId: number; seq: number; tsMs: number; uploads: RemoteScreenRectUpload[]; buffers: ArrayBuffer[]; width: number; height: number };

type RemoteScreenColumnAnswer = Exclude<ScreenCodecWorkerResponse, { kind: "broken" }>;

/**
 * 실행 하나의 기둥 답 장부(순수). 장마다 모든 기둥의 답이 모이면 그 장을 하나로 낸다 — 기둥마다 따로 그리면 화면이 찢어진다. 기둥 하나라도
 * 못 풀었으면(사각형이 화면 밖인 것도) 장 전체가 실패이고 실패는 한 번만 낸다. 열기도 같다: 다 열려야 opened, 하나라도 못 열면 openFailed 한 번.
 * Worker 는 받은 순서대로 답하므로 장은 seq 순서로 완성된다. 다른 실행의 답은 버린다.
 */
export class RemoteScreenColumnGather {
  readonly runId: number;
  readonly columns: number;
  private opened = 0;
  private openSettled = false;
  private readonly frames = new Map<number, { answers: number; error: string | null; uploads: RemoteScreenRectUpload[][]; buffers: ArrayBuffer[] }>();

  constructor(runId: number, columns: number) {
    this.runId = runId;
    this.columns = columns;
  }

  add(answer: RemoteScreenColumnAnswer): RemoteScreenCodecWorkerEvent | null {
    if (answer.runId !== this.runId) return null;
    switch (answer.kind) {
      case "opened":
        if (this.openSettled || ++this.opened < this.columns) return null;
        this.openSettled = true;
        return { kind: "opened", runId: this.runId, width: answer.width, height: answer.height, simd: answer.simd };
      case "openFailed":
        if (this.openSettled) return null;
        this.openSettled = true;
        return { kind: "openFailed", runId: this.runId, error: answer.error };
      case "failed":
        return this.settleColumn(answer.seq, answer.column, null, answer.error, answer);
      case "decoded": {
        const uploads = remoteScreenRectUploads(answer.rects, answer.rgba, answer.width, answer.height);
        const error = uploads ? null : `column ${answer.column}: decoded rects do not fit ${answer.width}x${answer.height} or the ${answer.rgba.byteLength} B of pixels`;
        return this.settleColumn(answer.seq, answer.column, uploads, error, answer);
      }
      default: {
        const unreachable: never = answer;
        return unreachable;
      }
    }
  }

  private settleColumn(
    seq: number,
    column: number,
    uploads: RemoteScreenRectUpload[] | null,
    error: string | null,
    answer: Extract<RemoteScreenColumnAnswer, { kind: "failed" | "decoded" }>,
  ): RemoteScreenCodecWorkerEvent | null {
    let frame = this.frames.get(seq);
    if (!frame) {
      frame = { answers: 0, error: null, uploads: [], buffers: [] };
      this.frames.set(seq, frame);
    }
    frame.answers += 1;
    frame.error ??= error;
    if (uploads && answer.kind === "decoded") {
      frame.uploads[column] = uploads;
      frame.buffers[column] = answer.rgba;
    }
    if (frame.answers < this.columns) return null;
    this.frames.delete(seq);
    if (frame.error !== null || answer.kind === "failed") return { kind: "failed", runId: this.runId, seq, error: frame.error ?? "decode failed without a reason" };
    return { kind: "decoded", runId: this.runId, seq, tsMs: answer.tsMs, uploads: frame.uploads.flat(), buffers: frame.buffers, width: answer.width, height: answer.height };
  }
}

/** 이 웹뷰가 화면 코덱을 돌릴 수 있는가 — 접속 전에 묻는다(Hello 에 gsc1 을 실을지). */
export function remoteScreenCodecAvailable(): boolean {
  return typeof Worker === "function" && typeof WebAssembly === "object" && typeof WebAssembly.instantiate === "function";
}

/**
 * 기둥마다 Worker 하나 — 실행이 열릴 때 스트림 머리의 기둥 수만큼 맞춘다(실행이 바뀌어도 남는 Worker 는 이어 써 WASM 을 다시 올리지 않는다).
 * 고른 판(SIMD · 스칼라)은 묶음이 사는 동안 그대로다. Worker 하나라도 멈추면 묶음째 버리고 `onBroken` 을 한 번 부른다 — 그 뒤로는 아무것도 오지 않는다.
 */
export class RemoteScreenCodecWorkers {
  readonly scalar: boolean;
  /** 풀린 화소의 바이트 순서 — 그리는 쪽(화가)이 정하고 묶음이 사는 동안 그대로다. */
  readonly pixelOrder: RemoteScreenPixelOrder;
  private workers: Worker[] = [];
  private gather: RemoteScreenColumnGather | null = null;
  private readonly onEvent: (event: RemoteScreenCodecWorkerEvent) => void;
  private readonly onBroken: (why: string, kind: RemoteScreenWorkerBreak) => void;
  /** 개발 빌드의 결함 주입 — 릴리스에서는 늘 null 이다(remote-screen-fault.ts). */
  private readonly fault: RemoteScreenWorkerFault | null;

  constructor(
    scalar: boolean,
    pixelOrder: RemoteScreenPixelOrder,
    onEvent: (event: RemoteScreenCodecWorkerEvent) => void,
    onBroken: (why: string, kind: RemoteScreenWorkerBreak) => void,
    fault: RemoteScreenWorkerFault | null = null,
  ) {
    this.scalar = scalar;
    this.pixelOrder = pixelOrder;
    this.onEvent = onEvent;
    this.onBroken = onBroken;
    this.fault = fault;
  }

  open(runId: number, streamHeader: Uint8Array): void {
    const columns = remoteScreenColumnCount(streamHeader) ?? 1;
    while (this.workers.length < columns) this.workers.push(this.spawnWorker());
    for (const extra of this.workers.splice(columns)) extra.terminate();
    this.gather = new RemoteScreenColumnGather(runId, columns);
    this.workers.forEach((worker, column) => {
      const copy = streamHeader.slice().buffer;
      const open: Extract<ScreenCodecWorkerRequest, { kind: "open" }> = { kind: "open", runId, streamHeader: copy, scalar: this.scalar, column, pixelOrder: this.pixelOrder };
      if (import.meta.env?.DEV && this.fault) open.fault = this.fault;
      worker.postMessage(open, [copy]);
    });
  }

  /** 장은 기둥마다 통째로 보낸다(Worker 가 제 구간을 찾는다). `frame` 은 복사해서 넘긴다 — Channel 메시지의 버퍼를 넘기면(transfer) 부른 쪽의 바이트 셈이 그 길이를 잃는다. */
  decode(runId: number, seq: number, tsMs: number, frame: Uint8Array): void {
    for (const worker of this.workers) {
      const bytes = frame.slice().buffer;
      worker.postMessage({ kind: "frame", runId, seq, tsMs, bytes } satisfies ScreenCodecWorkerRequest, [bytes]);
    }
  }

  /**
   * 다 그린 장의 RGBA 버퍼를 그 기둥의 Worker 에 넘긴다(transfer — 이 뒤로 그 장의 `uploads` 는 읽을 수 없다). texSubImage2D · putImageData 는
   * 부를 때 화소를 옮겨 가므로 그린 직후면 된다. 그 사이 Worker 가 바뀌었어도 해가 없다 — Worker 는 길이가 같을 때만 다시 쓴다.
   */
  recycle(buffers: readonly ArrayBuffer[]): void {
    buffers.forEach((rgba, column) => {
      const worker = this.workers[column];
      if (worker && rgba.byteLength > 0) worker.postMessage({ kind: "recycle", rgba } satisfies ScreenCodecWorkerRequest, [rgba]);
    });
  }

  terminate(): void {
    for (const worker of this.workers) worker.terminate();
    this.workers = [];
    this.gather = null;
  }

  private spawnWorker(): Worker {
    // `new URL(..., import.meta.url)` 꼴이어야 Vite 가 Worker 를 같은 출처의 별도 파일로 낸다 — blob: · inline 이면 문서 CSP 를
    // 물려받아 릴리스에서 WASM 컴파일이 막힌다(screen-codec.worker.ts 머리 주석).
    const worker = new Worker(new URL("./screen-codec.worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<ScreenCodecWorkerResponse>) => {
      if (!this.workers.includes(worker)) return;
      if (e.data.kind === "broken") {
        this.fail(e.data.error, e.data.stage === "load" ? "load" : "trap");
        return;
      }
      const event = this.gather?.add(e.data);
      if (event) this.onEvent(event);
    };
    // 스크립트 로드 실패 · 처리 안 된 예외 — 넣어 둔 장이 영영 안 나오지 않게 부른 쪽이 묶음째 갈아 끼운다.
    worker.onerror = (e) => {
      if (!this.workers.includes(worker)) return;
      this.fail(e.message || "screen codec worker failed", "script");
    };
    return worker;
  }

  private fail(why: string, kind: RemoteScreenWorkerBreak): void {
    this.terminate();
    this.onBroken(why, kind);
  }
}
