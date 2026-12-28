// 원격 데스크톱 프런트의 순수 로직 자가 검사(DOCS/remote-desktop-design.md §5.4 · §6.5 · §7.2) — 프런트에는 단위 테스트 러너가 없다.
//
//   node tests/remote/check-remote-frontend.mjs [lib 폴더]        (실패하면 비 0 종료)
//
// TS 원본을 그대로 import 한다(Node 가 타입을 벗겨 실행한다 — 22.18 이상). 그래서 여기서 재는 모듈은 실행 시점에
// 다른 모듈을 import 하지 않아야 한다(`import type` 만). 디코더 · 입력 수집은 브라우저 API 를 아래의 가짜로 받는다.
// [lib 폴더]는 변이 확인용이다 — src/lib 사본을 고쳐서 이 검사가 빨개지는지 볼 때 그 사본을 넘긴다(작업본을 건드리지 않는다).

import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const LIB = process.argv[2] ? resolve(process.argv[2]) : join(ROOT, "src", "lib");
const load = (file) => import(pathToFileURL(join(LIB, file)).href);

let failed = 0;
let passed = 0;
function check(name, ok, detail = "") {
  if (ok) {
    passed++;
    console.log(`  ok   ${name}`);
  } else {
    failed++;
    console.log(`  FAIL ${name}${detail ? ` — ${detail}` : ""}`);
  }
}
const settle = () => new Promise((done) => setImmediate(done));

// ── 가짜 브라우저 ────────────────────────────────────────────────────────────
const intervals = [];
const timeouts = [];
const windowListeners = new Map();
globalThis.window = {
  setInterval: (run) => intervals.push(run),
  clearInterval: (id) => {
    intervals[id - 1] = null;
  },
  setTimeout: (run, ms) => timeouts.push({ run, ms }),
  addEventListener: (type, run) => windowListeners.set(type, run),
  removeEventListener: (type) => windowListeners.delete(type),
};
const frames = [];
globalThis.requestAnimationFrame = (run) => frames.push(run);
globalThis.cancelAnimationFrame = () => {};
const runFrames = () => {
  for (const run of frames.splice(0)) run();
};
const fireTimeouts = () => {
  for (const timeout of timeouts.splice(0)) timeout.run();
};

const decoders = [];
globalThis.VideoDecoder = class {
  constructor(init) {
    this.init = init;
    this.state = "configured";
    this.decodeQueueSize = 0;
    this.chunks = [];
    decoders.push(this);
  }
  configure() {}
  decode(chunk) {
    this.chunks.push(chunk);
  }
  close() {
    this.state = "closed";
  }
};
globalThis.EncodedVideoChunk = class {
  constructor(init) {
    Object.assign(this, init);
  }
};

// ── 승인 창의 [허용] 버튼(GW-4) ──────────────────────────────────────────────
console.log("승인 창 — 허용 버튼이 풀리는 시각");
{
  const arming = await load("remote-approval-arming.ts");
  const DELAY = arming.REMOTE_APPROVAL_ARM_DELAY_MS;
  check("지연은 1.5초다", DELAY === 1500);
  check("뜬 직후 · 1499ms 에는 묶여 있다", !arming.remoteApprovalAllowIsArmed(1000, 1000) && !arming.remoteApprovalAllowIsArmed(1000, 2499));
  check("1500ms 에 풀린다", arming.remoteApprovalAllowIsArmed(1000, 2500));
  check(
    "풀리기 전의 키는 Tab · Enter · Space 도 기다림을 다시 잰다",
    ["Tab", "Enter", " ", "Shift", "a"].every((key) => arming.remoteApprovalQuietSinceAfterKey(1000, 1800, key) === 1800),
  );
  check(
    "풀린 뒤의 Tab · Shift · Enter · Space 는 그대로 둔다(키보드로 승인하는 길)",
    ["Tab", "Shift", "Enter", " "].every((key) => arming.remoteApprovalQuietSinceAfterKey(1000, 2600, key) === 1000),
  );
  check(
    "풀린 뒤의 그 밖의 키는 타자로 보고 다시 묶는다",
    ["a", "Backspace", "ArrowDown", "Process", "Control"].every((key) => arming.remoteApprovalQuietSinceAfterKey(1000, 2600, key) === 2600),
  );

  // 검토가 적은 사고: 터미널에 치는 도중 창이 뜨고, 자동완성 Tab Tab 뒤에 글자를 더 치고 Enter.
  const typeThrough = (keys, gapMs) => {
    let quietSince = 0;
    let now = 0;
    let armedWhenLastKeyArrived = false;
    for (const key of keys) {
      now += gapMs;
      quietSince = arming.remoteApprovalQuietSinceAfterKey(quietSince, now, key);
      armedWhenLastKeyArrived = arming.remoteApprovalAllowIsArmed(quietSince, now);
    }
    return armedWhenLastKeyArrived;
  };
  const shellLine = [..."git checkout fea", "Tab", "Tab", ..."ture", "Enter"];
  check("이어 치는 타자(키 간격 200ms)의 Enter 는 묶인 버튼에 닿는다", !typeThrough(shellLine, 200));
  check("느린 타자(키 간격 1.4초)도 같다", !typeThrough(shellLine, 1400));
  check("읽고 난 뒤의 Tab → Tab → Enter 는 풀린 버튼에 닿는다", typeThrough(["Tab", "Tab", "Enter"], 2000));
  check("일찍 누른 Tab 뒤에도 1.5초 쉬면 풀린다", (() => {
    const quietSince = arming.remoteApprovalQuietSinceAfterKey(0, 400, "Tab");
    return quietSince === 400 && !arming.remoteApprovalAllowIsArmed(quietSince, 1899) && arming.remoteApprovalAllowIsArmed(quietSince, 1900);
  })());

  check("첫 제어 승인은 10초 묶는다", arming.remoteApprovalControlWaitSecs(true, 5000, 5000) === 10 && arming.remoteApprovalControlWaitSecs(true, 5000, 14001) === 1);
  check("10초 뒤에는 0", arming.remoteApprovalControlWaitSecs(true, 5000, 15000) === 0);
  check("제어를 허용한 적 있는 기기에는 그 묶음이 없다", arming.remoteApprovalControlWaitSecs(false, 5000, 5000) === 0);
}

// ── 영상 바이트 장부 · 해상도 검사(VW-6 · VW-3) ──────────────────────────────
console.log("영상 — 바이트 장부와 사후 해상도 검사");
const video = await load("remote-video-decoder.ts");
{
  const pending = new video.RemoteVideoPendingBytes();
  pending.add(40_000, 100, 1);
  pending.add(40_000, 200, 2);
  pending.add(40_000, 400, 3);
  check("같은 타임스탬프 셋 가운데 한 장이 나오면 첫 항목만 끝난다", pending.settleThrough(40_000) === 100);
  check("다음 한 장은 둘째 항목", pending.settleThrough(40_000) === 200 && pending.oldestSubmittedAtMs() === 3);
  pending.add(80_000, 800, 4);
  check("뒤 프레임이 나오면 그보다 먼저 넣은 것(출력 없이 삼켜진 것)까지 끝난다", pending.settleThrough(80_000) === 1200);
  check("장부가 비었다", pending.oldestSubmittedAtMs() === null && pending.settleAll() === 0);

  pending.add(1, 10, 5);
  pending.add(2, 20, 6);
  check("모르는 타임스탬프는 아무것도 끝내지 않는다", pending.settleThrough(999) === 0 && pending.oldestSubmittedAtMs() === 5);
  check("settleAll 이 남은 것을 전부 돌려준다", pending.settleAll() === 30 && pending.oldestSubmittedAtMs() === null);

  const limit = (displayWidth, displayHeight, codedWidth, codedHeight, maxWidth, maxHeight) =>
    video.remoteVideoFrameExceedsLimit({ displayWidth, displayHeight, codedWidth, codedHeight }, maxWidth, maxHeight);
  check("크롭으로 display 만 줄인 큰 프레임을 잡는다", limit(1920, 1080, 16000, 16000, 3840, 2160));
  check("coded 는 폭만 넘어도 · 높이만 넘어도 잡는다", limit(1920, 1080, 3905, 1088, 3840, 2160) && limit(1920, 1080, 1920, 2225, 3840, 2160));
  check("정렬 몫은 지나간다(1440p 의 codedHeight 1442 · 4K 의 2178 · 여유 끝 64)", !limit(2560, 1440, 2560, 1442, 2560, 1440) && !limit(3840, 2160, 3840, 2178, 3840, 2160) && !limit(3840, 2160, 3904, 2224, 3840, 2160));
  check("display 가 넘으면 잡는다", limit(3841, 2160, 3841, 2160, 3840, 2160) && limit(3840, 2161, 3840, 2161, 3840, 2160));
}

// ── 디코더가 Rust 에 돌려주는 바이트(VW-5 · VW-6 · VW-3) ─────────────────────
console.log("영상 — 끝낸 바이트 보고");
{
  const done = [];
  const fatal = [];
  // webgl2 는 null — WebGL 화가를 고르는 OS(맥 · Windows)에서 이 검사를 돌려도 2D 로 내려가 아래 "canvas 크기 = 영상 크기"가 선다.
  const canvas = { width: 300, height: 150, getContext: (type) => (type === "2d" ? { drawImage() {} } : null) };
  const decoder = new video.RemoteVideoCanvasDecoder(
    canvas,
    { maxWidth: 1920, maxHeight: 1080 },
    {
      onFramesDone: (bytes, lastDrawn, decodeQueue) => done.push({ bytes, lastDrawn, decodeQueue }),
      onNeedsNewRun: () => {},
      onFatal: (reason, detail) => fatal.push({ reason, detail }),
    },
  );
  const tick = intervals[intervals.length - 1];

  tick();
  check("끝낸 것이 없으면 보고하지 않는다", done.length === 0);
  decoder.finishLinkMessage(120);
  decoder.finishLinkMessage(30);
  tick();
  check("JSON 메시지의 바이트가 다음 묶음에 실린다", done.length === 1 && done[0].bytes === 150 && done[0].lastDrawn === null, JSON.stringify(done));

  // avcC: version 1 · High 4.0
  decoder.startVideoRun({ runId: 7, displayId: 0, width: 1280, height: 720, fps: 60, rung: 0, avcc: btoa("\x01\x64\x00\x28") });
  const fake = decoders[decoders.length - 1];
  const frame = (timestampUs, size) => ({
    timestamp: timestampUs,
    displayWidth: size.displayWidth,
    displayHeight: size.displayHeight,
    codedWidth: size.codedWidth ?? size.displayWidth,
    codedHeight: size.codedHeight ?? size.displayHeight,
    closed: false,
    close() {
      this.closed = true;
    },
  });
  const sameTsMs = 40;
  decoder.submitVideoFrame(true, sameTsMs, new Uint8Array(94), 100);
  decoder.submitVideoFrame(false, sameTsMs, new Uint8Array(94), 100);
  decoder.submitVideoFrame(false, sameTsMs, new Uint8Array(94), 100);
  check("프레임 셋이 디코더에 들어갔다", fake.chunks.length === 3);
  const first = frame(sameTsMs * 1000, { displayWidth: 1280, displayHeight: 720 });
  fake.init.output(first);
  decoder.finishLinkMessage(11);
  tick();
  check(
    "같은 타임스탬프 셋 가운데 한 장을 그리면 그 한 장과 받은 JSON 만 돌려준다(큐에 남은 둘은 아직이다)",
    done.length === 2 && done[1].bytes === 111 && done[1].lastDrawn?.runId === 7 && done[1].lastDrawn?.tsMs === sameTsMs,
    JSON.stringify(done[1]),
  );
  check("그린 프레임은 닫는다", first.closed && canvas.width === 1280 && canvas.height === 720);

  const cropped = frame(sameTsMs * 1000, { displayWidth: 1280, displayHeight: 720, codedWidth: 16000, codedHeight: 16000 });
  fake.init.output(cropped);
  check(
    "크롭된 큰 프레임이 나오면 규약 위반으로 끝낸다",
    fatal.length === 1 && fatal[0].reason === "protocolViolation" && fake.state === "closed" && cropped.closed,
    JSON.stringify(fatal),
  );
  tick();
  check("닫힌 디코더에 남은 프레임의 바이트도 돌려준다", done.length === 3 && done[2].bytes === 200, JSON.stringify(done[2]));

  decoder.stop();
  decoder.finishLinkMessage(999);
  check("멈춘 뒤에는 세지도 보고하지도 않는다", intervals[intervals.length - 1] === null && done.length === 3);
}

