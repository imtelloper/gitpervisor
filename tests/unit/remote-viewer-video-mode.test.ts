// [동영상 모드] 맞추기 — 보내기가 실패하면 지금 바라는 값을 다시 보낸다. `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import { RemoteViewerVideoModeSync } from "../../src/lib/remote-viewer-video-mode.ts";

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

test("BUSY 로 없어진 동영상 모드는 맞을 때까지 다시 보내고, 그때 바라는 값을 보낸다", async () => {
  const sent: boolean[] = [];
  let busy = 2;
  let wanted: boolean | null = true;
  const sync = new RemoteViewerVideoModeSync(
    (on) => {
      sent.push(on);
      if (busy > 0) {
        busy -= 1;
        return Promise.reject(new Error("BUSY"));
      }
      return Promise.resolve();
    },
    () => wanted,
    5,
  );
  sync.sync();
  await wait(1);
  // 다시 보내기 전에 사용자가 껐다 — 옛 값이 아니라 지금 값이 간다
  wanted = false;
  await wait(40);
  assert.deepEqual(sent, [true, false, false]);
  // 맞은 뒤로는 보내지 않는다
  await wait(20);
  assert.equal(sent.length, 3);
  sync.dispose();
});

test("끊겼거나(바라는 값 없음) 버린 뒤에는 다시 보내지 않는다", async () => {
  const sent: boolean[] = [];
  let wanted: boolean | null = true;
  const sync = new RemoteViewerVideoModeSync(
    (on) => {
      sent.push(on);
      return Promise.reject(new Error("BUSY"));
    },
    () => wanted,
    5,
  );
  sync.sync();
  await wait(1);
  wanted = null;
  await wait(30);
  assert.deepEqual(sent, [true]);
  wanted = true;
  sync.sync();
  await wait(1);
  sync.dispose();
  await wait(30);
  assert.deepEqual(sent, [true, true]);
});
