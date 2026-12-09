// 원격 데스크톱 프런트의 순수 로직 자가 검사(DOCS/remote-desktop-design.md §5.4 · §6.5 · §7.2) — 프런트에는 단위 테스트 러너가 없다.
//
//   node tests/remote/check-remote-frontend.mjs [lib 폴더]        (실패하면 비 0 종료)
//
// TS 원본을 그대로 import 한다(Node 가 타입을 벗겨 실행한다 — 22.18 이상). 그래서 여기서 재는 모듈은 실행 시점에
// 다른 모듈을 import 하지 않아야 한다(`import type` 만). 디코더 · 입력 수집은 브라우저 API 를 아래의 가짜로 받는다.
// [lib 폴더]는 변이 확인용이다 — src/lib 사본을 고쳐서 이 검사가 빨개지는지 볼 때 그 사본을 넘긴다(작업본을 건드리지 않는다).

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
  const attach = () => {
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
      videoSize: () => ({ width: 100, height: 100 }),
      sendInputBatch: (events) => call("input", events),
      releaseAll: () => call("release_all", []),
      onSendFailure: (command) => failures.push(command),
      onUserInput: (nowMs) => userInputs.push(nowMs),
    });
    const key = (type, code, repeat = false) => listeners.get(type)({ type, code, repeat, preventDefault() {} });
    const move = (x, y) => windowListeners.get("mousemove")({ target: canvas, clientX: x, clientY: y });
    return { calls, failures, userInputs, detach, key, move, blur: () => listeners.get("blur")() };
  };
  const busy = { code: "BUSY", message: "viewer net is not reading", stderr: null };

  {
    const capture = attach();
    capture.key("keydown", "ShiftLeft");
    runFrames();
    check("첫 묶음이 나간다", capture.calls.length === 1 && capture.calls[0].command === "input" && capture.calls[0].events.length === 1);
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
    check("키는 rAF 가 돌기 전에 나간다", capture.calls.length === 1 && capture.calls[0].events[0]?.code === "KeyA", JSON.stringify(capture.calls.map((c) => c.events)));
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

  // Linux Wayland 호스트: 동의 창을 누르기 전에는 화면이 없고(알림), 누른 뒤에야 영상이 온다
  let waiting = session.applyRemoteViewerLinkMessage(
    session.REMOTE_VIEWER_SESSION_START,
    connected([{ kind: "needsLocalConsent" }, { kind: "encoderFallback", detail: "openh264" }]),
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
}

// ── 뷰어 창의 디스플레이 목록 갱신(설계서 §11.3) ─────────────────────────────
console.log("뷰어 창 — 호스트의 모니터 구성 변경");
{
  const session = await load("remote-viewer-session.ts");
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

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed === 0 ? 0 : 1);
