// 원격 뷰어의 화면 코덱 결함 주입(src/lib/remote-screen-fault.ts) — 개발 빌드 전용이라 주입하는 자리가 전부 `import.meta.env?.DEV` 분기
// 안이다. node 에는 `import.meta.env` 가 없어 그 분기가 늘 꺼지므로, 디코더 · Worker 는 그 표현을 `true` 로 바꾼 사본(개발 빌드와 같은
// 코드)을 임시 폴더에 두고 불러 잰다. Worker 는 진짜 WASM 을 올린다(test:unit 의 pretest 가 굽는다). `npm run test:unit`.

import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import { corruptRemoteScreenFrame, parseRemoteScreenFault, remoteScreenFaultFrameAction, remoteScreenWorkerFault } from "../../src/lib/remote-screen-fault.ts";

const LIB = fileURLToPath(new URL("../../src/lib/", import.meta.url));
const DEV_GUARD = "import.meta.env?.DEV";

// ── 순수 함수 ───────────────────────────────────────────────────────────────

test("주입 값을 읽는다 — 틀린 값은 null", () => {
  assert.deepEqual(parseRemoteScreenFault("corrupt@3"), { kind: "corrupt", at: 3, every: null });
  assert.deepEqual(parseRemoteScreenFault(" corrupt@every:4 "), { kind: "corrupt", at: 0, every: 4 });
  assert.deepEqual(parseRemoteScreenFault("drop@2"), { kind: "drop", at: 2 });
  assert.deepEqual(parseRemoteScreenFault("stall@1"), { kind: "stall", at: 1 });
  assert.deepEqual(parseRemoteScreenFault("trap@5"), { kind: "trap", at: 5 });
  assert.deepEqual(parseRemoteScreenFault("slow@250"), { kind: "slow", ms: 250 });
  assert.deepEqual(parseRemoteScreenFault("load"), { kind: "load", simdOnly: false });
  assert.deepEqual(parseRemoteScreenFault("loadSimd"), { kind: "load", simdOnly: true });
  for (const bad of ["", "corrupt", "corrupt@0", "drop@every:2", "stall@-1", "trap@1.5", "gsc-corrupt@1", "load@1", "slow@x"]) {
    assert.equal(parseRemoteScreenFault(bad), null, bad);
  }
});

test("장 번호마다 할 일 — corrupt 는 그 장(또는 배수 번째마다), drop 은 그 장만, Worker 주입은 메인 스레드에서 아무것도 안 한다", () => {
  const actions = (text: string) => [1, 2, 3, 4, 5, 6].map((n) => remoteScreenFaultFrameAction(parseRemoteScreenFault(text)!, n));
  assert.deepEqual(actions("corrupt@2"), [null, "corrupt", null, null, null, null]);
  assert.deepEqual(actions("corrupt@every:3"), [null, null, "corrupt", null, null, "corrupt"]);
  assert.deepEqual(actions("drop@4"), [null, null, null, "drop", null, null]);
  assert.deepEqual(actions("stall@1"), [null, null, null, null, null, null]);
  assert.equal(remoteScreenWorkerFault(parseRemoteScreenFault("corrupt@1")), null);
  assert.deepEqual(remoteScreenWorkerFault(parseRemoteScreenFault("slow@9")), { kind: "slow", ms: 9 });
  const frame = new Uint8Array([1, 2, 3, 4, 5]);
  assert.deepEqual([...corruptRemoteScreenFrame(frame)], [1, 2, 3 ^ 0x5a, 4, 5]);
  assert.deepEqual([...frame], [1, 2, 3, 4, 5], "the submitted frame is not changed in place");
});

// ── 개발 빌드 사본 ──────────────────────────────────────────────────────────