// ── 입력 보내기 실패 뒤의 떼기(VW-10) ────────────────────────────────────────
console.log("입력 — 보내기가 실패하면 호스트의 키를 뗀다");
{
  const input = await load("remote-input-capture.ts");
  check(
    "접속이 없다는 답에만 떼기를 다시 보내지 않는다",
    !input.remoteInputSendFailureNeedsRelease({ code: "NOT_FOUND", message: "", stderr: null }) &&
      input.remoteInputSendFailureNeedsRelease({ code: "BUSY", message: "", stderr: null }) &&
      input.remoteInputSendFailureNeedsRelease(new Error("x")) &&
      input.remoteInputSendFailureNeedsRelease("x"),
  );

  // 보낸 것을 순서대로 적고, 응답은 검사가 직접 준다.
  const attach = (hostOs = "windows") => {
    const listeners = new Map();
    const canvas = {
      addEventListener: (type, run) => listeners.set(type, run),
      removeEventListener: (type) => listeners.delete(type),
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 100, height: 100 }),
      focus() {},
    };
    const calls = [];
    const failures = [];
    const userInputs = [];
    const call = (command, events) =>
      new Promise((resolve, reject) => calls.push({ command, events, resolve, reject }));
    const detach = input.attachRemoteInputCapture(canvas, {
      hostOs,
      videoSize: () => ({ width: 100, height: 100 }),
      sendInputBatch: (events) => call("input", events),
      releaseAll: () => call("release_all", []),
      onSendFailure: (command) => failures.push(command),
      onUserInput: (nowMs) => userInputs.push(nowMs),
    });
    // 뷰어 키보드의 Lock 켜짐 — 검사가 바꾼다.
    const locks = { CapsLock: false, NumLock: false };
    const key = (type, code, repeat = false, name = "") =>
      listeners.get(type)({ type, code, key: name, repeat, getModifierState: (name) => locks[name] ?? false, preventDefault() {} });
    const move = (x, y) => windowListeners.get("mousemove")({ target: canvas, clientX: x, clientY: y });
    const fire = (type, init) =>
      listeners.get(type)({ ctrlKey: false, shiftKey: false, altKey: false, clientX: 50, clientY: 50, preventDefault() {}, ...init });
    return { calls, failures, userInputs, detach, key, move, fire, locks, blur: () => listeners.get("blur")() };
  };
  const busy = { code: "BUSY", message: "viewer net is not reading", stderr: null };

  {
    // 한/영 키 — 한국어 Windows 배열은 code AltRight · key HangulMode 로 준다(2026-12-16 VM 실측)
    const press = async (hostOs, code, name) => {
      const capture = attach(hostOs);
      const sent = [];
      for (const [type, repeat] of [["keydown", false], ["keydown", true], ["keyup", false]]) {
        const before = capture.calls.length;
        capture.key(type, code, repeat, name);
        for (const call of capture.calls.slice(before)) {
          sent.push(...call.events);
          call.resolve();
        }
        await settle();
      }
      capture.detach();
      return sent.filter((event) => event.t !== "lockState").map((event) => event.t === "key" ? `${event.code}:${event.down}` : event.t).join();
    };
    check("macOS 호스트에는 한/영 키가 전환 한 번으로 간다(반복 · 뗌 없음)", (await press("macos", "AltRight", "HangulMode")) === "hangulToggle" && (await press("macos", "Lang1", "HangulMode")) === "hangulToggle");
    check("macOS 호스트에서도 진짜 오른쪽 Alt 는 키 그대로다", (await press("macos", "AltRight", "Alt")) === "AltRight:true,AltRight:true,AltRight:false");
    check("Windows 호스트: 한/영 자리의 AltRight 는 그대로, 배열이 모르는 Lang1 만 전환으로", (await press("windows", "AltRight", "HangulMode")) === "AltRight:true,AltRight:true,AltRight:false" && (await press("windows", "Lang1", "")) === "hangulToggle");
    check("Linux 호스트에는 한/영 키도 키 그대로다", (await press("linux", "AltRight", "HangulMode")) === "AltRight:true,AltRight:true,AltRight:false" && (await press("linux", "Lang1", "HangulMode")) === "Lang1:true,Lang1:true,Lang1:false");
  }

  {
    const capture = attach();
    capture.key("keydown", "ShiftLeft");
    runFrames();
    // 수집의 첫 keydown 앞에는 Lock 켜짐이 붙는다(아래 "Lock 켜짐" 검사)
    check("첫 묶음이 나간다", capture.calls.length === 1 && capture.calls[0].command === "input" && capture.calls[0].events.length === 2);
    capture.key("keydown", "KeyA");
    capture.calls[0].reject(busy);
    await settle();
    check("실패를 알린다", capture.failures.join() === "input");
    check("쉬는 동안에는 아무것도 보내지 않는다", capture.calls.length === 1 && timeouts.length === 1 && timeouts[0].ms === input.REMOTE_INPUT_RETRY_WAIT_MS);
    capture.key("keyup", "ShiftLeft");
    runFrames();
    check("쉬는 동안 들어온 입력도 기다린다", capture.calls.length === 1);
    fireTimeouts();
    check("쉰 뒤 먼저 떼기를 보낸다", capture.calls.length === 2 && capture.calls[1].command === "release_all");
    capture.calls[1]?.resolve();
    await settle();
    runFrames();
    check(
      "떼기 뒤에는 실패 뒤에 들어온 입력만 간다(실패 전에 쌓인 KeyA 는 버렸다)",
      capture.calls.length === 3 && capture.calls[2].command === "input" && JSON.stringify(capture.calls[2].events) === JSON.stringify([{ t: "key", code: "ShiftLeft", down: false, repeat: false }]),
      JSON.stringify(capture.calls[2]?.events),
    );
    capture.calls[2]?.resolve();
    await settle();
    capture.detach();
    check("성공한 뒤에는 다시 보내기가 남아 있지 않다", timeouts.length === 0);
  }

  {
    const capture = attach();
    capture.blur();
    check("blur 는 바로 떼기를 보낸다", capture.calls.length === 1 && capture.calls[0].command === "release_all");
    capture.calls[0].reject(busy);
    await settle();
    check("떼기가 실패하면 곧바로 되풀이하지 않고 쉰다", capture.calls.length === 1 && timeouts.length === 1);
    // 걷은 뒤에도(툴바의 일시정지) 떼기는 나가야 한다 — 세션은 이어지고 호스트의 키는 눌려 있다.
    capture.detach();
    fireTimeouts();
    check("쉰 뒤 떼기를 다시 보낸다(걷은 뒤에도)", capture.calls.length === 2 && capture.calls[1].command === "release_all");
    capture.calls[1]?.reject(busy);
    await settle();
    fireTimeouts();
    check("성공할 때까지 되풀이한다", capture.calls.length === 3 && capture.calls[2].command === "release_all");
    capture.calls[2]?.reject({ code: "NOT_FOUND", message: "not connected", stderr: null });
    await settle();
    check("접속이 없다는 답이면 그만둔다", timeouts.length === 0 && capture.calls.length === 3 && capture.failures.length === 3);
  }

  console.log("입력 — 키 · 버튼은 다음 프레임을 기다리지 않는다");
  {
    frames.length = 0;
    const capture = attach();
    capture.key("keydown", "KeyA");
    check("키는 rAF 가 돌기 전에 나간다", capture.calls.length === 1 && capture.calls[0].events.at(-1)?.code === "KeyA", JSON.stringify(capture.calls.map((c) => c.events)));
    capture.calls[0].resolve();
    await settle();
    runFrames();

    capture.move(50, 50);
    check("이동은 rAF 전에는 나가지 않는다", capture.calls.length === 1);
    runFrames();
    check("이동은 rAF 뒤에 나간다", capture.calls.length === 2 && capture.calls[1].events[0]?.t === "move", JSON.stringify(capture.calls[1]?.events));

    // 이동 묶음이 날아가 있는 동안의 이동 · 키 — 키가 앞 묶음을 앞지르지 않고, 그 앞의 이동과 같은 묶음으로 순서대로 나간다.
    capture.move(60, 60);
    capture.key("keyup", "KeyA");
    runFrames();
    check("앞 묶음이 날아가 있으면 키도 그 응답을 기다린다", capture.calls.length === 2);
    capture.calls[1].resolve();
    await settle();
    runFrames();
    check(
      "응답 뒤에 이동 · 키가 순서대로 한 묶음으로 나간다",
      capture.calls.length === 3 && capture.calls[2].events.map((e) => e.t).join(",") === "move,key",
      JSON.stringify(capture.calls[2]?.events),
    );
    capture.calls[2]?.resolve();
    await settle();

    capture.key("keydown", "KeyB", true);
    check("입력 → 화면 지연의 시작점은 키 누름만(뗌 · 반복 · 이동은 아니다)", capture.userInputs.length === 1, String(capture.userInputs.length));
    capture.calls.at(-1)?.resolve();
    await settle();
    capture.detach();
  }

  {
    // 누름이 날아가 있는 동안 뗀 키 — rAF 를 한 번도 돌리지 않는다(창이 가려지거나 컴포지터가 밀린 꼴). Linux 호스트는 뗌이 늦은 만큼 글자를 되풀이한다.
    frames.length = 0;
    const capture = attach("linux");
    const keys = (call) => JSON.stringify(call?.events.filter((event) => event.t !== "lockState"));
    capture.key("keydown", "KeyK");
    capture.key("keyup", "KeyK");
    check("누름이 날아가 있으면 뗌은 그 응답을 기다린다", capture.calls.length === 1 && keys(capture.calls[0]) === JSON.stringify([{ t: "key", code: "KeyK", down: true, repeat: false }]), keys(capture.calls[0]));
    capture.calls[0].resolve();
    await settle();
    check(
      "누름의 응답이 오면 rAF 없이 뗌이 나간다",
      capture.calls.length === 2 && capture.calls[1].command === "input" && keys(capture.calls[1]) === JSON.stringify([{ t: "key", code: "KeyK", down: false, repeat: false }]),
      JSON.stringify(capture.calls.map((c) => c.events)),
    );
    capture.calls[1]?.resolve();
    await settle();

    capture.key("keydown", "KeyA");
    capture.move(10, 10);
    capture.calls[2]?.resolve();
    await settle();
    check("응답 뒤에 이동만 남았으면 여전히 rAF 를 기다린다", capture.calls.length === 3, String(capture.calls.length));
    runFrames();
    check("rAF 가 오면 이동이 나간다", capture.calls.length === 4 && capture.calls[3].events.map((e) => e.t).join() === "move", keys(capture.calls[3]));
    capture.calls[3]?.resolve();
    await settle();
    capture.detach();
  }

  {
    // 답을 잃은 것으로 보고 넘긴 호출의 늦은 답 — 그 뒤에 보낸 묶음이 아직 날아가 있으면 겹쳐 보내지 않는다. 500ms 넘김은 가짜 시계로만 탄다.
    const realPerformance = Object.getOwnPropertyDescriptor(globalThis, "performance");
    let nowMs = 1000;
    Object.defineProperty(globalThis, "performance", { value: { now: () => nowMs }, configurable: true, writable: true });
    try {
      frames.length = 0;
      const capture = attach("linux");
      const keys = (call) => JSON.stringify(call?.events.filter((event) => event.t !== "lockState"));
      capture.key("keydown", "KeyA");
      nowMs += 600;
      capture.key("keydown", "KeyB");
      check("앞 호출이 500ms 넘게 답이 없으면 다음 묶음을 보낸다", capture.calls.length === 2 && keys(capture.calls[1]) === JSON.stringify([{ t: "key", code: "KeyB", down: true, repeat: false }]), keys(capture.calls[1]));
      capture.key("keyup", "KeyB");
      nowMs += 10;
      capture.calls[0].resolve();
      await settle();
      check("넘긴 호출의 늦은 답은 날아가 있는 묶음 위에 겹쳐 보내지 않는다", capture.calls.length === 2, JSON.stringify(capture.calls.map((c) => c.events)));
      capture.calls[1].resolve();
      await settle();
      check("날아가 있던 묶음의 답이 오면 rAF 없이 뗌이 나간다", capture.calls.length === 3 && keys(capture.calls[2]) === JSON.stringify([{ t: "key", code: "KeyB", down: false, repeat: false }]), keys(capture.calls[2]));
      capture.calls[2]?.resolve();
      await settle();
      capture.detach();
    } finally {
      Object.defineProperty(globalThis, "performance", realPerformance);
    }
  }

  console.log("입력 — 걷을 때 이 수집이 눌러 둔 것이 있으면 뗀다");
  {
    // 탭 바꾸기는 포커스를 옮기지 않아 blur 없이 걷힌다 — 그 뒤의 keyup 은 오지 않는다.
    frames.length = 0;
    timeouts.length = 0;
    const capture = attach("linux");
    capture.key("keydown", "KeyA");
    capture.calls[0].resolve();
    await settle();
    capture.detach();
    check("키를 누른 채 걷으면 떼기가 나간다", capture.calls.length === 2 && capture.calls[1].command === "release_all", JSON.stringify(capture.calls.map((c) => c.command)));
    capture.calls[1]?.resolve();
    await settle();
    runFrames();
    fireTimeouts();
    check("걷은 뒤에는 떼기 말고 나가지 않는다", capture.calls.length === 2);

    const button = attach("linux");
    button.fire("mousedown", { button: 0 });
    button.calls[0].resolve();
    await settle();
    button.detach();
    check("버튼을 누른 채 걷어도 떼기가 나간다", button.calls.length === 2 && button.calls[1].command === "release_all", JSON.stringify(button.calls.map((c) => c.command)));
    button.calls[1]?.resolve();
    await settle();
  }

  {
    // 누름의 답을 기다리는 사이 뗌이 대기열에 있는 채로 걷힌다 — 버린 뗌 대신 답 뒤에 떼기.
    frames.length = 0;
    const capture = attach("linux");
    capture.key("keydown", "KeyK");
    capture.key("keyup", "KeyK");
    capture.detach();
    check("앞 묶음이 날아가 있으면 걷어도 그 답을 기다린다", capture.calls.length === 1);
    capture.calls[0].resolve();
    await settle();
    check("답이 오면 떼기가 나간다", capture.calls.length === 2 && capture.calls[1].command === "release_all", JSON.stringify(capture.calls.map((c) => c.command)));
    capture.calls[1]?.resolve();
    await settle();
    runFrames();
    check("버린 뗌은 떼기 뒤에 다시 나가지 않는다", capture.calls.length === 2, JSON.stringify(capture.calls.map((c) => c.events)));
  }

  {
    // 같은 꼴의 버튼판 — 버튼 누름이 날아가 있고 뗌은 대기열에 있는 채로 걷힌다(장부에서는 이미 빠졌다. 걷기 조건의 대기열 쪽이 버튼도 봐야 한다).
    frames.length = 0;
    const capture = attach("linux");
    capture.fire("mousedown", { button: 0 });
    windowListeners.get("mouseup")({ button: 0, clientX: 50, clientY: 50, preventDefault() {} });
    capture.detach();
    check("버튼 누름이 날아가 있으면 걷어도 그 답을 기다린다", capture.calls.length === 1);
    capture.calls[0].resolve();
    await settle();
    check("답이 오면 버튼 뗌 대신 떼기가 나간다", capture.calls.length === 2 && capture.calls[1].command === "release_all", JSON.stringify(capture.calls.map((c) => c.command)));
    capture.calls[1]?.resolve();
    await settle();
  }

  {
    // 보통의 탭 바꾸기 · 세션 끝 — 떼기는 세션 전체라 같은 세션의 다른 창이 누른 것까지 뗀다.
    frames.length = 0;
    timeouts.length = 0;
    const capture = attach("linux");
    capture.key("keydown", "KeyA");
    capture.calls[0].resolve();
    await settle();
    capture.key("keyup", "KeyA");
    capture.calls[1].resolve();
    await settle();
    capture.fire("mousedown", { button: 0 });
    capture.calls[2].resolve();
    await settle();
    windowListeners.get("mouseup")({ button: 0, clientX: 50, clientY: 50, preventDefault() {} });
    capture.calls[3].resolve();
    await settle();
    capture.move(10, 10);
    runFrames();
    capture.calls[4]?.resolve();
    await settle();
    const before = capture.calls.length;
    capture.detach();
    runFrames();
    fireTimeouts();
    await settle();
    check("눌러 둔 것이 없으면 걷어도 아무 호출이 없다", before === 5 && capture.calls.length === before, `${before} → ${capture.calls.length}`);
  }

  console.log("입력 — 포인터 이벤트의 수식키 보정(input-9)");
  {
    const keyEvent = (code, down) => ({ t: "key", code, down, repeat: false });
    const flags = (ctrlKey, shiftKey, altKey) => ({ ctrlKey, shiftKey, altKey });
    let wrap = input.remoteModifierWrap(flags(true, false, false), new Set(), ["ctrl"]);
    check(
      "보낸 적 없는 Ctrl 이 붙은 휠은 ControlLeft 누름 · 뗌으로 감싼다",
      JSON.stringify(wrap) === JSON.stringify({ before: [keyEvent("ControlLeft", true)], after: [keyEvent("ControlLeft", false)] }),
      JSON.stringify(wrap),
    );
    wrap = input.remoteModifierWrap(flags(true, false, false), new Set(["ControlRight"]), ["ctrl"]);
    check("이미 보낸 Ctrl(오른쪽이어도)이 있으면 감싸지 않는다", wrap.before.length === 0 && wrap.after.length === 0);
    wrap = input.remoteModifierWrap(flags(true, true, false), new Set(), ["shift", "ctrl", "alt"]);
    check(
      "둘이면 안쪽부터 거꾸로 뗀다",
      JSON.stringify(wrap.before) === JSON.stringify([keyEvent("ShiftLeft", true), keyEvent("ControlLeft", true)]) &&
        JSON.stringify(wrap.after) === JSON.stringify([keyEvent("ControlLeft", false), keyEvent("ShiftLeft", false)]),
      JSON.stringify(wrap),
    );
    wrap = input.remoteModifierWrap(flags(false, true, false), new Set(), ["ctrl"]);
    check("고르지 않은 수식키(휠의 Shift)는 보지 않는다", wrap.before.length === 0);
    check("수식키 판별", input.remoteKeyCodeIsModifier("AltRight") && !input.remoteKeyCodeIsModifier("MetaLeft") && !input.remoteKeyCodeIsModifier("KeyA"));

    frames.length = 0;
    const capture = attach();
    capture.fire("wheel", { ctrlKey: true, deltaX: 0, deltaY: -100, deltaMode: 0 });
    check(
      "핀치(ctrlKey 가 붙은 휠)는 [Ctrl 누름, 휠, Ctrl 뗌] 한 묶음으로 나간다",
      capture.calls.length === 1 &&
        JSON.stringify(capture.calls[0].events) === JSON.stringify([keyEvent("ControlLeft", true), { t: "wheel", dx: 0, dy: -120 }, keyEvent("ControlLeft", false)]),
      JSON.stringify(capture.calls.map((c) => c.events)),
    );
    capture.calls[0].resolve();
    await settle();
    runFrames();

    capture.key("keydown", "ControlLeft");
    capture.calls.at(-1).resolve();
    await settle();
    capture.fire("wheel", { ctrlKey: true, deltaX: 0, deltaY: 100, deltaMode: 0 });
    runFrames();
    check(
      "실제로 누른 Ctrl 과 함께 굴린 휠은 감싸지 않는다(휠만 · rAF 뒤에)",
      capture.calls.length === 3 && JSON.stringify(capture.calls[2].events) === JSON.stringify([{ t: "wheel", dx: 0, dy: 120 }]),
      JSON.stringify(capture.calls.map((c) => c.events)),
    );
    capture.calls.at(-1).resolve();
    await settle();
    capture.key("keyup", "ControlLeft");
    capture.calls.at(-1).resolve();
    await settle();

    const before = capture.calls.length;
    capture.fire("mousedown", { button: 0, shiftKey: true });
    check(
      "포커스 전에 누른 Shift 로 누른 버튼은 [Shift 누름, 이동, 버튼, Shift 뗌] 한 묶음",
      capture.calls.length === before + 1 &&
        JSON.stringify(capture.calls[before].events) ===
          JSON.stringify([keyEvent("ShiftLeft", true), { t: "move", x: 32768, y: 32768 }, { t: "button", n: 0, down: true }, keyEvent("ShiftLeft", false)]),
      JSON.stringify(capture.calls.slice(before).map((c) => c.events)),
    );
    capture.calls.at(-1)?.resolve();
    await settle();
    windowListeners.get("mouseup")({ button: 0, clientX: 50, clientY: 50, preventDefault() {} });
    capture.calls.at(-1)?.resolve();
    await settle();
    capture.key("keydown", "ControlLeft");
    capture.calls.at(-1)?.resolve();
    await settle();
    capture.blur();
    capture.calls.at(-1)?.resolve();
    await settle();
    capture.fire("wheel", { ctrlKey: true, deltaX: 0, deltaY: -100, deltaMode: 0 });
    check(
      "blur(전부 떼기) 뒤에는 보낸 수식키 장부도 비어 다시 감싼다",
      capture.calls.at(-1).events[0]?.code === "ControlLeft",
      JSON.stringify(capture.calls.at(-1)?.events),
    );
    capture.calls.at(-1)?.resolve();
    await settle();
    capture.detach();
  }

  console.log("입력 — Caps Lock · Num Lock 켜짐(input-4)");
  {
    const on = (caps, num) => ({ caps, num });
    const before = input.remoteLockStateBeforeKey;
    check("수집의 첫 keydown 은 켜짐을 보낸다", JSON.stringify(before("KeyA", true, on(true, false), null)) === JSON.stringify(on(true, false)));
    check("보낸 값과 같으면 보내지 않는다", before("KeyA", true, on(true, false), on(true, false)) === null);
    check("한쪽만 달라도 둘 다 보낸다", JSON.stringify(before("Digit1", true, on(true, true), on(true, false))) === JSON.stringify(on(true, true)));
    check(
      "Lock 키 자신의 이벤트 · keyup 에서는 읽지 않는다",
      before("CapsLock", true, on(true, false), on(false, false)) === null &&
        before("NumLock", true, on(false, true), null) === null &&
        before("KeyA", false, on(true, false), on(false, false)) === null,
    );

    frames.length = 0;
    const capture = attach();
    const lockEvent = (caps, num) => ({ t: "lockState", caps, num });
    const sent = () => capture.calls.at(-1)?.events ?? [];
    const answer = async () => {
      capture.calls.at(-1)?.resolve();
      await settle();
    };
    capture.locks.NumLock = true;
    capture.key("keydown", "KeyA");
    check(
      "첫 keydown 앞에 켜짐이 같은 묶음으로 간다",
      JSON.stringify(sent()) === JSON.stringify([lockEvent(false, true), { t: "key", code: "KeyA", down: true, repeat: false }]),
      JSON.stringify(sent()),
    );
    await answer();
    capture.key("keyup", "KeyA");
    await answer();
    capture.key("keydown", "KeyB");
    check("켜짐이 그대로면 키만 간다", sent().length === 1 && sent()[0].code === "KeyB", JSON.stringify(sent()));
    await answer();
    // Caps Lock 을 누르면 그 키만 건너가 원격을 뒤집는다 — 켜짐은 다음 키에서 보낸다(호스트는 이미 맞으면 누르지 않는다)
    capture.locks.CapsLock = true;
    capture.key("keydown", "CapsLock");
    check("Lock 키 누름에는 켜짐을 붙이지 않는다", sent().length === 1 && sent()[0].code === "CapsLock", JSON.stringify(sent()));
    await answer();
    capture.key("keydown", "KeyC");
    check("다음 키 앞에 바뀐 켜짐을 보낸다", JSON.stringify(sent()[0]) === JSON.stringify(lockEvent(true, true)), JSON.stringify(sent()));
    await answer();
    capture.blur();
    await answer();
    capture.key("keydown", "KeyD");
    check("blur 뒤의 첫 keydown 은 같은 켜짐이어도 다시 보낸다", JSON.stringify(sent()[0]) === JSON.stringify(lockEvent(true, true)), JSON.stringify(sent()));
    await answer();
    capture.detach();

    const again = attach();
    again.locks.CapsLock = true;
    again.locks.NumLock = true;
    again.key("keydown", "KeyE");
    check("수집을 다시 걸면 처음부터 보낸다", JSON.stringify(again.calls.at(-1)?.events[0]) === JSON.stringify(lockEvent(true, true)), JSON.stringify(again.calls.at(-1)?.events));
    again.calls.at(-1)?.resolve();
    await settle();
    again.detach();
  }
}

