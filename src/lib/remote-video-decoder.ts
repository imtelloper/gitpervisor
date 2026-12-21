// 원격 뷰어 창의 영상 경로(DOCS/remote-desktop-design.md §6.5) — Channel 메시지 → VideoHeader 로 디코더 설정 →
// 프레임 디코드 → canvas. 맥 · Windows 는 WebGL(Lanczos 재표본)로, Linux 는 2D `drawImage` 로 그린다
// (createRemoteVideoWebGlPainter 의 이유) — e2e 는 이 canvas 를 작은 canvas 로 복사해 픽셀을 읽는다.
//
// M0 실측(WebView2 158 · CSP 가 걸린 prod 창 — 결과는 설계서 §12.1 V4·V5)이 이 파일의 모양을 정했다:
//  · error 콜백이 온 디코더는 이미 closed 다(reset() 은 InvalidStateError). 되살리지 않고 **새 캡쳐 run 을 청한다** —
//    GOP 가 길어(10초에 키프레임 1개) 같은 스트림에서는 다음 키프레임이 오지 않는다.
//  · VideoFrame 은 그린 즉시 close() 한다. 하드웨어 디코드는 안 닫은 프레임 18장에서 오류 없이 멈춘다.
//  · decodeQueueSize 는 하드웨어 디코드에서 밀려도 0 이다 — 밀림은 "마지막으로 그린 프레임"으로 알린다.
//  · 설정이 끝난 디코더도 프레임 안에 낀 SPS 로 해상도가 바뀐다 — 나온 프레임의 크기를 매번 다시 잰다.
//
// 머리에 `screen` 이 있는 실행은 자체 화면 코덱(gsc1)이다 — Worker 의 WASM 이 바뀐 사각형만 풀고 이 파일의 화가가 그 자리만 올린다
// (screen-codec-client.ts). 장은 당겨 온다: 그렸거나 버린 장마다 곧바로 다음 장을 청한다(onScreenRequest).
import type {
  RemoteScreenStreamConfig,
  RemoteVideoStreamHeader,
  RemoteViewerLastDrawnFrame,
  ViewerNetToGuiMessage,
} from "./ipc";
import { isMac, isWindows } from "./platform.ts";
import { corruptRemoteScreenFrame, readRemoteScreenFault, remoteScreenFaultFrameAction, remoteScreenWorkerFault, type RemoteScreenFault } from "./remote-screen-fault.ts";
import {
  isRemoteScreenCodecName,
  planRemoteScreenRecovery,
  remoteScreenDecodeFailureKind,
  remoteScreenRecoveryKind,
  type RemoteScreenCodecFailureKind,
  type RemoteScreenCodecName,
  type RemoteScreenCodecLogEvent,
  RemoteScreenCodecWorkers,
  type RemoteScreenCodecWorkerEvent,
  RemoteScreenFailureStreak,
  type RemoteScreenFailureSummary,
  RemoteScreenFirstScreenGather,
  type RemoteScreenGiveUp,
  type RemoteScreenRectUpload,
  RemoteScreenRttFloor,
  screenRequestWindow,
  RemoteScreenRunLedger,
} from "./screen-codec-client.ts";
import type { RemoteScreenPixelOrder } from "./screen-codec.worker.ts";

/** Channel 메시지 첫 바이트 — Rust `LocalFrameKind`. */
export const REMOTE_LINK_MESSAGE_JSON = 1;
export const REMOTE_LINK_MESSAGE_VIDEO = 2;
/** 영상 메시지의 종류 바이트 뒤 고정부 `[u8 flags(bit0 = 키프레임)][u32 LE ts_ms]` — Rust `wire::VIDEO_FRAME_META_BYTES`. */
export const REMOTE_VIDEO_FRAME_META_BYTES = 5;

/** 소화한 바이트를 돌려주는 주기 — Rust 의 역압 상한(8MiB)과 짝이다. */
const REMOTE_FRAMES_DONE_INTERVAL_MS = 250;
// 뒤처짐 판정의 두 문턱(remoteVideoDecoderIsStalled). [가정 — 실측 없음]
/** 넣어 둔 프레임이 있는데 벽시계로 이만큼 아무것도 나오지 않았다. */
export const REMOTE_VIDEO_DECODER_STALL_MS = 3_000;
/** 마지막으로 그린 프레임이 넣은 가장 새 프레임보다 영상 시간으로 이만큼 넘게 뒤에 있다. */
export const REMOTE_VIDEO_DECODER_BEHIND_MS = 1_000;
// 느린 진행 판정(remoteVideoDecoderNeedsCatchUp, B-4 video-2). [가정 — 실측 없음]
/** 그린 프레임이 넣은 가장 새 프레임보다 영상 시간으로 이만큼 넘게 뒤에 있으면 밀리는 중이다. */
export const REMOTE_VIDEO_SLOW_BEHIND_MS = 300;
/** 밀림이 이만큼 이어지면 쌓인 대기열을 버리고 새 run 으로 따라잡는다. */
export const REMOTE_VIDEO_SLOW_FOR_MS = 2_000;
/** 마지막 출력이 이 안이면 디코더가 "느리지만 돌고 있다" — 멎은 디코더는 remoteVideoDecoderIsStalled 의 몫이다. */
const REMOTE_VIDEO_SLOW_OUTPUT_FRESH_MS = 500;
/** 이 시간 안에 새 run 을 이만큼 청하고도 또 실패하면 접속을 그만둔다. [가정 — 실측 없음] */
export const REMOTE_VIDEO_RECOVERY_WINDOW_MS = 30_000;
export const REMOTE_VIDEO_RECOVERY_MAX = 5;
/** 접속 전에 "이 WebView 가 H.264 를 푸는가"만 묻는 데 쓴다(High 4.0). 실제 설정은 스트림의 avcC 로 한다. */
const REMOTE_VIDEO_PROBE_CODEC = "avc1.640028";
/**
 * gsc 는 화면이 안 바뀌면 장이 안 오는 것이 정상이다 — 멎음은 "Worker 에 넣은 장이 이만큼 안 나온다"로만 본다. 멎음도 실패로 센다 — 안
 * 세면 같은 장에서 늘 멎는 세션이 5초마다 Worker 를 갈며 끝없이 돈다. [가정 — 실측 없음]
 */
export const REMOTE_SCREEN_WORKER_STALL_MS = 5_000;
/** 초기화 장을 이만큼 넘게 기다리면 창 위에 "화면을 다시 받는 중…" — 4K · 2Mbps 의 초기화 장 하나는 10초라 멎은 것으로 보이지 않게. */
export const REMOTE_SCREEN_RECOVERING_NOTICE_MS = 1_000;

/** 통계 줄에 보이는 지금 그리는 코덱. */
export type RemoteVideoCodecName = "H.264" | RemoteScreenCodecName;

export type RemoteViewerLinkMessage =
  | { kind: "json"; message: ViewerNetToGuiMessage }
  /** `payload` = H.264 실행이면 AVCC 접근 단위, gsc 실행이면 그 코덱의 장. 어느 쪽인지는 그 실행의 머리가 정한다. */
  | { kind: "video"; keyframe: boolean; tsMs: number; payload: Uint8Array }
  | { kind: "invalid"; why: string };

// `ViewerNetToGuiMessage` 의 type 전부. "Displays" 가 빠져 있던 동안 세션 도중의 모니터 목록이 조용히 버려졌다(실기 2026-12-09:
// 동의 창을 거친 Wayland 호스트 접속에서 툴바의 모니터 선택이 안 떴다) — type 을 늘리면 여기도 늘린다.
const REMOTE_LINK_JSON_TYPES: ReadonlySet<string> = new Set(["State", "Path", "LinkHealth", "VideoHeader", "Notice", "Displays", "PermissionChanged", "CursorShape", "DisplayThumbnail", "ViewEnded"]);
const remoteLinkUtf8 = new TextDecoder();

/** Channel 메시지 하나 `[u8 종류][본문]` 을 푼다. 종류 1 = JSON(`ViewerNetToGuiMessage`), 2 = 영상 프레임. */
export function parseRemoteViewerLinkMessage(bytes: Uint8Array): RemoteViewerLinkMessage {
  if (bytes.length === 0) return { kind: "invalid", why: "empty message" };
  const kind = bytes[0];
  if (kind === REMOTE_LINK_MESSAGE_VIDEO) {
    if (bytes.length <= 1 + REMOTE_VIDEO_FRAME_META_BYTES) {
      return { kind: "invalid", why: `video message of ${bytes.length} bytes carries no frame` };
    }
    const meta = new DataView(bytes.buffer, bytes.byteOffset + 1, REMOTE_VIDEO_FRAME_META_BYTES);
    return {
      kind: "video",
      // 모르는 flags 비트는 무시한다(Rust decode_video_frame_meta 와 같다).
      keyframe: (meta.getUint8(0) & 1) === 1,
      tsMs: meta.getUint32(1, true),
      payload: bytes.subarray(1 + REMOTE_VIDEO_FRAME_META_BYTES),
    };
  }
  if (kind !== REMOTE_LINK_MESSAGE_JSON) return { kind: "invalid", why: `unknown message kind ${kind}` };
  let parsed: unknown;
  try {
    parsed = JSON.parse(remoteLinkUtf8.decode(bytes.subarray(1)));
  } catch (e) {
    return { kind: "invalid", why: `JSON body does not parse (${describeRemoteVideoError(e)})` };
  }
  if (typeof parsed !== "object" || parsed === null || !("type" in parsed)) {
    return { kind: "invalid", why: "JSON body has no type" };
  }
  if (typeof parsed.type !== "string" || !REMOTE_LINK_JSON_TYPES.has(parsed.type)) {
    return { kind: "invalid", why: `unknown JSON message type ${String(parsed.type)}` };
  }
  // Rust 의 타입이 있는 enum 을 직렬화한 것이라 type 만 확인하고 모양은 믿는다(같은 앱 바이너리의 두 반쪽이다).
  return { kind: "json", message: parsed as ViewerNetToGuiMessage };
}

/** avcC 의 프로파일 · 제약 · 레벨 3바이트 → WebCodecs `codec`(`avc1.PPCCLL`). Rust `avc::avc_codec_string` 과 같은 규칙. */
export function remoteAvcCodecString(avcc: Uint8Array): string | null {
  if (avcc.length < 4 || avcc[0] !== 1) return null;
  const hex = (byte: number) => byte.toString(16).padStart(2, "0");
  return `avc1.${hex(avcc[1])}${hex(avcc[2])}${hex(avcc[3])}`;
}

/** 머리의 base64(avcC · 화면 코덱 스트림 머리) → 바이트. */
export function decodeRemoteAvccBase64(text: string): Uint8Array | null {
  try {
    return Uint8Array.from(atob(text), (ch) => ch.charCodeAt(0));
  } catch {
    // atob 는 base64 가 아니면 던진다 — 부르는 쪽이 null 을 규약 위반으로 처리한다.
    return null;
  }
}