const devCopy = mkdtempSync(join(tmpdir(), "gpv-remote-fault-test-"));
after(() => rmSync(devCopy, { recursive: true, force: true }));
for (const [file, guarded] of [
  ["remote-video-decoder.ts", true],
  ["screen-codec-client.ts", true],
  ["screen-codec.worker.ts", true],
  ["remote-screen-fault.ts", false],
  ["platform.ts", false],
] as const) {
  const source = readFileSync(join(LIB, file), "utf8");
  // 분기가 사라지면 이 사본은 릴리스와 같은 코드다 — 그러면 아래 시험이 주입 없이 돌아 헛것이 된다
  if (guarded) assert.ok(source.includes(DEV_GUARD), `${file}: ${DEV_GUARD} is gone — update this test`);
  writeFileSync(join(devCopy, file), source.replaceAll(DEV_GUARD, "true"));
}
mkdirSync(join(devCopy, "screen-codec-wasm"));
for (const file of ["gsc-relaxed.wasm", "gsc-simd.wasm", "gsc-scalar.wasm"]) copyFileSync(join(LIB, "screen-codec-wasm", file), join(devCopy, "screen-codec-wasm", file));
let devImports = 0;
/** 부를 때마다 새 모듈(모듈 전역 상태가 시험끼리 섞이지 않게). */
const importDevCopy = (file: string) => import(`${pathToFileURL(join(devCopy, file)).href}?n=${++devImports}`);

type Global = Record<string, unknown>;
const g = globalThis as unknown as Global;
// Worker 가 WASM 을 받는 fetch — node 의 fetch 는 file: 을 받지 않는다
g.fetch = async (url: URL) => {
  const bytes = new Uint8Array(readFileSync(fileURLToPath(url)));
  return { ok: true, status: 200, arrayBuffer: async () => bytes.buffer };
};

const header64 = () => new Uint8Array([0x47, 0x53, 0x43, 0x31, 64, 0, 64, 0, 1]).buffer;
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** 개발 빌드의 Worker 하나 — 보낸 것을 받은 순서대로 풀고 답을 모은다. */
async function devWorker() {
  const replies: Array<{ kind: string; [field: string]: unknown }> = [];
  const workerSelf: { onmessage: ((e: { data: unknown }) => void) | null; postMessage: (m: { kind: string }) => void } = {
    onmessage: null,
    postMessage: (m) => replies.push(m),
  };
  g.self = workerSelf;
  await importDevCopy("screen-codec.worker.ts");
  const send = (data: unknown) => workerSelf.onmessage!({ data });
  return {
    replies,
    open: (fault: unknown, scalar = false) => send({ kind: "open", runId: 1, streamHeader: header64(), scalar, column: 0, fault }),
    frame: (seq: number) => send({ kind: "frame", runId: 1, seq, tsMs: seq, bytes: new ArrayBuffer(4) }),
    async until(count: number) {
      for (let waited = 0; replies.length < count && waited < 5_000; waited += 5) await sleep(5);
      return replies.map((r) => (r.kind === "broken" ? `broken:${r.stage}` : r.kind));
    },
  };
}

test("Worker 주입 없음: 열리고(SIMD) 엉터리 장은 failed 로 답한다", async () => {
  const worker = await devWorker();
  worker.open(undefined);
  worker.frame(1);
  assert.deepEqual(await worker.until(2), ["opened", "failed"]);
  assert.equal(worker.replies[0].simd, true);
});

test("trap@2: 둘째 장에서 Worker 가 멈춘다 — WASM trap 과 같은 broken(decode)", async () => {
  const worker = await devWorker();
  worker.open({ kind: "trap", at: 2 });
  worker.frame(1);
  worker.frame(2);
  assert.deepEqual(await worker.until(3), ["opened", "failed", "broken:decode"]);
  assert.match(String(worker.replies[2].error), /^RuntimeError: unreachable \(fault injection trap@2\)/);
});

test("stall@2: 둘째 장부터 답하지 않는다", async () => {
  const worker = await devWorker();
  worker.open({ kind: "stall", at: 2 });
  for (const seq of [1, 2, 3]) worker.frame(seq);
  assert.deepEqual(await worker.until(2), ["opened", "failed"]);
  await sleep(200);
  assert.equal(worker.replies.length, 2, "a stalled worker answered");
});

test("slow@150: 장마다 그만큼 늦게 답한다", async () => {
  const worker = await devWorker();
  worker.open({ kind: "slow", ms: 150 });
  await worker.until(1);
  const sentAt = performance.now();
  worker.frame(1);
  assert.deepEqual(await worker.until(2), ["opened", "failed"]);
  assert.ok(performance.now() - sentAt >= 140, `answered after ${performance.now() - sentAt} ms`);
});