// ── 화면 맞춤 모드의 배치와 좌표(session-12) ────────────────────────────────
console.log("화면 맞춤 — 배치와 포인터 좌표");
{
  const input = await load("remote-input-capture.ts");
  const near = (a, b) => Math.abs(a - b) <= 1;
  const L = video.remoteVideoGlLayout;
  check(
    "창에 맞춤(WebGL)의 배치는 그대로다 — 1000×600 상자 · 1080p",
    JSON.stringify(L(1000, 600, 1, 1920, 1080)) === JSON.stringify({ width: 1000, height: 563, left: 0, top: 18, lod: 0, sourceWidth: 1920, sourceHeight: 1080 }),
    JSON.stringify(L(1000, 600, 1, 1920, 1080)),
  );
  check(
    "창에 맞춤(WebGL)의 배치는 그대로다 — 125% · 4K 를 작은 창에(밉맵 단)",
    JSON.stringify(L(800, 450, 1.25, 3840, 2160)) === JSON.stringify({ width: 1000, height: 563, left: 0, top: 0, lod: 1, sourceWidth: 1920, sourceHeight: 1080 }),
    JSON.stringify(L(800, 450, 1.25, 3840, 2160)),
  );
  check(
    "100% 는 영상 화소 그대로 · 창보다 크면 왼쪽 위부터(넘친 만큼은 스크롤)",
    JSON.stringify(L(800, 600, 1, 1920, 1080, 1)) === JSON.stringify({ width: 1920, height: 1080, left: 0, top: 0, lod: 0, sourceWidth: 1920, sourceHeight: 1080 }),
    JSON.stringify(L(800, 600, 1, 1920, 1080, 1)),
  );
  check("100% 에서 창보다 작으면 가운데", (() => {
    const l = L(800, 600, 1, 640, 480, 1);
    return l.width === 640 && l.height === 480 && l.left === 80 && l.top === 60;
  })());
  check("50% · 200%", L(800, 600, 1, 3840, 2160, 0.5).width === 1920 && L(800, 600, 1, 640, 480, 2).width === 1280 && L(800, 600, 1, 640, 480, 2).left === 0);
  check("배율이 0 이하면 놓지 않는다", L(800, 600, 1, 640, 480, 0) === null && L(800, 600, 1, 640, 480, -1) === null);

  // 배율 모드의 끝에서 끝: 배치 → (스크롤한) canvas 의 화면 사각형 → 누른 점 → 원격 화소. canvas 는 상자 div 안에 absolute 로 놓인다.
  const clickToRemotePx = ({ boxLeft, boxTop, boxW, boxH, dpr, vw, vh, scale, scrollX, scrollY, clientX, clientY }) => {
    const l = L(boxW, boxH, dpr, vw, vh, scale);
    const canvasBox = { left: boxLeft + l.left / dpr - scrollX, top: boxTop + l.top / dpr - scrollY, width: l.width / dpr, height: l.height / dpr };
    const n = input.remotePointerFromClient(clientX, clientY, canvasBox, { width: vw, height: vh });
    return { x: (n.x / input.REMOTE_POINTER_NORMALIZED_MAX) * vw, y: (n.y / input.REMOTE_POINTER_NORMALIZED_MAX) * vh, inside: n.inside };
  };
  {
    // 125% 화면 · 100% · 오른쪽 300 · 아래 100 스크롤: 상자 안 (490, 360) css = 장치 (612.5, 450) + 스크롤 장치 (375, 125)
    const p = clickToRemotePx({ boxLeft: 10, boxTop: 40, boxW: 800, boxH: 600, dpr: 1.25, vw: 1920, vh: 1080, scale: 1, scrollX: 300, scrollY: 100, clientX: 500, clientY: 400 });
    check("100% · 스크롤한 채 누른 점이 그 아래 원격 화소로 간다", p.inside && near(p.x, 987.5) && near(p.y, 575), JSON.stringify(p));
  }
  {
    const p = clickToRemotePx({ boxLeft: 0, boxTop: 32, boxW: 800, boxH: 600, dpr: 1, vw: 640, vh: 480, scale: 2, scrollX: 400, scrollY: 0, clientX: 100, clientY: 132 });
    check("200% · 스크롤: 화면 2px = 원격 1px", p.inside && near(p.x, 250) && near(p.y, 50), JSON.stringify(p));
  }
  {
    const p = clickToRemotePx({ boxLeft: 0, boxTop: 32, boxW: 800, boxH: 600, dpr: 1, vw: 640, vh: 480, scale: 1, scrollX: 0, scrollY: 0, clientX: 40, clientY: 300 });
    check("100% 에서 가운데 놓인 화면 바깥(왼쪽 여백)은 영상 밖이다", !p.inside, JSON.stringify(p));
  }
  {
    const p = clickToRemotePx({ boxLeft: 0, boxTop: 32, boxW: 1000, boxH: 600, dpr: 1, vw: 1920, vh: 1080, scale: null, scrollX: 0, scrollY: 0, clientX: 500, clientY: 32 + 18 + 281.5 });
    check("창에 맞춤(WebGL) — canvas 가운데는 원격 가운데", p.inside && near(p.x, 960) && near(p.y, 540), JSON.stringify(p));
  }
  {
    // 2D 창에 맞춤: canvas 가 상자를 채우고 영상은 그 안에 object-contain(좌우 여백 55.6px)
    const box = { left: 0, top: 32, width: 1000, height: 500 };
    const center = input.remotePointerFromClient(500, 282, box, { width: 1920, height: 1080 });
    const margin = input.remotePointerFromClient(20, 282, box, { width: 1920, height: 1080 });
    check("창에 맞춤(2D) — 가운데는 가운데 · 좌우 여백은 영상 밖", center.inside && near(center.x, 32768) && near(center.y, 32768) && !margin.inside && margin.x === 0, JSON.stringify({ center, margin }));
  }
  {
    // [화면] 단계가 줄여 보낸 실행(도우미 capture_args 의 화소 예산 — 짝수로 내림): 같은 상자 · 같은 점은 원래 크기 실행과 같은 원격 화소로
    // 간다(정규 좌표는 그린 사각형 안의 비율이고, 호스트는 스트림이 아니라 모니터 크기로 푼다). 종횡비를 내림한 실행은 원격 화소 ±1
    const remotePx = (n, display) => ({ x: Math.round((n.x / input.REMOTE_POINTER_NORMALIZED_MAX) * (display.width - 1)), y: Math.round((n.y / input.REMOTE_POINTER_NORMALIZED_MAX) * (display.height - 1)) });
    const cases = [
      { display: { width: 1920, height: 1080 }, stream: { width: 1280, height: 720 }, box: { left: 0, top: 32, width: 1000, height: 600 }, slack: 0 },
      { display: { width: 3840, height: 2160 }, stream: { width: 1920, height: 1080 }, box: { left: 10, top: 40, width: 1600, height: 900 }, slack: 0 },
      { display: { width: 5120, height: 1440 }, stream: { width: 1810, height: 508 }, box: { left: 0, top: 32, width: 1800, height: 700 }, slack: 1 },
      { display: { width: 1366, height: 768 }, stream: { width: 1280, height: 718 }, box: { left: 0, top: 32, width: 1000, height: 600 }, slack: 1 },
    ];
    const misses = [];
    for (const { display, stream, box, slack } of cases) {
      for (const [fx, fy] of [[0.5, 0.5], [0.1, 0.2], [0.93, 0.81]]) {
        const rect = input.remoteVideoRectInBox(box.width, box.height, display.width, display.height);
        const clientX = box.left + rect.left + rect.width * fx;
        const clientY = box.top + rect.top + rect.height * fy;
        const full = remotePx(input.remotePointerFromClient(clientX, clientY, box, display), display);
        const shrunk = remotePx(input.remotePointerFromClient(clientX, clientY, box, stream), display);
        const off = Math.max(Math.abs(full.x - shrunk.x), Math.abs(full.y - shrunk.y));
        if (off > slack) misses.push({ display, stream, fx, fy, full, shrunk });
      }
    }
    check("줄여 보낸 실행에서도 누른 점이 같은 원격 화소로 간다", misses.length === 0, JSON.stringify(misses));
  }
}