export interface RemoteVideoDecoderProgress {
  /** 이 run 에서 디코더에 넣은 가장 새 프레임의 ts_ms — 아직 없으면 null. */
  newestSubmittedTsMs: number | null;
  /** 이 run 에서 마지막으로 그린 프레임의 ts_ms — 아직 못 그렸으면 이 run 의 첫 프레임 것. */
  lastDrawnTsMs: number | null;
  /** 넣었지만 아직 안 나온 프레임 가운데 가장 오래된 것을 넣은 시각(벽시계). */
  oldestPendingSubmittedAtMs: number | null;
  lastOutputAtMs: number;
  nowMs: number;
}

/**
 * 뒤처짐 판정 — 디코더가 멎었는가. decodeQueueSize 로는 알 수 없고(하드웨어 디코드는 밀려도 0), 멎은 디코더는
 * error 콜백도 부르지 않는다. 주 신호는 "마지막으로 그린 프레임"이고 두 가지를 **둘 다** 본다:
 *  · 영상 시간: 그린 프레임이 넣은 가장 새 프레임보다 `REMOTE_VIDEO_DECODER_BEHIND_MS` 넘게 뒤에 있다.
 *    이것만 보면 멈춰 있던 화면이 바뀔 때(타임스탬프가 한 번에 몇 초를 건너뛴다) 그 프레임을 푸는 몇 ms 사이에 오판한다.
 *  · 벽시계: 넣어 둔 프레임이 있는데 `REMOTE_VIDEO_DECODER_STALL_MS` 동안 하나도 나오지 않았다.
 *    이것만 보면 스트림이 쉬는 동안 마지막 프레임을 쥐고 있는 디코더를 멎었다고 오판한다.
 */
export function remoteVideoDecoderIsStalled(progress: RemoteVideoDecoderProgress): boolean {
  const { newestSubmittedTsMs, lastDrawnTsMs, oldestPendingSubmittedAtMs, lastOutputAtMs, nowMs } = progress;
  if (newestSubmittedTsMs === null || lastDrawnTsMs === null || oldestPendingSubmittedAtMs === null) return false;
  if (newestSubmittedTsMs - lastDrawnTsMs <= REMOTE_VIDEO_DECODER_BEHIND_MS) return false;
  return nowMs - Math.max(oldestPendingSubmittedAtMs, lastOutputAtMs) > REMOTE_VIDEO_DECODER_STALL_MS;
}

/**
 * 느린 디코더 따라잡기 판정 — 출력은 나오는데 그린 프레임이 넣은 가장 새 프레임보다 `REMOTE_VIDEO_SLOW_BEHIND_MS` 넘게 뒤인 채로
 * `REMOTE_VIDEO_SLOW_FOR_MS` 가 이어졌다. 대기열이 쌓인 디코더는 그 순서대로 다 풀기 때문에 화면이 계속 그만큼 늦다 — 버리고 새
 * 키프레임부터 그리는 편이 낫다. 돌려준 `behindSinceMs` 를 다음 호출에 다시 넣는다(밀림이 시작된 시각, 밀리지 않으면 null).
 */
export function remoteVideoDecoderNeedsCatchUp(progress: {
  newestSubmittedTsMs: number | null;
  lastDrawnTsMs: number | null;
  behindSinceMs: number | null;
  lastOutputAtMs: number;
  nowMs: number;
}): { behindSinceMs: number | null; catchUp: boolean } {
  const { newestSubmittedTsMs, lastDrawnTsMs, behindSinceMs, lastOutputAtMs, nowMs } = progress;
  if (newestSubmittedTsMs === null || lastDrawnTsMs === null || newestSubmittedTsMs - lastDrawnTsMs <= REMOTE_VIDEO_SLOW_BEHIND_MS) {
    return { behindSinceMs: null, catchUp: false };
  }
  const since = behindSinceMs ?? nowMs;
  const outputFlowing = nowMs - lastOutputAtMs <= REMOTE_VIDEO_SLOW_OUTPUT_FRESH_MS;
  return { behindSinceMs: since, catchUp: outputFlowing && nowMs - since >= REMOTE_VIDEO_SLOW_FOR_MS };
}

/**
 * 새 run 을 한 번 더 청해도 되는가. 깨진 스트림을 계속 보내는 호스트 앞에서 "오류 → 새 run → 오류"가 끝없이
 * 돌지 않게 한다. 돌려준 `recentAtMs` 를 다음 호출에 다시 넣는다.
 */
export function planRemoteVideoRecovery(
  recentAtMs: readonly number[],
  nowMs: number,
): { recentAtMs: number[]; allowed: boolean } {
  const recent = recentAtMs.filter((at) => nowMs - at < REMOTE_VIDEO_RECOVERY_WINDOW_MS);
  if (recent.length >= REMOTE_VIDEO_RECOVERY_MAX) return { recentAtMs: recent, allowed: false };
  return { recentAtMs: [...recent, nowMs], allowed: true };
}

/**
 * 디코더에 넣었지만 아직 끝나지 않은 프레임의 바이트 장부. 끝난 바이트는 빠짐없이 Rust 에 돌려줘야 한다 —
 * 하나라도 새면 "보냈지만 돌려받지 못한 바이트"가 상한에 붙어 영상이 영구히 멎는다.
 */
export class RemoteVideoPendingBytes {
  // 프레임마다 한 항목, 넣은 순서 그대로. 같은 타임스탬프를 한 항목에 합치면 안 된다 — 그 첫 프레임이 나오는 순간
  // 아직 디코더 큐에 있는 뒤 프레임의 바이트까지 끝났다고 보고돼, 모든 프레임에 같은 ts 를 싣는 호스트 앞에서 역압이 사라진다.
  // ponytail: 앞에서 떼어 낼 때마다 배열을 당긴다(O(n)) — 정상 스트림의 대기 프레임은 수십 개다. 느려지면 머리 인덱스로.
  private readonly entries: { timestampUs: number; bytes: number; submittedAtMs: number }[] = [];

  add(timestampUs: number, bytes: number, nowMs: number): void {
    this.entries.push({ timestampUs, bytes, submittedAtMs: nowMs });
  }

  /**
   * 이 타임스탬프의 프레임이 한 장 나왔다 — 그 타임스탬프로 넣은 **첫** 항목과 그보다 먼저 넣은 것 전부를 끝난 것으로
   * 치고 바이트 합을 돌려준다. 디코더가 출력 없이 삼킨 프레임이 장부에 영영 남지 않게 한다.
   */
  settleThrough(timestampUs: number): number {
    const index = this.entries.findIndex((entry) => entry.timestampUs === timestampUs);
    if (index < 0) return 0;
    let bytes = 0;
    for (const entry of this.entries.splice(0, index + 1)) bytes += entry.bytes;
    return bytes;
  }

  settleAll(): number {
    let bytes = 0;
    for (const entry of this.entries.splice(0)) bytes += entry.bytes;
    return bytes;
  }

  oldestSubmittedAtMs(): number | null {
    return this.entries[0]?.submittedAtMs ?? null;
  }

  /** 아직 끝나지 않은 장 수 — gsc 는 Worker 를 버릴 때 이만큼을 버린 장으로 센다. */
  get size(): number {
    return this.entries.length;
  }

  submittedAtMsOf(timestampUs: number): number | null {
    return this.entries.find((entry) => entry.timestampUs === timestampUs)?.submittedAtMs ?? null;
  }
}

/** 뷰어 툴바의 측정 한 줄(2026-12-03 — "AnyDesk 보다 느리다"를 어디서 막히는지로 가르려고). 1초 묶음. */
export interface RemoteVideoStats {
  /** 그린 장 수/초. 화면이 멈춰 있으면 호스트가 장을 안 내므로 0 에 가깝다 — 움직이는 동안의 값을 본다. */
  fps: number;
  /** 받은 영상 바이트(kbit/s). */
  kbps: number;
  /** 그리고 있는 영상의 크기 — 호스트가 품질 단을 내리면 작아진다. 아직 못 그렸으면 null. */
  size: { width: number; height: number } | null;
  /** 디코더에 넣고 그리기까지의 평균(ms). */
  decodeMs: number | null;
  /**
   * 밀림 — 이 run 에서 가장 빨랐던 장보다 몇 ms 늦게 그렸나(묶음 안의 최댓값). 호스트 캡쳐 시각(ts) 기준이라 인코딩 대기 · 송신 대기 ·
   * 망 · 디코드가 다 들어간다. 두 PC 시계를 맞추지 않으므로 절대 지연이 아니라 "가장 좋았을 때보다 얼마나 더"다.
   */
  lagMs: number | null;
  /** 같은 밀림의 묶음 평균 — 최댓값만 크면 가끔 걸리는 것이고, 평균도 크면 내내 밀리는 것이다. */
  lagAvgMs: number | null;
  /** 그리는 경로 — 맥 · Windows 는 WebGL 이어야 한다(2D 로 내려가 있으면 맥은 4K 에서 느리고, 둘 다 배율이 1:1 이 아니면 글자가 뭉개진다). */
  painter: "webgl" | "2d" | null;
  /** 마지막으로 그린 장의 코덱 — 아직 못 그렸으면 null. */
  codec: RemoteVideoCodecName | null;
  /** 입력 → 화면 지연(RemoteInputEchoWindow)의 최근 10초 중앙값(ms) — 표본이 없으면 null. */
  inputEchoMs: number | null;
  inputEchoMaxMs: number | null;
  inputEchoCount: number;
  /** gsc 실행이 지금 청하는 요청 창(왕복으로 정한 것 — [화면] 단계의 보정은 호스트 캡쳐 자식이 더한다)과 그 창을 정한 왕복 바닥(RemoteScreenRttFloor) — gsc 가 아니면 null. 벤치가 canvas 에서 읽는다. */
  screenRequestWindow: number | null;
  rttFloorMs: number | null;
}

/** 이만큼 새 장이 없던 화면에 들어간 입력만 잰다 — 프레임이 계속 오는 중이면 다음 장이 그 입력의 반응인지 알 수 없다. */
export const REMOTE_INPUT_ECHO_STILL_MS = 150;
/** 이보다 오래 반응이 없던 입력은 화면을 안 바꾸는 입력이었다고 보고 버린다. */
export const REMOTE_INPUT_ECHO_MAX_MS = 1_000;
const REMOTE_INPUT_ECHO_WINDOW_MS = 10_000;

/**
 * 입력 → 화면 지연의 순수 장부(2026-12-08 — 툴바의 "밀림"은 캡쳐부터만 본다). 호스트는 화면이 바뀔 때만 장을 보내므로 멈춘 화면에 들어간
 * 입력 뒤의 첫 장이 곧 그 입력의 반응이다 — 프로토콜을 바꾸지 않고 뷰어에서만 잰다. 시각은 부르는 쪽이 넣는다(시험할 수 있게).
 */
export class RemoteInputEchoWindow {
  private lastDrawAtMs: number | null = null;
  private waitingSinceMs: number | null = null;
  private readonly samples: { atMs: number; ms: number }[] = [];