test("load: WASM 을 못 올린다 — broken(load). loadSimd 는 SIMD 판만 못 올리고 스칼라 판은 열린다", async () => {
  const both = await devWorker();
  both.open({ kind: "load", simdOnly: false }, true);
  assert.deepEqual(await both.until(1), ["broken:load"]);
  const simd = await devWorker();
  simd.open({ kind: "load", simdOnly: true });
  assert.deepEqual(await simd.until(1), ["broken:load"]);
  const scalar = await devWorker();
  scalar.open({ kind: "load", simdOnly: true }, true);
  scalar.frame(1);
  assert.deepEqual(await scalar.until(2), ["opened", "failed"], "the scalar worker loads and keeps decoding");
  assert.equal(scalar.replies[0].simd, false);
});

// ── 개발 빌드의 디코더(메인 스레드 주입) ────────────────────────────────────

g.window = { setInterval: () => 1, clearInterval: () => {}, setTimeout: () => 1, clearTimeout: () => {}, devicePixelRatio: 1 };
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
const canvas = { width: 0, height: 0, style: {}, parentElement: { clientWidth: 100, clientHeight: 100 }, getContext: () => ({ putImageData: () => {}, drawImage: () => {} }) };
let storedFault: string | null = null;
g.localStorage = { getItem: (key: string) => (key === "gpv.remoteFault" ? storedFault : null) };
// 가짜 Worker — 보낸 메시지를 모으고 장은 늘 64×64 한 사각형으로 푼다
const posted: Array<{ kind: string; seq?: number; bytes?: ArrayBuffer; fault?: unknown }> = [];
g.Worker = class {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: unknown = null;
  postMessage(m: { kind: string; runId: number; seq?: number; tsMs?: number; scalar?: boolean }): void {
    posted.push(m);
    queueMicrotask(() => {
      if (m.kind === "open") this.onmessage?.({ data: { kind: "opened", runId: m.runId, column: 0, width: 64, height: 64, simd: !m.scalar } });
      else {
        const decoded = { kind: "decoded", runId: m.runId, column: 0, seq: m.seq, tsMs: m.tsMs, width: 64, height: 64, rects: new Uint32Array([0, 0, 64, 64]), rgba: new ArrayBuffer(64 * 64 * 4), decodeMs: 1 };
        this.onmessage?.({ data: decoded });
      }
    });
  }
  terminate(): void {}
};

/** 주입 값 `fault` 로 개발 빌드의 디코더를 만들고 gsc 장 `count` 개(장 i 의 내용은 [i, i, i])를 넣은 뒤 Worker 로 간 것을 돌려준다. */
async function devDecoderFrames(fault: string | null, count: number) {
  storedFault = fault;
  posted.length = 0;
  const { RemoteVideoCanvasDecoder } = await importDevCopy("remote-video-decoder.ts");
  const warned = console.warn;
  console.warn = () => {};
  const hooks = {
    onScreenCodecEvent: () => {},
    onFramesDone: () => {},
    onNeedsNewRun: () => {},
    onFatal: (reason: string, detail: string) => assert.fail(`fatal ${reason}: ${detail}`),
    onStats: () => {},
    onScreenRequest: () => {},
    onScreenReset: () => {},
    onScreenCodecGaveUp: () => {},
    onScreenScalarChosen: () => {},
    onScreenRecovering: () => {},
  };
  const decoder = new RemoteVideoCanvasDecoder(canvas, { maxWidth: 3840, maxHeight: 2160 }, hooks);
  console.warn = warned;
  const streamHeader = Buffer.from([0x47, 0x53, 0x43, 0x31, 64, 0, 64, 0, 1]).toString("base64");
  decoder.startVideoRun({ runId: 7, displayId: 0, width: 64, height: 64, fps: 60, rung: 0, boost: false, avcc: "", screen: { codec: "gsc1", streamHeader } });
  for (let i = 1; i <= count; i++) {
    await sleep(0);
    decoder.submitVideoFrame(true, i, new Uint8Array([i, i, i]), 10);
  }
  await sleep(0);
  decoder.stop();
  return {
    open: posted.find((m) => m.kind === "open"),
    frames: posted.filter((m) => m.kind === "frame").map((m) => ({ seq: m.seq, bytes: [...new Uint8Array(m.bytes!)] })),
  };
}