// ── 입력 → 화면 지연(RemoteInputEchoWindow) ─────────────────────────────────
console.log("영상 — 입력 → 화면 지연");
{
  const STILL = video.REMOTE_INPUT_ECHO_STILL_MS;
  const MAX = video.REMOTE_INPUT_ECHO_MAX_MS;
  check("문턱은 150ms · 1000ms 다", STILL === 150 && MAX === 1000);

  const echo = new video.RemoteInputEchoWindow();
  echo.onInput(0);
  echo.onDraw(10);
  check("첫 장 전의 입력은 세지 않는다(첫 장은 반응이 아니다)", echo.take(10) === null);

  echo.onInput(1000);
  echo.onDraw(1060);
  check("멈춘 화면에서 입력 → 60ms 뒤 그림 = 표본 60", JSON.stringify(echo.take(1060)) === JSON.stringify({ medianMs: 60, maxMs: 60, count: 1 }), JSON.stringify(echo.take(1060)));

  echo.onDraw(1100);
  echo.onInput(1200);
  echo.onDraw(1210);
  check("프레임이 계속 오는 중(마지막 그림이 150ms 안)의 입력은 세지 않는다", echo.take(1210)?.count === 1);

  echo.onInput(2000);
  echo.onInput(2050);
  echo.onDraw(2100);
  check("기다리는 동안의 다음 입력은 시작점을 바꾸지 않는다", echo.take(2100)?.maxMs === 100);

  echo.onInput(3000);
  echo.onInput(4100);
  echo.onDraw(4140);
  const restarted = echo.take(4140);
  check("1초 넘게 반응 없던 입력은 버리고 다음 입력으로 다시 잰다", restarted?.count === 3 && restarted?.maxMs === 100, JSON.stringify(restarted));

  echo.onInput(5000);
  echo.onDraw(6200);
  check("1초 넘게 걸린 그림은 표본에 넣지 않는다", echo.take(6200)?.count === 3);

  echo.onInput(7000);
  echo.onDraw(7300);
  check(
    "중앙값 · 최댓값 · 개수(60 · 100 · 40 · 300 → 80 · 300 · 4)",
    JSON.stringify(echo.take(7300)) === JSON.stringify({ medianMs: 80, maxMs: 300, count: 4 }),
    JSON.stringify(echo.take(7300)),
  );
  check("10초 지난 표본은 빠진다(1060 · 2100 의 표본)", JSON.stringify(echo.take(12_100)) === JSON.stringify({ medianMs: 170, maxMs: 300, count: 2 }), JSON.stringify(echo.take(12_100)));
  check("전부 지나면 null", echo.take(17_300) === null);
}

// ── 뷰어 창의 호스트 알림(설계서 §7.5) ──────────────────────────────────────
console.log("뷰어 창 — 입력이 닿지 않는 상태의 알림");
{
  const session = await load("remote-viewer-session.ts");
  const connected = (notices) => ({
    type: "State",
    state: { phase: "connected", minor: 0, permission: "control", hostOs: "windows", displays: [], notices },
  });
  const kinds = (view) => view.notices.map((notice) => notice.kind).join(",");
  const shown = (view, kind, detail) => session.applyRemoteViewerLinkMessage(view, { type: "Notice", kind, detail });

  let view = session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, connected([]));
  view = shown(shown(view, "encoderFallback", "libx264"), "elevatedWindow");
  check("승격 창 알림이 뜬다", kinds(view) === "encoderFallback,elevatedWindow", kinds(view));
  view = shown(view, "secureDesktop");
  check("보안 화면으로 넘어가면 승격 창 알림을 갈아 끼운다", kinds(view) === "encoderFallback,secureDesktop", kinds(view));
  view = shown(view, "controlRestored");
  check("풀리면 그 알림이 내려가고 '풀렸다'는 줄은 남지 않는다", kinds(view) === "encoderFallback", kinds(view));
  view = shown(shown(view, "controlRestored"), "elevatedWindow");
  check("다시 생기면 다시 뜬다", kinds(view) === "encoderFallback,elevatedWindow", kinds(view));

  const fromHelloAck = session.applyRemoteViewerLinkMessage(
    session.REMOTE_VIEWER_SESSION_START,
    connected([{ kind: "elevatedWindow" }, { kind: "noDisplay" }, { kind: "controlRestored" }]),
  );
  check("접속할 때 실려 온 알림에도 같은 규칙이 걸린다", kinds(fromHelloAck) === "noDisplay", kinds(fromHelloAck));

  // 옛 판 원격 PC(뷰어 net 이 HelloAck 를 보고 붙인 판 알림) — 접속은 그대로고 줄로만 뜨며, 영상이 와도 남고 닫으면 내려간다
  let outdated = session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, connected([{ kind: "hostOutdated" }, { kind: "locked" }]));
  check("옛 판 원격 PC 알림이 접속과 함께 뜬다", outdated.link.phase === "connected" && kinds(outdated) === "hostOutdated,locked", kinds(outdated));
  outdated = session.applyRemoteViewerLinkMessage(outdated, { type: "VideoHeader", displayId: 0, rung: 0, fps: 30 });
  check("옛 판 알림은 영상이 와도 남는다", kinds(outdated).startsWith("hostOutdated"), kinds(outdated));
  check("닫으면 옛 판 알림이 내려간다", kinds(session.dismissRemoteHostNotice(outdated, "hostOutdated")) === "locked");

  // Linux Wayland 호스트: 동의 창을 누르기 전에는 화면이 없고(알림), 누른 뒤에야 영상이 온다
  let waiting = session.applyRemoteViewerLinkMessage(
    session.REMOTE_VIEWER_SESSION_START,
    connected([{ kind: "needsLocalConsent" }, { kind: "encoderFallback", detail: "mf-sw" }]),
  );
  waiting = shown(waiting, "noDisplay");
  check("화면이 오기 전에는 그 알림이 떠 있다", kinds(waiting) === "needsLocalConsent,encoderFallback,noDisplay", kinds(waiting));
  waiting = session.applyRemoteViewerLinkMessage(waiting, { type: "VideoHeader", runId: 1, displayId: 0, width: 1600, height: 900, fps: 30, rung: 0, avcc: "" });
  check("화면이 오면 '아직 화면이 없다'는 알림만 내려간다", kinds(waiting) === "encoderFallback", kinds(waiting));
}

// ── 툴바 [파일] 버튼(DOCS/remote-file-transfer-design.md §4-3) ────────────────
console.log("뷰어 창 — 파일 버튼의 상태");
{
  const session = await load("remote-viewer-session.ts");
  const connectedAs = (permission, files) => {
    const state = { phase: "connected", minor: 0, permission, hostOs: "windows", displays: [], notices: [] };
    if (files !== undefined) state.files = files;
    return session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, { type: "State", state });
  };
  const availability = (view) => session.remoteViewerFilesAvailability(view.link);
  check("연결 전에는 버튼이 없다", availability(session.REMOTE_VIEWER_SESSION_START) === null);
  check("제어 세션이고 호스트가 파일을 실었으면 켜진다", availability(connectedAs("control", true)) === "ready");
  check("보기 전용 세션은 꺼진다(호스트가 파일을 실어 보내도)", availability(connectedAs("view", true)) === "viewOnly");
  check("제어 세션인데 파일이 없으면 '원격 PC 의 앱이 지원하지 않음'", availability(connectedAs("control", false)) === "unsupported");
  check("파일 필드 전의 뷰어 net(필드 없음)은 지원하지 않음으로 읽는다", availability(connectedAs("control", undefined)) === "unsupported");
  const ended = session.endRemoteViewerSession(connectedAs("control", true), { kind: "stopped" });
  check("끊긴 뒤에는 버튼이 없다", availability(ended) === null);
  // 로그온 화면 세션은 다시 접속해도 승인을 받지 않는다 — "승인을 다시 받아야" 안내를 빼는 근거
  const logonState = { phase: "connected", minor: 0, permission: "control", hostOs: "windows", displays: [], notices: [{ kind: "logonScreen" }] };
  const logonEnded = session.endRemoteViewerSession(session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, { type: "State", state: logonState }), { kind: "stopped" });
  check("끊긴 세션이 로그온 화면이었는지 남는다", logonEnded.link.logonScreen === true && ended.link.logonScreen === false);
}

// ── 뷰어 창의 디스플레이 목록 갱신(설계서 §11.3) ─────────────────────────────
console.log("뷰어 창 — 호스트의 모니터 구성 변경");
{
  const session = await load("remote-viewer-session.ts");
  // 창이 받는 바이트부터 — 리듀서만 재면 파서가 type 을 버려도 초록이다(실제로 "Displays" 가 그렇게 빠져 있었다).
  const linkJson = (message) => video.parseRemoteViewerLinkMessage(new Uint8Array([1, ...new TextEncoder().encode(JSON.stringify(message))]));
  const parsedTypes = ["State", "Path", "VideoHeader", "Notice", "Displays"].map((type) => linkJson({ type }).kind);
  check("창 메시지 파서가 ViewerNetToGuiMessage 의 type 을 전부 받는다", parsedTypes.every((kind) => kind === "json"), parsedTypes.join(","));
  check("모르는 type 은 받지 않는다", linkJson({ type: "Nope" }).kind === "invalid");
  const five = [0, 1, 2, 3, 4].map((id) => ({ id, width: 1920, height: 1080, primary: id === 0 }));
  const three = five.slice(0, 3);
  const displaysMessage = (displays) => ({ type: "Displays", displays });
  const early = session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, displaysMessage(three));
  check("연결 전의 목록은 버린다", early.link.phase === "connecting");
  let view = session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, {
    type: "State",
    state: { phase: "connected", minor: 0, permission: "view", hostOs: "windows", displays: five, notices: [] },
  });
  view = session.applyRemoteViewerLinkMessage(view, { type: "VideoHeader", runId: 1, displayId: 2, width: 1920, height: 1080, fps: 30, rung: 0, avcc: "" });
  view = session.applyRemoteViewerLinkMessage(view, displaysMessage(three));
  check("목록을 갈아 끼운다(툴바의 모니터 선택이 따라간다)", view.link.phase === "connected" && view.link.displays.length === 3, JSON.stringify(view.link));
  check("권한 · 호스트 OS 는 그대로다", view.link.permission === "view" && view.link.hostOs === "windows");
  check("번호가 없는 목록(옛 호스트)이면 보던 화면 번호는 다음 VideoHeader 가 바꾼다", view.displayId === 2);
  // 보던 2번이 사라졌다 — 호스트가 주 모니터(0번)로 옮겼다고 번호를 실어 보낸다(일시정지 중이라 VideoHeader 는 오지 않는다)
  view = session.applyRemoteViewerLinkMessage(view, { type: "Displays", displays: three.slice(0, 2), captureDisplayId: 0 });
  check("번호가 같이 오면 툴바의 모니터 선택을 바로 맞춘다", view.displayId === 0, String(view.displayId));
  view = session.applyRemoteViewerLinkMessage(view, { type: "Notice", kind: "displayMoved" });
  view = session.applyRemoteViewerLinkMessage(view, { type: "Notice", kind: "displayMoved" });
  check("옮겨 간 알림은 한 줄로 접힌다", view.notices.map((n) => n.kind).join(",") === "displayMoved");
  check("알림을 닫을 수 있다", session.dismissRemoteHostNotice(view, "displayMoved").notices.length === 0);
  const beforeVideo = session.applyRemoteViewerLinkMessage(
    session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, {
      type: "State",
      state: { phase: "connected", minor: 0, permission: "view", hostOs: "windows", displays: five, notices: [] },
    }),
    { type: "Displays", displays: three, captureDisplayId: 1 },
  );
  check("영상을 받기 전이면 번호를 두지 않는다('영상 기다리는 중' 표시가 남는다)", beforeVideo.displayId === null);
}

// ── 설정 · 패널의 받기 상태(관리자 권한 실행 — 설계서 §13-Q38) ─────────────────
console.log("받기 상태 — 이 실행에서는 받을 수 없음");
{
  const { remoteHostReceiveState } = await load("remote-host-receive-state.ts");
  const state = (enabled, listening, unavailableReason = null) =>
    remoteHostReceiveState({ enabled, listening, unavailableReason });
  check("꺼짐 · 받는 중 · 켜져 있지만 못 받음", state(false, false) === "off" && state(true, true) === "listening" && state(true, false) === "notListening");
  check("끄는 중이라 enabled 가 먼저 내려가도 실제로 받으면 받는 중이다", state(false, true) === "listening");
  const reason = "관리자 권한으로 실행된 Gitpervisor 에서는 …";
  check("사유가 있으면 host.json 이 켜져 있어도 '받을 수 없음'이다", state(true, false, reason) === "unavailable");
  check("꺼져 있어도 '받을 수 없음'이다(켜기가 거절되니 '설정에서 켜기'를 권하지 않는다)", state(false, false, reason) === "unavailable");
}

