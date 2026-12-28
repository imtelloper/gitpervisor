// 자체 화면 코덱 실행의 순수한 부분 — 요청 창 · 장 장부(drawn 누계) · 첫 화면 모으기 · 사각형 올리기 자리 · 복구 사다리. `npm run test:unit`.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  isRemoteScreenCodecName,
  planRemoteScreenRecovery,
  REMOTE_SCREEN_CLEAN_RESET_MS,
  REMOTE_SCREEN_CODEC_NAME,
  REMOTE_SCREEN_CODEC_VIDEO_NAME,
  REMOTE_SCREEN_CODEC_LARGE_BLOCK_NAME,
  REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS,
  REMOTE_SCREEN_FIRST_SCREEN_STRIPS,
  RemoteScreenColumnGather,
  RemoteScreenFailureStreak,
  RemoteScreenFirstScreenGather,
  remoteScreenColumnCount,
  remoteScreenDecodeFailureKind,
  remoteScreenRecoveryKind,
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
  const rgba = new ArrayBuffer(8 * 2 * 4 + 4 * 3 * 4);
  const uploads = remoteScreenRectUploads(rects, rgba, 20, 27);
  assert.deepEqual(uploads, [
    { x: 0, y: 0, width: 8, height: 2, rgba, byteOffset: 0 },
    { x: 16, y: 24, width: 4, height: 3, rgba, byteOffset: 64 },
  ]);
  // 바뀐 곳이 없는 장도 그린 장이다
  assert.deepEqual(remoteScreenRectUploads(new Uint32Array(0), new ArrayBuffer(0), 20, 27), []);
});

test("사각형 올리기 자리 — 화면 밖 · 빈 사각형 · 바이트 수 불일치는 null", () => {
  const bytes = (n: number) => new ArrayBuffer(n);
  assert.equal(remoteScreenRectUploads(new Uint32Array([16, 0, 8, 1]), bytes(32), 20, 27), null, "오른쪽으로 넘친다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 26, 1, 2]), bytes(8), 20, 27), null, "아래로 넘친다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 0, 1]), bytes(0), 20, 27), null, "폭 0");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 2, 2]), bytes(15), 20, 27), null, "바이트가 모자란다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 2, 2]), bytes(17), 20, 27), null, "바이트가 남는다");
  assert.equal(remoteScreenRectUploads(new Uint32Array([0, 0, 2]), bytes(0), 20, 27), null, "네 개씩이 아니다");
});

test("스트림 머리의 기둥 수 — 아홉째 바이트, 1 ~ 4 밖이거나 없으면 null", () => {
  const header = (columns: number[]) => new Uint8Array([0x53, 0x54, 0x43, 0x31, 0, 15, 112, 8, ...columns]);
  assert.equal(remoteScreenColumnCount(header([1])), 1);
  assert.equal(remoteScreenColumnCount(header([4])), 4);
  assert.equal(remoteScreenColumnCount(header([2, 7])), 2);
  assert.equal(remoteScreenColumnCount(header([])), null);
  assert.equal(remoteScreenColumnCount(header([0])), null);
  assert.equal(remoteScreenColumnCount(header([5])), null);
  // 동영상 프로필 머리(`STC2` · … · 기둥 수 · 프로필 1)도 기둥 수는 같은 자리다
  assert.equal(remoteScreenColumnCount(new Uint8Array([0x53, 0x54, 0x43, 0x32, 0, 15, 112, 8, 4, 1])), 4);
  // 큰 블록 프로필 머리(`STC3` · 폭 · 높이)에는 기둥 수가 없다 — 늘 하나다
  assert.equal(remoteScreenColumnCount(new Uint8Array([0x53, 0x54, 0x43, 0x33, 0, 5, 208, 2])), 1);
});