  onInput(nowMs: number): void {
    if (this.waitingSinceMs !== null && nowMs - this.waitingSinceMs <= REMOTE_INPUT_ECHO_MAX_MS) return;
    this.waitingSinceMs = null;
    // 아직 한 장도 못 그렸으면 다음 장은 입력의 반응이 아니라 첫 화면이다.
    if (this.lastDrawAtMs === null || nowMs - this.lastDrawAtMs <= REMOTE_INPUT_ECHO_STILL_MS) return;
    this.waitingSinceMs = nowMs;
  }

  onDraw(nowMs: number): void {
    this.lastDrawAtMs = nowMs;
    const since = this.waitingSinceMs;
    if (since === null) return;
    this.waitingSinceMs = null;
    if (nowMs - since <= REMOTE_INPUT_ECHO_MAX_MS) this.samples.push({ atMs: nowMs, ms: nowMs - since });
  }

  /**
   * 최근 10초 표본의 중앙값 · 최댓값 · 개수. 평균이 아니라 중앙값인 이유: 커서 깜빡임처럼 입력과 무관한 장이 먼저 와 짧게 잡힌 표본과
   * 화면을 안 바꾼 입력 뒤라 길게 잡힌 표본이 섞인다 — 양 끝 몇 개에 휘둘리지 않는다.
   */
  take(nowMs: number): { medianMs: number; maxMs: number; count: number } | null {
    const fresh = this.samples.filter((sample) => nowMs - sample.atMs < REMOTE_INPUT_ECHO_WINDOW_MS);
    this.samples.splice(0, this.samples.length, ...fresh);
    if (fresh.length === 0) return null;
    const sorted = fresh.map((sample) => sample.ms).sort((a, b) => a - b);
    const mid = sorted.length >> 1;
    return {
      medianMs: sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2,
      maxMs: sorted[sorted.length - 1],
      count: sorted.length,
    };
  }
}

/** `RemoteVideoStats` 를 모으는 순수 장부 — 시각은 부르는 쪽이 넣는다(시험할 수 있게). */
export class RemoteVideoStatsWindow {
  private windowStartMs: number;
  private drawn = 0;
  private bytes = 0;
  private decodeTotalMs = 0;
  private decodeSamples = 0;
  private lagMaxMs: number | null = null;
  private lagTotalMs = 0;
  private runMinOffsetMs: number | null = null;

  constructor(nowMs: number) {
    this.windowStartMs = nowMs;
  }

  /** 새 캡쳐 run — 타임스탬프가 0 근처에서 다시 시작하므로 기준을 버린다. */
  onRunStart(): void {
    this.runMinOffsetMs = null;
  }

  onSubmit(bytes: number): void {
    this.bytes += bytes;
  }

  onDraw(nowMs: number, tsMs: number, submittedAtMs: number | null): void {
    this.drawn += 1;
    if (submittedAtMs !== null) {
      this.decodeTotalMs += nowMs - submittedAtMs;
      this.decodeSamples += 1;
    }
    const offset = nowMs - tsMs;
    this.runMinOffsetMs = this.runMinOffsetMs === null ? offset : Math.min(this.runMinOffsetMs, offset);
    const lag = offset - this.runMinOffsetMs;
    this.lagMaxMs = this.lagMaxMs === null ? lag : Math.max(this.lagMaxMs, lag);
    this.lagTotalMs += lag;
  }

  take(
    nowMs: number,
    size: { width: number; height: number } | null,
    painter: "webgl" | "2d" | null,
    inputEcho: { medianMs: number; maxMs: number; count: number } | null,
    codec: RemoteVideoCodecName | null,
  ): Omit<RemoteVideoStats, "screenRequestWindow" | "rttFloorMs"> {
    const seconds = Math.max(nowMs - this.windowStartMs, 1) / 1000;
    const stats: Omit<RemoteVideoStats, "screenRequestWindow" | "rttFloorMs"> = {
      fps: this.drawn / seconds,
      kbps: (this.bytes * 8) / seconds / 1000,
      size,
      decodeMs: this.decodeSamples > 0 ? this.decodeTotalMs / this.decodeSamples : null,
      lagMs: this.lagMaxMs,
      lagAvgMs: this.drawn > 0 ? this.lagTotalMs / this.drawn : null,
      painter,
      codec,
      inputEchoMs: inputEcho?.medianMs ?? null,
      inputEchoMaxMs: inputEcho?.maxMs ?? null,
      inputEchoCount: inputEcho?.count ?? 0,
    };
    this.windowStartMs = nowMs;
    this.drawn = 0;
    this.bytes = 0;
    this.decodeTotalMs = 0;
    this.decodeSamples = 0;
    this.lagMaxMs = null;
    this.lagTotalMs = 0;
    return stats;
  }
}

/** 툴바 측정을 내는 주기. */
const REMOTE_VIDEO_STATS_INTERVAL_MS = 1_000;

/** coded 크기에 주는 여유 — 디코더는 매크로블록 정렬 몫을 더한 버퍼를 잡는다(소프트웨어 디코드의 codedHeight 는 1440p 에서 1442 다). */
const REMOTE_VIDEO_CODED_SIZE_SLACK = 64;

/**
 * 디코더에서 나온 프레임이 호스트에 선언한 최대 해상도를 넘는가. display 크기만 보면 크롭으로 표시 영역만 줄인
 * SPS(coded 16000×16000 · display 1920×1080)가 지나가 프레임마다 큰 버퍼를 잡는다 — coded 크기도 본다.
 */
export function remoteVideoFrameExceedsLimit(
  frame: { displayWidth: number; displayHeight: number; codedWidth: number; codedHeight: number },
  maxWidth: number,
  maxHeight: number,
): boolean {
  return (
    frame.displayWidth > maxWidth ||
    frame.displayHeight > maxHeight ||
    frame.codedWidth > maxWidth + REMOTE_VIDEO_CODED_SIZE_SLACK ||
    frame.codedHeight > maxHeight + REMOTE_VIDEO_CODED_SIZE_SLACK
  );
}

function describeRemoteVideoError(e: unknown): string {
  return e instanceof Error ? `${e.name}: ${e.message}` : String(e);
}

/**
 * 접속을 걸기 **전에** 묻는다 — 풀지도 못할 화면 때문에 상대 PC 에 승인 창을 띄우지 않는다.
 * 풀 수 있으면 null, 아니면 사유(브라우저 쪽 문구라 영문).
 */
export async function probeRemoteVideoDecoder(): Promise<string | null> {
  if (typeof VideoDecoder !== "function" || typeof EncodedVideoChunk !== "function") {
    return "WebCodecs VideoDecoder is not available in this WebView";
  }
  try {
    const support = await VideoDecoder.isConfigSupported({ codec: REMOTE_VIDEO_PROBE_CODEC });
    return support.supported ? null : `H.264 (${REMOTE_VIDEO_PROBE_CODEC}) is not supported by this WebView`;
  } catch (e) {
    return `VideoDecoder.isConfigSupported failed (${describeRemoteVideoError(e)})`;
  }
}

export interface RemoteVideoCanvasDecoderHooks {
  /** 250ms 묶음 — 끝낸 Channel 메시지(그렸거나 버린 영상 프레임 · 받은 JSON)의 바이트 합과 마지막으로 그린 프레임. */
  onFramesDone(bytes: number, lastDrawn: RemoteViewerLastDrawnFrame | null, decodeQueue: number): void;
  /**
   * 디코더가 죽었거나 멎었다 — 새 캡쳐 run(pause → resume)이 와야 다시 그린다. `catchUp` = 오류가 아니라 느린 디코더의 대기열을
   * 버린 것이다(횟수 한도는 디코더 안에서 이미 지켰다 — "디코더 오류 되풀이"로 세지 않는다).
   */
  onNeedsNewRun(why: string, catchUp?: boolean): void;
  /** 이 접속은 계속할 수 없다. */
  onFatal(reason: "decoderUnsupported" | "protocolViolation", detail: string): void;
  /** 1초마다 툴바 측정 한 줄. */
  onStats(stats: RemoteVideoStats): void;
  /** gsc 실행: 장 하나를 그렸거나 버렸다 — 곧바로 보낸다(250ms 묶음에 태우면 그만큼 다음 장이 늦는다). 누계라 겹쳐도 안전하다. */
  onScreenRequest(runId: number, drawn: number, upTo: number, viewerMs: number): void;
  /** gsc 실행: 그림을 잃었다(디코드 실패 · Worker 교체 · WebGL 컨텍스트) — 초기화 장을 청한다. */
  onScreenReset(runId: number): void;
  /** gsc 사다리의 끝 — 이 디코더로는 더 못 푼다(planRemoteScreenRecovery 의 giveUp · giveUpLoad). 주 창은 H.264 안전망 · 접속 끝, 보조 창은 실패 단계. */
  onScreenCodecGaveUp(giveUp: RemoteScreenGiveUp): void;
  /** SIMD 판을 버렸다 — 부른 쪽이 탭에 기억해 다음 디코더(다시 접속 · 다시 붙기)도 스칼라로 시작하게 한다. */
  onScreenScalarChosen(): void;
  /** gsc 실행: 실패 · 그림 잃음 뒤 초기화 장을 1초 넘게 기다린다(true) · 그림이 돌아왔다(false). 바뀔 때만 불린다. */
  onScreenRecovering(recovering: boolean): void;
  /** gsc 사건(실패 · 멎음 · 그림 잃음) — 앱 로그 한 줄로 보낸다. 장마다가 아니라 사건 때만 불린다. */
  onScreenCodecEvent(event: RemoteScreenCodecLogEvent): void;
}

/** 디코드된 프레임 한 장을 canvas 에 그리는 쪽 — canvas 의 크기도 이쪽이 정한다(영상 크기는 디코더가 따로 쥔다). */
interface RemoteVideoFramePainter {
  readonly kind: "webgl" | "2d";
  /** gsc 화소를 어떤 바이트 순서로 받나 — Worker 를 열 때 넘긴다(screen-codec.worker.ts 의 RemoteScreenPixelOrder). */
  readonly screenPixelOrder: RemoteScreenPixelOrder;
  paint(frame: VideoFrame, width: number, height: number): void;
  /** gsc: 앞 그림 위에 바뀐 사각형만 올린다(기둥들의 사각형을 한 번에). 크기가 바뀌면 그림을 새로 잡는다(초기화 장). */
  paintScreenRects(uploads: readonly RemoteScreenRectUpload[], width: number, height: number): void;
  /** null = 창에 맞춤, 수 = 영상 화소 하나를 장치 화소 몇 개로 그릴지(1 = 원본 1:1). 새 장을 기다리지 않고 다시 놓는다. */
  setScale(scale: number | null): void;
  dispose(): void;
}

