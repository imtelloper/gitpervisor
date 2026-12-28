// RemoteVideoCanvasDecoder 의 끝 처리와 stc 복구 사다리 — 창 없이 돌린다(canvas · Worker · 타이머는 가짜, 사다리의 시계도 가짜). `npm run test:unit`.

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

// 가짜 Worker(기둥 하나) — open 은 받고, 장은 `failFrames` 인 동안 못 풀고 아니면 64×64 한 사각형으로 푼다. 마지막 open 이 스칼라 판을 청했나도 적는다.
let workersMade = 0;
let failFrames = true;
let lastOpenScalar: boolean | null = null;
type WorkerMessage = { kind: string; runId: number; seq?: number; tsMs?: number; scalar?: boolean; column?: number };
g.Worker = class {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: unknown = null;
  private column = 0;
  constructor() {
    workersMade += 1;
  }
  postMessage(m: WorkerMessage): void {
    if (m.kind === "open") lastOpenScalar = m.scalar ?? null;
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

const { planRemoteVideoRecovery, RemoteScreenLadderMemory, RemoteVideoCanvasDecoder, REMOTE_SCREEN_RECOVERING_NOTICE_MS, REMOTE_SCREEN_WORKER_STALL_MS, REMOTE_VIDEO_RECOVERY_MAX, REMOTE_VIDEO_RECOVERY_WINDOW_MS } =
  await import("../../src/lib/remote-video-decoder.ts");
const { REMOTE_SCREEN_CLEAN_RESET_MS, REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS, REMOTE_SCREEN_FIRST_SCREEN_STRIPS } = await import("../../src/lib/screen-codec-client.ts");

type Decoder = InstanceType<typeof RemoteVideoCanvasDecoder>;
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const b64 = (bytes: number[]) => Buffer.from(bytes).toString("base64");
const silenceWarnings = () => {
  const warned = console.warn;
  console.warn = () => {};
  return () => {
    console.warn = warned;
  };
};

// 앱 로그로 가는 stc 사건 — 시험마다 비우고 본다.
const screenEvents: Array<{ kind: string; [field: string]: unknown }> = [];
let lastGiveUp: unknown = null;

function hooks(log: string[]) {
  return {
    onScreenCodecEvent: (event: { kind: string }) => screenEvents.push(event),
    onFramesDone: () => {},
    onNeedsNewRun: (why: string) => log.push(`needsNewRun ${why}`),
    onFatal: (reason: string, detail: string) => log.push(`fatal ${reason}: ${detail}`),
    onStats: () => {},
    onScreenRequest: () => log.push("request"),
    onScreenReset: () => log.push("reset"),
    onScreenCodecGaveUp: (giveUp: unknown) => {
      lastGiveUp = giveUp;
      log.push("gaveUp");
    },
    onScreenScalarChosen: () => log.push("scalar"),
    onScreenRecovering: (recovering: boolean) => log.push(`recovering ${recovering}`),
  };
}

/** 사다리의 시계 — 시험이 직접 옮긴다. */
function fakeClock() {
  const clock = { ms: 0, now: () => clock.ms };
  return clock;
}

function newDecoder(log: string[], options: { screenScalar?: boolean; screenLadder?: InstanceType<typeof RemoteScreenLadderMemory>; now?: () => number } = {}): Decoder {
  return new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, hooks(log), options);
}

function screenRun(decoder: Decoder, runId: number): void {
  decoder.startVideoRun({
    runId,
    displayId: 0,
    width: 64,
    height: 64,
    fps: 60,
    rung: 0,
    boost: false,
    avcc: "",
    screen: { codec: "stc1", streamHeader: b64([0x53, 0x54, 0x43, 0x31, 64, 0, 64, 0, 1]) },
  });
}

/** 초기화 장 하나를 넣고 Worker 의 답까지 기다린다(실패 뒤에는 초기화 장만 Worker 로 간다). */
async function submitKeyframe(decoder: Decoder, tsMs: number): Promise<void> {
  decoder.submitVideoFrame(true, tsMs, new Uint8Array([1]), 10);
  await tick();
  await tick();
}

const steps = () => screenEvents.filter((e) => e.kind === "decodeFailed").map((e) => e.step);

test("WebCodecs 가 없는 창에 H.264 실행이 오면 던지지 않고 decoderUnsupported 로 끝을 알린다", () => {
  assert.equal(typeof (globalThis as Global).VideoDecoder, "undefined");
  const log: string[] = [];
  const decoder = newDecoder(log);
  decoder.startVideoRun({ runId: 1, displayId: 0, width: 1280, height: 720, fps: 60, rung: 0, boost: false, avcc: b64([1, 0x64, 0, 0x28, 0xff, 0xe1, 0, 0]) });
  assert.deepEqual(log, ["fatal decoderUnsupported: WebCodecs VideoDecoder is not available"]);
  decoder.stop();
});

test("U1 ~ U5 되풀이한 디코드 실패: 초기화 → 스칼라 Worker → 새 Worker 둘 → 새 실행 → 그 실행에서 30초 안에 또 → 끝(요약)", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  screenEvents.length = 0;
  lastGiveUp = null;
  failFrames = true;
  const clock = fakeClock();
  const decoder = newDecoder(log, { now: clock.now });
  screenRun(decoder, 21);
  await tick();
  const made = workersMade;
  const workersAfter: number[] = [];
  for (let i = 1; i <= 5; i++) {
    clock.ms += 1_000;
    await submitKeyframe(decoder, i);
    workersAfter.push(workersMade - made);
  }
  assert.deepEqual(steps(), ["reset", "scalarWorker", "freshWorker", "freshWorker", "newRun"]);
  // U1 초기화만(Worker 그대로) · U2 스칼라 Worker · U3 새 Worker 둘 · U4' 새 실행은 Worker 를 버리고 새 실행이 열 때 띄운다
  assert.deepEqual(workersAfter, [0, 1, 2, 3, 3]);
  assert.equal(lastOpenScalar, true, "3 · 4번째의 새 Worker 도 스칼라 판이다");
  assert.equal(log.filter((l) => l === "scalar").length, 1, "스칼라 선택을 한 번 알린다(탭이 기억한다)");
  assert.equal(log.filter((l) => l.startsWith("needsNewRun")).length, 1);
  assert.deepEqual(
    screenEvents.map(({ count, simd }) => ({ count, simd })),
    [1, 2, 3, 4, 5].map((count) => ({ count, simd: count <= 2 })),
  );
  // 새 실행을 기다리는 동안 옛 실행의 장은 풀지 않는다(실패로 세지 않는다)
  await submitKeyframe(decoder, 6);
  assert.equal(steps().length, 5);

  // U5 새 실행이 와서 30초 안에 또 실패 → 끝
  clock.ms += 5_000;
  screenRun(decoder, 22);
  await tick();
  await submitKeyframe(decoder, 0);
  assert.deepEqual(steps().slice(5), ["giveUp"]);
  assert.ok(log.includes("gaveUp"), log.join("\n"));
  assert.deepEqual(lastGiveUp, { summary: { checksum: 0, sequence: 0, stalled: 0, error: 6, scalar: true }, loadDetail: null });
  // 뷰어는 이것으로 "포기한 뒤 호스트가 H.264 안전망에도 stc 를 보낸다"를 알아채 세션을 끝낸다(RemoteViewerSession)
  assert.deepEqual(decoder.screenCodecGaveUp(), lastGiveUp);
  assert.deepEqual(decoder.screenCodecTotals(), { simd: false, failures: 6, stalls: 0 });
  decoder.stop();
  restore();
});