test("창이 푸는 화면 코덱 이름은 stc1 · stc2(동영상 프로필) · stc3(큰 블록 프로필) 셋이다", () => {
  for (const name of [REMOTE_SCREEN_CODEC_NAME, REMOTE_SCREEN_CODEC_VIDEO_NAME, REMOTE_SCREEN_CODEC_LARGE_BLOCK_NAME]) assert.ok(isRemoteScreenCodecName(name), name);
  // gsc1 = v0.29.0 · v0.30.0 이 쓰던 이름 — 알아듣지 않는다
  for (const name of ["stc2 ", "stc4", "gsc1", "H.264", "", null, undefined]) assert.equal(isRemoteScreenCodecName(name), false, String(name));
  // Rust 쪽 이름과 같다(공유 상수가 없어 소스를 읽는다)
  const rust = readFileSync(new URL("../../src-tauri/remote/screen-codec/src/lib.rs", import.meta.url), "utf8");
  assert.ok(rust.includes(`pub const SCREEN_CODEC_NAME: &str = "${REMOTE_SCREEN_CODEC_NAME}";`));
  assert.ok(rust.includes(`pub const SCREEN_CODEC_VIDEO_NAME: &str = "${REMOTE_SCREEN_CODEC_VIDEO_NAME}";`));
  assert.ok(rust.includes(`pub const SCREEN_CODEC_LARGE_BLOCK_NAME: &str = "${REMOTE_SCREEN_CODEC_LARGE_BLOCK_NAME}";`));
});

/** 기둥 하나의 답 — 사각형 하나(rect)나 없음(그대로인 기둥). */
function columnDecoded(runId: number, column: number, seq: number, rect: [number, number, number, number] | null) {
  const rects = new Uint32Array(rect ?? []);
  const rgba = new ArrayBuffer(rect ? rect[2] * rect[3] * 4 : 0);
  return { kind: "decoded", runId, column, seq, tsMs: seq * 16, rects, rgba, width: 64, height: 32, decodeMs: 1 } as const;
}

test("기둥 답 모으기 — 장은 모든 기둥이 답해야 한 번에, 사각형은 기둥 순서로 모여 나온다", () => {
  const gather = new RemoteScreenColumnGather(3, 2);
  assert.equal(gather.add({ kind: "opened", runId: 3, column: 1, width: 64, height: 32, simd: true }), null);
  assert.deepEqual(gather.add({ kind: "opened", runId: 3, column: 0, width: 64, height: 32, simd: true }), { kind: "opened", runId: 3, width: 64, height: 32, simd: true });
  assert.equal(gather.add(columnDecoded(3, 1, 1, [32, 0, 8, 8])), null, "한 기둥만 답했다");
  assert.equal(gather.add(columnDecoded(3, 1, 2, null)), null);
  const column0 = columnDecoded(3, 0, 1, [0, 8, 16, 8]);
  const first = gather.add(column0);
  assert.ok(first?.kind === "decoded");
  assert.deepEqual(
    first.uploads.map(({ x, y }) => [x, y]),
    [
      [0, 8],
      [32, 0],
    ],
  );
  // 그린 뒤 Worker 에 돌려줄 버퍼는 기둥 번호 자리에 — 기둥 0 은 그 기둥이 보낸 버퍼 그대로, 기둥 1 은 8x8 의 것
  assert.equal(first.buffers.length, 2);
  assert.equal(first.buffers[0], column0.rgba);
  assert.equal(first.buffers[1].byteLength, 8 * 8 * 4);
  assert.ok(first.uploads.every((upload) => first.buffers.includes(upload.rgba)), "uploads 가 가리키는 버퍼가 모두 돌려줄 목록에 있다");
  // 바뀐 것이 없는 기둥만 모인 장도 그린 장이다
  const second = gather.add(columnDecoded(3, 0, 2, null));
  assert.ok(second?.kind === "decoded" && second.uploads.length === 0 && second.seq === 2);
  assert.equal(gather.add(columnDecoded(4, 0, 3, null)), null, "다른 실행의 답");
});