/** 툴바의 배율 — "fit" = 창에 맞춤, 수 = %(100 = 받은 영상의 화소를 화면 화소에 하나씩). */
export const REMOTE_VIEWER_SCALE_PERCENTS = [50, 75, 100, 125, 150, 200] as const;
export type RemoteViewerScale = "fit" | (typeof REMOTE_VIEWER_SCALE_PERCENTS)[number];

// 화면을 덮는 삼각형 하나. 텍스처 · 중간 버퍼는 첫 행이 그림의 맨 위다 — canvas 에 낼 때만 세로를 뒤집는다(flipY = 1).
const REMOTE_VIDEO_GL_VERTEX_SHADER = `#version 300 es
uniform float flipY;
out vec2 uv;
void main() {
  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  uv = vec2(p.x, mix(p.y, 1.0 - p.y, flipY));
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}`;
// 한 축의 Lanczos(a = 2) 재표본. 가로 → 세로 두 번 돈다(한 번에 하면 탭 수가 제곱이다). 줄일 때는 커널을 그만큼 넓혀(stretch)
// 건너뛰는 화소가 없게 한다 — 안 넓히면 4K 의 1px 글자 획이 깜빡인다. highp: mediump(반정밀도)는 3840 화소 좌표를 가르지 못해
// 화면 오른쪽 · 아래쪽이 뭉개진다(2026-12-03 — WebGL 로 바꾼 직후 "화질이 떨어졌다").
const REMOTE_VIDEO_GL_FRAGMENT_SHADER = `#version 300 es
precision highp float;
uniform sampler2D src;
uniform int lod;
uniform ivec2 axis;
uniform float stretch;
uniform bool swapRedBlue;
in vec2 uv;
out vec4 color;
float lanczos2(float x) {
  x = abs(x);
  if (x < 0.0001) return 1.0;
  if (x >= 2.0) return 0.0;
  float px = 3.14159265358979 * x;
  return 2.0 * sin(px) * sin(px * 0.5) / (px * px);
}
void main() {
  ivec2 size = textureSize(src, lod);
  // 이 패스가 건드리지 않는 축은 원본과 출력의 크기가 같다 — 그 축은 화소 번호 그대로다. // i18n-ok: GLSL 셰이더 소스 안의 주석
  ivec2 base = ivec2(floor(uv * vec2(size)));
  float center = dot(uv * vec2(size) - 0.5, vec2(axis));
  float radius = 2.0 * stretch;
  int last = int(floor(center + radius));
  vec4 sum = vec4(0.0);
  float weights = 0.0;
  for (int i = int(ceil(center - radius)); i <= last; i++) {
    float w = lanczos2((float(i) - center) / stretch);
    ivec2 at = clamp(base * (ivec2(1) - axis) + i * axis, ivec2(0), size - 1);
    sum += texelFetch(src, at, lod) * w;
    weights += w;
  }
  color = vec4((swapRedBlue ? sum.bgr : sum.rgb) / weights, 1.0);
}`;

/** 한 축에서 커널을 넓히는 한도 — 이보다 더 줄일 때는 밉맵 단을 올려 그 단에서 다시 잰다(탭 수가 축마다 9개를 넘지 않는다). */
const REMOTE_VIDEO_GL_MAX_STRETCH = 2;

/**
 * WebGL 화가의 배치 계산(순수) — 상자(부모 요소, CSS px)에 영상을 비율 그대로 넣었을 때 canvas 의 장치 화소 크기와 자리, 그리고
 * 재표본의 원본으로 쓸 밉맵 단. canvas 를 화면 화소와 1:1 로 맞춰야 한다 — 안 맞추면 브라우저 합성기가 bilinear 로 한 번 더 줄여
 * 직접 한 재표본이 소용없다. 상자가 없으면(숨은 탭) null.
 * `fixedScale`(장치 화소 / 영상 화소)을 주면 상자에 맞추지 않고 그 배율로 놓는다 — 상자보다 크면 left · top 이 0 이고 넘친 만큼은
 * 부모의 스크롤바로 본다. 1 이면 Lanczos 의 탭이 원본 화소 중심에 정확히 놓여 그대로 옮겨진다(재표본 없음과 같다).
 */
export function remoteVideoGlLayout(
  boxCssWidth: number,
  boxCssHeight: number,
  devicePixelRatio: number,
  videoWidth: number,
  videoHeight: number,
  fixedScale: number | null = null,
): { width: number; height: number; left: number; top: number; lod: number; sourceWidth: number; sourceHeight: number } | null {
  const boxWidth = Math.round(boxCssWidth * devicePixelRatio);
  const boxHeight = Math.round(boxCssHeight * devicePixelRatio);
  if (boxWidth < 1 || boxHeight < 1 || videoWidth < 1 || videoHeight < 1) return null;
  if (fixedScale !== null && !(fixedScale > 0)) return null;
  const scale = fixedScale ?? Math.min(boxWidth / videoWidth, boxHeight / videoHeight);
  const width = fixedScale === null ? Math.min(boxWidth, Math.max(1, Math.round(videoWidth * scale))) : Math.max(1, Math.round(videoWidth * scale));
  const height = fixedScale === null ? Math.min(boxHeight, Math.max(1, Math.round(videoHeight * scale))) : Math.max(1, Math.round(videoHeight * scale));
  let lod = 0;
  // 원본 단의 폭이 출력 폭의 MAX_STRETCH 배를 넘으면 한 단 올린다.
  while (lod < 8 && Math.max(1, videoWidth >> lod) > width * REMOTE_VIDEO_GL_MAX_STRETCH) lod += 1;
  return {
    width,
    height,
    left: Math.max(0, Math.floor((boxWidth - width) / 2)),
    top: Math.max(0, Math.floor((boxHeight - height) / 2)),
    lod,
    sourceWidth: Math.max(1, videoWidth >> lod),
    sourceHeight: Math.max(1, videoHeight >> lod),
  };
}

/**
 * WebGL 로 그린다 — 맥(WKWebView) · Windows(WebView2). Linux(WebKitGTK)는 여기서 WebGL2 를 재 본 적이 없어 2D 그대로다.
 * 맥: WebKit 의 2D canvas `drawImage(VideoFrame)` 는 GPU 프로세스가 장마다 CPU 로 색 변환 · 복사한다:
 * 4K 60fps(ROG Strix 호스트)에서 GPU 프로세스가 CPU 112% · 3.2GB 를 쓰며 그리기가 평균 34~94ms 밀리고 55fps 로 떨어졌다(2026-12-03
 * 실측, 앱에 닿을 때의 밀림은 13~24ms 였다). 텍스처로 올리면 색 변환이 GPU 몫이다.
 * Windows: 2D 는 canvas 를 영상 크기로 두고 CSS 로 늘리므로, 창 크기 · 배율(125% · 150%)이 영상과 1:1 이 아니면 합성기가 bilinear 로
 * 늘려 글자가 뭉개진다(2026-12-08). 장치 화소에 맞춘 canvas 에 Lanczos 로 직접 재표본한다. 컨텍스트를 못 만들면 null — 2D 로 그린다.
 * preserveDrawingBuffer: 화면이 멈춰 새 장이 없는 동안에도 마지막 그림이 남아야 하고, e2e 가 이 canvas 를 다른 canvas 로 복사해 읽는다.
 */