test("U4 Worker 회복 예산(30초에 5번)이 다 찼으면 3번째에 곧바로 새 실행을 청한다", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  screenEvents.length = 0;
  failFrames = true;
  const clock = fakeClock();
  clock.ms = 100_000;
  const decoder = newDecoder(log, { now: clock.now });
  screenRun(decoder, 30);
  await tick();
  await submitKeyframe(decoder, 1);
  await submitKeyframe(decoder, 2);
  // 앞의 회복이 30초 안에 다섯 번 있었다
  (decoder as unknown as { screenLadder: { recoveryAtMs: number[] } }).screenLadder.recoveryAtMs = Array.from({ length: REMOTE_VIDEO_RECOVERY_MAX }, () => clock.ms - 1_000);
  await submitKeyframe(decoder, 3);
  assert.deepEqual(steps(), ["reset", "scalarWorker", "newRun"]);
  assert.equal(log.filter((l) => l.startsWith("needsNewRun")).length, 1);
  decoder.stop();
  restore();
});

test("U6 깨끗한 60초(실패 없이 60초, 그 사이 그린 장)가 지나면 사다리를 처음부터 — 스칼라 선택은 남는다", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  screenEvents.length = 0;
  failFrames = true;
  const clock = fakeClock();
  const decoder = newDecoder(log, { now: clock.now });
  screenRun(decoder, 40);
  await tick();
  await submitKeyframe(decoder, 1);
  await submitKeyframe(decoder, 2);
  failFrames = false;
  await submitKeyframe(decoder, 3);
  clock.ms += REMOTE_SCREEN_CLEAN_RESET_MS;
  failFrames = true;
  await submitKeyframe(decoder, 4);
  await submitKeyframe(decoder, 5);
  assert.deepEqual(steps(), ["reset", "scalarWorker", "reset", "freshWorker"]);
  assert.deepEqual(
    screenEvents.map((e) => e.count),
    [1, 2, 1, 2],
  );
  decoder.stop();
  restore();
});