// ── 뷰어 창의 탭(설계서 §9.3 D-U5 — 접속 하나 = 탭 하나) ─────────────────────
console.log("뷰어 창 — 탭 목록");
{
  const tabs = await load("remote-viewer-tabs.ts");
  const tab = (sessionId, hostName = `pc${sessionId}`, want = "control") => ({ sessionId, hostName, want });
  const ids = (state) => state.tabs.map((t) => t.sessionId).join(",");

  let state = tabs.remoteViewerTabsFromAttach([tab(3), tab(5)]);
  check("붙을 때 받은 목록의 마지막 탭을 보인다(방금 연 · 옮겨 온 탭)", state.selected === 5 && ids(state) === "3,5");
  check("빈 목록이면 보일 탭이 없다", tabs.remoteViewerTabsFromAttach([]).selected === null);

  state = tabs.focusRemoteViewerTab(state, tab(8));
  check("새 탭은 맨 뒤에 붙고 그 탭을 보인다", ids(state) === "3,5,8" && state.selected === 8);
  check("처음 붙는 탭에는 다시 접속 신호가 없다(어차피 접속부터 한다)", state.focusCounts[8] === undefined);
  state = tabs.focusRemoteViewerTab(state, tab(3, "renamed", "view"));
  check("이미 있는 탭이면 늘지 않고 그 탭을 보인다", ids(state) === "3,5,8" && state.selected === 3);
  check("다시 가리킨 탭은 다시 접속 신호를 받는다(끝난 탭이면 거기서 다시 접속)", state.focusCounts[3] === 1);
  check("이름 · 요청 권한은 새로 받는다", state.tabs[0].hostName === "renamed" && state.tabs[0].want === "view");
  check("같은 탭을 또 가리키면 신호가 또 바뀐다", tabs.focusRemoteViewerTab(state, tab(3)).focusCounts[3] === 2);

  check("없는 탭은 고르지 못한다", tabs.selectRemoteViewerTab(state, 99) === state);
  state = tabs.selectRemoteViewerTab(state, 5);
  check("탭을 고른다", state.selected === 5);
  let closed = tabs.removeRemoteViewerTab(state, 5);
  check("보이던 탭을 닫으면 오른쪽 탭을 보인다", ids(closed) === "3,8" && closed.selected === 8);
  closed = tabs.removeRemoteViewerTab(tabs.selectRemoteViewerTab(state, 8), 8);
  check("오른쪽이 없으면 왼쪽 탭을 보인다", ids(closed) === "3,5" && closed.selected === 5);
  closed = tabs.removeRemoteViewerTab(state, 3);
  check("다른 탭을 닫으면 보이던 탭은 그대로다", closed.selected === 5 && closed.focusCounts[3] === undefined);
  closed = tabs.removeRemoteViewerTab(tabs.removeRemoteViewerTab(tabs.removeRemoteViewerTab(state, 3), 5), 8);
  check("마지막 탭을 닫으면 보일 탭이 없다(창을 닫는다)", closed.tabs.length === 0 && closed.selected === null);
  check("없는 탭을 닫아도 그대로다", tabs.removeRemoteViewerTab(state, 99) === state);

  const paused = (userPaused, windowHidden, selected) => tabs.remoteViewerTabPaused({ userPaused, windowHidden, selected });
  check("보이는 탭만 영상을 받는다 — 숨은 탭은 일시정지", paused(false, false, true) === false && paused(false, false, false) === true);
  check("사용자 일시정지 · 창 최소화도 일시정지다", paused(true, false, true) && paused(false, true, true));
  check("탭이 하나면 메뉴에 새 창으로 띄우기가 없다", tabs.remoteViewerTabMenuItems(1, null).join(",") === "close");
  check("탭이 둘 이상이면 새 창으로 띄우기 · 탭 닫기", tabs.remoteViewerTabMenuItems(2, null).join(",") === "moveToNewWindow,close");
  check("접속 중이 아닌 탭(files=null)은 메뉴에 파일이 없다", !tabs.remoteViewerTabMenuItems(2, null).includes("openFiles"));
  for (const files of ["ready", "viewOnly", "unsupported"]) {
    check(`files=${files} 이면 파일이 맨 앞(탭 하나)`, tabs.remoteViewerTabMenuItems(1, files).join(",") === "openFiles,close");
    check(`files=${files} 이면 파일이 맨 앞(탭 둘 이상)`, tabs.remoteViewerTabMenuItems(2, files).join(",") === "openFiles,moveToNewWindow,close");
  }
}

// ── 링크 상태 · 품질 단 표시(remote-rustdesk-adoption-design.md B-1 · B-3) ─────
console.log("뷰어 창 — 연결 불안정 · 품질 단 표시");
{
  const session = await load("remote-viewer-session.ts");
  const apply = session.applyRemoteViewerLinkMessage;
  const jsonMessage = (body) => new Uint8Array([1, ...new TextEncoder().encode(JSON.stringify(body))]);
  const parsed = video.parseRemoteViewerLinkMessage(jsonMessage({ type: "LinkHealth", rttMs: 42, unstable: false }));
  check("LinkHealth 를 모르는 type 으로 버리지 않는다", parsed.kind === "json" && parsed.message.type === "LinkHealth", JSON.stringify(parsed));

  const connected = apply(session.REMOTE_VIEWER_SESSION_START, {
    type: "State",
    state: { phase: "connected", minor: 0, permission: "control", hostOs: "windows", displays: [], notices: [{ kind: "encoderFallback", detail: "x264" }], files: true },
  });
  check("옛 원격 PC(Pong 을 안 보낸다)는 링크 상태가 끝까지 없다", connected.linkHealth === null);
  let view = apply(connected, { type: "LinkHealth", rttMs: 42, unstable: false });
  check("RTT 를 받는다", view.linkHealth?.rttMs === 42 && view.linkHealth.unstable === false);
  view = apply(view, { type: "LinkHealth", rttMs: null, unstable: true });
  check("불안정이 오면 불안정이다", view.linkHealth?.unstable === true && view.linkHealth.rttMs === null);
  view = apply(view, { type: "LinkHealth", rttMs: 30, unstable: false });
  check("돌아오면 곧바로 내린다", view.linkHealth?.unstable === false && view.linkHealth.rttMs === 30);
  check("끊기면 링크 상태를 버린다", session.endRemoteViewerSession(view, { kind: "connectionLost" }).linkHealth === null);

  check("첫 영상 머리 전에는 품질이 없다", connected.quality === null);
  const header = { type: "VideoHeader", runId: 3, displayId: 0, width: 1920, height: 1080, fps: 30, rung: 2, avcc: "AQ==" };
  view = apply(view, header);
  check("머리의 단 · fps 를 보인다 — boost 필드가 없는 원격 PC 는 꺼짐", view.quality?.rung === 2 && view.quality.boost === false && view.quality.fps === 30, JSON.stringify(view.quality));
  view = apply(view, { ...header, runId: 4, rung: 0, boost: true, fps: 60 });
  check("새 실행의 머리가 품질을 갈아 끼운다", view.quality?.rung === 0 && view.quality.boost === true && view.quality.fps === 60);

  check("접속 때 실려 온 인코더 대체를 보인다", connected.encoderFallback === "x264");
  view = apply(view, { type: "Notice", kind: "encoderFallback", detail: "mf-sw" });
  check("세션 도중의 대체가 그것을 갈아 끼운다", view.encoderFallback === "mf-sw");
  view = session.dismissRemoteHostNotice(view, "encoderFallback");
  check("알림을 닫아도 통계 줄의 인코더는 남는다", view.encoderFallback === "mf-sw" && !view.notices.some((n) => n.kind === "encoderFallback"));
  check("다른 알림은 인코더를 바꾸지 않는다", apply(view, { type: "Notice", kind: "locked" }).encoderFallback === "mf-sw");
}

// ── 느린 디코더 따라잡기(B-4 video-2) ─────
console.log("뷰어 창 — 느린 디코더 따라잡기");
{
  const slow = (newestSubmittedTsMs, lastDrawnTsMs, behindSinceMs, lastOutputAtMs, nowMs) =>
    video.remoteVideoDecoderNeedsCatchUp({ newestSubmittedTsMs, lastDrawnTsMs, behindSinceMs, lastOutputAtMs, nowMs });
  const behind = video.REMOTE_VIDEO_SLOW_BEHIND_MS;
  const longFor = video.REMOTE_VIDEO_SLOW_FOR_MS;
  check("문턱 이하로 뒤면 밀림이 아니다 — 시작 시각도 지운다", (() => {
    const r = slow(10_000, 10_000 - behind, 1_000, 9_990, 10_000);
    return r.behindSinceMs === null && !r.catchUp;
  })());
  check("아직 그린 것이 없으면 판정하지 않는다(멎은 디코더 규칙의 몫)", slow(10_000, null, null, 0, 10_000).catchUp === false);
  check("밀리기 시작한 때를 적는다", (() => {
    const r = slow(10_000, 9_000, null, 9_990, 10_000);
    return r.behindSinceMs === 10_000 && !r.catchUp;
  })());
  check("출력이 나오는 채로 2초 밀리면 따라잡는다", (() => {
    const r = slow(20_000, 19_000, 10_000, 10_000 + longFor - 10, 10_000 + longFor);
    return r.catchUp && r.behindSinceMs === 10_000;
  })());
  check("2초가 안 됐으면 기다린다", slow(20_000, 19_000, 10_000, 11_990, 10_000 + longFor - 1).catchUp === false);
  check("출력이 멎었으면 따라잡기가 아니다(3초 멎음 규칙이 맡는다)", (() => {
    const r = slow(20_000, 19_000, 10_000, 10_000, 10_000 + longFor);
    return !r.catchUp && r.behindSinceMs === 10_000;
  })());
  check("화면이 바뀌며 ts 가 몇 초 건너뛰어도 곧 따라잡으면 시작 시각이 지워진다", slow(15_000, 15_000, 10_000, 10_100, 10_100).behindSinceMs === null);
}

// ── 세션 도중 모니터 목록 변경 · 커서 모양(묶음 H) ─────
console.log("뷰어 창 — Displays 메시지 · 커서 모양");
{
  const session = await load("remote-viewer-session.ts");
  const cursor = await load("remote-viewer-cursor.ts");
  const jsonMessage = (body) => new Uint8Array([1, ...new TextEncoder().encode(JSON.stringify(body))]);
  const displays = [
    { id: 1, width: 2560, height: 1440, primary: true },
    { id: 2, width: 1920, height: 1080, primary: false },
  ];
  // Rust 는 Displays 를 창 Channel 로 보낸다(remote_viewer_link.rs ViewerWindowMessageKind::Displays) — 여기서 모르는 type 으로 버리면 목록이 영영 안 바뀐다
  const parsed = video.parseRemoteViewerLinkMessage(jsonMessage({ type: "Displays", displays, captureDisplayId: 2 }));
  check("Displays 를 모르는 type 으로 버리지 않는다", parsed.kind === "json" && parsed.message.type === "Displays", JSON.stringify(parsed));
  const connected = session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, {
    type: "State",
    state: { phase: "connected", minor: 0, permission: "control", hostOs: "windows", displays: [displays[0]], notices: [], files: true },
  });
  const after = parsed.kind === "json" ? session.applyRemoteViewerLinkMessage(connected, parsed.message) : connected;
  check("받은 Displays 가 모니터 목록을 갈아 끼운다", after.link.phase === "connected" && after.link.displays.length === 2);

  check("커서 모양: 모르는 값 · 저장된 것이 없으면 원격 모양", cursor.parseRemoteViewerCursorShape("x") === "remote" && cursor.parseRemoteViewerCursorShape(null) === "remote");
  check("커서 모양: 저장된 화살표 · 점은 그대로", cursor.parseRemoteViewerCursorShape("dot") === "dot" && cursor.parseRemoteViewerCursorShape("arrow") === "arrow");
  check("화살표는 브라우저 기본 커서(빈 값)", cursor.remoteViewerCursorCss("arrow", "url(\"blob:x\") 1 1, auto", false) === "");
  const dot = cursor.remoteViewerCursorCss("dot", null, false);
  check("점은 data URL + 핫스팟 + 폴백", /^url\("data:image\/svg\+xml,[^"]+"\) \d+ \d+, crosshair$/.test(dot), dot);
  check("원격 모양이 한 번도 안 왔으면 화살표(빈 값)", cursor.remoteViewerCursorCss("remote", null, false) === "");
  const remoteCss = cursor.remoteCursorCss("blob:http://tauri.localhost/0b6c", 3, 7);
  check("원격 모양은 blob URL + 핫스팟 + 기본 커서 폴백", remoteCss === 'url("blob:http://tauri.localhost/0b6c") 3 7, auto', remoteCss);
  check("원격 모양이 오면 그 CSS", cursor.remoteViewerCursorCss("remote", remoteCss, false) === remoteCss);
  // 커서 2단계(remote-rustdesk-adoption-design.md §10-P): 원격 모양은 영상에 커서가 없다 — 원격 커서가 숨으면 포인터를 점으로
  check("숨은 원격 커서: 원격 모양의 포인터는 점이 된다", cursor.remoteViewerCursorCss("remote", remoteCss, true) === dot);
  check("숨은 원격 커서: 한 번도 모양이 안 왔어도 점", cursor.remoteViewerCursorCss("remote", null, true) === dot);
  check("숨은 원격 커서: 화살표 · 점 선택은 그대로", cursor.remoteViewerCursorCss("arrow", remoteCss, true) === "" && cursor.remoteViewerCursorCss("dot", null, true) === dot);
  check(
    "영상 속 커서는 원격 모양에서만 뺀다",
    cursor.remoteViewerWantsVideoCursor("remote") === false && cursor.remoteViewerWantsVideoCursor("arrow") === true && cursor.remoteViewerWantsVideoCursor("dot") === true,
  );
  const hiddenShape = video.parseRemoteViewerLinkMessage(jsonMessage({ type: "CursorShape", id: 9, hidden: true }));
  check("숨음이 실린 CursorShape 를 버리지 않는다", hiddenShape.kind === "json" && hiddenShape.message.type === "CursorShape" && hiddenShape.message.hidden === true, JSON.stringify(hiddenShape));

  // 커서 모양 메시지: 창이 모르는 type 으로 버리지 않고, 화면 상태는 바꾸지 않는다
  const shapeMessage = video.parseRemoteViewerLinkMessage(jsonMessage({ type: "CursorShape", id: 7 }));
  check("CursorShape 를 모르는 type 으로 버리지 않는다", shapeMessage.kind === "json" && shapeMessage.message.type === "CursorShape", JSON.stringify(shapeMessage));
  check("CursorShape 는 화면 상태를 바꾸지 않는다", shapeMessage.kind === "json" && session.applyRemoteViewerLinkMessage(connected, shapeMessage.message) === connected);

  // 호스트가 보낸 픽셀을 다시 검사한다 — 1×2, 핫스팟 (0,1)
  const b64 = (bytes) => btoa(String.fromCharCode(...bytes));
  const good = { w: 1, h: 2, hotX: 0, hotY: 1, rgba: b64([1, 2, 3, 4, 5, 6, 7, 8]) };
  const decoded = cursor.decodeRemoteCursorImage(good);
  check("맞는 모양은 RGBA 로 풀린다", decoded !== null && decoded.width === 1 && decoded.height === 2 && decoded.hotY === 1 && Array.from(decoded.rgba).join() === "1,2,3,4,5,6,7,8");
  const refused = [
    ["폭 0", { ...good, w: 0 }],
    ["폭 129", { ...good, w: 129, rgba: b64(new Array(129 * 2 * 4).fill(0)) }],
    ["소수 폭", { ...good, w: 1.5 }],
    ["핫스팟이 그림 밖", { ...good, hotY: 2 }],
    ["음수 핫스팟", { ...good, hotX: -1 }],
    ["길이가 하나 모자람", { ...good, rgba: b64([1, 2, 3, 4, 5, 6, 7]) }],
    ["길이가 하나 넘침", { ...good, rgba: b64([1, 2, 3, 4, 5, 6, 7, 8, 9]) }],
    ["base64 가 아님", { ...good, rgba: "!!!!!!!!!!!!" }],
    ["문자열이 아님", { ...good, rgba: 12 }],
  ];
  for (const [label, image] of refused) check(`틀린 모양은 버린다: ${label}`, cursor.decodeRemoteCursorImage(image) === null);

  // id 캐시: 64개 · 오래 안 쓴 것부터 버리고 · 버리거나 닫을 때 blob URL 을 놓는다
  const revoked = [];
  const cache = new cursor.RemoteCursorCssCache((url) => revoked.push(url), 3);
  for (const id of [1, 2, 3]) cache.put(id, `blob:${id}`, 0, 0);
  check("넣은 모양은 id 로 꺼낸다", cache.use(1) === cursor.remoteCursorCss("blob:1", 0, 0));
  cache.put(4, "blob:4", 1, 2);
  check("넘치면 가장 오래 안 쓴 것(2)을 버리고 그 URL 을 놓는다", cache.use(2) === null && revoked.join() === "blob:2" && cache.use(1) !== null);
  cache.put(4, "blob:4b", 1, 2);
  check("같은 id 를 다시 넣으면 옛 URL 을 놓는다", revoked.join() === "blob:2,blob:4");
  cache.dispose();
  check("닫으면 남은 URL 을 전부 놓는다", ["blob:1", "blob:3", "blob:4b"].every((url) => revoked.includes(url)) && revoked.length === 5);
  check("닫은 뒤에 끝난 인코딩의 URL 은 곧바로 놓고 CSS 를 내지 않는다", cache.put(9, "blob:9", 0, 0) === null && revoked.at(-1) === "blob:9");
  check("캐시 크기는 호스트가 기억하는 id 수와 같다(64)", cursor.REMOTE_CURSOR_CACHE_MAX === 64);
}

