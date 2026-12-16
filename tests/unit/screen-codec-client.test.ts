// 자체 화면 코덱 실행의 순수한 부분 — 요청 창 · 장 장부(drawn 누계) · 사각형 올리기 자리 · 실패 단계. `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  planRemoteScreenFailure,
  remoteScreenRectUploads,
  RemoteScreenRunLedger,
  RemoteScreenRttFloor,
  screenRequestWindow,
} from "../../src/lib/screen-codec-client.ts";

test("요청 창은 RTT 40ms 아래면 2, 33ms 마다 하나씩, 많아야 5 — 모르면 2", () => {
  const cases: [number | null, number][] = [
    [null, 2],
    [0, 2],
    [39.9, 2],
    [40, 3],
    [72, 3],
    [73, 4],
    [105, 4],
    [106, 5],
    [10_000, 5],
    [Number.NaN, 2],
  ];
  for (const [rtt, want] of cases) assert.equal(screenRequestWindow(rtt), want, `rtt ${rtt}`);
});

test("왕복은 최근 10 ~ 20초의 최솟값 — 막혀서 부푼 값은 창에 닿지 않고, 정말 길어진 왕복은 따라간다", () => {
  const floor = new RemoteScreenRttFloor();
  assert.equal(floor.current(0), null);
  floor.note(20, 1_000);
  floor.note(400, 3_000);
  floor.note(null, 4_000);
  assert.equal(floor.current(5_000), 20);
  assert.equal(floor.current(12_000), 20);
  floor.note(25, 12_500);
  assert.equal(floor.current(21_500), 20);
  // 길이 바뀌었다(직결 → 중계) — 바뀐 뒤 소식이 하나뿐이어도 20초 안에 따라간다
  floor.note(160, 22_500);
  assert.equal(floor.current(32_000), 25);
  assert.equal(floor.current(42_500), 160);
  // 짧아진 왕복은 바로
  floor.note(8, 43_000);
  assert.equal(floor.current(43_000), 8);
  // 오래 소식이 없었다
  floor.note(50, 100_000);
  assert.equal(floor.current(200_000), 50);
});

test("drawn 은 그린 장과 버린 장을 다 센다 — 초기화 장 전의 장은 버린다", () => {
  const ledger = new RemoteScreenRunLedger(7);
  // 실행의 첫 장이 초기화 장이 아니면 풀 수 없다 — 버리고 센다
  assert.deepEqual(ledger.request(10), { runId: 7, drawn: 0, upTo: 2, viewerMs: 0 });
  ledger.received(1_000);
  assert.equal(ledger.submit(false), null);
  assert.equal(ledger.frameDone(1_000), 1);
  ledger.received(1_010);
  assert.equal(ledger.submit(true), 1);
  ledger.received(1_015);
  assert.equal(ledger.submit(false), 2);
  // viewerMs = 마지막으로 끝낸 장이 닿은 뒤 그려지기까지 — 앞 장을 푸는 동안 줄 선 시간까지 든다
  assert.equal(ledger.frameDone(1_050.4), 2);
  assert.deepEqual(ledger.request(10), { runId: 7, drawn: 2, upTo: 4, viewerMs: 40 });
  assert.equal(ledger.frameDone(1_090), 3);
  assert.deepEqual(ledger.request(10), { runId: 7, drawn: 3, upTo: 5, viewerMs: 75 });
  assert.deepEqual(ledger.request(200), { runId: 7, drawn: 3, upTo: 8, viewerMs: 75 });
});