function createRemoteVideoWebGlPainter(canvas: HTMLCanvasElement, onPictureLost: () => void): RemoteVideoFramePainter | null {
  const gl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: false,
    depth: false,
    stencil: false,
    preserveDrawingBuffer: true,
    powerPreference: "high-performance",
  });
  const parent = canvas.parentElement;
  if (!gl || !parent) return null;

  interface Resources {
    program: WebGLProgram;
    frameTexture: WebGLTexture;
    middleTexture: WebGLTexture;
    framebuffer: WebGLFramebuffer;
    flipY: WebGLUniformLocation | null;
    lod: WebGLUniformLocation | null;
    axis: WebGLUniformLocation | null;
    stretch: WebGLUniformLocation | null;
    swapRedBlue: WebGLUniformLocation | null;
    /** 중간 버퍼를 반정밀도 실수로 — Lanczos 의 음수 · 1 넘는 값이 첫 패스에서 잘리지 않는다. 못 쓰는 GPU 면 8비트로 내려간다. */
    middleIsFloat: boolean;
  }
  // 컨텍스트를 잃으면(GPU 프로세스 재시작 · 절전 복귀) 전부 사라진다 — 되돌아오면 다시 만든다.
  const setUp = (): Resources | null => {
    const compile = (type: number, source: string) => {
      const shader = gl.createShader(type);
      if (!shader) return null;
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      return shader;
    };
    const program = gl.createProgram();
    const vertex = compile(gl.VERTEX_SHADER, REMOTE_VIDEO_GL_VERTEX_SHADER);
    const fragment = compile(gl.FRAGMENT_SHADER, REMOTE_VIDEO_GL_FRAGMENT_SHADER);
    const frameTexture = gl.createTexture();
    const middleTexture = gl.createTexture();
    const framebuffer = gl.createFramebuffer();
    if (!program || !vertex || !fragment || !frameTexture || !middleTexture || !framebuffer) return null;
    gl.attachShader(program, vertex);
    gl.attachShader(program, fragment);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      console.warn(
        `[remote-viewer] WebGL program did not link: ${gl.getProgramInfoLog(program) ?? ""} ${gl.getShaderInfoLog(fragment) ?? ""}`,
      );
      return null;
    }
    gl.useProgram(program);
    for (const [texture, filter] of [
      [frameTexture, gl.LINEAR],
      [middleTexture, gl.NEAREST],
    ] as const) {
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    }
    return {
      program,
      frameTexture,
      middleTexture,
      framebuffer,
      flipY: gl.getUniformLocation(program, "flipY"),
      lod: gl.getUniformLocation(program, "lod"),
      axis: gl.getUniformLocation(program, "axis"),
      stretch: gl.getUniformLocation(program, "stretch"),
      swapRedBlue: gl.getUniformLocation(program, "swapRedBlue"),
      middleIsFloat: gl.getExtension("EXT_color_buffer_float") !== null || gl.getExtension("EXT_color_buffer_half_float") !== null,
    };
  };
  let resources = setUp();
  if (!resources) return null;
  let middleSize = { width: 0, height: 0 };
  /** 지금 텍스처에 올라가 있는 그림의 크기 — 없으면 null. 상자 크기가 바뀌면 이 텍스처로 다시 그린다. */
  let video: { width: number; height: number } | null = null;
  /** 텍스처가 gsc 의 그림(사각형을 쌓아 가는 것)이면 그 크기 — H.264 장이 덮으면 null(다음 gsc 장이 텍스처를 새로 잡는다). */
  let screenTexture: { width: number; height: number } | null = null;
  let fixedScale: number | null = null;
  const parentBox = parent.getBoundingClientRect();
  let box = { width: parentBox.width, height: parentBox.height };

  const allocateMiddle = (res: Resources, width: number, height: number): boolean => {
    const fits = (float: boolean) => {
      gl.bindTexture(gl.TEXTURE_2D, res.middleTexture);
      if (float) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, width, height, 0, gl.RGBA, gl.HALF_FLOAT, null);
      else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, res.framebuffer);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, res.middleTexture, 0);
      return gl.checkFramebufferStatus(gl.FRAMEBUFFER) === gl.FRAMEBUFFER_COMPLETE;
    };
    if (res.middleIsFloat && !fits(true)) res.middleIsFloat = false;
    return res.middleIsFloat || fits(false);
  };

  /** `upload` 가 있으면 텍스처에 올리고, 지금 상자에 맞춰 그린다. 상자가 없으면(숨은 탭) 올리기만 한다. */
  const draw = (upload: (() => void) | null) => {
    const res = resources;
    if (!res || !video) return;
    gl.bindTexture(gl.TEXTURE_2D, res.frameTexture);
    upload?.();
    const dpr = window.devicePixelRatio || 1;
    const layout = remoteVideoGlLayout(box.width, box.height, dpr, video.width, video.height, fixedScale);
    if (!layout) return;
    if (canvas.width !== layout.width || canvas.height !== layout.height) {
      canvas.width = layout.width;
      canvas.height = layout.height;
    }
    // 클래스의 `h-full w-full object-contain` 대신 자리 · 크기를 장치 화소에 맞춰 직접 준다(remoteVideoGlLayout 의 이유).
    placeRemoteVideoCanvas(canvas, layout, dpr);
    if (layout.lod > 0) {
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_NEAREST);
      gl.generateMipmap(gl.TEXTURE_2D);
    } else {
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    }
    if (middleSize.width !== layout.width || middleSize.height !== layout.sourceHeight) {
      if (!allocateMiddle(res, layout.width, layout.sourceHeight)) return;
      middleSize = { width: layout.width, height: layout.sourceHeight };
    }
    // 가로: 영상 텍스처(밉맵 단 lod) → 중간 버퍼(출력 폭 × 원본 높이)
    gl.bindFramebuffer(gl.FRAMEBUFFER, res.framebuffer);
    gl.viewport(0, 0, layout.width, layout.sourceHeight);
    gl.bindTexture(gl.TEXTURE_2D, res.frameTexture);
    gl.uniform1f(res.flipY, 0);
    gl.uniform1i(res.lod, layout.lod);
    gl.uniform2i(res.axis, 1, 0);
    gl.uniform1f(res.stretch, Math.max(1, layout.sourceWidth / layout.width));
    // gsc 의 그림은 디코더 캔버스의 바이트 순서(B G R x)로 올라가 있다 — 첫 패스에서 RGB 로 바로잡는다
    gl.uniform1i(res.swapRedBlue, screenTexture ? 1 : 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    // 세로: 중간 버퍼 → canvas
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, layout.width, layout.height);
    gl.bindTexture(gl.TEXTURE_2D, res.middleTexture);
    gl.uniform1f(res.flipY, 1);
    gl.uniform1i(res.lod, 0);
    gl.uniform2i(res.axis, 0, 1);
    gl.uniform1f(res.stretch, Math.max(1, layout.sourceHeight / layout.height));
    gl.uniform1i(res.swapRedBlue, 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };

  const onContextLost = (e: Event) => {
    // preventDefault 가 있어야 webglcontextrestored 가 온다.
    e.preventDefault();
    resources = null;
    video = null;
  };
  const onContextRestored = () => {
    resources = setUp();
    middleSize = { width: 0, height: 0 };
    // gsc 의 그림은 텍스처에만 있었다 — 새 텍스처는 비어 있으니 초기화 장을 받아야 다시 보인다(H.264 는 다음 장이 통째로 온다).
    screenTexture = null;
    onPictureLost();
  };
  canvas.addEventListener("webglcontextlost", onContextLost);
  canvas.addEventListener("webglcontextrestored", onContextRestored);
  // 창 크기 · 탭 전환(숨었다 보임)으로 상자가 바뀌면 새 장을 기다리지 않고 다시 그린다 — 멈춘 화면은 새 장이 오지 않는다.
  const observer = new ResizeObserver((entries) => {
    const rect = entries[entries.length - 1]?.contentRect;
    if (!rect) return;
    box = { width: rect.width, height: rect.height };
    draw(null);
  });
  observer.observe(parent);

  return {
    kind: "webgl",
    screenPixelOrder: "bgrx",
    paint(frame, width, height) {
      video = { width, height };
      screenTexture = null;
      draw(() => gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, frame));
    },
    paintScreenRects(uploads, width, height) {
      video = { width, height };
      draw(() => {
        if (!screenTexture || screenTexture.width !== width || screenTexture.height !== height) {
          // null 로 잡으면 0(검정)으로 채워진다 — 디코더의 빈 그림과 같다.
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
          screenTexture = { width, height };
        }
        for (const rect of uploads) {
          const pixels = new Uint8Array(rect.rgba, rect.byteOffset, rect.width * rect.height * 4);
          gl.texSubImage2D(gl.TEXTURE_2D, 0, rect.x, rect.y, rect.width, rect.height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
        }
      });
    },
    setScale(scale) {
      fixedScale = scale;
      draw(null);
    },
    dispose() {
      observer.disconnect();
      canvas.removeEventListener("webglcontextlost", onContextLost);
      canvas.removeEventListener("webglcontextrestored", onContextRestored);
      const res = resources;
      resources = null;
      if (!res) return;
      gl.deleteTexture(res.frameTexture);
      gl.deleteTexture(res.middleTexture);
      gl.deleteFramebuffer(res.framebuffer);
      gl.deleteProgram(res.program);
    },
  };
}

function placeRemoteVideoCanvas(
  canvas: HTMLCanvasElement,
  layout: { width: number; height: number; left: number; top: number },
  dpr: number,
): void {
  canvas.style.position = "absolute";
  canvas.style.left = `${layout.left / dpr}px`;
  canvas.style.top = `${layout.top / dpr}px`;
  canvas.style.width = `${layout.width / dpr}px`;
  canvas.style.height = `${layout.height / dpr}px`;
}

function createRemoteVideo2dPainter(canvas: HTMLCanvasElement): RemoteVideoFramePainter | null {
  const context = canvas.getContext("2d", { alpha: false });
  if (!context) return null;
  // 창에 맞춤은 클래스의 `object-contain` 이 한다. 배율일 때만 자리 · 크기를 직접 준다(canvas 화소는 언제나 영상 크기 그대로다).
  let fixedScale: number | null = null;
  let observer: ResizeObserver | null = null;
  const place = () => {
    const parent = canvas.parentElement;
    if (fixedScale === null || !parent || canvas.width < 1) {
      for (const key of ["position", "left", "top", "width", "height"] as const) canvas.style[key] = "";
      return;
    }
    const dpr = window.devicePixelRatio || 1;
    const layout = remoteVideoGlLayout(parent.clientWidth, parent.clientHeight, dpr, canvas.width, canvas.height, fixedScale);
    if (layout) placeRemoteVideoCanvas(canvas, layout, dpr);
  };
  return {
    kind: "2d",
    screenPixelOrder: "rgba",
    paint(frame, width, height) {
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
        if (fixedScale !== null) place();
      }
      context.drawImage(frame, 0, 0);
    },
    paintScreenRects(uploads, width, height) {
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
        if (fixedScale !== null) place();
      }
      for (const rect of uploads) {
        const pixels = new Uint8ClampedArray(rect.rgba, rect.byteOffset, rect.width * rect.height * 4);
        context.putImageData(new ImageData(pixels, rect.width, rect.height), rect.x, rect.y);
      }
    },
    setScale(scale) {
      fixedScale = scale;
      observer?.disconnect();
      observer = null;
      // 창 크기가 바뀌면 가운데 자리를 다시 잰다 — 창에 맞춤은 CSS 가 하므로 볼 필요가 없다.
      if (scale !== null && canvas.parentElement) {
        observer = new ResizeObserver(place);
        observer.observe(canvas.parentElement);
      }
      place();
    },
    dispose() {
      observer?.disconnect();
    },
  };
}

/** 첫 화면 모으기가 미룬 그리기 하나 — `submittedAtMs` = 그 장을 Worker 에 넣은 시각(통계의 지연). */
interface RemoteScreenHeldPaint {
  event: Extract<RemoteScreenCodecWorkerEvent, { kind: "decoded" }>;
  submittedAtMs: number | null;
}

/** gsc 실행 하나. `header` 는 Worker 를 갈아 끼울 때 디코더를 다시 여는 데 쓴다. */
interface RemoteScreenRun {
  ledger: RemoteScreenRunLedger;
  header: Uint8Array;
  codec: RemoteScreenCodecName;
  firstScreen: RemoteScreenFirstScreenGather<RemoteScreenHeldPaint>;
}

/**
 * 사다리(planRemoteScreenRecovery)의 재료와 끝 요약의 누계 — 디코더를 건너 살 수 있게 따로 둔다. 주 창은 접속 하나에 디코더 하나라 디코더가
 * 만든 것으로 충분하다. 보조 창은 새 실행마다 다시 붙어 디코더를 새로 만든다 — 창이 이것을 쥐고 넘기지 않으면 횟수가 매번 0 으로 돌아가
 * 사다리의 끝에 닿지 않고, 같은 실패에 캡쳐 자식을 끝없이 새로 띄운다.
 */
export class RemoteScreenLadderMemory {
  streak = new RemoteScreenFailureStreak();
  /** Worker 회복 예산(planRemoteVideoRecovery)의 장부. */
  recoveryAtMs: number[] = [];
  /** 사다리가 새 실행을 청한 시각. */
  newRunAtMs: number | null = null;
  failuresTotal = 0;
  stalls = 0;
  checksumFailures = 0;
  sequenceFailures = 0;

  /** 사용자가 다시 골랐다(안전망에서 [화면] · 보조 창 [다시 보기]) — 사다리를 처음부터. 누계는 남긴다(로그 · 통계는 접속 하나 동안 센다). */
  restart(): void {
    this.streak = new RemoteScreenFailureStreak();
    this.recoveryAtMs = [];
    this.newRunAtMs = null;
  }
}

