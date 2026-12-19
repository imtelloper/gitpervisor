// RemoteVideoCanvasDecoder 의 끝 처리 — 창 없이 돌린다(canvas · Worker · 타이머는 가짜). `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

type Global = Record<string, unknown>;
const g = globalThis as unknown as Global;
g.window = {
  setInterval: () => 1,
  clearInterval: () => {},
  setTimeout: (run: () => void, ms: number) => setTimeout(run, ms),
  clearTimeout: (handle: ReturnType<typeof setTimeout>) => clearTimeout(handle),
  devicePixelRatio: 1,
};
g.ResizeObserver = class {
  observe(): void {}
  disconnect(): void {}
};
g.ImageData = class {
  data: unknown;
  width: number;
  height: number;
  constructor(data: unknown, width: number, height: number) {
    this.data = data;
    this.width = width;
    this.height = height;
  }
};
let painted = 0;
const canvas = {
  width: 0,
  height: 0,
  style: {},
  parentElement: { clientWidth: 100, clientHeight: 100 },
  getContext: () => ({
    putImageData: () => {
      painted += 1;
    },
    drawImage: () => {},
  }),
};

// 가짜 Worker(기둥 하나) — open 은 받고, 장은 `failFrames` 인 동안 못 풀고 아니면 64×64 한 사각형으로 푼다.
let workersMade = 0;
let failFrames = true;
type WorkerMessage = { kind: string; runId: number; seq?: number; tsMs?: number; scalar?: boolean; column?: number };
g.Worker = class {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: unknown = null;
  private column = 0;
  constructor() {
    workersMade += 1;
  }
  postMessage(m: WorkerMessage): void {
    queueMicrotask(() => {
      const column = this.column;
      if (m.kind === "open") {
        this.column = m.column ?? 0;
        this.onmessage?.({ data: { kind: "opened", runId: m.runId, column: this.column, width: 64, height: 64, simd: !m.scalar } });
      } else if (failFrames) {
        this.onmessage?.({ data: { kind: "failed", runId: m.runId, column, seq: m.seq, error: "bad" } });
      } else {
        const rgba = new ArrayBuffer(64 * 64 * 4);
        const decoded = { kind: "decoded", runId: m.runId, column, seq: m.seq, tsMs: m.tsMs, width: 64, height: 64, rects: new Uint32Array([0, 0, 64, 64]), rgba, decodeMs: 1 };
        this.onmessage?.({ data: decoded });
      }
    });
  }
  terminate(): void {}
};

const { planRemoteVideoRecovery, RemoteVideoCanvasDecoder, REMOTE_SCREEN_WORKER_STALL_MS, REMOTE_VIDEO_RECOVERY_MAX, REMOTE_VIDEO_RECOVERY_WINDOW_MS } = await import(
  "../../src/lib/remote-video-decoder.ts"
);
const { REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS, REMOTE_SCREEN_FIRST_SCREEN_STRIPS } = await import("../../src/lib/screen-codec-client.ts");

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const b64 = (bytes: number[]) => Buffer.from(bytes).toString("base64");

// 앱 로그로 가는 gsc 사건 — 시험마다 비우고 본다.
const screenEvents: Array<{ kind: string; [field: string]: unknown }> = [];

function hooks(log: string[]) {
  return {
    onScreenCodecEvent: (event: { kind: string }) => screenEvents.push(event),
    onFramesDone: () => {},
    onNeedsNewRun: (why: string) => log.push(`needsNewRun ${why}`),
    onFatal: (reason: string, detail: string) => log.push(`fatal ${reason}: ${detail}`),
    onStats: () => {},
    onScreenRequest: () => log.push("request"),
    onScreenReset: () => log.push("reset"),
    onScreenCodecGaveUp: () => log.push("gaveUp"),
  };
}