// ── 바로 접속 기기 자동 재접속(remote-rustdesk-adoption-design.md §6 F · session-2) ─────
console.log("뷰어 창 — 바로 접속 기기 자동 재접속");
{
  const reconnect = await load("remote-viewer-reconnect.ts");
  const session = await load("remote-viewer-session.ts");
  const plan = (reason, attempts = 0, sinceFirstDropMs = 0, autoApproved = true) =>
    reconnect.planRemoteViewerReconnect({ reason, autoApproved, attempts, sinceFirstDropMs });
  const lost = { kind: "connectionLost" };
  const busy = { kind: "denied", reason: "busy" };
  const retryIn = (p) => (p.kind === "retry" ? p.retryInMs : null);

  check("망 단절이면 1초 뒤 다시 건다", retryIn(plan(lost)) === 1_000, JSON.stringify(plan(lost)));
  check("호스트가 알린 망 단절(Bye connectionLost)도 다시 건다", retryIn(plan({ kind: "bye", reason: "connectionLost" })) === 1_000);
  const intervals = [0, 1, 2, 3, 4, 5, 6, 9].map((n) => retryIn(plan(lost, n)));
  check("간격은 1 → 2 → 4 → 8 → 16 → 30초, 그 뒤로 30초", intervals.join(",") === "1000,2000,4000,8000,16000,30000,30000,30000", intervals.join(","));
  check("승인 창으로 선 세션(autoApproved=false)은 다시 걸지 않는다", plan(lost, 0, 0, false).kind === "stop");
  check("재시도 중의 Busy(호스트가 옛 세션을 아직 쥐고 있다)는 계속한다", retryIn(plan(busy, 1, 1_000)) === 2_000);
  check("첫 접속의 Busy 는 다시 걸지 않는다", plan(busy, 0).kind === "stop");
  for (const reason of ["hostStopped", "peerRemoved", "hostDisabled", "hostShutdown", "idle", "preempted", "viewerLeft", "captureFailed", "bannerLost", "unknown"]) {
    check(`의도한 종료 bye:${reason} 는 멈춘다`, plan({ kind: "bye", reason }, 1, 1_000).kind === "stop");
  }
  for (const reason of ["rejected", "timeout", "noUi", "peerOutdated", "unknown"]) {
    check(`거절 denied:${reason} 는 멈춘다(재시도 중이어도)`, plan({ kind: "denied", reason }, 2, 3_000).kind === "stop");
  }
  for (const kind of ["stopped", "unknownToHost", "relayRefused", "protocolViolation", "decoderFailed", "pinUnsupported"]) {
    check(`${kind} 는 멈춘다`, plan({ kind }, 1, 1_000).kind === "stop");
  }
  check("창 쪽 사유(디코더 · 커맨드 실패)도 멈춘다", plan({ kind: "decoderUnsupported", detail: "x" }).kind === "stop" && plan({ kind: "commandFailed", message: "x" }).kind === "stop");
  const limit = reconnect.REMOTE_VIEWER_RECONNECT_LIMIT_MS;
  check("2분 한도는 120초다", limit === 120_000);
  check("다음 시도가 첫 끊김부터 2분 안이면 건다", retryIn(plan(lost, 6, limit - 30_000)) === 30_000);
  check("다음 시도가 2분을 넘기면 멈춘다", plan(lost, 6, limit - 29_999).kind === "stop" && plan(busy, 3, limit).kind === "stop");

  // 다시 선 세션의 autoApproved 를 창 상태에서 읽는다 — 옛 호스트 · 옛 뷰어 net 은 싣지 않는다(= 자동 재접속 없음)
  const connectedWith = (autoApproved) => {
    const state = { phase: "connected", minor: 0, permission: "control", hostOs: "windows", displays: [], notices: [], files: true };
    if (autoApproved !== undefined) state.autoApproved = autoApproved;
    return session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, { type: "State", state }).link;
  };
  check("바로 접속 세션이면 창 상태에 autoApproved 가 선다", connectedWith(true).autoApproved === true);
  check("승인 창 세션은 false", connectedWith(false).autoApproved === false);
  check("필드가 없으면(옛 호스트) false", connectedWith(undefined).autoApproved === false);
}