test("기둥 답 모으기 — 기둥 하나라도 못 풀면 장 전체가 실패, 한 번만 낸다", () => {
  const gather = new RemoteScreenColumnGather(1, 3);
  assert.equal(gather.add({ kind: "failed", runId: 1, column: 0, seq: 5, error: "hash mismatch" }), null);
  assert.equal(gather.add(columnDecoded(1, 1, 5, [0, 0, 8, 8])), null);
  assert.deepEqual(gather.add(columnDecoded(1, 2, 5, null)), { kind: "failed", runId: 1, seq: 5, error: "hash mismatch" });
  // 화면 밖 사각형도 그 기둥의 실패다
  assert.equal(gather.add(columnDecoded(1, 0, 6, null)), null);
  assert.equal(gather.add(columnDecoded(1, 1, 6, [60, 0, 8, 8])), null);
  const outside = gather.add(columnDecoded(1, 2, 6, null));
  assert.ok(outside?.kind === "failed" && outside.error.startsWith("column 1:"), JSON.stringify(outside));
  // 열기: 하나라도 못 열면 openFailed 한 번, 뒤늦은 opened 는 버린다
  assert.equal(gather.add({ kind: "opened", runId: 1, column: 0, width: 64, height: 32, simd: false }), null);
  assert.deepEqual(gather.add({ kind: "openFailed", runId: 1, column: 1, error: "bad header" }), { kind: "openFailed", runId: 1, error: "bad header" });
  assert.equal(gather.add({ kind: "opened", runId: 1, column: 2, width: 64, height: 32, simd: false }), null);
  assert.equal(gather.add({ kind: "openFailed", runId: 1, column: 2, error: "again" }), null);
});

test("U12 복구 사다리의 전 경우 — 종류 5 × 횟수 1 ~ 7 × 스칼라 × 예산 × 최근 새 실행", () => {
  // "S2" = 2번째 — SIMD 판이면 스칼라 판으로, 이미 스칼라면 같은 판으로 새 Worker
  const ladders = {
    budget: ["S2", "freshWorker", "freshWorker", "newRun", "giveUp", "giveUp"],
    noBudget: ["S2", "newRun", "newRun", "newRun", "giveUp", "giveUp"],
    newRunRecent: ["S2", "giveUp", "giveUp", "giveUp", "giveUp", "giveUp"],
  } as const;
  // 1번째 — 장 · 머리를 못 푼 것은 초기화 장만, Worker 가 못 쓰게 된 것(멎음 · trap)은 새 Worker 로
  const first = { decode: "reset", open: "reset", stall: "freshWorker", trap: "freshWorker" } as const;
  let cases = 0;
  for (const kind of ["decode", "open", "stall", "load", "trap"] as const) {
    for (let streak = 1; streak <= 7; streak++) {
      for (const scalar of [false, true]) {
        for (const budgetAllowed of [true, false]) {
          for (const newRunTriedRecently of [false, true]) {
            const got = planRemoteScreenRecovery({ kind, streak, scalar, budgetAllowed, newRunTriedRecently });
            let want: string;
            if (kind === "load") {
              // 적재 실패는 다시 해도 같다 — 횟수 · 예산과 상관없이 SIMD 면 스칼라, 스칼라면 끝
              want = scalar ? "giveUpLoad" : "scalarWorker";
            } else {
              const ladder = newRunTriedRecently ? ladders.newRunRecent : budgetAllowed ? ladders.budget : ladders.noBudget;
              const step = streak === 1 ? first[kind] : ladder[streak - 2];
              want = step === "S2" ? (scalar ? "freshWorker" : "scalarWorker") : step;
            }
            assert.equal(got, want, JSON.stringify({ kind, streak, scalar, budgetAllowed, newRunTriedRecently }));
            cases += 1;
          }
        }
      }
    }
  }
  assert.equal(cases, 280);
});

test("실패 종류 → 사다리 종류: 장 · 머리 못 풂은 decode, 스크립트 오류는 trap 과 같이", () => {
  for (const failure of ["checksum", "sequence", "corrupt", "needsReset", "canvas"] as const) assert.equal(remoteScreenRecoveryKind(failure), "decode");
  for (const failure of ["open", "stall", "load", "trap"] as const) assert.equal(remoteScreenRecoveryKind(failure), failure);
  assert.equal(remoteScreenRecoveryKind("script"), "trap");
});