test("실패 하나에 초기화 요청 하나 — Worker 에 같이 들어 있던 장의 실패는 꼬리다", () => {
  const ledger = new RemoteScreenRunLedger(1);
  const k1 = ledger.submit(true)!;
  const a = ledger.submit(false)!;
  const b = ledger.submit(false)!;
  const c = ledger.submit(false)!;
  assert.equal(k1, 1);
  assert.equal(ledger.failed(a), true, "첫 실패는 새 사고");
  assert.equal(ledger.failed(b), false, "이미 넣어 둔 뒤 장의 실패는 꼬리");
  // 초기화 장을 기다리는 동안 온 장은 버린다
  assert.equal(ledger.submit(false), null);
  const k2 = ledger.submit(true)!;
  assert.ok(k2 > c);
  // 초기화 장보다 먼저 넣은 장의 늦은 실패도 꼬리
  assert.equal(ledger.failed(c), false);
  // 초기화 장 뒤의 실패는 새 사고
  const d = ledger.submit(false)!;
  assert.equal(ledger.failed(d), true);
});

test("그림을 잃으면(needReset) 다음 초기화 장까지 버리지만 실패로 세지 않는다", () => {
  const ledger = new RemoteScreenRunLedger(1);
  ledger.submit(true);
  const a = ledger.submit(false)!;
  ledger.needReset();
  assert.equal(ledger.failed(a), false);
  assert.equal(ledger.submit(false), null);
  assert.notEqual(ledger.submit(true), null);
});

test("없어졌을지 모르는 요청은 1초마다, 초기화 요청은 초기화 장이 안 온 채 5초면 다시 보낸다", () => {
  const ledger = new RemoteScreenRunLedger(1);
  assert.deepEqual(ledger.repeatDue(0), { request: true, reset: false }, "아직 아무것도 안 보냈다 — 첫 장은 청하지 않아도 초기화 장이다");
  ledger.noteRequestSent(0);
  assert.equal(ledger.repeatDue(999).request, false);
  assert.equal(ledger.repeatDue(1_000).request, true);
  ledger.submit(true);
  ledger.needReset();
  ledger.noteResetSent(100);
  assert.equal(ledger.repeatDue(5_099).reset, false);
  assert.equal(ledger.repeatDue(5_100).reset, true);
  // 초기화 장이 오면 더 청하지 않는다([새로 고침]처럼 기다리지 않는 초기화도 다시 보내지 않는다)
  ledger.submit(true);
  assert.equal(ledger.repeatDue(60_000).reset, false);
});

test("사각형 올리기 자리 — 바이트 시작은 앞 사각형들의 크기를 더한 것", () => {
  const rects = new Uint32Array([0, 0, 8, 2, 16, 24, 4, 3]);
  const uploads = remoteScreenRectUploads(rects, 8 * 2 * 4 + 4 * 3 * 4, 20, 27);
  assert.deepEqual(uploads, [
    { x: 0, y: 0, width: 8, height: 2, byteOffset: 0 },
    { x: 16, y: 24, width: 4, height: 3, byteOffset: 64 },
  ]);
  // 바뀐 곳이 없는 장도 그린 장이다
  assert.deepEqual(remoteScreenRectUploads(new Uint32Array(0), 0, 20, 27), []);
});

test("사각형 올리기 자리 — 화면 밖 · 빈 사각형 · 바이트 수 불일치는 null", () => {
  assert.equal(remoteScreenRectUploads(new Uint32Array([16, 0, 8, 1]), 32, 20, 27), null, "오른쪽으로 넘친다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 26, 1, 2]), 8, 20, 27), null, "아래로 넘친다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 0, 1]), 0, 20, 27), null, "폭 0");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 2, 2]), 15, 20, 27), null, "바이트가 모자란다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 2, 2]), 17, 20, 27), null, "바이트가 남는다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 2]), 0, 20, 27), null, "네 개씩이 아니다");
});

test("세션의 n 번째 실패: 초기화 → 스칼라 판 → 동영상 모드", () => {
  assert.equal(planRemoteScreenFailure(1), "reset");
  assert.equal(planRemoteScreenFailure(2), "scalarWorker");
  assert.equal(planRemoteScreenFailure(3), "videoMode");
  assert.equal(planRemoteScreenFailure(9), "videoMode");
});