test("개발 빌드 drop@2: 둘째 장은 Worker 에 가지 않고, 다음 장이 순번을 이어받는다(디코더 안의 순번이 어긋난다)", async () => {
  const { frames } = await devDecoderFrames("drop@2", 3);
  assert.deepEqual(frames, [
    { seq: 1, bytes: [1, 1, 1] },
    { seq: 2, bytes: [3, 3, 3] },
  ]);
});

test("개발 빌드 corrupt@2: 둘째 장의 가운데 바이트만 뒤집혀 Worker 로 간다", async () => {
  const { frames } = await devDecoderFrames("corrupt@2", 3);
  assert.deepEqual(frames, [
    { seq: 1, bytes: [1, 1, 1] },
    { seq: 2, bytes: [2, 2 ^ 0x5a, 2] },
    { seq: 3, bytes: [3, 3, 3] },
  ]);
});

test("개발 빌드: Worker 주입은 open 메시지에 실리고, 메인 스레드 주입 · 주입 없음 · 틀린 값은 싣지 않는다", async () => {
  assert.deepEqual((await devDecoderFrames("stall@3", 0)).open?.fault, { kind: "stall", at: 3 });
  for (const fault of ["corrupt@1", null, "nonsense"]) {
    const { open, frames } = await devDecoderFrames(fault, 2);
    assert.equal(open && "fault" in open, false, String(fault));
    if (fault !== "corrupt@1") assert.deepEqual(frames.map((f) => f.bytes), [[1, 1, 1], [2, 2, 2]], String(fault));
  }
});

// ── 주입 → 앱 로그 사건(개발 빌드의 디코더 + 진짜 Worker 코드 · WASM) ─────────

/** 모듈은 불러올 때 전역 `self` 에 onmessage 를 건다 — Worker 를 잇달아 만들면 서로의 self 를 덮지 않게 하나씩 불러온다. */
let devWorkerImports: Promise<unknown> = Promise.resolve();

/** 개발 빌드의 Worker 모듈을 이 스레드에서 돌리는 가짜 Worker — 살아 있는 Worker 가 하나일 때만 맞다(모듈은 답할 때도 전역 `self` 를 쓴다). */
class DevWasmWorker {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: unknown = null;
  private readonly ready: Promise<(data: unknown) => void>;
  constructor() {
    const workerSelf: { onmessage: ((e: { data: unknown }) => void) | null; postMessage: (m: unknown) => void } = {
      onmessage: null,
      postMessage: (m) => queueMicrotask(() => this.onmessage?.({ data: m })),
    };
    this.ready = devWorkerImports.then(async () => {
      g.self = workerSelf;
      await importDevCopy("screen-codec.worker.ts");
      return (data: unknown) => workerSelf.onmessage!({ data });
    });
    devWorkerImports = this.ready;
  }
  postMessage(m: unknown): void {
    void this.ready.then((send) => send(m));
  }
  terminate(): void {}
}

/**
 * 주입 `fault` 로 장 `frames` 개(0 이면 열기만)를 넣고 앱 로그로 갈 사건을 모은다. 적재 주입은 0 으로 부른다 — 버린 Worker 모듈이 넣어 둔 장에
 * 늦게 답하면 그 답이 전역 `self` 를 거쳐 새 Worker 의 답으로 들어온다(이 가짜의 한계 — 진짜 Worker 는 따로 산다).
 */