test("WebCodecs 가 없는 창에 H.264 실행이 오면 던지지 않고 decoderUnsupported 로 끝을 알린다", () => {
  assert.equal(typeof (globalThis as Global).VideoDecoder, "undefined");
  const log: string[] = [];
  const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log));
  decoder.startVideoRun({ runId: 1, displayId: 0, width: 1280, height: 720, fps: 60, rung: 0, boost: false, avcc: b64([1, 0x64, 0, 0x28, 0xff, 0xe1, 0, 0]) });
  assert.deepEqual(log, ["fatal decoderUnsupported: WebCodecs VideoDecoder is not available"]);
  decoder.stop();
});

test("gsc 를 포기한 뒤 호스트가 gsc 그대로인데 동영상 모드를 끄면, 지금 실행을 초기화 장부터 다시 푼다", async () => {
  const log: string[] = [];
  failFrames = true;
  const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log));
  decoder.startVideoRun({
    runId: 7,
    displayId: 0,
    width: 64,
    height: 64,
    fps: 60,
    rung: 0,
    boost: false,
    avcc: "",
    screen: { codec: "gsc1", streamHeader: b64([0x47, 0x53, 0x43, 0x31, 64, 0, 64, 0, 1]) },
  });
  for (let i = 0; i < 3; i++) {
    decoder.submitVideoFrame(true, i, new Uint8Array([1]), 10);
    await tick();
    await tick();
  }
  assert.ok(log.includes("gaveUp"), log.join("\n"));
  // 뷰어는 이것으로 "포기한 뒤 호스트가 [동영상 모드]에도 gsc 를 보낸다"를 알아채 세션을 끝낸다(RemoteViewerSession)
  assert.equal(decoder.screenCodecGaveUp(), true);
  const made = workersMade;
  log.length = 0;

  failFrames = false;
  decoder.retryScreenCodec();
  assert.equal(decoder.screenCodecGaveUp(), false);
  assert.equal(workersMade, made + 1, "Worker 를 다시 띄운다");
  assert.ok(log.includes("reset"), "초기화 장을 청한다");
  const before = painted;
  decoder.submitVideoFrame(true, 100, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.equal(painted, before + 1, "초기화 장이 그려진다");
  decoder.stop();
});

test("기둥이 여럿인 실행은 기둥마다 Worker 를 띄우고, 기둥들의 사각형을 한 장으로 그린다", async () => {
  const log: string[] = [];
  failFrames = false;
  const made = workersMade;
  const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log));
  decoder.startVideoRun({
    runId: 8,
    displayId: 0,
    width: 64,
    height: 64,
    fps: 60,
    rung: 0,
    boost: false,
    avcc: "",
    screen: { codec: "gsc1", streamHeader: b64([0x47, 0x53, 0x43, 0x31, 64, 0, 64, 0, 4]) },
  });
  assert.equal(workersMade, made + 4);
  const before = painted;
  decoder.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
  await tick();
  await tick();
  // 실행의 첫 장은 첫 화면 모으기에 걸린다 — 다음 장 요청은 그래도 곧바로 나간다
  assert.equal(painted, before, "첫 장은 모은다");
  assert.equal(log.filter((line) => line === "request").length, 2, "첫 요청 + 풀린 장 하나에 요청 하나");
  await sleep(REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS + 20);
  assert.equal(painted, before + 4, "기둥 넷의 사각형");
  decoder.stop();
});

