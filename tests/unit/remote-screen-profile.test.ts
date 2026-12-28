// [화면] 단계 맞추기 — 보내기가 실패하면 지금 바라는 값을 다시 보낸다 · 모르는 값은 글자 우선 · 옛 원격 PC 에는 고르기를 내놓지 않는다.
// `npm run test:unit`.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  parseRemoteScreenProfile,
  REMOTE_SCREEN_PROFILE_H264_FALLBACK_VALUE,
  REMOTE_SCREEN_PROFILES,
  remoteScreenProfileChoices,
  remoteScreenProfilesOffered,
  RemoteViewerScreenProfileSync,
  type RemoteScreenProfileWanted,
} from "../../src/lib/remote-screen-profile.ts";

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

test("BUSY 로 없어진 단계는 맞을 때까지 다시 보내고, 그때 바라는 값을 보낸다", async () => {
  const sent: RemoteScreenProfileWanted[] = [];
  let busy = 2;
  let wanted: RemoteScreenProfileWanted | null = { profile: "videoSmooth", h264Fallback: false };
  const sync = new RemoteViewerScreenProfileSync(
    (value) => {
      sent.push(value);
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
  // 다시 보내기 전에 사용자가 다른 단계를 골랐다 — 옛 값이 아니라 지금 값이 간다
  wanted = { profile: "slowLink", h264Fallback: false };
  await wait(40);
  assert.deepEqual(sent, [
    { profile: "videoSmooth", h264Fallback: false },
    { profile: "slowLink", h264Fallback: false },
    { profile: "slowLink", h264Fallback: false },
  ]);
  // 맞은 뒤로는 보내지 않는다
  await wait(20);
  assert.equal(sent.length, 3);
  sync.dispose();
});

test("끊겼거나(바라는 값 없음) 버린 뒤에는 다시 보내지 않는다", async () => {
  const sent: RemoteScreenProfileWanted[] = [];
  let wanted: RemoteScreenProfileWanted | null = { profile: "textFirst", h264Fallback: true };
  const sync = new RemoteViewerScreenProfileSync(
    (value) => {
      sent.push(value);
      return Promise.reject(new Error("BUSY"));
    },
    () => wanted,
    5,
  );
  sync.sync();
  await wait(1);
  wanted = null;
  await wait(30);
  assert.equal(sent.length, 1);
  wanted = { profile: "textFirst", h264Fallback: false };
  sync.sync();
  await wait(1);
  sync.dispose();
  await wait(30);
  assert.deepEqual(sent, [
    { profile: "textFirst", h264Fallback: true },
    { profile: "textFirst", h264Fallback: false },
  ]);
});

test("단계 이름은 넷이고, 모르는 값(더 새 판 · 망가진 저장값)은 글자 우선으로 읽는다", () => {
  assert.deepEqual([...REMOTE_SCREEN_PROFILES], ["textFirst", "videoSharp", "videoSmooth", "slowLink"]);
  for (const profile of REMOTE_SCREEN_PROFILES) assert.equal(parseRemoteScreenProfile(profile), profile);
  for (const raw of ["unknown", "videoUltra", "", null, undefined, 3]) assert.equal(parseRemoteScreenProfile(raw), "textFirst");
});

test("[화면] 고르기는 단계가 듣는 원격 PC(와이어 minor 3 이상)에만 내놓는다", () => {
  // v0.29.0 이하(0) · 판을 알리기 시작한 판(1)은 단계를 버리고, v0.30.0(2)은 화면 코덱의 이름이 달라 H.264 로 보낸다 — 고르기를 보이면 골라도
  // 아무 일이 없다
  assert.equal(remoteScreenProfilesOffered(0), false);
  assert.equal(remoteScreenProfilesOffered(1), false);
  assert.equal(remoteScreenProfilesOffered(2), false);
  assert.equal(remoteScreenProfilesOffered(3), true);
  assert.equal(remoteScreenProfilesOffered(7), true);
});

test("H.264 안전망 중에는 고를 수 있는 단계가 모두 지금 보이는 값과 달라 change 가 난다 · 옛 원격 PC 도 글자 우선으로 돌아올 수 있다", () => {
  assert.deepEqual(remoteScreenProfileChoices(3, false), REMOTE_SCREEN_PROFILES);
  assert.deepEqual(remoteScreenProfileChoices(3, true), REMOTE_SCREEN_PROFILES);
  assert.equal(remoteScreenProfileChoices(2, false), null);
  assert.deepEqual(remoteScreenProfileChoices(2, true), ["textFirst"]);
  assert.deepEqual(remoteScreenProfileChoices(0, true), ["textFirst"]);
  for (const profile of REMOTE_SCREEN_PROFILES) assert.notEqual(profile, REMOTE_SCREEN_PROFILE_H264_FALLBACK_VALUE);
});