/** 접속 한 번에 하나 만든다. `stop()` 뒤에는 훅을 부르지 않는다. */
export class RemoteVideoCanvasDecoder {
  private readonly painter: RemoteVideoFramePainter | null;
  private readonly maxWidth: number;
  private readonly maxHeight: number;
  private readonly hooks: RemoteVideoCanvasDecoderHooks;
  private readonly pending = new RemoteVideoPendingBytes();
  private readonly interval: number;
  private decoder: VideoDecoder | null = null;
  private runId: number | null = null;
  // 뒤처짐 판정용 — 전부 지금 run 의 값이다(run 이 바뀌면 타임스탬프가 0 근처에서 다시 시작한다).
  private runFirstTsMs: number | null = null;
  private newestSubmittedTsMs: number | null = null;
  private runLastDrawnTsMs: number | null = null;
  /** 느린 진행이 시작된 시각과 따라잡기를 청한 시각들(planRemoteVideoRecovery 의 한도를 오류 복구와 따로 센다). */
  private slowSinceMs: number | null = null;
  private catchUpAtMs: number[] = [];
  private awaitingKeyframe = true;
  private doneBytes = 0;
  private lastDrawn: RemoteViewerLastDrawnFrame | null = null;
  private lastOutputAtMs = 0;
  /** 지금 canvas 에 그려져 있는 원격 화면의 크기(canvas 의 화소 크기와는 다를 수 있다 — WebGL 은 창 크기로 그린다). */
  private videoSize: { width: number; height: number } | null = null;
  private drawnCodec: RemoteVideoCodecName | null = null;
  /** 지금 gsc 실행 — H.264 실행이거나 머리 전이면 null. */
  private screenRun: RemoteScreenRun | null = null;
  /** 첫 화면 모으기의 기한 타이머 — 실행이 바뀌거나 멈추면 지운다. */
  private screenFirstScreenTimer: number | null = null;
  /** 실행이 바뀌어도 이어 쓴다(WASM 을 다시 올리지 않게). 사다리가 Worker 를 버렸으면(새 실행을 기다림 · 끝) null 인 채로 남는다. */
  private screenWorker: RemoteScreenCodecWorkers | null = null;
  /** 사다리의 재료 · 누계(RemoteScreenLadderMemory)와 SIMD 를 버렸는가. screenSimd = 마지막으로 연 WASM 판. */
  private readonly screenLadder: RemoteScreenLadderMemory;
  private screenScalar: boolean;
  private screenSimd: boolean | null = null;
  /** 사다리의 끝에 닿았다 — 그 뒤로 오는 gsc 장은 버린다(retryScreenCodec 이 비운다). */
  private screenGaveUp: RemoteScreenGiveUp | null = null;
  /** 초기화 장을 기다리기 시작한 시각(실패 · 그림 잃음) — 그렸으면 null. */
  private screenRecoveringSinceMs: number | null = null;
  private screenRecoveringShown = false;
  private readonly now: () => number;
  /** 개발 빌드의 결함 주입(remote-screen-fault.ts) — 릴리스에서는 Vite 가 읽는 코드째 지운다. 장 번호는 이 창에서 넘긴 gsc 장(1부터). */
  private readonly screenFault: RemoteScreenFault | null = import.meta.env?.DEV ? readRemoteScreenFault() : null;
  private screenFaultFrames = 0;
  private readonly rttFloor = new RemoteScreenRttFloor();
  private stopped = false;
  private readonly stats = new RemoteVideoStatsWindow(performance.now());
  private readonly inputEcho = new RemoteInputEchoWindow();
  private statsDueAtMs = performance.now() + REMOTE_VIDEO_STATS_INTERVAL_MS;

  /**
   * `screenScalar` = 이 탭이 전에 SIMD 판을 버렸다(스칼라로 시작). `screenLadder` = 앞 디코더의 사다리를 잇는다(보조 창의 다시 붙기).
   * `now` = 사다리의 시계(시험이 가짜 시각을 넣는다).
   */
  constructor(
    canvas: HTMLCanvasElement,
    limits: { maxWidth: number; maxHeight: number },
    hooks: RemoteVideoCanvasDecoderHooks,
    options: { screenScalar?: boolean; screenLadder?: RemoteScreenLadderMemory; now?: () => number } = {},
  ) {
    this.maxWidth = limits.maxWidth;
    this.maxHeight = limits.maxHeight;
    this.hooks = hooks;
    this.screenScalar = options.screenScalar ?? false;
    this.screenLadder = options.screenLadder ?? new RemoteScreenLadderMemory();
    this.now = options.now ?? (() => performance.now());
    // 앞 접속의 마지막 화면이 새 접속의 첫 프레임 전까지 살아 있는 화면처럼 남지 않게 비운다.
    canvas.width = 0;
    canvas.height = 0;
    // 같은 canvas 를 접속마다 다시 쓴다 — 한 번 고른 컨텍스트 종류는 그 canvas 에서 바뀌지 않으므로 고르는 규칙이 늘 같아야 한다.
    this.painter =
      (isMac || isWindows ? createRemoteVideoWebGlPainter(canvas, () => this.onScreenPictureLost("the WebGL context was restored")) : null) ??
      createRemoteVideo2dPainter(canvas);
    this.interval = window.setInterval(() => this.onInterval(), REMOTE_FRAMES_DONE_INTERVAL_MS);
  }

  /** 지금 canvas 에 그려져 있는 원격 화면의 크기 — 이 접속에서 아직 한 장도 못 그렸으면 null. */
  drawnVideoSize(): { width: number; height: number } | null {
    return this.videoSize;
  }

  /** 툴바의 배율 — 장치 화소 기준이라 dpr 이 125% 여도 100% 는 영상 화소 하나 = 화면 화소 하나다. */
  setViewScale(scale: RemoteViewerScale): void {
    if (this.stopped) return;
    this.painter?.setScale(scale === "fit" ? null : scale / 100);
  }

  /** 링크의 왕복 시간 — gsc 의 요청 창을 정한다(screenRequestWindow). 모르면 null. */
  setRttMs(rttMs: number | null): void {
    this.rttFloor.note(rttMs, performance.now());
  }

  /** [새로 고침] — gsc 실행이면 초기화 장을 청하고 true. H.264 실행 · 머리 전이면 false. */
  requestScreenRefresh(): boolean {
    const run = this.screenRun;
    if (this.stopped || !run) return false;
    this.sendScreenReset(run);
    return true;
  }

  /** gsc 사다리의 끝에 닿았으면 그 요약 — 그동안 오는 gsc 실행의 장은 버린다. 아니면 null. */
  screenCodecGaveUp(): RemoteScreenGiveUp | null {
    return this.screenGaveUp;
  }

  /** 10초 통계 줄에 싣는 이 접속의 gsc 누계. */
  screenCodecTotals(): { simd: boolean | null; failures: number; stalls: number } {
    return { simd: this.screenSimd, failures: this.screenLadder.failuresTotal, stalls: this.screenLadder.stalls };
  }

  /** 사용자가 H.264 안전망에서 [화면] 단계를 다시 골랐다 — 포기했던 gsc 를 사다리 처음부터 다시 쓴다. 스칼라 선택은 남긴다(탭이 기억한다). */
  retryScreenCodec(): void {
    this.screenGaveUp = null;
    this.screenLadder.restart();
    // 포기한 뒤에도 gsc 실행이 그대로 온다(안전망 요청이 호스트에 닿기 전에 단계를 골랐다) — 호스트는 이미 gsc 라 새 실행을 열지 않으므로
    // 이 실행을 Worker 부터 다시 띄워 초기화 장으로 잇는다. 안 그러면 장을 버리기만 해 화면이 멎는다.
    const run = this.screenRun;
    if (this.stopped || !run || this.screenWorker) return;
    this.ensureScreenWorker(run);
    run.ledger.needReset();
    this.screenRecoveringSinceMs ??= this.now();
    this.sendScreenReset(run);
  }

  /** 사용자가 키를 누르거나 · 버튼을 누르거나 · 휠을 굴렸다(입력 수집이 DOM 이벤트를 받은 시각). */
  noteUserInput(nowMs: number): void {
    if (this.stopped) return;
    this.inputEcho.onInput(nowMs);
  }

  /** 새 캡쳐 run 의 머리 — 앞 run 의 디코더를 버리고 이 머리(avcC 또는 화면 코덱 스트림 머리)로 새로 만든다. */
  startVideoRun(header: RemoteVideoStreamHeader): void {
    if (this.stopped) return;
    this.closeDecoder();
    this.screenRun = null;
    this.clearFirstScreenTimer();
    this.runId = header.runId;
    this.runFirstTsMs = null;
    this.newestSubmittedTsMs = null;
    this.runLastDrawnTsMs = null;
    this.slowSinceMs = null;
    this.stats.onRunStart();
    if (header.screen) {
      this.startScreenRun(header.runId, header.screen);
      return;
    }
    const avcc = decodeRemoteAvccBase64(header.avcc ?? "");
    const codec = avcc ? remoteAvcCodecString(avcc) : null;
    if (!avcc || !codec) {
      this.hooks.onFatal("protocolViolation", `run ${header.runId}: the avcC is not a version 1 AVC configuration`);
      return;
    }
    if (!this.painter) {
      this.hooks.onFatal("decoderUnsupported", "canvas context is unavailable");
      return;
    }
    // WebCodecs 가 없는 WebView 도 gsc 로는 접속한다 — 옛 호스트 · gsc 를 못 띄운 호스트가 H.264 를 보내면 여기서 끝을 알린다(안 그러면
    // ReferenceError 가 메시지 처리 밖으로 빠져 '접속됨'인 채 화면이 빈다).
    if (typeof VideoDecoder !== "function") {
      this.hooks.onFatal("decoderUnsupported", "WebCodecs VideoDecoder is not available");
      return;
    }
    const decoder: VideoDecoder = new VideoDecoder({
      output: (frame) => this.onDecoderOutput(decoder, frame),
      error: (e) => this.onDecoderError(decoder, e),
    });
    try {
      // hardwareAcceleration 은 비워 둔다(no-preference): "prefer-hardware" 는 하드웨어 디코더가 없는 PC 에서
      // NotSupportedError("only supported by the software decoder")가 된다.
      decoder.configure({ codec, description: avcc, optimizeForLatency: true });
    } catch (e) {
      if (decoder.state !== "closed") decoder.close();
      this.hooks.onFatal("decoderUnsupported", `configure(${codec}) threw ${describeRemoteVideoError(e)}`);
      return;
    }
    this.decoder = decoder;
    this.awaitingKeyframe = true;
    this.lastOutputAtMs = performance.now();
  }

  /** 영상 프레임 하나. `messageBytes` = 그 Channel 메시지 전체의 바이트 수(Rust 가 센 것과 같은 단위). */
  submitVideoFrame(keyframe: boolean, tsMs: number, payload: Uint8Array, messageBytes: number): void {
    if (this.stopped) return;
    this.stats.onSubmit(messageBytes);
    if (this.screenRun) {
      this.submitScreenFrame(this.screenRun, keyframe, tsMs, payload, messageBytes);
      return;
    }
    const avcc = payload;
    const decoder = this.decoder;
    // 디코더가 없거나(머리 전 · 오류 뒤 새 run 을 기다리는 중) 키프레임 전의 델타는 풀 수 없다 — 버리되 바이트는 돌려준다.
    if (!decoder || (this.awaitingKeyframe && !keyframe)) {
      this.doneBytes += messageBytes;
      return;
    }
    const timestampUs = tsMs * 1000;
    try {
      decoder.decode(new EncodedVideoChunk({ type: keyframe ? "key" : "delta", timestamp: timestampUs, data: avcc }));
    } catch (e) {
      // DataError(키프레임이라던 것이 아니었다)든 InvalidStateError(방금 닫혔다)든 이 run 은 더 못 푼다.
      this.doneBytes += messageBytes;
      this.failRun(`decode() threw ${describeRemoteVideoError(e)}`);
      return;
    }
    this.awaitingKeyframe = false;
    this.runFirstTsMs ??= tsMs;
    this.newestSubmittedTsMs = tsMs;
    this.pending.add(timestampUs, messageBytes, performance.now());
  }