test("gsc 실패는 사건마다 앱 로그로 한 줄 — 종류 · 몇 번째 · 단계 · 실행 · 장 · WASM 판이 실리고, 같은 사고의 꼬리 · 성공한 장은 보내지 않는다", async () => {
  const log: string[] = [];
  screenEvents.length = 0;
  failFrames = false;
  const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log));
  screenRun(decoder, 21);
  await tick();
  decoder.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.deepEqual(screenEvents, [], "그린 장은 로그가 없다");
  failFrames = true;
  // 실패 뒤에는 초기화 장(keyframe)까지 버리므로 오는 장마다 초기화 장이다 — 그것도 못 푼다
  for (let i = 1; i <= 3; i++) {
    decoder.submitVideoFrame(true, i, new Uint8Array([1]), 10);
    await tick();
    await tick();
  }
  assert.deepEqual(
    screenEvents.map(({ kind, failure, count, step, runId, simd, detail }) => ({ kind, failure, count, step, runId, simd, detail })),
    [
      { kind: "decodeFailed", failure: "corrupt", count: 1, step: "reset", runId: 21, simd: true, detail: "bad" },
      { kind: "decodeFailed", failure: "corrupt", count: 2, step: "scalarWorker", runId: 21, simd: true, detail: "bad" },
      { kind: "decodeFailed", failure: "corrupt", count: 3, step: "videoMode", runId: 21, simd: false, detail: "bad" },
    ],
  );
  assert.deepEqual(decoder.screenCodecTotals(), { simd: false, failures: 3, stalls: 0 });
  decoder.stop();
});

test("Worker 멎음은 실패 단계로 세지 않지만 사건 한 줄과 통계 누계에 남는다", async () => {
  const log: string[] = [];
  screenEvents.length = 0;
  failFrames = false;
  const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log));
  screenRun(decoder, 22);
  // 가짜 Worker 는 장을 늘 푼다 — 멎음은 1초 주기 검사(가짜 setInterval 은 돌지 않는다)를 직접 불러 만든다: 넣은 장이 5초 넘게 안 나왔다
  const stallCheck = decoder as unknown as { pending: { oldestSubmittedAtMs(): number | null }; restartStalledScreenWorker(nowMs: number): void };
  stallCheck.pending.oldestSubmittedAtMs = () => 0;
  stallCheck.restartStalledScreenWorker(REMOTE_SCREEN_WORKER_STALL_MS + 1);
  stallCheck.restartStalledScreenWorker(2 * REMOTE_SCREEN_WORKER_STALL_MS + 2);
  assert.deepEqual(screenEvents, [
    { kind: "workerStalled", count: 1, runId: 22 },
    { kind: "workerStalled", count: 2, runId: 22 },
  ]);
  assert.equal(decoder.screenCodecTotals().failures, 0, "실패 단계는 그대로");
  assert.equal(decoder.screenCodecTotals().stalls, 2);
  decoder.stop();
});

function screenRun(decoder: InstanceType<typeof RemoteVideoCanvasDecoder>, runId: number): void {
  decoder.startVideoRun({
    runId,
    displayId: 0,
    width: 64,
    height: 64,
    fps: 60,
    rung: 0,
    boost: false,
    avcc: "",
    screen: { codec: "gsc1", streamHeader: b64([0x47, 0x53, 0x43, 0x31, 64, 0, 64, 0, 1]) },
  });
}

test("첫 화면의 띠가 다 풀리면 기한 전에 한 번에 그리고, 그 뒤 장은 오는 대로 그린다", async () => {
  const log: string[] = [];
  failFrames = false;
  const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log));
  screenRun(decoder, 9);
  const before = painted;
  for (let strip = 0; strip < REMOTE_SCREEN_FIRST_SCREEN_STRIPS; strip++) {
    assert.equal(painted, before, `띠 ${strip} 전에는 그리지 않는다`);
    decoder.submitVideoFrame(strip === 0, strip, new Uint8Array([1]), 10);
    await tick();
    await tick();
  }
  assert.equal(painted, before + REMOTE_SCREEN_FIRST_SCREEN_STRIPS, "띠가 다 오자 곧바로");
  assert.equal(log.filter((line) => line === "request").length, 1 + REMOTE_SCREEN_FIRST_SCREEN_STRIPS);
  decoder.submitVideoFrame(false, 50, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.equal(painted, before + REMOTE_SCREEN_FIRST_SCREEN_STRIPS + 1, "그 뒤 장은 오는 대로");
  decoder.stop();
});