test("U7 Worker 멎음도 센다 — 멎음만 되풀이해도 사다리 끝에 닿고 요약에 멎음으로 남는다", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  screenEvents.length = 0;
  lastGiveUp = null;
  failFrames = false;
  const clock = fakeClock();
  const decoder = newDecoder(log, { now: clock.now });
  screenRun(decoder, 50);
  await tick();
  // 가짜 Worker 는 장을 늘 푼다 — 멎음은 1초 주기 검사(가짜 setInterval 은 돌지 않는다)를 직접 불러 만든다: 넣은 장이 5초 넘게 안 나왔다
  const stallCheck = decoder as unknown as { pending: { oldestSubmittedAtMs(): number | null }; restartStalledScreenWorker(nowMs: number): void };
  stallCheck.pending.oldestSubmittedAtMs = () => 0;
  const made = workersMade;
  for (let i = 1; i <= 5; i++) {
    clock.ms += 1_000;
    stallCheck.restartStalledScreenWorker(REMOTE_SCREEN_WORKER_STALL_MS + i);
  }
  assert.deepEqual(steps(), ["freshWorker", "scalarWorker", "freshWorker", "freshWorker", "newRun"]);
  assert.equal(workersMade - made, 4, "멎은 Worker 는 매번 버리고 새로(새 실행 단계는 새 실행이 열 때)");
  assert.ok(screenEvents.every((e) => e.failure === "stall"));
  // 새 실행을 기다리는 동안은 Worker 가 없어 멎음 검사도 쉰다
  stallCheck.restartStalledScreenWorker(REMOTE_SCREEN_WORKER_STALL_MS + 10);
  assert.equal(steps().length, 5);
  screenRun(decoder, 51);
  stallCheck.restartStalledScreenWorker(REMOTE_SCREEN_WORKER_STALL_MS + 11);
  assert.deepEqual(steps().slice(5), ["giveUp"]);
  assert.deepEqual(lastGiveUp, { summary: { checksum: 0, sequence: 0, stalled: 6, error: 0, scalar: true }, loadDetail: null });
  const totals = decoder.screenCodecTotals();
  assert.deepEqual([totals.failures, totals.stalls], [0, 6]);
  decoder.stop();
  restore();
});