// ── 로그온 화면 → 사용자 앱 인계 뒤 자동 재접속(remote-logon-screen-design.md §4.5 (1) 3 · §11 H3) ─────
console.log("뷰어 창 — 로그온 화면 인계 자동 재접속");
{
  const handover = await load("remote-viewer-handover-reconnect.ts");
  const session = await load("remote-viewer-session.ts");
  const plan = (reason, attempts = 0, sinceHandoverMs = 0, logonScreen = false) =>
    handover.planRemoteViewerHandoverReconnect({ reason, logonScreen, attempts, sinceHandoverMs });
  const bye = (reason) => ({ kind: "bye", reason });
  const denied = (reason) => ({ kind: "denied", reason });
  const lost = { kind: "connectionLost" };
  const show = (p) => (p.kind === "retry" ? `retry ${p.retryInMs}` : p.kind);
  const limit = handover.REMOTE_VIEWER_HANDOVER_LIMIT_MS;

  // 사유 × 거절 × 시도 × 시각 — [끝 사유, 이미 건 횟수, 인계 Bye 뒤 지난 ms, 기대]
  const table = [
    [bye("hostHandover"), 0, 0, "retry 500"],
    [denied("busy"), 1, 500, "retry 1000"],
    [lost, 2, 1_500, "retry 1000"],
    [denied("busy"), 3, 2_500, "retry 2000"],
    [lost, 4, 4_500, "retry 4000"],
    [denied("busy"), 5, 8_500, "retry 8000"],
    [lost, 6, 16_500, "retry 8000"],
    [bye("hostHandover"), 2, 1_500, "retry 1000"],
    [denied("busy"), 9, limit - 8_000, "retry 8000"],
    [denied("busy"), 9, limit - 7_999, "giveUp"],
    [lost, 1, limit, "giveUp"],
    // 시간당 상한 초과 · 그 밖 거절은 다시 걸어도 같다
    [denied("rejected"), 1, 1_000, "giveUp"],
    [denied("timeout"), 1, 1_000, "giveUp"],
    [denied("noUi"), 1, 1_000, "giveUp"],
    [denied("unknown"), 1, 1_000, "giveUp"],
    [bye("consoleUserChanged"), 1, 1_000, "giveUp"],
    [bye("hostStopped"), 1, 1_000, "giveUp"],
    [bye("connectionLost"), 1, 1_000, "giveUp"],
    [bye("hostDisabled"), 1, 1_000, "giveUp"],
    // 멈추는 서비스 net 은 말없이 닫는다 — 뷰어 net 은 그것을 "이 기기를 모름"과 가르지 못한다(0.96.4 VM: 다시 시작)
    [{ kind: "unknownToHost" }, 1, 1_000, "retry 1000"],
    [{ kind: "unknownToHost" }, 0, 0, "none"],
    [{ kind: "relayRefused" }, 1, 1_000, "giveUp"],
    [{ kind: "stopped" }, 1, 1_000, "giveUp"],
    [{ kind: "commandFailed", message: "x" }, 1, 1_000, "giveUp"],
    // 인계가 아닌 첫 끊김은 이 정책의 몫이 아니다 — 바로 접속 재접속 · [다시 접속] 버튼
    [bye("consoleUserChanged"), 0, 0, "none"],
    [bye("unknown"), 0, 0, "none"],
    [bye("hostStopped"), 0, 0, "none"],
    [bye("hostShutdown"), 0, 0, "none"],
    [lost, 0, 0, "none"],
    [denied("busy"), 0, 0, "none"],
    [denied("rejected"), 0, 0, "none"],
  ];
  for (const [reason, attempts, since, want] of table) {
    const got = show(plan(reason, attempts, since));
    check(`${session.remoteViewerEndReasonCode(reason)} · ${attempts}회 · ${since}ms → ${want}`, got === want, got);
  }

  // 원격 PC 다시 시작 — 로그온 화면 세션을 서비스가 `hostShutdown` 으로 끝내면 따라간다(§4.5 (2). 0.96.7 VM: 여기서 [다시 접속]에 멈췄다)
  const onLogonScreen = [
    [bye("hostShutdown"), "retry 500", "hostRestart"],
    [bye("hostHandover"), "retry 500", "userApp"],
    // 로그온 화면 세션이어도 그 밖의 끝은 이 정책의 몫이 아니다
    [bye("hostDisabled"), "none", null],
    [bye("consoleUserChanged"), "none", null],
    [bye("captureFailed"), "none", null],
    [bye("viewerLeft"), "none", null],
    [lost, "none", null],
    [{ kind: "stopped" }, "none", null],
  ];
  for (const [reason, want, follow] of onLogonScreen) {
    const got = show(plan(reason, 0, 0, true));
    const gotFollow = handover.remoteViewerHandoverFollowOf(reason, true);
    check(`로그온 화면 세션 · ${session.remoteViewerEndReasonCode(reason)} → ${want} · ${follow}`, got === want && gotFollow === follow, `${got} · ${gotFollow}`);
  }
  check(
    "사용자 앱 세션의 hostShutdown(앱을 껐다 · 서비스 없는 로그오프)은 따라가지 않는다",
    plan(bye("hostShutdown"), 0, 0, false).kind === "none" && handover.remoteViewerHandoverFollowOf(bye("hostShutdown"), false) === null,
  );
  check("사용자 앱 세션의 hostHandover 는 그대로 따라간다", handover.remoteViewerHandoverFollowOf(bye("hostHandover"), false) === "userApp");
  check("따라가는 중에 받은 hostShutdown(멈추는 서비스가 막 받은 접속을 끝냈다)은 공백이다", show(plan(bye("hostShutdown"), 1, 1_000)) === "retry 1000");
  check("따라가는 중의 판정은 로그온 화면 여부를 보지 않는다", show(plan(lost, 2, 1_500, true)) === show(plan(lost, 2, 1_500, false)));
  check("다시 시작을 따라가는 묶음도 기한에서 멈춘다", plan(lost, 9, limit, true).kind === "giveUp" && plan({ kind: "unknownToHost" }, 9, limit - 7_999, true).kind === "giveUp");
  // 다시 시작 한 번의 흐름: Bye → (멈추는 서비스가 말없이 닫음) → (꺼져 있어 답 없음) … → 붙는다. 붙기 전까지 한 번도 멈추지 않는다
  {
    const during = [{ kind: "unknownToHost" }, lost, lost, denied("busy"), lost];
    let attempts = 0;
    let since = 0;
    let p = plan(bye("hostShutdown"), 0, 0, true);
    for (const reason of during) {
      if (p.kind !== "retry") break;
      since += p.retryInMs + 20_000; // 답 없는 시도는 뷰어 net 기한(20초)까지 버틴다
      attempts += 1;
      p = plan(reason, attempts, since);
    }
    check("다시 시작 흐름(말없이 닫힘 → 답 없음 ×2 → Busy → 답 없음)에서 계속 다시 건다", p.kind === "retry" && attempts === during.length, `${show(p)} · ${attempts}회 · ${since}ms`);
  }
  check("인계 기한은 서비스의 인계 대기와 같은 120초다", limit === 120_000);
  // 시도가 곧바로 끝나는(Busy) 최악에서 120초 안에 거는 횟수 — 원격 PC 상한에는 안 들어가도 시도마다 뷰어 net 기동 · 릴레이 접속이 든다
  {
    let attempts = 0;
    let since = 0;
    for (let p = plan(bye("hostHandover")); p.kind === "retry"; p = plan(denied("busy"), attempts, since)) {
      since += p.retryInMs;
      attempts += 1;
    }
    check("120초 안의 인계 재시도는 18회 이하다", attempts > 0 && attempts <= 18 && since <= limit, `${attempts}회 · 마지막 ${since}ms`);
  }
  // 짧은 다이얼(뷰어 net 의 viewer_handover_dial_attempt_ms)은 인계 묶음의 시도에만 — 플래그가 IPC 를 지나 Start 까지 가는지 소스로 잰다.
  // 컴파일러는 키 이름(`handover`)이 어긋나도 못 본다: Rust 는 Option 이라 빠진 키를 일반 접속으로 받는다
  {
    const read = (path) => readFileSync(join(ROOT, path), "utf8");
    const viewerSession = read("src/components/remote/RemoteViewerSession.tsx");
    const ipcSource = read("src/lib/ipc.ts");
    const command = read("src-tauri/src/commands/remote.rs");
    // 서비스가 접속을 쥐고 새 로그온 화면을 기다리는 동안(끝나는 콘솔) 뷰어 net 은 승인 대기에 머문다 — 따라가는 묶음에서는 그것도 다시 접속 중이다
    check(
      "따라가는 묶음의 승인 대기는 다시 접속 중으로 그린다(승인 창 안내가 아니다)",
      handover.remoteViewerApprovalWaitIsReconnect("awaitingApproval", "userApp") &&
        handover.remoteViewerApprovalWaitIsReconnect("awaitingApproval", "hostRestart") &&
        !handover.remoteViewerApprovalWaitIsReconnect("awaitingApproval", null) &&
        !handover.remoteViewerApprovalWaitIsReconnect("connecting", "userApp") &&
        !handover.remoteViewerApprovalWaitIsReconnect("connected", "userApp") &&
        !handover.remoteViewerApprovalWaitIsReconnect("disconnected", "userApp"),
    );
    check(
      "다시 접속 중 카드와 승인 대기 안내가 그 판정을 같이 쓴다(둘이 겹치거나 둘 다 빠지지 않는다)",
      /const approvalWaitIsReconnect = remoteViewerApprovalWaitIsReconnect\(link\.phase, reconnect\?\.follow \?\? null\);/.test(viewerSession) &&
        /\{reconnect !== null && \(link\.phase === "disconnected" \|\| link\.phase === "connecting" \|\| approvalWaitIsReconnect\) && \(/.test(viewerSession) &&
        /\{\(\(link\.phase === "awaitingApproval" && !approvalWaitIsReconnect\) \|\| \(link\.phase === "connecting" && reconnect === null\)\) && \(/.test(viewerSession),
    );
    check(
      "따라가는 묶음(인계 · 다시 시작)의 시도만 handover 로 접속한다",
      /const handover = \(reconnectSeriesRef\.current\?\.follow \?\? null\) !== null;/.test(viewerSession) && /ipc\.remoteViewerConnect\(sessionId, onLinkMessage, handover, videoCursor, screenCodec, h264Fallback, screenProfileRef\.current\)/.test(viewerSession),
    );
    check("ipc 래퍼가 handover 를 remote_viewer_connect 에 싣는다", /callMutating<void>\("remote_viewer_connect", \{ sessionId, onMessage, handover, videoCursor, screenCodec, h264Fallback, screenProfile \}\)/.test(ipcSource));
    // [화면] 고르기는 원격 PC 의 minor 만 본다(remoteScreenProfilesOffered) — 그것이 min(원격 PC, 이 PC) 와 같으려면 이 판의 와이어 minor 가 문턱 이상이어야 한다
    const wireMinor = Number(/pub const REMOTE_WIRE_MINOR: u16 = (\d+);/.exec(read("src-tauri/remote/core/src/wire.rs"))?.[1]);
    const profilesMinor = Number(/export const REMOTE_SCREEN_PROFILES_MIN_WIRE_MINOR = (\d+);/.exec(read("src/lib/remote-screen-profile.ts"))?.[1]);
    check(
      "[화면] 고르기의 문턱(minor)이 이 판의 와이어 minor 이하다 — 원격 PC 의 minor 만 봐도 min(원격 PC, 이 PC) 판정과 같다",
      Number.isInteger(wireMinor) && Number.isInteger(profilesMinor) && profilesMinor >= 2 && profilesMinor <= wireMinor,
      `REMOTE_WIRE_MINOR=${wireMinor} · 문턱=${profilesMinor}`,
    );
    check("Rust 커맨드가 handover 를 받는다(없으면 일반 접속)", /pub fn remote_viewer_connect\([^)]*handover: Option<bool>[^)]*\)/.test(command) && /handover == Some\(true\)/.test(command));
    // 커서 2단계(§10-P): 접속마다(자동 재접속 · 인계 재접속 포함) 지금 커서 선택이 실린다. 없으면 그린다(옛 창 · 빠진 인자)
    check(
      "접속은 지금 커서 선택으로 영상 속 커서를 청한다",
      /const videoCursor = remoteViewerWantsVideoCursor\(cursorShapeRef\.current\);/.test(viewerSession),
    );
    check(
      "Rust 커맨드는 video_cursor 가 false 일 때만 숨긴다",
      /pub fn remote_viewer_connect\([^)]*video_cursor: Option<bool>,[^)]*\)/.test(command) && /video_cursor == Some\(false\)/.test(command),
    );
  }

  const jsonMessage = (body) => new Uint8Array([1, ...new TextEncoder().encode(JSON.stringify(body))]);
  const connectedWith = (notices, files = false) =>
    session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, {
      type: "State",
      state: { phase: "connected", minor: 0, permission: "control", hostOs: "windows", displays: [], notices, files, autoApproved: true },
    });
  const logon = connectedWith([{ kind: "logonScreen" }]);
  check("HelloAck 의 logonScreen 이면 창 상태에 logonScreen 이 선다", logon.link.logonScreen === true && logon.notices.some((n) => n.kind === "logonScreen"));
  check("로그온 화면 세션에는 [파일] 버튼이 없다", session.remoteViewerFilesAvailability(logon.link) === null);
  check("알림을 닫아도 로그온 화면 세션 표시는 남는다", session.dismissRemoteHostNotice(logon, "logonScreen").link.logonScreen === true);
  check("보통 세션은 logonScreen 이 아니고 [파일]도 그대로다", connectedWith([], true).link.logonScreen === false && session.remoteViewerFilesAvailability(connectedWith([], true).link) === "ready");
  const parsed = video.parseRemoteViewerLinkMessage(jsonMessage({ type: "Notice", kind: "handingOver" }));
  const holding = parsed.kind === "json" ? session.applyRemoteViewerLinkMessage(logon, parsed.message) : logon;
  check("세션 도중 handingOver 알림이 창 상태에 선다", holding.notices.some((n) => n.kind === "handingOver"), JSON.stringify(holding.notices));
  const resumed = session.applyRemoteViewerLinkMessage(holding, { type: "VideoHeader", runId: 2, displayId: 0, width: 1280, height: 720, rung: 0, fps: 30, codec: "avc1.42E01F", description: "" });
  check("영상이 다시 오면 handingOver 를 내린다(로그온 화면 알림은 남는다)", !resumed.notices.some((n) => n.kind === "handingOver") && resumed.notices.some((n) => n.kind === "logonScreen"), JSON.stringify(resumed.notices));

  // [끊기]는 끝난 접속에만 없다 — 인계 재접속의 시도 사이(끊긴 채 타이머를 기다리는 동안)에도 남는다(0.95.14 VM: 그 순간 버튼이 없었다)
  const handedOver = session.endRemoteViewerSession(holding, bye("hostHandover"));
  const shown = session.remoteViewerDisconnectShown;
  check("[끊기]: 연결 중 · 승인 대기", shown({ phase: "connecting" }, false) && shown({ phase: "awaitingApproval" }, false));
  check("[끊기]: 인계 대기(handingOver · 화면 없음)", shown(holding.link, false));
  check("[끊기]: 인계 Bye 뒤 재접속 대기 · 다시 거는 중", handedOver.link.phase === "disconnected" && shown(handedOver.link, true) && shown({ phase: "connecting" }, true));
  check("[끊기]: 재접속 없이 끝난 접속에는 없다(끝 카드의 [탭 닫기] · [다시 접속])", !shown(handedOver.link, false));
  {
    const read = (path) => readFileSync(join(ROOT, path), "utf8");
    const toolbar = read("src/components/remote/RemoteViewerToolbar.tsx");
    const viewerSession = read("src/components/remote/RemoteViewerSession.tsx");
    check("툴바가 [끊기]를 remoteViewerDisconnectShown 으로 그린다", /\{remoteViewerDisconnectShown\(link, reconnectPending\) && \(/.test(toolbar) && !/link\.phase !== "disconnected" && \(/.test(toolbar));
    check("뷰어 탭이 재접속 상태를 넘기고 [끊기]가 재접속도 멈춘다", /reconnectPending=\{reconnect !== null\}/.test(viewerSession) && /onDisconnect=\{cancelReconnect\}/.test(viewerSession));
  }
}

// ── 세션 도중 보기 전용으로 낮추기(remote-rustdesk-adoption-design.md §6 G · session-7) ─────
console.log("뷰어 창 — 원격 PC 가 보기 전용으로 낮춤");
{
  const session = await load("remote-viewer-session.ts");
  const jsonMessage = (body) => new Uint8Array([1, ...new TextEncoder().encode(JSON.stringify(body))]);
  const parsed = video.parseRemoteViewerLinkMessage(jsonMessage({ type: "PermissionChanged", permission: "view" }));
  check("PermissionChanged 를 모르는 type 으로 버리지 않는다", parsed.kind === "json" && parsed.message.type === "PermissionChanged", JSON.stringify(parsed));
  const connectedAs = (permission) =>
    session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, {
      type: "State",
      state: { phase: "connected", minor: 0, permission, hostOs: "windows", displays: [], notices: [], files: permission === "control", autoApproved: true },
    });
  const lowered = parsed.kind === "json" ? session.applyRemoteViewerLinkMessage(connectedAs("control"), parsed.message) : connectedAs("control");
  check(
    "제어 세션이 보기로 바뀌고 파일 버튼이 꺼진다",
    lowered.link.phase === "connected" && lowered.link.permission === "view" && session.remoteViewerFilesAvailability(lowered.link) === "viewOnly",
    JSON.stringify(lowered.link),
  );
  check("알림 줄이 선다", lowered.loweredToViewNotice === true);
  check("자동 재접속이 꺼진다(다시 붙으면 제어로 되살아난다)", lowered.link.phase === "connected" && lowered.link.autoApproved === false);
  const raised = session.applyRemoteViewerLinkMessage(connectedAs("view"), { type: "PermissionChanged", permission: "control" });
  check("올리는 변경은 받지 않는다", raised.link.phase === "connected" && raised.link.permission === "view" && raised.loweredToViewNotice === false);
  const early = session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, { type: "PermissionChanged", permission: "view" });
  check("연결 전에 온 것은 버린다", early.link.phase === "connecting" && early.loweredToViewNotice === false);
}

// ── 원격 PC 잠그기(remote-rustdesk-adoption-design.md §8-K · input-7 · session-6) ─────
console.log("뷰어 창 — 원격 PC 잠그기");
{
  const session = await load("remote-viewer-session.ts");
  const connectedWith = (canLock) => {
    const state = { phase: "connected", minor: 0, permission: "control", hostOs: "windows", displays: [], notices: [], files: true, autoApproved: false };
    if (canLock !== undefined) state.canLock = canLock;
    return session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, { type: "State", state });
  };
  check("잠글 수 있는 제어 세션이면 canLock 이 선다", connectedWith(true).link.canLock === true);
  check("필드가 없으면(옛 호스트 · 옛 뷰어 net) 버튼이 없다", connectedWith(undefined).link.canLock === false && connectedWith(false).link.canLock === false);
  check("끝나면 잠그기는 접속마다 꺼진 채 시작한다", session.REMOTE_VIEWER_SESSION_START.lockOnEnd === false && connectedWith(true).lockOnEnd === false);
  const lowered = session.applyRemoteViewerLinkMessage({ ...connectedWith(true), lockOnEnd: true }, { type: "PermissionChanged", permission: "view" });
  check(
    "보기 전용으로 낮추면 [잠그기] · 토글을 내린다",
    lowered.link.phase === "connected" && lowered.link.canLock === false,
    JSON.stringify(lowered.link),
  );
}

// ── 원격 모니터 해상도 바꾸기(remote-rustdesk-adoption-design.md §8-N) ─────
console.log("뷰어 창 — 원격 모니터 해상도 메뉴");
{
  const session = await load("remote-viewer-session.ts");
  const modes = [
    { width: 1920, height: 1080 },
    { width: 1600, height: 900 },
    { width: 1024, height: 768 },
  ];
  const displays = [
    { id: 0, width: 1024, height: 768, primary: true, modes },
    { id: 1, width: 1280, height: 1024, primary: false, modes: [{ width: 1280, height: 1024 }] },
  ];
  const connectedAs = (permission, shown = displays) =>
    session.applyRemoteViewerLinkMessage(session.REMOTE_VIEWER_SESSION_START, {
      type: "State",
      state: { phase: "connected", minor: 0, permission, hostOs: "windows", displays: shown, notices: [], files: true, autoApproved: false, canLock: false },
    });
  const choice = session.remoteViewerDisplayModeChoice(connectedAs("control").link, null);
  check(
    "제어 세션 · 첫 머리 전에는 주 모니터의 메뉴(지금 값 표시)",
    choice?.displayId === 0 && choice.current === "1024x768" && choice.modes.map((m) => m.value).join(",") === "1920x1080,1600x900,1024x768",
    JSON.stringify(choice),
  );
  check("보기 전용 세션에는 메뉴가 없다", session.remoteViewerDisplayModeChoice(connectedAs("view").link, null) === null);
  check("고를 것이 하나뿐인 모니터를 보고 있으면 메뉴가 없다", session.remoteViewerDisplayModeChoice(connectedAs("control").link, 1) === null);
  const oldHost = displays.map(({ modes: _modes, ...rest }) => rest);
  check("modes 가 없는 옛 호스트에는 메뉴가 없다", session.remoteViewerDisplayModeChoice(connectedAs("control", oldHost).link, 0) === null);
  check("연결 전에는 메뉴가 없다", session.remoteViewerDisplayModeChoice(session.REMOTE_VIEWER_SESSION_START.link, 0) === null);
  const changed = session.applyRemoteViewerLinkMessage(connectedAs("control"), {
    type: "Displays",
    displays: [{ ...displays[0], width: 1600, height: 900 }, displays[1]],
    captureDisplayId: 0,
  });
  check("바뀐 목록이 오면 메뉴가 새 값을 보인다", session.remoteViewerDisplayModeChoice(changed.link, 0)?.current === "1600x900");
  const lowered = session.applyRemoteViewerLinkMessage(changed, { type: "PermissionChanged", permission: "view" });
  check("보기 전용으로 낮추면 메뉴를 내린다", session.remoteViewerDisplayModeChoice(lowered.link, 0) === null);
}