test("모으던 그림은 실행이 바뀌거나 그림을 잃으면 그리지 않는다", async () => {
  const log: string[] = [];
  failFrames = false;
  const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log));
  screenRun(decoder, 10);
  const before = painted;
  decoder.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
  await tick();
  await tick();
  // 새 실행이 왔다 — 옛 실행의 첫 장이 새 실행 위에 그려지면 안 된다. 새 실행의 첫 장도 모은다
  screenRun(decoder, 11);
  decoder.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.equal(painted, before);
  await sleep(REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS + 20);
  assert.equal(painted, before + 1, "새 실행의 장 하나만");

  // 모으는 중에 그림을 잃었다(디코드 실패) — 모은 장은 버리고, 뒤의 초기화 장은 곧바로 그린다
  screenRun(decoder, 12);
  decoder.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
  await tick();
  await tick();
  failFrames = true;
  decoder.submitVideoFrame(false, 1, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.ok(log.includes("reset"), "초기화를 청한다");
  failFrames = false;
  await sleep(REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS + 20);
  assert.equal(painted, before + 1, "모은 장은 그리지 않는다");
  decoder.submitVideoFrame(true, 2, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.equal(painted, before + 2, "초기화 장은 곧바로");
  decoder.stop();
});

test("보조 화면 창의 회복 예산은 30초에 5번 — 장부를 다음 호출에 넘기면 6번째를 막고, 30초가 지나면 다시 허락한다", () => {
  let ledger: number[] = [];
  const allowed = (nowMs: number) => {
    const plan = planRemoteVideoRecovery(ledger, nowMs);
    ledger = plan.recentAtMs;
    return plan.allowed;
  };
  for (let i = 0; i < REMOTE_VIDEO_RECOVERY_MAX; i++) assert.equal(allowed(1_000 + i), true, `${i + 1}번째`);
  assert.equal(allowed(2_000), false, "예산을 넘었다");
  assert.equal(allowed(1_000 + REMOTE_VIDEO_RECOVERY_WINDOW_MS), true, "가장 오래된 회복이 창을 벗어났다");
});

test("창 둘: 한 창이 gsc 를 3번 놓쳐 그 콜백 안에서 retryScreenCodec 을 불러도 그 창만 다시 풀고, 다른 창의 실패 셈 · 그림은 그대로다", async () => {
  const logA: string[] = [];
  const logB: string[] = [];
  const decoderB = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(logB));
  const hooksA = {
    ...hooks(logA),
    // 보조 창의 처리 — 다시 붙지 않고 같은 디코더를 처음부터 다시 띄운다
    onScreenCodecGaveUp: () => {
      logA.push("gaveUp");
      decoderA.retryScreenCodec();
    },
  };
  const decoderA = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooksA);
  screenRun(decoderA, 3);
  screenRun(decoderB, 3);
  failFrames = true;
  for (let i = 0; i < 3; i++) {
    decoderA.submitVideoFrame(true, i, new Uint8Array([1]), 10);
    await tick();
    await tick();
  }
  assert.ok(logA.includes("gaveUp"), logA.join("\n"));
  assert.equal(logA.at(-1), "reset", "포기 직후 같은 실행의 초기화 장을 청한다");
  assert.ok(!logB.includes("reset") && !logB.includes("gaveUp"), logB.join("\n"));

  failFrames = false;
  const before = painted;
  decoderA.submitVideoFrame(true, 10, new Uint8Array([1]), 10);
  decoderB.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
  await sleep(REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS + 20);
  assert.equal(painted, before + 2, "두 창 모두 그린다");
  // A 의 실패 셈은 비워졌다 — 한 번 더 놓쳐도 포기가 아니라 초기화 장이다
  logA.length = 0;
  failFrames = true;
  decoderA.submitVideoFrame(false, 11, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.deepEqual(logA.filter((l) => l !== "request"), ["reset"]);
  failFrames = false;
  decoderA.stop();
  decoderB.stop();
});