test("U10 탭이 기억한 스칼라 선택으로 만든 디코더는 처음부터 스칼라 판이고, 2번째 실패는 스칼라를 다시 고르지 않고 새 Worker 다", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  screenEvents.length = 0;
  failFrames = true;
  lastOpenScalar = null;
  const decoder = newDecoder(log, { screenScalar: true, now: fakeClock().now });
  screenRun(decoder, 60);
  await tick();
  assert.equal(lastOpenScalar, true);
  await submitKeyframe(decoder, 1);
  await submitKeyframe(decoder, 2);
  assert.deepEqual(steps(), ["reset", "freshWorker"]);
  assert.ok(!log.includes("scalar"));
  assert.equal(lastOpenScalar, true);
  decoder.stop();
  restore();
});

test("초기화 장을 1초 넘게 기다리면 '다시 받는 중'을 알리고, 그림이 돌아오면 거둔다 — 바뀔 때만 한 번씩", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  failFrames = true;
  const clock = fakeClock();
  const decoder = newDecoder(log, { now: clock.now });
  const interval = decoder as unknown as { onInterval(): void };
  screenRun(decoder, 70);
  await tick();
  await submitKeyframe(decoder, 1);
  clock.ms = REMOTE_SCREEN_RECOVERING_NOTICE_MS - 1;
  interval.onInterval();
  assert.ok(!log.some((l) => l.startsWith("recovering")));
  clock.ms = REMOTE_SCREEN_RECOVERING_NOTICE_MS;
  interval.onInterval();
  interval.onInterval();
  assert.deepEqual(log.filter((l) => l.startsWith("recovering")), ["recovering true"]);
  failFrames = false;
  await submitKeyframe(decoder, 2);
  assert.deepEqual(log.filter((l) => l.startsWith("recovering")), ["recovering true", "recovering false"]);
  decoder.stop();
  restore();
});

test("사다리 끝 뒤 사용자가 단계를 다시 고르면(retryScreenCodec) 지금 실행을 초기화 장부터 다시 푼다 — 스칼라 선택은 남는다", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  failFrames = true;
  const decoder = newDecoder(log, { now: fakeClock().now });
  screenRun(decoder, 7);
  await tick();
  for (let i = 1; i <= 5; i++) await submitKeyframe(decoder, i);
  screenRun(decoder, 8);
  await tick();
  await submitKeyframe(decoder, 0);
  assert.ok(log.includes("gaveUp"), log.join("\n"));
  const made = workersMade;
  log.length = 0;

  failFrames = false;
  decoder.retryScreenCodec();
  assert.equal(decoder.screenCodecGaveUp(), null);
  assert.equal(workersMade, made + 1, "Worker 를 다시 띄운다");
  assert.equal(lastOpenScalar, true, "스칼라 선택은 탭이 기억한다 — 비우지 않는다");
  assert.ok(log.includes("reset"), "초기화 장을 청한다");
  const before = painted;
  await submitKeyframe(decoder, 100);
  await sleep(REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS + 20);
  assert.equal(painted, before + 1, "초기화 장이 그려진다");
  // 사다리도 처음부터다 — 한 번 더 놓치면 초기화 장
  screenEvents.length = 0;
  failFrames = true;
  await submitKeyframe(decoder, 101);
  assert.deepEqual(steps(), ["reset"]);
  decoder.stop();
  restore();
});