test("U6 실패 횟수는 깨끗한 60초(실패 없이 60초 + 그 사이 그린 장)로만 비운다 — 시간 창으로 세지 않는다", () => {
  const streak = new RemoteScreenFailureStreak();
  assert.equal(streak.failed(0), 1);
  assert.equal(streak.failed(10_000), 2);
  // 60초가 지났어도 그린 장이 없으면 그대로 쌓인다(4K · 2Mbps 의 초기화 장이 아직 오는 중)
  assert.equal(streak.failed(10_000 + REMOTE_SCREEN_CLEAN_RESET_MS + 5_000), 3);
  // 그렸어도 마지막 실패 뒤 60초가 안 됐으면 그대로
  streak.drew();
  assert.equal(streak.failed(75_000 + REMOTE_SCREEN_CLEAN_RESET_MS - 1), 4);
  // 그리고 60초 — 처음부터
  streak.drew();
  const t = 140_000 + REMOTE_SCREEN_CLEAN_RESET_MS;
  assert.equal(streak.failed(t), 1);
  // 비운 뒤의 실패는 다시 그린 장이 있어야 또 비운다
  assert.equal(streak.failed(t + 2 * REMOTE_SCREEN_CLEAN_RESET_MS), 2);
});

test("디코더 사유 → 로그의 실패 종류 — 그 문구는 코덱 크레이트가 실제로 내는 것이다", () => {
  const codecSource = ["difference.rs", "lib.rs"]
    .map((file) => readFileSync(new URL(`../../src-tauri/remote/screen-codec/src/${file}`, import.meta.url), "utf8"))
    .join("\n");
  const cases: Array<[string, string, string]> = [
    ["reconstruction hash mismatch at sequence 7", "checksum", "reconstruction hash mismatch"],
    ["sequence gap: got 9, want 8", "sequence", "sequence gap"],
    ["screen codec: waiting for a reset frame", "needsReset", "waiting for a reset frame"],
  ];
  for (const [error, kind, phrase] of cases) {
    assert.equal(remoteScreenDecodeFailureKind(error), kind, error);
    // 크레이트가 문구를 바꾸면 여기서 빨개진다 — 안 그러면 로그가 말없이 전부 corrupt 로 센다
    assert.ok(codecSource.includes(phrase), `screen-codec 크레이트에 "${phrase}" 가 없다`);
  }
  assert.equal(remoteScreenDecodeFailureKind("bad"), "corrupt");
});

test("첫 화면 모으기 — 띠 수만큼 풀리면 한 번에, 그 뒤로는 오는 대로", () => {
  assert.equal(REMOTE_SCREEN_FIRST_SCREEN_STRIPS, 4);
  const gather = new RemoteScreenFirstScreenGather<number>();
  assert.equal(gather.dueAtMs(), null);
  for (let strip = 1; strip < REMOTE_SCREEN_FIRST_SCREEN_STRIPS; strip++) assert.deepEqual(gather.decoded(strip, 100 + strip), []);
  assert.equal(gather.dueAtMs(), 101 + REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS);
  assert.deepEqual(gather.decoded(4, 120), [1, 2, 3, 4]);
  assert.equal(gather.dueAtMs(), null);
  assert.deepEqual(gather.tick(10_000), []);
  assert.deepEqual(gather.decoded(5, 130), [5]);
});

test("첫 화면 모으기 — 띠가 덜 오면(느린 길 · 멈춘 화면) 첫 장 뒤 60ms 에 모은 것을 내고, 그 전에는 내지 않는다", () => {
  const gather = new RemoteScreenFirstScreenGather<string>();
  assert.deepEqual(gather.tick(0), []);
  assert.deepEqual(gather.decoded("top", 1_000), []);
  assert.deepEqual(gather.decoded("second", 1_030), []);
  assert.deepEqual(gather.tick(1_000 + REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS - 1), []);
  assert.deepEqual(gather.tick(1_000 + REMOTE_SCREEN_FIRST_SCREEN_GATHER_MS), ["top", "second"]);
  assert.deepEqual(gather.tick(2_000), []);
  // 늦게 온 띠는 곧바로
  assert.deepEqual(gather.decoded("third", 1_200), ["third"]);
});

test("첫 화면 모으기 — 그림을 잃으면 모은 것은 그리지 않고 버리며, 뒤의 초기화 장은 곧바로 그린다", () => {
  const gather = new RemoteScreenFirstScreenGather<string>();
  assert.deepEqual(gather.decoded("strip", 0), []);
  gather.discard();
  assert.equal(gather.dueAtMs(), null);
  assert.deepEqual(gather.tick(1_000), []);
  assert.deepEqual(gather.decoded("reset", 1_000), ["reset"]);
});