async function devLogEvents(fault: string, frames = 1) {
  storedFault = fault;
  const fakeWorker = g.Worker;
  g.Worker = DevWasmWorker;
  const events: Array<{ kind: string; [field: string]: unknown }> = [];
  const gaveUp: unknown[] = [];
  const warned = console.warn;
  console.warn = () => {};
  try {
    const { RemoteVideoCanvasDecoder } = await importDevCopy("remote-video-decoder.ts");
    const noop = () => {};
    const hooks = {
      onScreenCodecEvent: (e: { kind: string }) => events.push(e),
      onFramesDone: noop,
      onNeedsNewRun: noop,
      onFatal: noop,
      onStats: noop,
      onScreenRequest: noop,
      onScreenReset: noop,
      onScreenCodecGaveUp: (giveUp: unknown) => gaveUp.push(giveUp),
      onScreenScalarChosen: noop,
      onScreenRecovering: noop,
    };
    const decoder = new RemoteVideoCanvasDecoder(canvas, { maxWidth: 3840, maxHeight: 2160 }, hooks);
    const streamHeader = Buffer.from(new Uint8Array(header64())).toString("base64");
    decoder.startVideoRun({ runId: 9, displayId: 0, width: 64, height: 64, fps: 60, rung: 0, boost: false, avcc: "", screen: { codec: "gsc1", streamHeader } });
    if (frames > 0) decoder.submitVideoFrame(true, 1, new Uint8Array([1, 2, 3]), 10);
    for (let waited = 0; events.length === 0 && waited < 300; waited += 5) await sleep(5);
    return { decoder, events, gaveUp };
  } finally {
    console.warn = warned;
    g.Worker = fakeWorker;
  }
}

test("U9 trap@1 은 실패로 센다 — 앱 로그의 decode-failed kind=trap 한 줄, 그 Worker 는 못 쓰니 새 Worker 로", async () => {
  const trap = await devLogEvents("trap@1");
  await sleep(200);
  trap.decoder.stop();
  assert.deepEqual(
    trap.events.map(({ kind, failure, count, step }) => ({ kind, failure, count, step })),
    [{ kind: "decodeFailed", failure: "trap", count: 1, step: "freshWorker" }],
  );
  assert.match(String(trap.events[0].detail), /fault injection trap@1/);
});

test("U8 load: SIMD 판을 못 올리면 곧바로 스칼라, 스칼라도 못 올리면 다시 하지 않고 곧바로 끝(giveUpLoad) — loadSimd 는 스칼라에서 산다", async () => {
  const load = await devLogEvents("load", 0);
  await sleep(200);
  load.decoder.stop();
  assert.deepEqual(
    load.events.map(({ kind, failure, count, step }) => ({ kind, failure, count, step })),
    [
      { kind: "decodeFailed", failure: "load", count: 1, step: "scalarWorker" },
      { kind: "decodeFailed", failure: "load", count: 2, step: "giveUpLoad" },
    ],
  );
  assert.equal(load.gaveUp.length, 1);
  const giveUp = load.gaveUp[0] as { loadDetail: string | null; summary: { error: number; scalar: boolean } };
  assert.match(String(giveUp.loadDetail), /fault injection load/);
  assert.deepEqual([giveUp.summary.error, giveUp.summary.scalar], [2, true]);

  const simdOnly = await devLogEvents("loadSimd", 0);
  await sleep(200);
  simdOnly.decoder.stop();
  assert.deepEqual(
    simdOnly.events.map(({ failure, step }) => ({ failure, step })),
    [{ failure: "load", step: "scalarWorker" }],
  );
  assert.deepEqual(simdOnly.gaveUp, []);
});

test("U7 stall@1 은 멎음 검사에서 실패로 센다 — decode-failed kind=stall, 멎은 Worker 는 새로", async () => {
  const { decoder, events } = await devLogEvents("stall@1");
  assert.deepEqual(events, [], "a stalled worker does not answer, so nothing is logged yet");
  // 1초 주기 검사(가짜 setInterval 은 돌지 않는다)를 직접 부른다 — 넣은 장이 5초 넘게 안 나왔다
  const stallCheck = decoder as unknown as { pending: { oldestSubmittedAtMs(): number | null }; restartStalledScreenWorker(nowMs: number): void };
  stallCheck.pending.oldestSubmittedAtMs = () => 0;
  stallCheck.restartStalledScreenWorker(60_000);
  decoder.stop();
  assert.deepEqual(
    events.map(({ kind, failure, count, step, runId }) => ({ kind, failure, count, step, runId })),
    [{ kind: "decodeFailed", failure: "stall", count: 1, step: "freshWorker", runId: 9 }],
  );
});