test("기둥이 여럿인 실행은 기둥마다 Worker 를 띄우고, 기둥들의 사각형을 한 장으로 그린다", async () => {
  const log: string[] = [];
  failFrames = false;
  const made = workersMade;
  const decoder = newDecoder(log);
  decoder.startVideoRun({
    runId: 8,
    displayId: 0,
    width: 64,
    height: 64,
    fps: 60,
    rung: 0,
    boost: false,
    avcc: "",
    screen: { codec: "stc1", streamHeader: b64([0x53, 0x54, 0x43, 0x31, 64, 0, 64, 0, 4]) },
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

test("stc 실패는 사건마다 앱 로그로 한 줄 — 종류 · 횟수 · 단계 · 실행 · WASM 판이 실리고, 같은 사고의 꼬리 · 성공한 장은 보내지 않는다", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  screenEvents.length = 0;
  failFrames = false;
  const decoder = newDecoder(log, { now: fakeClock().now });
  screenRun(decoder, 21);
  await tick();
  await submitKeyframe(decoder, 0);
  assert.deepEqual(screenEvents, [], "그린 장은 로그가 없다");
  failFrames = true;
  // 실패 뒤에는 초기화 장(keyframe)까지 버린다 — 델타는 Worker 로 가지 않아 새 사고가 아니다
  await submitKeyframe(decoder, 1);
  decoder.submitVideoFrame(false, 2, new Uint8Array([1]), 10);
  await tick();
  await tick();
  await submitKeyframe(decoder, 3);
  assert.deepEqual(
    screenEvents.map(({ kind, failure, count, step, runId, simd, detail }) => ({ kind, failure, count, step, runId, simd, detail })),
    [
      { kind: "decodeFailed", failure: "corrupt", count: 1, step: "reset", runId: 21, simd: true, detail: "bad" },
      { kind: "decodeFailed", failure: "corrupt", count: 2, step: "scalarWorker", runId: 21, simd: true, detail: "bad" },
    ],
  );
  assert.deepEqual(decoder.screenCodecTotals(), { simd: false, failures: 2, stalls: 0 });
  decoder.stop();
  restore();
});

test("첫 화면의 띠가 다 풀리면 기한 전에 한 번에 그리고, 그 뒤 장은 오는 대로 그린다", async () => {
  const log: string[] = [];
  failFrames = false;
  const decoder = newDecoder(log);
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

test("동영상 · 큰 블록 프로필(stc2 · stc3) 실행도 같은 Worker 로 풀어 그리고 통계에 그 이름을 싣는다 — 모르는 이름은 끊는다", async () => {
  const runs = [
    // 머리 `STC2` · 64x64 · 기둥 둘 · 프로필 1 — 기둥 수는 프로필 머리에서도 아홉째 바이트다. `STC3` 은 크기까지뿐이고 기둥 하나다
    { codec: "stc2", header: [0x53, 0x54, 0x43, 0x32, 64, 0, 64, 0, 2, 1], workers: 2 },
    { codec: "stc3", header: [0x53, 0x54, 0x43, 0x33, 64, 0, 64, 0], workers: 1 },
  ];
  for (const { codec, header, workers } of runs) {
    const log: string[] = [];
    const codecs: (string | null)[] = [];
    failFrames = false;
    const decoder = new RemoteVideoCanvasDecoder(canvas as unknown as HTMLCanvasElement, { maxWidth: 3840, maxHeight: 2160 }, { ...hooks(log), onStats: (stats) => codecs.push(stats.codec) }, {});
    const made = workersMade;
    decoder.startVideoRun({ runId: 3, displayId: 0, width: 64, height: 64, fps: 60, rung: 0, boost: false, avcc: "", screen: { codec, streamHeader: b64(header) } });
    assert.equal(workersMade, made + workers, codec);
    const before = painted;
    decoder.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
    await sleep(REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS + 20);
    assert.ok(painted > before, `${codec}: 그렸다`);
    // 가짜 setInterval 은 돌지 않는다 — 1초 주기의 통계를 직접 부른다
    const statsTick = decoder as unknown as { statsDueAtMs: number; onInterval(): void };
    statsTick.statsDueAtMs = 0;
    statsTick.onInterval();
    assert.deepEqual(codecs, [codec]);
    decoder.stop();
    assert.deepEqual(log.filter((line) => line.startsWith("fatal")), [], codec);
  }

  const unknown: string[] = [];
  const other = newDecoder(unknown);
  other.startVideoRun({ runId: 4, displayId: 0, width: 64, height: 64, fps: 60, rung: 0, boost: false, avcc: "", screen: { codec: "stc9", streamHeader: b64([0x53, 0x54, 0x43, 0x31, 64, 0, 64, 0, 1]) } });
  assert.ok(unknown.some((line) => line.startsWith("fatal protocolViolation")), JSON.stringify(unknown));
  other.stop();
});

test("모으던 그림은 실행이 바뀌거나 그림을 잃으면 그리지 않는다", async () => {
  const restore = silenceWarnings();
  const log: string[] = [];
  failFrames = false;
  const decoder = newDecoder(log);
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
  restore();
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

test("창 둘: 한 창의 사다리는 그 창만 — 다른 창의 실패 횟수 · 그림은 그대로다", async () => {
  const restore = silenceWarnings();
  const logA: string[] = [];
  const logB: string[] = [];
  screenEvents.length = 0;
  const decoderB = newDecoder(logB, { now: fakeClock().now });
  const decoderA = newDecoder(logA, { now: fakeClock().now });
  screenRun(decoderA, 3);
  screenRun(decoderB, 3);
  failFrames = true;
  for (let i = 0; i < 3; i++) await submitKeyframe(decoderA, i);
  assert.deepEqual(steps(), ["reset", "scalarWorker", "freshWorker"]);
  assert.ok(!logB.includes("reset") && !logB.includes("scalar"), logB.join("\n"));

  failFrames = false;
  const before = painted;
  decoderA.submitVideoFrame(true, 10, new Uint8Array([1]), 10);
  decoderB.submitVideoFrame(true, 0, new Uint8Array([1]), 10);
  await sleep(REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS + 20);
  assert.equal(painted, before + 2, "두 창 모두 그린다");
  // A 는 자기 횟수를 잇고(깨끗한 60초가 아니다), B 의 첫 실패는 초기화 장이다
  screenEvents.length = 0;
  failFrames = true;
  await submitKeyframe(decoderA, 11);
  decoderB.submitVideoFrame(false, 1, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.deepEqual(screenEvents.map((e) => [e.count, e.step]), [
    [4, "freshWorker"],
    [1, "reset"],
  ]);
  failFrames = false;
  decoderA.stop();
  decoderB.stop();
  restore();
});

test("보조 창: 사다리의 새 실행 단계가 다시 붙어 디코더를 새로 만들어도 횟수 · 누계가 이어져 끝에 닿는다 — [다시 보기]는 처음부터", async () => {
  const restore = silenceWarnings();
  screenEvents.length = 0;
  lastGiveUp = null;
  failFrames = true;
  const clock = fakeClock();
  // RemoteViewerViewWindow 가 쥐는 것 — 붙기마다 새 디코더에 넘긴다
  const ladder = new RemoteScreenLadderMemory();
  const firstLog: string[] = [];
  const first = newDecoder(firstLog, { screenScalar: false, screenLadder: ladder, now: clock.now });
  screenRun(first, 1);
  await tick();
  for (let i = 1; i <= 5; i++) {
    clock.ms += 1_000;
    await submitKeyframe(first, i);
  }
  assert.deepEqual(steps(), ["reset", "scalarWorker", "freshWorker", "freshWorker", "newRun"]);
  first.stop();

  // 다시 붙기 = 새 디코더 · 새 실행. 그 실행에서 30초 안에 또 실패하면 끝이다(새 디코더라고 1번째로 돌아가지 않는다)
  const secondLog: string[] = [];
  clock.ms += 5_000;
  const second = newDecoder(secondLog, { screenScalar: true, screenLadder: ladder, now: clock.now });
  screenRun(second, 2);
  await tick();
  await submitKeyframe(second, 0);
  assert.deepEqual(steps().slice(5), ["giveUp"]);
  assert.ok(secondLog.includes("gaveUp"), secondLog.join("\n"));
  assert.deepEqual(lastGiveUp, { summary: { checksum: 0, sequence: 0, stalled: 0, error: 6, scalar: true }, loadDetail: null }, "요약은 두 디코더의 누계");
  second.stop();

  // [다시 보기]
  ladder.restart();
  screenEvents.length = 0;
  const third = newDecoder([], { screenScalar: true, screenLadder: ladder, now: clock.now });
  screenRun(third, 3);
  await tick();
  await submitKeyframe(third, 0);
  assert.deepEqual(screenEvents.map((e) => [e.count, e.step]), [[1, "reset"]]);
  assert.equal(third.screenCodecTotals().failures, 7, "누계는 남는다");
  third.stop();
  failFrames = false;
  restore();
});