  /**
   * 영상 프레임이 아닌 Channel 메시지(JSON · 못 읽은 것)는 받은 순간이 끝이다 — 그 바이트도 같은 묶음으로 돌려준다.
   * Rust 는 창으로 간 **모든** 메시지의 길이를 상한에 세므로, 안 돌려주면 그 몫이 8MiB 에 쌓이기만 한다.
   */
  finishLinkMessage(messageBytes: number): void {
    if (this.stopped) return;
    this.doneBytes += messageBytes;
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    window.clearInterval(this.interval);
    this.closeDecoder();
    this.clearFirstScreenTimer();
    this.screenWorker?.terminate();
    this.screenWorker = null;
    this.painter?.dispose();
  }

  /** 끝 요약(문구 2a) — 이 접속의 누계. */
  private screenFailureSummary(): RemoteScreenFailureSummary {
    const { stalls: stalled, checksumFailures: checksum, sequenceFailures: sequence, failuresTotal } = this.screenLadder;
    return { checksum, sequence, stalled, error: failuresTotal - checksum - sequence, scalar: this.screenScalar };
  }

  /** "화면을 다시 받는 중…" — 바뀔 때만 알린다. */
  private updateScreenRecovering(nowMs: number): void {
    const since = this.screenRecoveringSinceMs;
    const recovering = since !== null && nowMs - since >= REMOTE_SCREEN_RECOVERING_NOTICE_MS;
    if (recovering === this.screenRecoveringShown) return;
    this.screenRecoveringShown = recovering;
    this.hooks.onScreenRecovering(recovering);
  }

  private screenPictureBack(): void {
    this.screenRecoveringSinceMs = null;
    this.updateScreenRecovering(this.now());
  }

  // ── gsc 실행 ──────────────────────────────────────────────────────────────

  private startScreenRun(runId: number, screen: RemoteScreenStreamConfig): void {
    // 뷰어 net 이 이미 이름 · 크기를 봤다 — 여기서는 모르는 이름을 받아 엉뚱한 디코더에 넣지 않을 만큼만 본다.
    const header = decodeRemoteAvccBase64(screen.streamHeader);
    const codec = screen.codec;
    if (!isRemoteScreenCodecName(codec) || !header) {
      this.hooks.onFatal("protocolViolation", `run ${runId}: screen codec ${JSON.stringify(screen.codec)} with a ${header ? "" : "non-base64 "}stream header`);
      return;
    }
    if (!this.painter) {
      this.hooks.onFatal("decoderUnsupported", "canvas context is unavailable");
      return;
    }
    if (this.screenGaveUp) {
      // H.264 안전망으로 내려가는 중에 온 gsc 실행(요청이 닿기 전) — 장은 버리고 센다(submitScreenFrame 에 Worker 가 없다).
      this.screenRun = { ledger: new RemoteScreenRunLedger(runId), header, codec, firstScreen: new RemoteScreenFirstScreenGather() };
      return;
    }
    const run: RemoteScreenRun = { ledger: new RemoteScreenRunLedger(runId), header, codec, firstScreen: new RemoteScreenFirstScreenGather() };
    this.screenRun = run;
    this.lastOutputAtMs = performance.now();
    this.ensureScreenWorker(run);
    // 첫 장들(첫 화면의 띠)은 요청 없이 온다 — 그래도 처음부터 창만큼 걸어 둔다(왕복이 긴 길에서 그 뒤가 비지 않게).
    this.sendScreenRequest(run);
  }

  /** 지금 Worker 가 없으면 띄우고 이 실행의 디코더를 연다. */
  private ensureScreenWorker(run: RemoteScreenRun): void {
    let worker = this.screenWorker;
    if (!worker) {
      worker = new RemoteScreenCodecWorkers(
        this.screenScalar,
        this.painter?.screenPixelOrder ?? "rgba",
        (event) => this.onScreenWorkerEvent(event),
        (why, kind) => this.onScreenWorkerBroken(why, kind),
        import.meta.env?.DEV ? remoteScreenWorkerFault(this.screenFault) : null,
      );
      this.screenWorker = worker;
    }
    worker.open(run.ledger.runId, run.header);
  }

  private submitScreenFrame(
    run: RemoteScreenRun,
    keyframe: boolean,
    tsMs: number,
    frame: Uint8Array,
    messageBytes: number,
  ): void {
    const worker = this.screenWorker;
    run.ledger.received(performance.now());
    let bytes = frame;
    if (import.meta.env?.DEV && worker && this.screenFault) {
      this.screenFaultFrames += 1;
      const action = remoteScreenFaultFrameAction(this.screenFault, this.screenFaultFrames);
      if (action === "drop") {
        this.doneBytes += messageBytes;
        this.screenFramesDone(run, 1);
        return;
      }
      if (action === "corrupt") bytes = corruptRemoteScreenFrame(frame);
    }
    const seq = worker ? run.ledger.submit(keyframe) : null;
    if (!worker || seq === null) {
      this.doneBytes += messageBytes;
      this.screenFramesDone(run, 1);
      return;
    }
    worker.decode(run.ledger.runId, seq, tsMs, bytes);
    this.runFirstTsMs ??= tsMs;
    this.newestSubmittedTsMs = tsMs;
    this.pending.add(seq, messageBytes, performance.now());
  }

  /** 장 `count` 개를 그렸거나 버렸다 — 다음 장을 곧바로 청한다. */
  private screenFramesDone(run: { ledger: RemoteScreenRunLedger }, count: number): void {
    if (count <= 0) return;
    for (let i = 0; i < count; i++) run.ledger.frameDone(performance.now());
    this.sendScreenRequest(run);
  }

  private sendScreenRequest(run: { ledger: RemoteScreenRunLedger }): void {
    const request = run.ledger.request(this.rttFloor.current(performance.now()));
    run.ledger.noteRequestSent(performance.now());
    this.hooks.onScreenRequest(request.runId, request.drawn, request.upTo, request.viewerMs);
  }

  private sendScreenReset(run: { ledger: RemoteScreenRunLedger }): void {
    run.ledger.noteResetSent(performance.now());
    this.hooks.onScreenReset(run.ledger.runId);
  }

  /** 없어졌을지 모르는 요청 · 초기화를 다시 보낸다(RemoteScreenRunLedger.repeatDue). */
  private repeatScreenMessages(nowMs: number): void {
    const run = this.screenRun;
    if (!run) return;
    const due = run.ledger.repeatDue(nowMs);
    if (due.request) this.sendScreenRequest(run);
    // Worker 가 없으면 새 실행을 기다리거나 포기한 것이다 — 그 실행의 초기화 장은 받아도 풀 곳이 없다
    if (due.reset && this.screenWorker) this.sendScreenReset(run);
  }

  private onScreenWorkerEvent(event: RemoteScreenCodecWorkerEvent): void {
    const run = this.screenRun;
    // 앞 실행의 늦은 답 — 그 장들의 바이트는 실행이 바뀔 때 이미 끝난 것으로 셌다.
    if (this.stopped || !run || event.runId !== run.ledger.runId) return;
    switch (event.kind) {
      case "opened":
        if (event.width > this.maxWidth || event.height > this.maxHeight) {
          this.hooks.onFatal("protocolViolation", `screen stream is ${event.width}x${event.height}, over the declared ${this.maxWidth}x${this.maxHeight}`);
        }
        this.screenSimd = event.simd;
        return;
      case "openFailed":
        this.screenFailure(run, "open", null, event.error);
        return;
      case "failed": {
        this.doneBytes += this.pending.settleThrough(event.seq);
        const isNew = run.ledger.failed(event.seq);
        this.screenFramesDone(run, 1);
        if (isNew) this.screenFailure(run, remoteScreenDecodeFailureKind(event.error), event.seq, event.error);
        return;
      }
      case "decoded":
        this.onScreenDecoded(run, event);
        return;
      default: {
        const unreachable: never = event;
        return unreachable;
      }
    }
  }

  private onScreenDecoded(
    run: RemoteScreenRun,
    event: Extract<RemoteScreenCodecWorkerEvent, { kind: "decoded" }>,
  ): void {
    const painter = this.painter;
    if (!painter) {
      this.doneBytes += this.pending.settleThrough(event.seq);
      const isNew = run.ledger.failed(event.seq);
      this.screenFramesDone(run, 1);
      if (isNew) this.screenFailure(run, "canvas", event.seq, "canvas context is unavailable");
      return;
    }
    // 실행의 첫 장들(첫 화면의 띠)은 모아서 그린다 — 다음 장 요청은 미루지 않는다(미루면 띠 뒤의 장이 그만큼 늦게 출발한다)
    const ready = run.firstScreen.decoded({ event, submittedAtMs: this.pending.submittedAtMsOf(event.seq) }, performance.now());
    for (const held of ready) this.paintScreenFrame(run, painter, held);
    this.scheduleFirstScreenPaint(run);
    this.doneBytes += this.pending.settleThrough(event.seq);
    this.screenFramesDone(run, 1);
  }

  /** 풀린 장 하나를 그린다. 첫 그림이 나왔다는 신호(크기 · 코덱 이름 · 마지막으로 그린 장 · 통계)는 실제로 그린 때에 맞춘다. */
  private paintScreenFrame(run: RemoteScreenRun, painter: RemoteVideoFramePainter, { event, submittedAtMs }: RemoteScreenHeldPaint): void {
    painter.paintScreenRects(event.uploads, event.width, event.height);
    this.screenWorker?.recycle(event.buffers);
    this.screenLadder.streak.drew();
    this.screenPictureBack();
    this.videoSize = { width: event.width, height: event.height };
    this.drawnCodec = run.codec;
    this.runLastDrawnTsMs = event.tsMs;
    this.lastDrawn = { runId: run.ledger.runId, tsMs: event.tsMs };
    this.lastOutputAtMs = performance.now();
    this.stats.onDraw(this.lastOutputAtMs, event.tsMs, submittedAtMs);
    this.inputEcho.onDraw(this.lastOutputAtMs);
  }

  /** 첫 화면 모으기에 미룬 것이 있으면 기한에 그린다. 그 사이 실행이 바뀌었으면 그리지 않는다(새 실행에 옛 그림이 얹히지 않게). */
  private scheduleFirstScreenPaint(run: RemoteScreenRun): void {
    const dueAtMs = run.firstScreen.dueAtMs();
    if (dueAtMs === null || this.screenFirstScreenTimer !== null) return;
    this.screenFirstScreenTimer = window.setTimeout(() => {
      this.screenFirstScreenTimer = null;
      const painter = this.painter;
      if (this.stopped || this.screenRun !== run || !painter) return;
      for (const held of run.firstScreen.tick(performance.now())) this.paintScreenFrame(run, painter, held);
      // 타이머가 기한보다 조금 일찍 깨면 아직 남아 있다 — 다시 건다
      this.scheduleFirstScreenPaint(run);
    }, Math.max(0, dueAtMs - performance.now()));
  }