console.log("설정 — 로그아웃 상태에서도 접속");
{
  const logon = await load("remote-logon-access.ts");
  const on = { allowControl: true, autoApprove: true };
  check("Windows · 바로 접속 기기만 켤 수 있다", logon.remoteLogonAccessAvailability("windows", on) === "available");
  check(
    "Windows · 바로 접속이 꺼진 기기는 막는다",
    logon.remoteLogonAccessAvailability("windows", { allowControl: true, autoApprove: false }) === "needsAutoApprove" &&
      logon.remoteLogonAccessAvailability("windows", { allowControl: false, autoApprove: true }) === "needsAutoApprove",
  );
  check("macOS 는 준비 중", logon.remoteLogonAccessAvailability("macos", on) === "macosPending");
  check("Linux 는 로그인 화면이 없다", logon.remoteLogonAccessAvailability("linux", on) === "linuxUnsupported");
  check(
    "켠 뒤의 승격 — 서비스가 없으면 enable, 있으면 refresh",
    logon.remoteLogonAccessActionForTurningOn({ serviceInstalled: false }) === "enable" &&
      logon.remoteLogonAccessActionForTurningOn({ serviceInstalled: true }) === "refresh",
  );
  check(
    "마지막 기기를 끄면 서비스 지우기를 묻는다 — 남아 있거나 서비스가 없으면 묻지 않는다",
    logon.remoteLogonAccessOffersDisable({ serviceInstalled: true }, [{ logonAccess: false }]) &&
      logon.remoteLogonAccessOffersDisable({ serviceInstalled: true }, []) &&
      !logon.remoteLogonAccessOffersDisable({ serviceInstalled: true }, [{ logonAccess: false }, { logonAccess: true }]) &&
      !logon.remoteLogonAccessOffersDisable({ serviceInstalled: false }, []),
  );
  const healthy = { serviceInstalled: true, startDisabled: false, storePresent: true };
  const drift = (d) => ({ copyDrift: { copyMissing: false, endpointDiffers: false, relayDiffers: false, missingPeers: [], ...d } });
  const notice = (status, lease, any = true) => logon.remoteLogonServiceNotice({ ...healthy, ...status }, lease, any);
  check("맞으면 안내가 없다", notice({}, drift({})) === "none" && notice({}, null) === "none");
  check("켜 둔 기기가 없으면 서비스가 없어도 조용하다", notice({ serviceInstalled: false }, null, false) === "none");
  check("켜 둔 기기가 있는데 서비스가 없으면 다시 켜기(enable)", notice({ serviceInstalled: false }, null) === "serviceMissing" && logon.remoteLogonServiceNoticeAction("serviceMissing") === "enable");
  check("업데이트가 남긴 꺼진 서비스는 기기가 없어도 알린다", notice({ startDisabled: true }, null, false) === "startDisabled");
  // 앱 시작 안내(useRemoteLogonStartupNotice)는 임대 · 기기 없이 이 판정을 부른다 — 꺼진 서비스 말고는 조용해야 한다
  check(
    "앱 시작 안내는 꺼진 서비스에만 뜨고, 다시 맞추기 안내보다 먼저다",
    notice({}, null, false) === "none" &&
      notice({ storePresent: false }, null, false) === "none" &&
      notice({ startDisabled: true }, drift({ copyMissing: true, missingPeers: ["gpv-rv1:AA"] })) === "startDisabled" &&
      logon.remoteLogonServiceNoticeAction("startDisabled") === "refresh",
  );
  check("사본이 비었으면 알린다", notice({ storePresent: false }, null) === "copyMissing");
  check(
    "저장소 폴더는 있는데 서비스에 사본이 없으면(거절 포함) 다시 맞추기",
    notice({}, drift({ copyMissing: true, missingPeers: ["gpv-rv1:AA"] })) === "copyMissing" && logon.remoteLogonServiceNoticeAction("copyMissing") === "refresh",
  );
  check("키가 바뀌었으면 릴레이 차이보다 먼저 말한다", notice({}, drift({ endpointDiffers: true, relayDiffers: true })) === "keyChanged");
  check(
    "릴레이 · 빠진 기기는 다시 맞추기(refresh)",
    notice({}, drift({ relayDiffers: true })) === "copyStale" &&
      notice({}, drift({ missingPeers: ["gpv-rv1:AA"] })) === "copyStale" &&
      logon.remoteLogonServiceNoticeAction("copyStale") === "refresh",
  );
}

// ── 보조 화면 창의 회복(review-views 결함 2) · 복구 사다리(U10 · U11) — 컴포넌트라 소스로 잰다 ─────
console.log("보조 화면 창 — 회복 예산 · 사다리의 끝 · 스칼라 기억");
{
  const viewWindow = readFileSync(join(ROOT, "src/components/remote/RemoteViewerViewWindow.tsx"), "utf8");
  const mainSession = readFileSync(join(ROOT, "src/components/remote/RemoteViewerSession.tsx"), "utf8");
  const videoDecoder = readFileSync(join(ROOT, "src/lib/remote-video-decoder.ts"), "utf8");
  const ledgerAt = viewWindow.indexOf("const recoveryAtMsRef = useRef<number[]>([]);");
  check("회복 예산 장부는 effect 밖 useRef 다(다시 붙어도 비워지지 않는다)", ledgerAt >= 0 && ledgerAt < viewWindow.indexOf("useEffect("));
  // 사다리는 디코더 하나에 있다 — 주 창 · 보조 창 둘 다 그 디코더를 쓰니 단계를 정하는 함수도 하나다
  check(
    "U11 사다리의 단계는 디코더가 planRemoteScreenRecovery 로만 정한다(주 창 · 보조 창 공통)",
    /const step = planRemoteScreenRecovery\(\{/.test(videoDecoder) &&
      !/planRemoteScreen(Failure|Recovery)/.test(viewWindow) &&
      !/planRemoteScreen(Failure|Recovery)/.test(mainSession),
  );
  const gaveUpStart = viewWindow.indexOf("onScreenCodecGaveUp:");
  const gaveUp = gaveUpStart >= 0 ? viewWindow.slice(gaveUpStart, viewWindow.indexOf("onFatal:", gaveUpStart)) : "";
  check(
    "U11 보조 창의 사다리 끝은 그 창만 실패 단계(요약을 싣는다) — 세션을 H.264 로 내리지 않고, SIMD 부터 다시 띄우지도 않는다",
    /setPhase\(\{ kind: "failed", error: [^}]*screen: giveUp \}\)/.test(gaveUp) &&
      !gaveUp.includes("retryScreenCodec") &&
      !gaveUp.includes("setAttempt") &&
      !gaveUp.includes("h264"),
  );
  check("예산이 다하면 디코더를 멈춘 뒤 실패를 보인다(호스트에 장을 더 청하지 않는다)", /decoder\.stop\(\);\s*if \(live\) setPhase\(\{ kind: "failed"/.test(gaveUp));
  // U10 스칼라 선택은 다시 접속 · 다시 붙기를 건너 남는다 — 접속 effect 밖의 ref 를 디코더에 넘기고, 디코더가 SIMD 를 버리면 그 ref 를 켠다
  for (const [name, source] of [
    ["주 창", mainSession],
    ["보조 창", viewWindow],
  ]) {
    const refAt = source.indexOf("const screenScalarRef = useRef(false);");
    check(
      `U10 ${name}: 스칼라 선택은 접속 effect 밖 useRef 이고, 새 디코더마다 그 값으로 시작하며, onScreenScalarChosen 이 켠다`,
      refAt >= 0 &&
        refAt < source.indexOf("new RemoteVideoCanvasDecoder(") &&
        /\{ screenScalar: screenScalarRef\.current(, screenLadder: screenLadderRef\.current)? \},?\s*\);/.test(source) &&
        /onScreenScalarChosen: \(\) => \{\s*screenScalarRef\.current = true;\s*\}/.test(source),
    );
    check(
      `${name}: "화면을 다시 받는 중…"은 디코더의 onScreenRecovering 으로 켜고 끄며 role="status" 로 읽힌다`,
      /onScreenRecovering: \(recovering\) => \{\s*if \(live\) setScreenRecovering\(recovering\);/.test(source) &&
        /role="status" aria-live="polite"[^>]*>\s*\{t\.screenRecovering\}/.test(source),
    );
  }
  // 보조 창의 새 실행 단계는 다시 붙기(새 디코더)다 — 사다리의 횟수 · 새 실행 시각 · 누계가 디코더를 건너 살아야 끝에 닿는다
  const ladderAt = viewWindow.indexOf("const screenLadderRef = useRef(new RemoteScreenLadderMemory());");
  check(
    "보조 창: 사다리 장부는 effect 밖 useRef 이고 새 디코더마다 넘기며, [다시 보기]만 처음부터로 돌린다",
    ladderAt >= 0 &&
      ladderAt < viewWindow.indexOf("useEffect(") &&
      /screenLadder: screenLadderRef\.current \}/.test(viewWindow) &&
      (viewWindow.match(/screenLadderRef\.current\.restart\(\)/g) ?? []).length === 1 &&
      /data-gpv="remote-viewer-view-reopen"\s*onClick=\{\(\) => \{\s*screenLadderRef\.current\.restart\(\);/.test(viewWindow),
  );
  const newRunStart = viewWindow.indexOf("onNeedsNewRun:");
  const newRun = newRunStart >= 0 ? viewWindow.slice(newRunStart, viewWindow.indexOf("onStats:", newRunStart)) : "";
  check(
    "보조 창: 회복 예산이 다하면 디코더를 멈춘 뒤 실패를 보인다(아무도 안 보는 화면을 계속 청하지 않는다)",
    /decoder\.stop\(\);\s*if \(live\) setPhase\(\{ kind: "failed", error: why \}\)/.test(newRun),
  );
  // 호스트의 초기화 문은 그린 장 수(장 요청)가 초기화보다 먼저 닿는다고 본다 — 두 커맨드는 앱의 다른 스레드라 창이 순서를 잇는다
  for (const [name, source] of [
    ["주 창", mainSession],
    ["보조 창", viewWindow],
  ]) {
    const resetStart = source.indexOf("onScreenReset:");
    const reset = resetStart >= 0 ? source.slice(resetStart, source.indexOf("onScreenCodecEvent:", resetStart)) : "";
    check(
      `${name}: 초기화 요청은 앞서 보낸 장 요청이 끝난 뒤에 보낸다`,
      /screenRequestSent = ipc\s*\.remoteViewerScreenRequest\(/.test(source) && /\.then\(\(\) => ipc\.remoteViewerScreenReset\(/.test(reset),
    );
  }
  check(
    "주 창: 사다리 끝 — H.264 를 못 받으면 요약을 실어 decoderFailed 로 끝낸다(그 밖은 H.264 안전망)",
    /endSession\(\{ kind: "decoderFailed", screen: giveUp \}, true\);/.test(mainSession) && /setH264Fallback\(true\);/.test(mainSession),
  );
}

// ── [화면] 단계의 요청 창 보정 — 주인은 도우미의 캡쳐 자식 하나다. 뷰어도 더하면 둘이 단계를 따로 정해 어긋날 때 화질 제어가 왕복을 틀리게 읽는다 ─────
console.log("요청 창 보정 — 도우미 표 · 뷰어는 모름 · 주 화면만");
{
  const read = (path) => readFileSync(join(ROOT, path), "utf8");
  const captureArgs = read("src-tauri/remote/agent/src/capture_args.rs");
  const host = {};
  for (const m of captureArgs.matchAll(/RemoteScreenProfile::(\w+)(?: \| RemoteScreenProfile::Unknown)? => ScreenProfileCapture \{[^}]*window_extra: (\w+) \}/g)) host[m[1]] = m[2];
  check("도우미 단계 표에 네 단계가 다 있고 글자 우선의 요청 창은 보정하지 않는다", Object.keys(host).length === 4 && host.TextFirst === "0", JSON.stringify(host));
  const viewerSources = ["src/lib/screen-codec-client.ts", "src/lib/remote-video-decoder.ts", "src/components/remote/RemoteViewerSession.tsx", "src/components/remote/RemoteViewerViewWindow.tsx"];
  check(
    "뷰어는 요청 창에 단계의 보정을 더하지 않는다(ledger 의 upTo = drawn + 왕복으로 정한 창)",
    viewerSources.every((path) => !/windowExtra|WINDOW_EXTRA/.test(read(path))) &&
      read("src/lib/screen-codec-client.ts").includes("upTo: this.drawn + screenRequestWindow(rttMs), viewerMs"),
  );
  const guard = read("src-tauri/remote/agent/src/session_guard.rs");
  const viewStart = guard.indexOf(".view_capture_child_specs(");
  const viewMap = viewStart >= 0 ? guard.slice(viewStart, guard.indexOf(".collect()", viewStart)) : "";
  check(
    "보정은 주 화면만 — 도우미는 보조 화면 실행에 싣지 않는다",
    viewMap.length > 0 &&
      !viewMap.includes("capture_spec_with_screen_window_extra") &&
      (guard.match(/\.map\(\|spec\| capture_spec_with_screen_window_extra\(spec, screen_codec\.profile\)\)/g) ?? []).length === 1,
  );
}

// ── stc 화소의 바이트 순서는 화가마다 하나 — 2D 의 putImageData 는 RGBA 만 받는다. 실제 화소 대조는 check-screen-codec-native-wasm.mjs
//    (Worker 그대로, 두 순서)와 e2e 74 의 막대 차례(WebGL 셰이더)가 본다 ─────────────────────────────────────────────────────────
console.log("stc 화소 — 화가마다 바이트 순서");
{
  const decoder = readFileSync(join(ROOT, "src/lib/remote-video-decoder.ts"), "utf8");
  const orders = [...decoder.matchAll(/kind: "(webgl|2d)",[^]*?screenPixelOrder: "(\w+)"/g)].map(([, kind, order]) => `${kind}=${order}`);
  check("WebGL 화가는 bgrx(셰이더가 바로잡는다), 2D 화가는 rgba 를 받는다", orders.join(" ") === "webgl=bgrx 2d=rgba", orders.join(" "));
}

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed === 0 ? 0 : 1);
