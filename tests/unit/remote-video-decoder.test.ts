// RemoteVideoCanvasDecoder 의 끝 처리 — 창 없이 돌린다(canvas · Worker · 타이머는 가짜). `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

type Global = Record<string, unknown>;
const g = globalThis as unknown as Global;
g.window = { setInterval: () => 1, clearInterval: () => {}, devicePixelRatio: 1 };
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

// 가짜 Worker — open 은 받고, 장은 `failFrames` 인 동안 못 풀고 아니면 64×64 한 사각형으로 푼다.
let workersMade = 0;
let failFrames = true;
type WorkerMessage = { kind: string; runId: number; seq?: number; tsMs?: number; scalar?: boolean };
g.Worker = class {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: unknown = null;
  constructor() {
    workersMade += 1;
  }
  postMessage(m: WorkerMessage): void {
    queueMicrotask(() => {
      if (m.kind === "open") {
        this.onmessage?.({ data: { kind: "opened", runId: m.runId, width: 64, height: 64, simd: !m.scalar } });
      } else if (failFrames) {
        this.onmessage?.({ data: { kind: "failed", runId: m.runId, seq: m.seq, error: "bad" } });
      } else {
        const rgba = new ArrayBuffer(64 * 64 * 4);
        this.onmessage?.({ data: { kind: "decoded", runId: m.runId, seq: m.seq, tsMs: m.tsMs, width: 64, height: 64, rects: new Uint32Array([0, 0, 64, 64]), rgba } });
      }
    });
  }
  terminate(): void {}
};

const { RemoteVideoCanvasDecoder } = await import("../../src/lib/remote-video-decoder.ts");

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
const b64 = (bytes: number[]) => Buffer.from(bytes).toString("base64");

function hooks(log: string[]) {
  return {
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
    screen: { codec: "gsc1", streamHeader: b64([0x47, 0x53, 0x43, 0x31, 64, 0, 64, 0]) },
  });
  for (let i = 0; i < 3; i++) {
    decoder.submitVideoFrame(true, i, new Uint8Array([1]), 10);
    await tick();
    await tick();
  }
  assert.ok(log.includes("gaveUp"), log.join("\n"));
  const made = workersMade;
  log.length = 0;

  failFrames = false;
  decoder.retryScreenCodec();
  assert.equal(workersMade, made + 1, "Worker 를 다시 띄운다");
  assert.ok(log.includes("reset"), "초기화 장을 청한다");
  const before = painted;
  decoder.submitVideoFrame(true, 100, new Uint8Array([1]), 10);
  await tick();
  await tick();
  assert.equal(painted, before + 1, "초기화 장이 그려진다");
  decoder.stop();
});