  private clearFirstScreenTimer(): void {
    if (this.screenFirstScreenTimer !== null) window.clearTimeout(this.screenFirstScreenTimer);
    this.screenFirstScreenTimer = null;
  }

  /** 새 사고 하나 — 단계는 planRemoteScreenRecovery 가 정한다(DOCS/remote-screen-codec-design.md §5.4). */
  private screenFailure(run: RemoteScreenRun, failure: RemoteScreenCodecFailureKind, seq: number | null, why: string): void {
    run.ledger.needReset();
    run.firstScreen.discard();
    const nowMs = this.now();
    const ladder = this.screenLadder;
    if (failure === "stall") ladder.stalls += 1;
    else ladder.failuresTotal += 1;
    if (failure === "checksum") ladder.checksumFailures += 1;
    if (failure === "sequence") ladder.sequenceFailures += 1;
    const streak = ladder.streak.failed(nowMs);
    const budget = planRemoteVideoRecovery(ladder.recoveryAtMs, nowMs);
    const step = planRemoteScreenRecovery({
      kind: remoteScreenRecoveryKind(failure),
      streak,
      scalar: this.screenScalar,
      budgetAllowed: budget.allowed,
      newRunTriedRecently: ladder.newRunAtMs !== null && nowMs - ladder.newRunAtMs < REMOTE_VIDEO_RECOVERY_WINDOW_MS,
    });
    console.warn(`[remote-viewer] screen codec failure #${streak} (${failure}) in run ${run.ledger.runId} (${step}): ${why}`);
    this.hooks.onScreenCodecEvent({ kind: "decodeFailed", failure, count: streak, step, runId: run.ledger.runId, seq, simd: this.screenSimd, detail: why });
    this.screenRecoveringSinceMs ??= nowMs;
    switch (step) {
      case "reset":
        break;
      case "scalarWorker":
        // WebKit 의 SIMD 오컴파일 같은 판 탓일 수 있다 — 같은 장을 스칼라 판으로 다시 받아 본다.
        this.screenScalar = true;
        this.hooks.onScreenScalarChosen();
        this.dropScreenWorker(run);
        break;
      case "freshWorker":
        ladder.recoveryAtMs = budget.recentAtMs;
        this.dropScreenWorker(run);
        break;
      case "newRun":
        // 호스트의 캡쳐 자식을 새로 띄운다(새 실행 = 새 스트림 머리 · 초기화 장). Worker 는 새 실행이 열 때 다시 띄운다 — 그때까지 오는 장은 버린다
        ladder.newRunAtMs = nowMs;
        this.dropScreenWorker(run);
        this.hooks.onNeedsNewRun(`screen codec failure #${streak} (${failure}): ${why}`);
        return;
      case "giveUp":
      case "giveUpLoad": {
        const giveUp: RemoteScreenGiveUp = { summary: this.screenFailureSummary(), loadDetail: step === "giveUpLoad" ? why : null };
        this.screenGaveUp = giveUp;
        this.dropScreenWorker(run);
        this.screenPictureBack();
        this.hooks.onScreenCodecGaveUp(giveUp);
        return;
      }
      default: {
        const unreachable: never = step;
        return unreachable;
      }
    }
    if (!this.screenWorker) this.ensureScreenWorker(run);
    this.sendScreenReset(run);
  }

  /** Worker 를 버린다 — 넣어 둔 장은 영영 안 나오니 버린 장으로 센다(바이트도, 요청 누계도). */
  private dropScreenWorker(run: { ledger: RemoteScreenRunLedger } | null): void {
    this.screenWorker?.terminate();
    this.screenWorker = null;
    const lost = this.pending.size;
    this.doneBytes += this.pending.settleAll();
    if (run) this.screenFramesDone(run, lost);
  }

  private onScreenWorkerBroken(why: string, kind: RemoteScreenCodecFailureKind): void {
    if (this.stopped) return;
    this.screenWorker = null;
    const run = this.screenRun;
    console.warn(`[remote-viewer] screen codec worker broke: ${why}`);
    if (!run) return;
    this.dropScreenWorker(run);
    this.screenFailure(run, kind, null, why);
  }

  /** 그림을 잃었다(WebGL 컨텍스트) — 디코더 탓이 아니라 실패로 세지 않고 초기화 장만 청한다. */
  private onScreenPictureLost(why: string): void {
    const run = this.screenRun;
    if (this.stopped || !run || !this.screenWorker) return;
    console.warn(`[remote-viewer] screen picture lost in run ${run.ledger.runId}: ${why}`);
    this.hooks.onScreenCodecEvent({ kind: "pictureLost", runId: run.ledger.runId });
    run.ledger.needReset();
    run.firstScreen.discard();
    this.screenRecoveringSinceMs ??= this.now();
    this.sendScreenReset(run);
  }

  private restartStalledScreenWorker(nowMs: number): void {
    const run = this.screenRun;
    const oldest = this.pending.oldestSubmittedAtMs();
    if (!run || !this.screenWorker || oldest === null || nowMs - oldest <= REMOTE_SCREEN_WORKER_STALL_MS) return;
    this.screenFailure(run, "stall", null, `no frame came out of the worker for ${REMOTE_SCREEN_WORKER_STALL_MS} ms`);
  }

  private onDecoderOutput(decoder: VideoDecoder, frame: VideoFrame): void {
    try {
      const painter = this.painter;
      // 닫은 디코더의 늦은 출력은 그리지 않는다.
      if (this.decoder !== decoder || !painter) return;
      const width = frame.displayWidth;
      const height = frame.displayHeight;
      if (remoteVideoFrameExceedsLimit(frame, this.maxWidth, this.maxHeight)) {
        this.closeDecoder();
        this.hooks.onFatal(
          "protocolViolation",
          `decoded frame is ${width}x${height} (coded ${frame.codedWidth}x${frame.codedHeight}), over the declared ${this.maxWidth}x${this.maxHeight}`,
        );
        return;
      }
      // coded 크기가 아니라 display 크기로 잡는다(소프트웨어 디코드의 codedHeight 는 1440p 에서 1442 다).
      painter.paint(frame, width, height);
      this.screenPictureBack();
      this.videoSize = { width, height };
      this.drawnCodec = "H.264";
      const tsMs = Math.round(frame.timestamp / 1000);
      this.runLastDrawnTsMs = tsMs;
      if (this.runId !== null) this.lastDrawn = { runId: this.runId, tsMs };
      this.lastOutputAtMs = performance.now();
      this.stats.onDraw(this.lastOutputAtMs, tsMs, this.pending.submittedAtMsOf(frame.timestamp));
      this.inputEcho.onDraw(this.lastOutputAtMs);
      this.doneBytes += this.pending.settleThrough(frame.timestamp);
    } finally {
      frame.close();
    }
  }

  private onDecoderError(decoder: VideoDecoder, e: DOMException): void {
    if (this.decoder !== decoder) return;
    // 이 설정을 못 푼다는 답은 새 run 을 받아도 같다.
    if (e.name === "NotSupportedError") {
      this.closeDecoder();
      this.hooks.onFatal("decoderUnsupported", e.message);
      return;
    }
    this.failRun(`${e.name}: ${e.message}`);
  }

  private failRun(why: string): void {
    // 같은 사고가 error 콜백과 decode() 예외로 둘 다 온다 — 한 번만 알린다.
    if (!this.decoder) return;
    this.closeDecoder();
    this.hooks.onNeedsNewRun(why);
  }

  private closeDecoder(): void {
    const decoder = this.decoder;
    this.decoder = null;
    // 닫은 디코더는 넣어 둔 프레임을 내놓지 않는다 — 그 바이트도 끝난 것이다.
    this.doneBytes += this.pending.settleAll();
    if (decoder && decoder.state !== "closed") decoder.close();
  }

  private onInterval(): void {
    const nowMs = performance.now();
    if (nowMs >= this.statsDueAtMs) {
      this.statsDueAtMs = nowMs + REMOTE_VIDEO_STATS_INTERVAL_MS;
      const rttFloorMs = this.screenRun ? this.rttFloor.current(nowMs) : null;
      this.hooks.onStats({
        ...this.stats.take(nowMs, this.drawnVideoSize(), this.painter?.kind ?? null, this.inputEcho.take(nowMs), this.drawnCodec),
        screenRequestWindow: this.screenRun ? screenRequestWindow(rttFloorMs) : null,
        rttFloorMs,
      });
    }
    if (this.doneBytes > 0) {
      const bytes = this.doneBytes;
      this.doneBytes = 0;
      this.hooks.onFramesDone(bytes, this.lastDrawn, this.decoder?.decodeQueueSize ?? 0);
    }
    this.updateScreenRecovering(this.now());
    if (this.screenRun) {
      this.restartStalledScreenWorker(nowMs);
      this.repeatScreenMessages(nowMs);
      return;
    }
    if (
      this.decoder &&
      remoteVideoDecoderIsStalled({
        newestSubmittedTsMs: this.newestSubmittedTsMs,
        lastDrawnTsMs: this.runLastDrawnTsMs ?? this.runFirstTsMs,
        oldestPendingSubmittedAtMs: this.pending.oldestSubmittedAtMs(),
        lastOutputAtMs: this.lastOutputAtMs,
        nowMs: performance.now(),
      })
    ) {
      this.failRun(`no decoder output for ${REMOTE_VIDEO_DECODER_STALL_MS} ms while frames keep arriving`);
      return;
    }
    if (this.decoder) this.catchUpIfSlow(performance.now());
  }

  private catchUpIfSlow(nowMs: number): void {
    const slow = remoteVideoDecoderNeedsCatchUp({
      newestSubmittedTsMs: this.newestSubmittedTsMs,
      lastDrawnTsMs: this.runLastDrawnTsMs,
      behindSinceMs: this.slowSinceMs,
      lastOutputAtMs: this.lastOutputAtMs,
      nowMs,
    });
    this.slowSinceMs = slow.behindSinceMs;
    if (!slow.catchUp) return;
    const behindMs = (this.newestSubmittedTsMs ?? 0) - (this.runLastDrawnTsMs ?? 0);
    this.slowSinceMs = null;
    const plan = planRemoteVideoRecovery(this.catchUpAtMs, nowMs);
    this.catchUpAtMs = plan.recentAtMs;
    // 한도를 넘었으면 늦은 채로 계속 그린다 — 접속을 끊을 만한 일은 아니다
    if (!plan.allowed) return;
    this.closeDecoder();
    this.hooks.onNeedsNewRun(`decoder is ${behindMs} ms behind for ${REMOTE_VIDEO_SLOW_FOR_MS} ms, dropping its queue to catch up`, true);
  }
}
