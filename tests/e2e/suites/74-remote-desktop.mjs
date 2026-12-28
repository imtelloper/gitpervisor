// 원격 데스크톱(M1a) — **같은 앱이 호스트이자 뷰어**가 되어 자기 자신에게 접속한다(DOCS/remote-desktop-design.md §12.3 ③).
//
// 제품과 같은 경로로 붙는다: 샤드 드라이버가 `remote-dev-tools` 피처로 빌드한 앱을 `GPV_REMOTE_E2E=1` 로 띄우면 호스트 net 이
// 로컬 테스트 릴레이를 같이 띄우고, 도우미는 **가짜 모드**로 돈다(화면을 잡지 않고 자기 자신의 `--capture` 로 시험 무늬를 내며 — ffmpeg 없이 —, 입력은 주입하지 않고
// `<데이터 폴더>/remote-host/fake-agent-input.jsonl` 에 적는다). 그래서 이 스위트는 개발자의 화면도 마우스도 건드리지 않는다.
//
// **샤드 드라이버 밖에서는 돌지 않는다**(`GPV_E2E_DATA_DIR` 가 없으면 통째로 skip). 떠 있는 dev 앱에 붙여 돌리면 진짜 도우미가
// 뜨고, 그 앱의 수신 설정·기기 목록을 바꾼다.
//
// 판정은 훅이 아니라 결과로 한다: 영상 = 뷰어 canvas 의 **픽셀**, 입력 = 가짜 도우미의 **기록 파일**, 프로세스 정리 = 세션 중에
// 적어 둔 **PID**(앱 종료 뒤 "이 부모의 자식"을 세면 정의상 0 이다), 뷰어 창의 경계 = 그 창의 CDP 타깃에서 **직접 부른 결과**.
//
// 창의 DEV 여부로 두 모드를 가른다(72 와 같은 구분):
//   dev 모드  — 화면으로 돈다: 타이틀바 "원격" → 패널 → 설정 › 원격 → 기기 추가 → 접속 → 승인 모달 → 뷰어 창.
//   prod 모드 — 훅이 없어 화면 동선 대신 커맨드로 붙이고, **CSP 가 걸린 실제
//               창**에서만 잴 수 있는 것을 잰다: WebCodecs 디코드 → canvas 픽셀, 뷰어 창의 커맨드 허용 목록, 저장소 격리.
//
// 파일(DOCS/remote-file-transfer-design.md): 보기 전용 세션에서는 툴바 [파일]이 꺼져 있고 커맨드로 불러도 거절된다. 제어 세션에서
// [파일] → 별도 문서 창 → 그 창에서 호스트 임시 폴더를 나열하고 보내기 · 받기를 디스크의 바이트로 잰다. 자기 접속이라 호스트와 뷰어가
// 같은 PC 다 — 호스트 쪽 폴더와 이 PC 쪽 폴더를 따로 만들어(mkdtemp) 둘이 섞이지 않게 한다. prod 모드도 보내기 한 건을 잰다(실제
// 번들의 뷰어 net 이 나르는가).
//
// 시나리오 순서에는 이유가 있다 — 호스트 net 의 정책이 메모리에 남는다:
//   · 승인 거절 뒤 그 기기는 30초(연속 3회면 10분) 동안 요청하지 못한다 → 거절은 맨 뒤쪽에 한 번만.
//   · 제어 세션이 끝난 뒤 10분은 권한을 올리는 변경(기기 추가 · 켜기)이 Busy 다 → 기기 추가는 맨 앞, 삭제(내리는 변경)는 뒤.
//   · 화면 코덱 결함 주입(복구 사다리)은 보기 전용 접속 둘로 ① 뒤 · ② 앞에 둔다 — 제어를 먼저 허용하면 ②의 "처음 제어 허용은 10초" 판정이 사라진다.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { connectDocWindowProd, connectLabel, docWindowsBefore, newDocWindow } from "../lib/cdp.mjs";

export const name = "원격 데스크톱 — 같은 앱이 호스트이자 뷰어(릴레이 경유 · 가짜 도우미 · 뷰어 창 경계)";

const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
const J = JSON.stringify;
const HOST_NAME = "gpv74-self";
const PEER_NAME = "gpv74-viewer";
const TERM_ID = "gpv-e2e-74-term";
const BROWSER_ID = "gpv-e2e-74-browser";
// 뷰어 창은 창마다 `remote-viewer-<n>` 이다(n 은 앱이 떠 있는 동안 다시 쓰지 않는다) — 줄기로 찾는다.
const VIEWER = "remote-viewer";
// 가짜 도우미의 H.264 는 Windows 내장 소프트웨어 인코더(mf-sw)뿐이다 — 다른 OS 의 가짜 호스트는 H.264 안전망을 청해도 자체 화면 코덱으로 보낸다.
const FAKE_HOST_HAS_H264 = process.platform === "win32";
// 가짜 화면의 크기(remote/agent/src/capture_args.rs fake_capture_size — 회차가 GPV_REMOTE_FAKE_CAPTURE_SIZE 로 키운다).
const [FAKE_W, FAKE_H] = (process.env.GPV_REMOTE_FAKE_CAPTURE_SIZE || "1280x720").split("x").map(Number);
// [화면] 단계가 캡쳐 자식에 거는 장 수 상한 · 화소 예산 · 기둥 수 하한(capture_args.rs screen_profile_capture). 예산을 넘으면 종횡비대로 줄인다 — 가짜 화면이
// 16:9 일 때만 그 결과가 예산 크기 그대로라 크기를 단언한다(다른 비율이면 크기는 보지 않는다).
const SCREEN_PROFILE_EXPECT = {
  textFirst: { fps: 60, budget: null, columnsMin: 1 },
  videoSharp: { fps: 30, budget: [1920, 1080], columnsMin: 4 },
  videoSmooth: { fps: 60, budget: [1280, 720], columnsMin: 4 },
  slowLink: { fps: 20, budget: [1280, 720], columnsMin: 2 },
};
// stc3(큰 블록 프로필) · stc2(동영상 프로필)로 보내는 [화면] 단계 — 도우미의 표 두 줄(capture_args.rs)을 읽는다. stc3 표가 먼저다. 그 표를 바꿔도
// 이 스위트는 고치지 않는다. 주 화면만이다 — 보조 화면 창은 어느 단계든 stc1 이다.
const screenCodecSteps = (name) => {
  const src = readFileSync(new URL("../../../src-tauri/remote/agent/src/capture_args.rs", import.meta.url), "utf8");
  const table = src.match(new RegExp(`const ${name}: &\\[RemoteScreenProfile\\] = &\\[([^\\]]*)\\];`));
  if (!table) throw new Error(`capture_args.rs ${name} not found — update this suite`);
  return [...table[1].matchAll(/RemoteScreenProfile::(\w+)/g)].map((m) => m[1][0].toLowerCase() + m[1].slice(1));
};
// 어느 단계에도 켜지 않은 프로필의 앱 경로(Worker · WASM · CSP)는 측정용 강제를 걸고 돌려 본다: GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE=large-block(가짜 도우미가 동영상 단계를 모두 stc3 으로 연다)
const STC3_FORCED = process.env.GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE === "large-block";
const STC3_STEPS = STC3_FORCED ? ["videoSmooth", "videoSharp", "slowLink"] : screenCodecSteps("SCREEN_CODEC_LARGE_BLOCK_STEPS");
const STC2_STEPS = screenCodecSteps("SCREEN_CODEC_VIDEO_STEPS").filter((step) => !STC3_STEPS.includes(step));
// prod 블록이 고를 단계 — 프로필마다 하나씩. 하나도 없으면 undefined 로 엉뚱한 곳에서 깨지기 전에 까닭을 말한다
const PROD_STEPS = [STC2_STEPS[0], STC3_STEPS[0]].filter(Boolean);
if (!PROD_STEPS.length) throw new Error("capture_args.rs has no stc2 or stc3 step — the prod block needs one, update this suite");
const mainScreenCodecOf = (profile) => (STC3_STEPS.includes(profile) ? "stc3" : STC2_STEPS.includes(profile) ? "stc2" : "stc1");
function screenProfileSize(profile) {
  const budget = SCREEN_PROFILE_EXPECT[profile].budget;
  if (!budget || FAKE_W * FAKE_H <= budget[0] * budget[1]) return `${FAKE_W}x${FAKE_H}`;
  return FAKE_W * 9 === FAKE_H * 16 ? `${budget[0]}x${budget[1]}` : null;
}

async function poll(fn, ok, tries, ms) {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn();
    if (ok(v)) return v;
    await sleep(ms);
  }
  return v;
}

const dom = (c, sel) =>
  c
    .eval(`(() => { const e = document.querySelector(${J(sel)}); if (!e) return null;
      return { disabled: !!e.disabled, value: e.value ?? null, checked: e.checked ?? null,
               text: (e.textContent || "").trim().slice(0, 300), data: { ...e.dataset } }; })()`)
    .catch(() => null);
/** 눌릴 수 있을 때만 누른다 — disabled 버튼의 `click()` 은 조용히 아무 일도 안 한다. */
const click = (c, sel) =>
  c.eval(`(() => { const e = document.querySelector(${J(sel)}); if (!e || e.disabled) return false; e.click(); return true; })()`).catch(() => false);
/** React 가 쥔 input 에 값을 넣는다(네이티브 setter + input 이벤트). */
const typeInto = (c, sel, value) =>
  c.eval(`(() => { const e = document.querySelector(${J(sel)}); if (!e) return false;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(e, ${J(value)});
    e.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);

function pidAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return e.code === "EPERM";
  }
}

/** 로그에 찍힌 캡쳐 자식 번호가 아직 그 캡쳐 자식(도우미 실행 파일)인가. Windows 는 끝난 프로세스 번호를 곧바로 다시 쓴다 — 다른 일로
 *  PC 가 바쁘면 몇 분 전에 끝난 캡쳐 자식의 번호가 남의 셸에 붙어 "살아 있다"로 읽혔다(2026-12-23, 번호 하나가 2분 뒤 bash.exe). */
function captureChildAlive(pid) {
  if (!pidAlive(pid)) return false;
  if (process.platform !== "win32") return true;
  const row = execFileSync("tasklist", ["/FI", `PID eq ${pid}`, "/FO", "CSV", "/NH"], { encoding: "utf8", windowsHide: true });
  return /remote-agent/i.test(row);
}

/** 대표 스크린샷 — `GPV_E2E_SHOTS=<폴더>` 를 줬을 때만 남긴다(평소 회차는 파일을 만들지 않는다). */
async function shot(c, file) {
  const dir = process.env.GPV_E2E_SHOTS;
  if (!dir) return;
  try {
    const res = await c._send("Page.captureScreenshot", { format: "png" });
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, file), Buffer.from(res.result.data, "base64"));
  } catch (e) {
    console.log(`  (스크린샷 ${file} 실패: ${e.message})`);
  }
}

// ── 뷰어 창 안에서 도는 조각들 ─────────────────────────────────────────────────────────────────────

/** canvas 를 작은 canvas 로 **복사해** 읽는다 — 원본을 getImageData 하면 그 canvas 가 소프트웨어 렌더로 내려간다. */
const SAMPLE_CANVAS = `(() => {
  const cv = document.querySelector('[data-gpv="remote-viewer-canvas"]');
  if (!cv) return { w: -1, h: -1 };
  if (!cv.width || !cv.height) return { w: cv.width, h: cv.height };
  const s = document.createElement("canvas"); s.width = 96; s.height = 54;
  const g = s.getContext("2d", { willReadFrequently: true });
  g.drawImage(cv, 0, 0, s.width, s.height);
  const d = g.getImageData(0, 0, s.width, s.height).data;
  const colors = new Set(); let saturated = 0, hash = 0;
  for (let i = 0; i < d.length; i += 4) {
    const r = d[i], gr = d[i + 1], b = d[i + 2];
    colors.add(((r >> 5) << 6) | ((gr >> 5) << 3) | (b >> 5));
    if (Math.max(r, gr, b) - Math.min(r, gr, b) > 120) saturated++;
    hash = (Math.imul(hash, 31) + r * 7 + gr * 13 + b * 17) >>> 0;
  }
  return { w: cv.width, h: cv.height, colors: colors.size, saturated, hash, invisible: cv.classList.contains("invisible") };
})()`;
/**
 * 색 막대의 차례 — 흰 막대 오른쪽 첫 막대가 노랑이면 "yellow", 청록이면 "cyan"(빨강 · 파랑이 바뀌었다). 시험 무늬는 색 가짓수 · 채도로는
 * 빨강 · 파랑을 바꿔도 같아 보이므로(막대도 색상환도 그 맞바꿈에 닫혀 있다) 차례로 본다. 막대는 위 2/3, 한 막대가 96 중 12칸이다.
 */
const SAMPLE_BAR_ORDER = `(() => {
  const cv = document.querySelector('[data-gpv="remote-viewer-canvas"]');
  if (!cv || !cv.width || !cv.height) return null;
  const s = document.createElement("canvas"); s.width = 96; s.height = 54;
  const g = s.getContext("2d", { willReadFrequently: true });
  g.drawImage(cv, 0, 0, s.width, s.height);
  const d = g.getImageData(0, 10, s.width, 1).data;
  const at = (x) => { const i = ((x + 96) % 96) * 4; return [d[i], d[i + 1], d[i + 2]]; };
  const white = ([r, gr, b]) => r > 200 && gr > 200 && b > 200;
  for (let x = 0; x < 96; x++) {
    if (!white(at(x)) || !white(at(x - 1))) continue;
    for (let k = 1; k <= 14; k++) {
      const [r, gr, b] = at(x + k);
      if (white([r, gr, b])) continue;
      if (r > 180 && gr > 180 && b < 80) return "yellow";
      if (r < 80 && gr > 180 && b > 180) return "cyan";
    }
  }
  return null;
})()`;
/** 보조 화면 창의 canvas — 읽는 법은 위와 같다. */
const SAMPLE_VIEW_CANVAS = SAMPLE_CANVAS.replace("remote-viewer-canvas", "remote-viewer-view-canvas");

/** canvas 위에 마우스·키·휠을 낸다. 좌표는 **그려진 영상의 몇 %** 로 정한다 — 기대값은 그 비율 × 65535 다. */
const SEND_INPUT = `(() => {
  const cv = document.querySelector('[data-gpv="remote-viewer-canvas"]');
  const box = cv.getBoundingClientRect();
  const scale = Math.min(box.width / cv.width, box.height / cv.height);
  const w = cv.width * scale, h = cv.height * scale;
  const at = (fx, fy) => ({ clientX: box.left + (box.width - w) / 2 + w * fx, clientY: box.top + (box.height - h) / 2 + h * fy });
  const mouse = (type, p) => cv.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, ...p }));
  const key = (type, code, k) => cv.dispatchEvent(new KeyboardEvent(type, { bubbles: true, cancelable: true, code, key: k }));
  mouse("mousedown", at(0.25, 0.5));
  mouse("mouseup", at(0.75, 0.25));
  key("keydown", "KeyA", "a");
  key("keyup", "KeyA", "a");
  cv.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: 100, deltaMode: 0, ...at(0.5, 0.5) }));
  // 떼지 않는다 — 세션이 끝날 때 호스트가 대신 뗐는지를 기록 파일 끝에서 본다.
  key("keydown", "ShiftLeft", "Shift");
  return [box.width, box.height];
})()`;
const UNIT = (f) => Math.round(f * 65535);
const EXPECTED_INPUT = [
  { t: "move", x: UNIT(0.25), y: UNIT(0.5) },
  { t: "button", n: 0, down: true },
  { t: "move", x: UNIT(0.75), y: UNIT(0.25) },
  { t: "button", n: 0, down: false },
  // 첫 키 앞에 Caps / Num Lock 켜짐이 한 번 붙는다(3a160f0 — 그 뒤로는 값이 바뀔 때만). 합성 KeyboardEvent 는 modifier 를 안 줘 둘 다 꺼짐이다
  { t: "lockState", caps: false, num: false },
  { t: "key", code: "KeyA", down: true, repeat: false },
  { t: "key", code: "KeyA", down: false, repeat: false },
  // 휠 한 칸 = 120. WebView2 는 한 칸에 100px 을 준다.
  { t: "wheel", dx: 0, dy: 120 },
  { t: "key", code: "ShiftLeft", down: true, repeat: false },
];
/** 좌표는 화면 배율의 반올림으로 ±2 까지 봐준다. 그 밖은 정확히 같아야 한다. */
function sameInput(got, want) {
  if (got.length !== want.length) return false;
  return want.every((w, i) => {
    const g = got[i];
    if (!g || g.t !== w.t) return false;
    if (w.t === "move") return Math.abs(g.x - w.x) <= 2 && Math.abs(g.y - w.y) <= 2;
    return J(g) === J(w);
  });
}

/** Tauri 커맨드를 그 창에서 직접 부른다 — `{ ok, r }` 또는 `{ ok: false, code, message }`(문자열 거절은 message 에). */
const callIn = (c, cmd, args = {}, options = null) =>
  c.eval(`window.__TAURI_INTERNALS__.invoke(${J(cmd)}, ${J(args)}, ${J(options)}).then(
    (r) => ({ ok: true, r: r instanceof ArrayBuffer ? { arrayBuffer: r.byteLength } : r }),
    (e) => ({ ok: false, code: (e && e.code) || null, message: typeof e === "string" ? e : (e && e.message) || JSON.stringify(e) }))`);

/** 파일 창에서 `fm_*` 를 부른다. dev 는 앱이 쓰는 래퍼(`ipc.fm*`)로, prod 는 vite 모듈이 없어 같은 커맨드를 직접 부른다(Channel 인자는
 *  `__CHANNEL__:<콜백>` — 래퍼가 넘기는 모양 그대로). 돌려주는 값은 callIn 과 같은 `{ ok, r }` · `{ ok: false, code, message }`. */
function fmIn(c, prod, remote, op, args) {
  const wrapper = {
    list: `ipc.fmRemoteList(remote, ${J(args.path)})`,
    transfer: `ipc.fmTransferRun(${J(args.transferId)}, remote, ${J(args.direction)}, ${J(args.items)}, ${J(args.destDir)}, ${J(!!args.skipIdentical)}, () => {})`,
  }[op];
  const raw = {
    list: ["fm_remote_list", `{ remote, path: ${J(args.path)} }`],
    transfer: [
      "fm_transfer_run",
      `{ transferId: ${J(args.transferId)}, remote, direction: ${J(args.direction)}, items: ${J(args.items)}, destDir: ${J(args.destDir)}, skipIdentical: ${J(!!args.skipIdentical)}, onEvent: "__CHANNEL__:" + T.transformCallback(() => {}) }`,
    ],
  }[op];
  const call = prod
    ? `const T = window.__TAURI_INTERNALS__; return await T.invoke(${J(raw[0])}, ${raw[1]});`
    : `const { ipc } = await import("/src/lib/ipc.ts"); return await ${wrapper};`;
  return c
    .eval(`(async () => { const remote = ${J(remote)};
      try { return { ok: true, r: await (async () => { ${call} })() }; }
      catch (e) { return { ok: false, code: (e && e.code) || null, message: typeof e === "string" ? e : (e && e.message) || JSON.stringify(e) }; } })()`)
    .catch((e) => ({ ok: false, code: null, message: e.message }));
}

/** 그 폴더에 남은 `.gpv-part`(반쯤 쓴 파일) — 끝난 전송은 하나도 남기지 않아야 한다. */
const partFilesIn = (dir) => {
  try {
    return readdirSync(dir).filter((n) => n.endsWith(".gpv-part"));
  } catch {
    return ["(폴더를 읽지 못함)"];
  }
};

export async function run({ cdp: main, report: r, fix, port }) {
  const dataDir = process.env.GPV_E2E_DATA_DIR;
  const appLogFile = process.env.GPV_E2E_APP_LOG;
  if (!dataDir || !appLogFile) {
    r.skip(
      "원격 데스크톱 전체",
      "샤드 드라이버가 띄운 앱에서만 돈다(GPV_REMOTE_E2E=1 · 가짜 도우미) — node tests/e2e/shard.mjs 로 돌려라",
    );
    return;
  }
  const prod = !(await main.eval("!!window.__gpv?.ui").catch(() => false));
  if (prod) {
    const origin = await main.eval("location.origin").catch(() => null);
    if (!r.check("(prod) 훅 없는 창의 origin 이 http://tauri.localhost 다", origin === "http://tauri.localhost", `origin=${origin}`)) return;
  }

  const fakeLogFile = join(dataDir, "remote-host", "fake-agent-input.jsonl");
  const hostPidFile = join(dataDir, "remote-host", "host.pid");
  const appLog = () => {
    try {
      return readFileSync(appLogFile, "utf8");
    } catch {
      return "";
    }
  };
  /** 가짜 도우미의 기록을 세션별로 — `{ start, lines }[]`. 반쯤 쓰인 마지막 줄은 다음 읽기에 잡힌다. */
  const fakeSessions = () => {
    let text = "";
    try {
      text = readFileSync(fakeLogFile, "utf8");
    } catch {
      return [];
    }
    const out = [];
    for (const raw of text.split("\n")) {
      let line;
      try {
        line = JSON.parse(raw);
      } catch {
        continue;
      }
      if (line.marker === "sessionStart") out.push({ start: line, lines: [] });
      else if (out.length) out[out.length - 1].lines.push(line);
    }
    return out;
  };
  const lastSession = () => fakeSessions().at(-1) ?? null;
  const inputsOf = (s) => (s ? s.lines.filter((l) => !l.marker) : []);
  /** 앱 로그에서 뷰어 net 접속 기록 — `connect #k` 별 pid 와 끝날 때의 바이트 장부. */
  const viewerConnects = () => {
    const log = appLog();
    const out = new Map();
    for (const m of log.matchAll(/viewer net started \(pid (\d+), connect #(\d+)[,)]/g)) out.set(Number(m[2]), { pid: Number(m[1]) });
    for (const m of log.matchAll(/\(connect #(\d+)[^)]*\) — sent to the window (\d+) B, window finished (\d+) B/g)) {
      const c = out.get(Number(m[1])) ?? {};
      out.set(Number(m[1]), { ...c, sent: Number(m[2]), finished: Number(m[3]) });
    }
    return out;
  };
  const lastConnect = () => {
    const all = viewerConnects();
    const k = Math.max(0, ...all.keys());
    return k ? { seq: k, ...all.get(k) } : null;
  };
  const capturePids = () => [...appLog().matchAll(/capture child spawned pid=(\d+)/g)].map((m) => Number(m[1]));

  let viewer = null;
  const attachViewer = async () => {
    viewer?.close();
    viewer = await connectLabel(VIEWER, { port, prefix: true }).catch(() => null);
    return viewer;
  };
  /** 뷰어 창에서 보이는 탭의 세션 id — 탭에 작용하는 커맨드는 이것을 받는다. */
  const viewerSessionId = () =>
    dom(viewer, '[data-gpv="remote-viewer-tab"][data-selected="true"]').then((d) => (d ? Number(d.data.sessionId) : null));
  /** 뷰어 창이 사라졌는가 — 제목(원격 — <붙인 이름>)으로 CDP 타깃 목록을 본다. */
  const viewerWindowGone = async () => {
    const list = await fetch(`http://127.0.0.1:${port}/json`).then((x) => x.json()).catch(() => null);
    return !!list && !list.some((t) => t.type === "page" && (t.title || "").includes(HOST_NAME));
  };
  const viewerState = () => dom(viewer, '[data-gpv="remote-viewer-root"]').then((d) => d?.data.state ?? null);
  const endReason = () => dom(viewer, '[data-gpv="remote-viewer-end-reason"]').then((d) => d?.data.reason ?? null);
  /** 프레임이 그려졌는가 — 시험 무늬(remote/agent/src/capture_test_pattern.rs)는 색 막대와 색상환 띠라 색 가짓수가 많고 채도가 높다. 빈 canvas 는 0×0 이다. */
  // canvas 크기는 영상 크기(1280×720)가 아닐 수 있다 — WebGL 화가(맥 · Windows)는 canvas 를 창의 장치 화소에 맞춘다. 비율만 본다.
  const showsTestPattern = (s) => !!s && s.w > 0 && s.h > 0 && Math.abs(s.w / s.h - 1280 / 720) < 0.02 && s.colors >= 12 && s.saturated >= 200;
  const waitForPicture = () => poll(() => viewer.eval(SAMPLE_CANVAS).catch(() => null), showsTestPattern, 80, 250);
  /** 마지막으로 그린 장의 코덱("stc1" · "H.264") — 아직 못 그렸으면 "". */
  const canvasCodec = () => dom(viewer, '[data-gpv="remote-viewer-canvas"]').then((d) => d?.data.codec ?? null);
  const pictureDetail = (s) => (s ? `${s.w}×${s.h} · 색 ${s.colors}가지 · 채도 높은 점 ${s.saturated}/5184` : "canvas 를 읽지 못함");
  /** 그 뒤로도 **계속** 그려지는가 — 간격을 두고 세 번 읽어 전부 달라야 한다(시험 무늬는 매 프레임 움직인다). */
  const pictureKeepsMoving = async (c = viewer, sample = SAMPLE_CANVAS) => {
    const hashes = [];
    for (let i = 0; i < 3; i++) {
      if (i) await sleep(1200);
      hashes.push((await c.eval(sample).catch(() => null))?.hash ?? null);
    }
    return { ok: hashes.every((h) => h !== null) && new Set(hashes).size === 3, hashes };
  };

  // ── [화면] 단계 — 툴바의 고르기(select). 판정은 훅 없이: 앱 로그의 캡쳐 자식 줄(실제 인자), canvas 의 data-codec · data-video-size(받은 영상) ──
  const PROFILE_SEL = '[data-gpv="remote-viewer-screen-profile"]';
  /** 사용자가 고르는 것과 같은 길 — React 가 쥔 select 라 네이티브 setter + change 이벤트. */
  const pickProfile = (profile) =>
    viewer
      .eval(`(() => { const e = document.querySelector(${J(PROFILE_SEL)}); if (!e || e.disabled) return false;
        Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(e, ${J(profile)});
        e.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`)
      .catch(() => false);
  /** 글자가 흐려지는 단계면 상자가 강조색이다. */
  const profileAccented = () =>
    viewer.eval(`document.querySelector(${J(PROFILE_SEL)})?.closest("label")?.className.includes("text-accent") ?? null`).catch(() => null);
  /** 캡쳐 자식이 연 화면 코덱 실행마다 한 줄(remote/agent/src/screen_codec_capture.rs) — 크기 · 장 수 상한 · 기둥 수 · 스레드. */
  const screenCodecRuns = () =>
    [...appLog().matchAll(/capture: screen codec (\d+)x(\d+), at most (\d+) fps, (\d+) columns, (\d+) threads/g)].map((m) => ({
      size: `${m[1]}x${m[2]}`,
      fps: Number(m[3]),
      columns: Number(m[4]),
      threads: Number(m[5]),
    }));
  const canvasVideoSize = (c = viewer, sel = '[data-gpv="remote-viewer-canvas"]') => dom(c, sel).then((d) => d?.data.videoSize ?? null);
  /** 단계를 고르고, 주 화면(+ 보조 창들)의 캡쳐 자식이 그 단계의 인자로 다시 떴는지 · 받은 영상의 크기와 코덱을 잰다 — 주 화면은 그 단계의
   *  코덱(`mainScreenCodecOf`), 보조 창은 늘 stc1. 그린 장이 있어야 data-codec 이 서고 화면이 계속 움직인다.
   *  `sizedColumns` = 원래 크기에서 크기로 고른 기둥 수(글자 우선 실행의 수). 다른 단계는 그 하한이다 — 줄인 크기(1080p 예산 이하)는 크기로
   *  고르면 기둥 하나라 하한(동영상 4 · 느린 회선 2)이 이긴다(screen-codec screen_column_count). stc3 은 늘 하나다. */
  const checkScreenProfilePick = async (tag, profile, sizedColumns, views = []) => {
    const before = screenCodecRuns().length;
    const picked = await pickProfile(profile);
    const columns = profile === "textFirst" ? sizedColumns : mainScreenCodecOf(profile) === "stc3" ? 1 : SCREEN_PROFILE_EXPECT[profile].columnsMin;
    const want = { ...SCREEN_PROFILE_EXPECT[profile], columns, size: screenProfileSize(profile) };
    const matches = (run) => run.fps === want.fps && run.columns === want.columns && (want.size === null || run.size === want.size);
    // 주 화면과 보조 창마다 새 실행 하나씩 — 단계는 세션 단위라 같이 다시 뜬다
    const runs = await poll(() => screenCodecRuns().slice(before), (l) => l.length >= 1 + views.length && l.every(matches), 80, 250);
    const size = await poll(() => canvasVideoSize(), (v) => want.size === null || v === want.size, 40, 250);
    const wantCodec = mainScreenCodecOf(profile);
    const codec = await poll(canvasCodec, (c) => c === wantCodec, 40, 250);
    const moving = await pictureKeepsMoving();
    const viewSizes = [];
    for (const v of views) viewSizes.push([await poll(() => canvasVideoSize(v, VIEW_CANVAS), (x) => want.size === null || x === want.size, 40, 250), await viewCodec(v)]);
    const value = (await dom(viewer, PROFILE_SEL))?.value ?? null;
    const accented = await profileAccented();
    return r.check(
      `${tag}[화면] ${profile} 고르기 → 캡쳐 자식이 ${want.size ?? "(크기는 안 봄)"} · 초당 ${want.fps}장 상한 · 기둥 ${want.columns}로 다시 뜨고${views.length ? ` (보조 창 ${views.length}개도)` : ""}, 받은 영상이 그 크기의 ${wantCodec} 로 그려지며 이어진다${views.length ? "(보조 창은 stc1)" : ""} · 상자 강조색은 글자 우선이 아닐 때만`,
      picked && value === profile && runs.length >= 1 + views.length && runs.every(matches) && (want.size === null || size === want.size) && codec === wantCodec && moving.ok &&
        viewSizes.every(([s, c]) => (want.size === null || s === want.size) && c === "stc1") && accented === (profile !== "textFirst"),
      `골랐음=${picked} · 값=${value} · 새 실행 ${J(runs)} · data-video-size=${J(size)} · data-codec=${J(codec)} · ${J(moving.hashes)} · 보조 ${J(viewSizes)} · 강조=${accented}`,
    );
  };

  // ── 보조 화면 창(모니터 고르기 카드의 [새 창]) — 앱은 가짜 모니터 둘로 뜬다(shard.mjs 의 GPV_REMOTE_FAKE_DISPLAY_COUNT=2) ──
  // 보조 창의 라벨도 `remote-viewer-<n>` 이다 — 이미 아는 라벨을 빼고 새로 뜬 창에 붙는다. 그 창이 보조 창인지는 뿌리 요소로 가린다.
  const VIEW_CANVAS = '[data-gpv="remote-viewer-view-canvas"]';
  const viewCodec = (c) => dom(c, VIEW_CANVAS).then((d) => d?.data.codec ?? null);
  const viewPhase = (c) => dom(c, '[data-gpv="remote-viewer-view-root"]').then((d) => d?.data.state ?? null);
  const windowGone = (label) => connectLabel(label, { port, tries: 1 }).then((c) => (c.close(), false), () => true);
  const openViewWindow = async (known) => {
    if (!(await click(viewer, '[data-gpv="remote-viewer-display-picker"]'))) return { why: "툴바에 모니터 고르기가 없다(모니터가 하나로 보인다)" };
    const cards = await poll(() => viewer.eval(`document.querySelectorAll('[data-gpv="remote-viewer-display-card"]').length`).catch(() => 0), (n) => n >= 2, 20, 250);
    const newWindow = '[data-gpv="remote-viewer-display-new-window"][data-display-id="1"]';
    if (!(await poll(() => click(viewer, newWindow), (v) => v === true, 20, 250))) return { why: `둘째 모니터 카드의 [새 창]이 없다(카드 ${cards}장)` };
    for (let i = 0; i < 3; i++) {
      const c = await connectLabel(VIEWER, { port, prefix: true, exclude: known }).catch(() => null);
      if (!c) continue;
      if ((await poll(() => viewPhase(c), (v) => v !== null, 20, 250)) !== null) return { cdp: c, cards };
      known = [...known, c.label];
      c.close();
    }
    return { why: "새로 뜬 보조 화면 창을 찾지 못했다" };
  };
  const closeViewWindow = async (c) => {
    await c.eval(`void window.__TAURI_INTERNALS__.invoke("remote_viewer_close_window", {})`).catch(() => {});
    c.close();
    return (await poll(() => windowGone(c.label), (v) => v === true, 20, 250)) === true;
  };
  /** 보조 창이 둘째 모니터를 stc1 로 그리는지 — 판정은 그 창의 DOM(data-codec · data-state)과 canvas 화소로 한다. */
  const checkViewShowsScreenCodec = async (c, what) => {
    // dev 창은 StrictMode 라 붙기가 두 번 간다 — 첫 화면이 1~2초 늦을 수 있어 넉넉히 기다린다
    const pic = await poll(() => c.eval(SAMPLE_VIEW_CANVAS).catch(() => null), showsTestPattern, 120, 250);
    const moving = await pictureKeepsMoving(c, SAMPLE_VIEW_CANVAS);
    const codec = await poll(() => viewCodec(c), (v) => v === "stc1", 40, 250);
    const phase = await viewPhase(c);
    return r.check(
      `${what} — 보조 창 canvas 에 둘째 모니터의 시험 무늬가 자체 화면 코덱(stc1)으로 그려지고 계속 움직인다(data-state=showing · data-codec=stc1)`,
      showsTestPattern(pic) && pic.invisible === false && moving.ok && codec === "stc1" && phase === "showing",
      `${pictureDetail(pic)} · ${J(moving.hashes)} · data-codec=${J(codec)} · data-state=${phase}`,
    );
  };
  // 부하 관찰(판정 아님) — GPV_E2E_74_LOAD_DWELL_S=<초> 를 주면 주 화면만 볼 때와 보조 창을 같이 볼 때를 그만큼씩 머물며 앱 로그의 캡쳐 통계
  // (10초마다 한 줄 · 자식마다)와 창의 console.warn 을 모아 info 로 남긴다. 앱 로그 시각은 UTC 초 단위다.
  const LOAD_DWELL_MS = Number(process.env.GPV_E2E_74_LOAD_DWELL_S || 0) * 1000;
  const observeLoad = async (what, windows) => {
    const HOOK_WARN = `(() => { if (window.__gpv74Warn) return; window.__gpv74Warn = []; const warn = console.warn;
      console.warn = (...a) => { window.__gpv74Warn.push(a.map(String).join(" ").slice(0, 200)); warn(...a); }; })()`;
    for (const c of windows) await c.eval(HOOK_WARN).catch(() => {});
    const from = Math.floor(Date.now() / 1000) * 1000;
    await sleep(LOAD_DWELL_MS);
    const until = Date.now();
    const lines = appLog().split("\n").filter((line) => {
      const m = /^\[(\d+)-(\d+)-(\d+)\]\[(\d+):(\d+):(\d+)\]/.exec(line);
      const at = m && Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]);
      return at && at >= from && at <= until;
    }).join("\n");
    const encode = [...lines.matchAll(/capture: stats [\d.]+s: sent ([\d.]+) fps .*?encode avg ([\d.]+) ms max ([\d.]+) ms/g)].map((m) => `${m[1]}fps/${m[2]}/${m[3]}ms`);
    const arrival = [...lines.matchAll(/arrival stats [^:]*: (\d+) frames, lag avg \+(\d+) ms max \+(\d+) ms, (\d+) B queued/g)].map((m) => `${m[1]}장 +${m[2]}/${m[3]}ms 대기${m[4]}B`);
    const warns = [];
    for (const c of windows) warns.push(...((await c.eval("(window.__gpv74Warn ?? []).splice(0)").catch(() => [])) ?? []));
    r.info(`부하 관찰 — ${what} ${LOAD_DWELL_MS / 1000}s: 캡쳐 통계(fps/인코드 평균/최대) ${J(encode)} · 도착 ${J(arrival)} · 창 경고 ${warns.length}건 ${J(warns.slice(0, 6))}`);
  };
  const checkExtraViewWindow = async (tag, { screenProfiles }) => {
    const mainLabel = viewer.label;
    if (LOAD_DWELL_MS) await observeLoad("주 화면만", [viewer]);
    const first = await openViewWindow([mainLabel]);
    if (!r.check(`${tag}모니터 고르기(카드 둘) → 둘째 모니터 [새 창] → 보조 화면 창이 뜨고 CDP 로 붙는다`, !!first.cdp, first.why ?? `${first.cdp.label} · 카드 ${first.cards}장`)) return;
    let view = first.cdp;
    await checkViewShowsScreenCodec(view, `${tag}보조 창`);
    if (LOAD_DWELL_MS) await observeLoad("주 + 보조 화면", [viewer, view]);
    await shot(view, tag ? "08-extra-view-prod.png" : "08-extra-view.png");
    const refreshClicked = await click(view, '[data-gpv="remote-viewer-view-refresh"]');
    const afterRefresh = await pictureKeepsMoving(view, SAMPLE_VIEW_CANVAS);
    r.check(
      `${tag}보조 창 [새로 고침]이 있고, 누른 뒤에도 영상이 stc1 로 이어진다`,
      refreshClicked && afterRefresh.ok && (await viewCodec(view)) === "stc1",
      `눌림=${refreshClicked} · ${J(afterRefresh.hashes)} · data-codec=${J(await viewCodec(view))}`,
    );
    const mainMoving = await pictureKeepsMoving();
    r.check(`${tag}보조 창이 떠 있는 동안 주 창 영상도 계속 움직인다`, mainMoving.ok, J(mainMoving.hashes));

    // 닫고 같은 모니터를 다시 연다 — 다시 보여야 한다(옛 창의 정리가 새 창의 캡쳐를 지우면 '대기'에서 멎는다)
    const firstLabel = view.label;
    r.check(`${tag}보조 창을 닫으면 그 창이 사라진다`, await closeViewWindow(view), firstLabel);
    const second = await openViewWindow([mainLabel, firstLabel]);
    if (!r.check(`${tag}같은 모니터를 다시 [새 창]으로 열면 새 보조 창이 뜬다`, !!second.cdp, second.why ?? second.cdp.label)) return;
    view = second.cdp;
    await checkViewShowsScreenCodec(view, `${tag}다시 연 보조 창`);

    if (screenProfiles) {
      // [화면] 단계는 세션 단위다 — 주 창에서 고르면 보조 창의 실행도 그 단계로 다시 뜨고, 되돌리면 둘 다 돌아온다
      const sized = screenCodecRuns()[0]?.columns ?? 1;
      await checkScreenProfilePick(`${tag}보조 창이 떠 있을 때 `, "videoSmooth", sized, [view]);
      const movingView = await pictureKeepsMoving(view, SAMPLE_VIEW_CANVAS);
      r.check(`${tag}단계를 바꾼 뒤에도 보조 창 영상이 이어진다`, movingView.ok && (await viewPhase(view)) === "showing", J(movingView.hashes));
      if (FAKE_HOST_HAS_H264) {
        // H.264 안전망도 세션 단위다 — 보조 창도 H.264 로 그려야 한다(그 창의 needsH264 길). 이어지는 고르기가 둘 다 stc1 로 되돌린다
        const fallbackSent = await callIn(viewer, "remote_viewer_screen_profile", { sessionId: await viewerSessionId(), profile: "videoSmooth", h264Fallback: true });
        const onMain = await poll(canvasCodec, (c) => c === "H.264", 80, 250);
        const onView = await poll(() => viewCodec(view), (c) => c === "H.264", 80, 250);
        const movingH264 = await pictureKeepsMoving(view, SAMPLE_VIEW_CANVAS);
        r.check(
          `${tag}H.264 안전망 → 주 창 · 보조 창 둘 다 H.264 로 그려지고 보조 창 영상이 이어진다`,
          fallbackSent.ok && onMain === "H.264" && onView === "H.264" && movingH264.ok && (await viewPhase(view)) === "showing",
          `${fallbackSent.ok ? "ok" : fallbackSent.message} · 주 data-codec=${J(onMain)} · 보조 data-codec=${J(onView)} · ${J(movingH264.hashes)}`,
        );
      } else {
        r.skip(`${tag}보조 창의 H.264 안전망 왕복`, `가짜 호스트의 H.264 인코더(mf-sw)는 Windows 에만 있다(${process.platform})`);
      }
      await checkScreenProfilePick(`${tag}보조 창이 떠 있을 때 `, "textFirst", sized, [view]);
    }

    const viewLabel = view.label;
    r.check(`${tag}다시 연 보조 창도 닫으면 사라진다`, await closeViewWindow(view), viewLabel);
    // 보조 화면의 캡쳐 자식도 끝난다 — 살아 있는 캡쳐 자식은 주 화면 것 하나뿐이다
    const aliveCaptures = await poll(async () => capturePids().filter(captureChildAlive), (pids) => pids.length === 1, 60, 250);
    r.check(`${tag}보조 창을 닫으면 그 화면의 캡쳐 자식도 끝나 주 화면 것 하나만 남는다`, aliveCaptures.length === 1, `살아 있는 캡쳐 자식 ${J(aliveCaptures)}`);
    const mainAfter = await pictureKeepsMoving();
    r.check(`${tag}보조 창을 닫은 뒤에도 주 창 영상은 계속 움직인다(접속은 그대로)`, mainAfter.ok && (await viewerState()) === "connected", `${J(mainAfter.hashes)} · ${await viewerState()}`);
  };

  // 승인 창이 뜨는 순간과 [허용]이 풀리는 순간을 페이지 시계로 적는다 — 러너의 폴링 간격이 판정에 끼지 않게.
  const watchApproval = () =>
    main.eval(`(() => {
      window.__gpv74Approval?.observer.disconnect();
      const log = (window.__gpv74Approval = { events: [], observer: null });
      const snap = (why) => {
        const d = document.querySelector('[data-gpv="remote-approval"]');
        if (!d) return;
        const b = (n) => document.querySelector('[data-gpv="remote-approval-' + n + '"]');
        const last = log.events.at(-1);
        const e = { why, at: performance.now(), id: d.dataset.requestId, armed: d.dataset.allowArmed,
          active: document.activeElement?.dataset?.gpv ?? document.activeElement?.tagName ?? null,
          view: b("view")?.disabled ?? null, reject: b("reject")?.disabled ?? null, control: b("control") ? b("control").disabled : null };
        if (!last || last.id !== e.id || last.armed !== e.armed || last.control !== e.control) log.events.push(e);
      };
      // 뜬 직후의 포커스는 effect 가 준다 — 한 프레임 뒤에 읽는다.
      log.observer = new MutationObserver(() => requestAnimationFrame(() => snap("mutation")));
      log.observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["data-allow-armed", "disabled"] });
      return true;
    })()`);
  const approvalEvents = (requestId) =>
    main.eval(`(window.__gpv74Approval?.events ?? []).filter((e) => e.id === ${J(requestId)})`).catch(() => []);
  const waitApproval = () => poll(() => dom(main, '[data-gpv="remote-approval"]'), (v) => !!v, 80, 250);
  /** 버튼이 눌릴 수 있게 될 때까지 기다렸다 누른다(첫 제어 승인은 10초). 고정 sleep 이 아니라 `disabled` 를 본다. */
  const decide = async (which, tries = 80) => {
    const sel = `[data-gpv="remote-approval-${which}"]`;
    await poll(() => dom(main, sel), (b) => !!b && !b.disabled, tries, 250);
    const clicked = await click(main, sel);
    const gone = clicked && (await poll(() => dom(main, '[data-gpv="remote-approval"]'), (v) => v === null, 40, 250)) === null;
    return clicked && gone;
  };

  // 메인 창의 큰 Channel 메시지(fetch 로 가져가는 1KiB 이상)를 붙잡는다 — 큐에 머무는 틈을 만든다.
  // reject 하면 안 된다: Tauri 의 IPC 스크립트가 그 창의 IPC 를 영구히 postMessage 로 바꾼다.
  const HOLD_CHANNEL_FETCH = `(() => {
    const orig = window.fetch;
    const held = (window.__gpv74Held = { ids: [], orig, release: null });
    const gate = new Promise((res) => (held.release = res));
    window.fetch = function (input, init) {
      let id = null;
      try { id = init && init.headers && typeof init.headers.get === "function" ? init.headers.get("Tauri-Channel-Id") : null; } catch (_) {}
      if (id === null) return orig.apply(this, arguments);
      held.ids.push(Number(id));
      return gate.then(() => orig.apply(this, arguments));
    };
    return true;
  })()`;
  const RELEASE_CHANNEL_FETCH = `(() => { const h = window.__gpv74Held; if (!h) return false; window.fetch = h.orig; h.release(); return true; })()`;

  // 인앱 브라우저에 띄울 "외부" 페이지 — 그 webview 는 CDP 에 안 잡히므로 페이지가 스스로 두드리고 결과를 이 서버에 알린다.
  const probe = { hello: null, results: [], waitingJob: null, queuedJob: null };
  const PROBE_PAGE = `<!doctype html><meta charset="utf-8"><title>gpv74 outside page</title><script>
(async () => {
  const T = window.__TAURI_INTERNALS__;
  await fetch("/hello", { method: "POST", body: JSON.stringify({ internals: typeof T, invoke: typeof (T && T.invoke), origin: location.origin }) });
  for (;;) {
    const job = await (await fetch("/job")).json();
    if (job.done) return;
    const late = (ms) => new Promise((_, rej) => setTimeout(() => rej("probe-timeout"), ms));
    const out = job.cmd ? [await Promise.race([T.invoke(job.cmd, {}), late(5000)]).then(
        () => ({ cmd: job.cmd, ok: true }),
        (e) => ({ cmd: job.cmd, ok: false, err: typeof e === "string" ? e : JSON.stringify(e) }))]
      : await Promise.all(job.ids.map((id) =>
      Promise.race([
        T.invoke("plugin:__TAURI_CHANNEL__|fetch", null, { headers: { "Tauri-Channel-Id": String(id) } }),
        new Promise((_, rej) => setTimeout(() => rej("probe-timeout"), 5000)),
      ]).then(
        (v) => ({ id, ok: true, bytes: v && v.byteLength !== undefined ? v.byteLength : null }),
        (e) => ({ id, ok: false, err: typeof e === "string" ? e : JSON.stringify(e) }))));
    await fetch("/result", { method: "POST", body: JSON.stringify(out) });
  }
})();
</script>`;
  const body = (req) =>
    new Promise((res) => {
      const chunks = [];
      req.on("data", (d) => chunks.push(d));
      req.on("end", () => res(Buffer.concat(chunks).toString("utf8")));
    });
  const server = http.createServer(async (req, res) => {
    if (req.url === "/hello") probe.hello = JSON.parse(await body(req));
    else if (req.url === "/result") probe.results.push(JSON.parse(await body(req)));
    else if (req.url === "/job") {
      if (probe.queuedJob) {
        res.end(J(probe.queuedJob));
        probe.queuedJob = null;
      } else probe.waitingJob = res;
      return;
    } else {
      res.setHeader("content-type", "text/html; charset=utf-8");
      res.end(PROBE_PAGE);
      return;
    }
    res.end("{}");
  });
  const giveProbeJob = (job) => {
    if (probe.waitingJob) {
      probe.waitingJob.end(J(job));
      probe.waitingJob = null;
    } else probe.queuedJob = job;
  };
  const scratch = join(tmpdir(), `gpv74-${process.pid}`);
  // 파일 전송의 양쪽 — 호스트 쪽(원격 PC 로 보이는 폴더)과 이 PC 쪽. 지우는 것은 여기서 만든 이 둘뿐이다.
  const fileDirs = { host: null, local: null };
  const makeFileDirs = () => {
    fileDirs.host ??= mkdtempSync(join(tmpdir(), "gpv74-files-host-"));
    fileDirs.local ??= mkdtempSync(join(tmpdir(), "gpv74-files-local-"));
    return fileDirs;
  };
  let fileWindow = null;
  /** 파일 창 하나에서 호스트 폴더 나열 → 보내기(→ 받기)를 재고 디스크로 판정한다. `withDownload` 가 false 면 보내기 한 건만(prod). */
  async function checkFileRoundTrip(tag, sessionId, { withDownload }) {
    const { host, local } = makeFileDirs();
    const fromHost = randomBytes(300_000 + Math.floor(Math.random() * 1000));
    const toHost = randomBytes(200_000 + Math.floor(Math.random() * 1000));
    writeFileSync(join(host, "from-host.bin"), fromHost);
    writeFileSync(join(local, "to-host.bin"), toHost);
    const remote = { kind: "remoteDesktop", sessionId };
    // 파일 창은 뜨면서 스스로 fm_remote_open 을 부른다 — 그것이 끝나야 이 창의 연결이 선다(그 전에는 '연결되어 있지 않음')
    const listed = await poll(() => fmIn(fileWindow, prod, remote, "list", { path: host }), (v) => v.ok, 60, 250);
    const seen = listed.ok ? listed.r.find((e) => e.name === "from-host.bin") : null;
    r.check(
      `${tag}파일 창에서 호스트 임시 폴더를 나열한다 — 러너가 둔 파일이 이름 · 종류 · 크기 그대로 보인다`,
      seen?.kind === "file" && seen.size === fromHost.length,
      listed.ok ? J(listed.r).slice(0, 200) : `${listed.code} ${listed.message}`,
    );
    const up = await fmIn(fileWindow, prod, remote, "transfer", {
      transferId: `gpv74-up-${Date.now()}`,
      direction: "upload",
      items: [{ path: join(local, "to-host.bin"), isDir: false }],
      destDir: host,
    });
    const landed = existsSync(join(host, "to-host.bin")) ? readFileSync(join(host, "to-host.bin")) : null;
    r.check(
      `${tag}보내기: 이 PC 의 파일이 호스트 폴더에 원본과 같은 바이트로 생기고 .gpv-part 가 남지 않는다`,
      up.ok && up.r.done === 1 && up.r.failed === 0 && !!landed && landed.equals(toHost) && partFilesIn(host).length === 0,
      `${up.ok ? J(up.r) : `${up.code} ${up.message}`} · 받은 쪽 ${landed ? `${landed.length}B` : "없음"} · 남은 part ${J(partFilesIn(host))}`,
    );
    if (!withDownload) return;
    const down = await fmIn(fileWindow, prod, remote, "transfer", {
      transferId: `gpv74-down-${Date.now()}`,
      direction: "download",
      items: [{ path: join(host, "from-host.bin"), isDir: false }],
      destDir: local,
    });
    const got = existsSync(join(local, "from-host.bin")) ? readFileSync(join(local, "from-host.bin")) : null;
    r.check(
      `${tag}받기: 호스트 폴더의 파일이 이 PC 폴더에 원본과 같은 바이트로 생기고 .gpv-part 가 남지 않는다`,
      down.ok && down.r.done === 1 && down.r.failed === 0 && !!got && got.equals(fromHost) && partFilesIn(local).length === 0,
      `${down.ok ? J(down.r) : `${down.code} ${down.message}`} · 받은 쪽 ${got ? `${got.length}B` : "없음"} · 남은 part ${J(partFilesIn(local))}`,
    );
    // [이어서 전송] — 같은 항목을 skipIdentical 로 다시 돌리면 방금 다 옮긴 파일은 묻지 않고 건너뛴다. 실제 경로(호스트 목록의 크기 ·
    // 수정 시각, 양쪽의 시각 복원)를 탄다 — 시각이 복원되지 않으면 같은 파일로 못 봐 충돌 질문에서 멈춘다(그때는 취소하고 빨갛다).
    const resumed = [];
    for (const [direction, src, destDir] of [["upload", join(local, "to-host.bin"), host], ["download", join(host, "from-host.bin"), local]]) {
      const transferId = `gpv74-resume-${direction}-${Date.now()}`;
      const again = await fmIn(fileWindow, prod, remote, "transfer", { transferId, direction, items: [{ path: src, isDir: false }], destDir, skipIdentical: true });
      if (!again.ok) await callIn(fileWindow, "fm_transfer_cancel", { transferId });
      resumed.push(again);
    }
    r.check(
      `${tag}이어서 전송: 이미 다 옮긴 파일은 양방향 모두 묻지 않고 건너뛴다(완료 0 · 건너뜀 1) — 파일은 그대로다`,
      resumed.every((a) => a.ok && a.r.done === 0 && a.r.skipped === 1 && a.r.failed === 0) &&
        readFileSync(join(host, "to-host.bin")).equals(toHost) && readFileSync(join(local, "from-host.bin")).equals(fromHost),
      resumed.map((a) => (a.ok ? J(a.r) : `${a.code} ${a.message}`)).join(" · "),
    );
    // 중간부터 잇기(remote-file-transfer-design §12 ②) — 받는 쪽에 원본과 **앞부분이 다른 바이트의** 조각을 원본 수정 시각(표식)으로 미리
    // 둔다. 결과가 "조각 + 원본[조각 길이..]" 이면 정말 조각 뒤부터 갔다는 증거다(처음부터 갔으면 원본 그대로가 된다).
    const resumeSource = randomBytes(200_000 + Math.floor(Math.random() * 100_000));
    const planted = randomBytes(80_000);
    const spliced = Buffer.concat([planted, resumeSource.subarray(planted.length)]);
    writeFileSync(join(local, "resume-up.bin"), resumeSource);
    writeFileSync(join(host, "resume-up.bin.gpv-part"), planted);
    const upMtime = statSync(join(local, "resume-up.bin")).mtime;
    utimesSync(join(host, "resume-up.bin.gpv-part"), upMtime, upMtime);
    writeFileSync(join(host, "resume-down.bin"), resumeSource);
    writeFileSync(join(local, "resume-down.bin.gpv-part"), planted);
    const downMtime = statSync(join(host, "resume-down.bin")).mtime;
    utimesSync(join(local, "resume-down.bin.gpv-part"), downMtime, downMtime);
    const midway = [];
    for (const [direction, src, destDir] of [["upload", join(local, "resume-up.bin"), host], ["download", join(host, "resume-down.bin"), local]]) {
      const transferId = `gpv74-resume-mid-${direction}-${Date.now()}`;
      const sent = await fmIn(fileWindow, prod, remote, "transfer", { transferId, direction, items: [{ path: src, isDir: false }], destDir });
      if (!sent.ok) await callIn(fileWindow, "fm_transfer_cancel", { transferId });
      midway.push(sent);
    }
    const readIfAny = (p) => (existsSync(p) ? readFileSync(p) : null);
    const describeSpliced = (b) => (!b ? "없음" : b.equals(spliced) ? "조각+원본의 뒤" : b.equals(resumeSource) ? "처음부터 감(원본 그대로)" : `${b.length}B 다른 내용`);
    const upSpliced = readIfAny(join(host, "resume-up.bin"));
    const downSpliced = readIfAny(join(local, "resume-down.bin"));
    r.check(
      `${tag}중간부터 잇기: 받는 쪽에 표식(원본 수정 시각)이 찍힌 조각이 있으면 그 뒤부터만 옮긴다 — 양방향 모두 결과가 "조각 + 원본의 뒤"이고 .gpv-part 가 남지 않는다`,
      midway.every((a) => a.ok && a.r.done === 1 && a.r.failed === 0) &&
        !!upSpliced && upSpliced.equals(spliced) && !!downSpliced && downSpliced.equals(spliced) &&
        partFilesIn(host).length === 0 && partFilesIn(local).length === 0,
      `${midway.map((a) => (a.ok ? J(a.r) : `${a.code} ${a.message}`)).join(" · ")} · 보내기 ${describeSpliced(upSpliced)} · 받기 ${describeSpliced(downSpliced)} · 남은 part ${J([...partFilesIn(host), ...partFilesIn(local)])}`,
    );
  }

  // ── 뷰어 창의 경계(보안 검토의 핵심) — 전부 그 창의 CDP 타깃에서 직접 부른다. 메인 창의 같은 호출이 대조다. ──
  async function checkViewerWindowBoundary(tag) {
    // (a) 허용 목록 밖 커맨드
    const outside = [
      ["get_settings", {}],
      ["remote_host_config_set", { patch: { enabled: false } }],
      ["remote_viewer_add_host", { address: "gpv-rh1:AAAA", name: "x" }],
      // 파일 창의 커맨드도 이 창에는 열리지 않는다 — [파일]은 별도 문서 창을 여는 것뿐이다(파일 전송 설계서 R-K9)
      ["fm_local_home", {}],
    ];
    const refused = [];
    for (const [cmd, args] of outside) refused.push([cmd, await callIn(viewer, cmd, args)]);
    const control = await callIn(main, "get_settings");
    r.check(
      `${tag}(a) 뷰어 창에서 허용 목록 밖 커맨드(get_settings · remote_host_config_set · remote_viewer_add_host · fm_local_home)가 거절된다 — 대조: 메인 창의 get_settings 는 된다`,
      refused.every(([, res]) => res.ok === false && res.code === "PERMISSION_DENIED") && control.ok === true,
      J(refused.map(([cmd, res]) => `${cmd}:${res.ok ? "통과!" : res.code}`)) + ` · 메인 ${control.ok ? "ok" : control.code}`,
    );
    const stillOn = await callIn(main, "remote_host_status");
    r.check(
      `${tag}(a) 거절된 remote_host_config_set 은 실제로 아무것도 끄지 않았다(수신이 그대로 켜져 있다)`,
      stillOn.ok && stillOn.r.enabled === true && stillOn.r.listening === true,
      stillOn.ok ? `enabled=${stillOn.r.enabled} listening=${stillOn.r.listening}` : stillOn.message,
    );
    const allowed = await callIn(viewer, "remote_viewer_bootstrap");
    r.check(
      `${tag}(a) 반증: 같은 창에서 허용 목록 안의 remote_viewer_bootstrap 은 된다(거절이 "이 창은 아무것도 못 부른다"가 아니다)`,
      allowed.ok === true && allowed.r?.maxWidth > 0,
      allowed.ok ? J(allowed.r) : `${allowed.code} ${allowed.message}`,
    );

    // (b) 플러그인 커맨드 — 이 창의 capability 는 자기 창 끌기 · 최소화 · 최대화뿐이다(capabilities/remote-viewer.json). 이벤트 · 창 목록은 없다.
    const listenArgs = { event: "gpv74://nothing", target: { kind: "Any" }, handler: 0 };
    const viewerListen = await callIn(viewer, "plugin:event|listen", listenArgs);
    const viewerWindows = await callIn(viewer, "plugin:window|get_all_windows");
    const mainWindows = await callIn(main, "plugin:window|get_all_windows");
    const mainListen = await main
      .eval(`(async () => { const T = window.__TAURI_INTERNALS__; const h = T.transformCallback(() => {});
        try { const id = await T.invoke("plugin:event|listen", { event: "gpv74://nothing", target: { kind: "Any" }, handler: h });
              await T.invoke("plugin:event|unlisten", { event: "gpv74://nothing", eventId: id }); return { ok: true }; }
        catch (e) { return { ok: false, message: typeof e === "string" ? e : JSON.stringify(e) }; } })()`)
      .catch((e) => ({ ok: false, message: e.message }));
    r.check(
      `${tag}(b) 뷰어 창에서 플러그인 커맨드(이벤트 listen · 창 목록)가 거절된다 — 대조: 메인 창에서는 둘 다 된다`,
      viewerListen.ok === false && viewerWindows.ok === false && mainListen.ok === true && mainWindows.ok === true,
      `뷰어 listen=${viewerListen.ok ? "통과!" : String(viewerListen.message).slice(0, 70)} · 뷰어 창 목록=${viewerWindows.ok ? "통과!" : "거절"} · 메인 listen=${mainListen.ok ? "ok" : mainListen.message} · 메인 창 목록=${mainWindows.ok ? "ok" : mainWindows.message}`,
    );

    // (c) 저장소 격리 — 같은 origin 이지만 incognito 다.
    const key = `gpv74-${tag}-${Date.now()}`;
    await main.eval(`localStorage.setItem(${J(`${key}-main`)}, "1")`);
    const seen = await viewer.eval(`(() => {
      const before = { terminals: localStorage.getItem("gp:terminals"), theme: localStorage.getItem("gp:theme"), fromMain: localStorage.getItem(${J(`${key}-main`)}), origin: location.origin };
      localStorage.setItem(${J(`${key}-viewer`)}, "1");
      return { ...before, wrote: localStorage.getItem(${J(`${key}-viewer`)}) };
    })()`);
    const back = await main.eval(`(() => {
      const v = { fromViewer: localStorage.getItem(${J(`${key}-viewer`)}), mine: localStorage.getItem(${J(`${key}-main`)}), origin: location.origin };
      localStorage.removeItem(${J(`${key}-main`)}); localStorage.removeItem(${J(`${key}-viewer`)});
      return v; })()`);
    r.check(
      `${tag}(c) 저장소 격리 — 메인 창이 쓴 키가 뷰어 창에 안 보이고(gp:terminals · gp:theme 도 null), 뷰어 창이 쓴 키가 메인 창에 안 보인다(같은 origin)`,
      seen.origin === back.origin && seen.fromMain === null && seen.terminals === null && seen.theme === null &&
        seen.wrote === "1" && back.fromViewer === null && back.mine === "1",
      `origin ${seen.origin} · 뷰어가 본 메인 키=${J(seen.fromMain)} gp:terminals=${J(seen.terminals && "있음")} gp:theme=${J(seen.theme)} · 메인이 본 뷰어 키=${J(back.fromViewer)}`,
    );
  }

  // ── 화면 코덱 실패 사다리(결함 주입 — DOCS/remote-screen-codec-design.md §5.4 · §5.5) ──
  // 호스트 주입은 shard.mjs 가 준 파일(GPV_REMOTE_FAULT=file:…)이다 — 캡쳐 자식이 뜰 때마다 읽으므로 실행마다 걸고 푼다. 뷰어 주입은 창의
  // localStorage 이고 디코더를 만들 때(접속마다) 한 번 읽는다. 판정은 훅 없이: 앱 로그(도우미 · 감독 · 뷰어 사건 줄), canvas 화소 · data-codec.
  const faultFile = process.env.GPV_E2E_REMOTE_FAULT_FILE ?? null;
  const setHostFault = (value) => writeFileSync(faultFile, value);
  const logCount = (re) => (appLog().match(re) || []).length;
  const viewerFailures = () =>
    [...appLog().matchAll(/\[screen-codec\] viewer decode-failed kind=(\S+) n=(\d+) step=(\S+) [^\n]*view=main /g)].map((m) => ({ kind: m[1], n: Number(m[2]), step: m[3] }));
  const viewerGaveUps = () => [...appLog().matchAll(/\[screen-codec\] viewer gave-up total=(\d+) then=(\S+) view=main /g)].map((m) => ({ total: Number(m[1]), then: m[2] }));
  const HOST_RESET_FOLLOWED = /\[screen-codec\] host reset-followed view=0 /g;
  /** 호스트가 새 캡쳐 실행을 띄우게 한다(일시정지 → 다시 보기 — 디코더의 "새 실행" 단계와 같은 길). 새 자식이 화면 코덱을 연 줄이 나오면 그
   *  자식은 주입 파일을 이미 읽었다(screen_codec_capture.rs 가 주입을 읽은 뒤에 그 줄을 찍는다) — 그때 풀어야 다음 자식에 새지 않는다. */
  const freshCaptureRun = async () => {
    const before = screenCodecRuns().length;
    const sessionId = await viewerSessionId();
    const paused = await callIn(viewer, "remote_viewer_pause", { sessionId });
    const resumed = await callIn(viewer, "remote_viewer_resume", { sessionId });
    return paused.ok && resumed.ok && (await poll(() => screenCodecRuns().length, (n) => n > before, 120, 50)) > before;
  };
  /** 끊김 화면에서 보기 전용 접속 하나를 다시 건다 — 제어를 허용하지 않으므로 뒤의 "처음 제어 허용은 10초" 판정은 그대로다. 승인 창이 닫힌
   *  것까지 본다(남아 있으면 다음 접속의 승인 대기가 옛 창을 집는다). */
  const reconnectViewOnly = async () => {
    if (!(await click(viewer, '[data-gpv="remote-viewer-reconnect"]'))) return "[다시 접속]이 없다";
    const pending = await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && !!s.r.pendingApproval, 80, 250);
    const request = pending.ok ? pending.r.pendingApproval : null;
    if (!request) return "승인 요청이 오지 않았다";
    const decided = await callIn(main, "remote_host_session_decide", { requestId: request.requestId, decision: "view", remember: false });
    if (!decided.ok) return `승인 실패 ${decided.message}`;
    if ((await poll(() => dom(main, '[data-gpv="remote-approval"]'), (v) => v === null, 40, 250)) !== null) return "승인 창이 닫히지 않았다";
    if ((await poll(viewerState, (s) => s === "connected", 80, 250)) !== "connected") return `접속 상태 ${await viewerState()} · 끝 사유 ${await endReason()}`;
    const pic = await waitForPicture();
    return showsTestPattern(pic) ? null : pictureDetail(pic);
  };
  const disconnectViewer = async () => (await click(viewer, '[data-gpv="remote-viewer-disconnect"]')) && (await poll(endReason, (v) => v === "stopped", 40, 250)) === "stopped";
  /** 사다리가 돈 뒤에도 화면이 산다 — 계속 움직이고 · stc1 이고 · 접속이 그대로다. */
  const screenIsBack = async () => {
    const moving = await pictureKeepsMoving();
    const codec = await poll(canvasCodec, (c) => c === "stc1", 40, 250);
    const state = await viewerState();
    return { ok: moving.ok && codec === "stc1" && state === "connected", detail: `${J(moving.hashes)} · data-codec=${J(codec)} · ${state}` };
  };

  /** 뷰어 주입 stall — Worker 가 300번째 장부터 답하지 않는다. 새 Worker 도 같은 주입을 받아 장 번호를 처음부터 세므로, 한 번 회복을 본 뒤
   *  (다음 멎음 전 약 5초 안) 접속을 끊는다. */
  const checkViewerStallRecovers = async () => {
    const failuresBefore = viewerFailures().length;
    await viewer.eval(`localStorage.setItem("gpv.remoteFault", "stall@300")`);
    let why;
    try {
      why = await reconnectViewOnly();
    } finally {
      // 디코더는 [다시 접속]을 누를 때 이미 읽었다 — 같은 출처의 다른 창 · 다음 접속에 새지 않게 곧바로 뺀다
      await viewer.eval(`localStorage.removeItem("gpv.remoteFault")`).catch(() => {});
    }
    if (!r.check("(뷰어 주입 stall@300) 보기 전용으로 다시 접속하면 화면이 나온다", why === null, why ?? "")) return;
    const resetsBefore = logCount(HOST_RESET_FOLLOWED);
    // 300장(60fps 로 5초) + 멎음 기한 5초
    const stalled = await poll(() => viewerFailures().slice(failuresBefore), (l) => l.length >= 1, 100, 250);
    const back = await screenIsBack();
    const resets = await poll(() => logCount(HOST_RESET_FOLLOWED), (n) => n > resetsBefore, 20, 250);
    r.check(
      "뷰어 주입 stall: 장이 Worker 에서 안 나오면 5초 뒤 실패로 센다(kind=stall · 1번째 · 단계 fresh-worker) → 호스트가 초기화 장을 보내고(host reset-followed) 새 Worker 가 그려 화면이 돌아온다",
      stalled[0]?.kind === "stall" && stalled[0].n === 1 && stalled[0].step === "fresh-worker" && resets > resetsBefore && back.ok,
      `실패 줄 ${J(stalled)} · reset-followed ${resetsBefore}→${resets} · ${back.detail}`,
    );
    r.check("멎음 주입 접속을 끊는다", await disconnectViewer(), String(await endReason()));
    // 새 Worker 도 300번째 장에서 다시 멎는다 — 끊기 전에 두 번째가 세지면 2번째 단계가 SIMD 를 버리고 이 탭이 그것을 기억해, 뒤의 호스트 사다리에
    // scalar-worker 단계가 안 나온다. 그때는 원인이 여기라고 바로 보이게 한다
    const stallSteps = viewerFailures().slice(failuresBefore).map((f) => f.step);
    r.check("멎음 주입 접속은 끊기 전에 실패를 하나만 셌다(SIMD 를 버리지 않았다 — 뒤의 사다리가 scalar-worker 부터 잰다)", !stallSteps.includes("scalar-worker"), J(stallSteps));
  };

  /** 호스트 주입 셋을 보기 전용 접속 하나에서 — 장 하나 손상(초기화 장으로 회복) → 캡쳐 자식 죽음(새 실행으로 회복) → 매 장 손상(사다리 끝). */
  const checkHostFaultLadder = async (sizedColumns) => {
    const why = await reconnectViewOnly();
    if (!r.check("(호스트 주입) 보기 전용으로 다시 접속하면 화면이 나온다", why === null, why ?? "")) return;

    // ① 장 하나가 깨져 온다 — 뷰어의 진짜 WASM 디코더가 거절하고, 1번째 실패라 초기화 장으로 돌아온다
    {
      const failuresBefore = viewerFailures().length;
      const corruptedBefore = logCount(/fault injection corrupted stc frame 30\b/g);
      const resetsBefore = logCount(HOST_RESET_FOLLOWED);
      setHostFault("stc-corrupt@30");
      let started;
      try {
        started = await freshCaptureRun();
      } finally {
        setHostFault("");
      }
      const corrupted = await poll(() => logCount(/fault injection corrupted stc frame 30\b/g), (n) => n > corruptedBefore, 40, 250);
      const failed = await poll(() => viewerFailures().slice(failuresBefore), (l) => l.length >= 1, 40, 250);
      const resets = await poll(() => logCount(HOST_RESET_FOLLOWED), (n) => n > resetsBefore, 20, 250);
      const back = await screenIsBack();
      const failures = viewerFailures().slice(failuresBefore);
      r.check(
        "호스트 주입 stc-corrupt@30: 새 캡쳐 실행의 30번째 장이 깨져 오면 뷰어가 실패로 센다(1번째 · 단계 reset) → 호스트가 초기화 장을 보내고 화면이 돌아온다 — 더 세는 실패 없이",
        started && corrupted > corruptedBefore && failures.length === 1 && /^(corrupt|checksum)$/.test(failures[0].kind) && failures[0].n === 1 && failures[0].step === "reset" &&
          resets > resetsBefore && back.ok,
        `새 실행=${started} · 도우미가 깬 장 ${corruptedBefore}→${corrupted} · 실패 줄 ${J(failed)} → ${J(failures)} · reset-followed ${resetsBefore}→${resets} · ${back.detail}`,
      );
    }

    // ② 캡쳐 자식이 90번째 장 뒤 패닉 코드로 끝난다 — 감독이 같은 후보를 다시 띄우고(새 실행) 화면이 돌아온다
    {
      const exitRe = /fault injection ends the capture with exit code 101/g;
      const retryRe = /\[screen-codec\] host capture-failed encoder=stc ended=exited exit=101 then=retry-same 1\/\d+ in \d+ ms/g;
      const exitsBefore = logCount(exitRe);
      const retriesBefore = logCount(retryRe);
      const runsBefore = screenCodecRuns().length;
      const failuresBefore = viewerFailures().length;
      setHostFault("stc-exit@90:101");
      let started;
      try {
        started = await freshCaptureRun();
      } finally {
        setHostFault("");
      }
      const exited = await poll(() => logCount(exitRe), (n) => n > exitsBefore, 40, 250);
      const retried = await poll(() => logCount(retryRe), (n) => n > retriesBefore, 40, 250);
      // 주입한 실행 하나 + 감독이 다시 띄운 실행 하나
      const runs = await poll(() => screenCodecRuns().length, (n) => n >= runsBefore + 2, 40, 250);
      const back = await screenIsBack();
      r.check(
        "호스트 주입 stc-exit@90:101: 캡쳐 자식이 중간에 죽으면 감독이 판정 줄(exit=101 · retry-same 1/n)을 남기고 새 자식을 띄워 화면이 돌아온다(접속은 그대로)",
        started && exited > exitsBefore && retried > retriesBefore && runs >= runsBefore + 2 && back.ok,
        `새 실행=${started} · 죽음 ${exitsBefore}→${exited} · 판정 줄 ${retriesBefore}→${retried} · 실행 ${runsBefore}→${runs} · 뷰어 실패 줄 ${J(viewerFailures().slice(failuresBefore))} · ${back.detail}`,
      );
    }

    // ③ 장마다 깨진다 — 사다리가 끝까지 간다: (①의 1번째에 이어) 스칼라 판 → 새 Worker → … → 새 캡쳐 실행 → 끝. 끝에서 이 PC 의 가짜 호스트
    //    (Windows — mf-sw)는 H.264 를 내므로 H.264 안전망으로, H.264 가 없는 호스트는 접속을 끝내고 요약을 보인다.
    {
      const failuresBefore = viewerFailures().length;
      const gaveUpsBefore = viewerGaveUps().length;
      setHostFault("stc-corrupt@every:1");
      let started;
      let gaveUp;
      try {
        started = await freshCaptureRun();
        // 새 실행 단계의 자식도 깨진 장을 내야 끝에 닿는다 — 끝날 때까지 걸어 둔다
        gaveUp = await poll(() => viewerGaveUps().slice(gaveUpsBefore), (l) => l.length >= 1, 160, 250);
      } finally {
        setHostFault("");
      }
      const steps = viewerFailures().slice(failuresBefore).map((f) => f.step);
      const ladder = steps.includes("scalar-worker") && steps.includes("new-run") && steps.at(-1) === "give-up" && steps.indexOf("scalar-worker") < steps.indexOf("new-run");
      if (FAKE_HOST_HAS_H264) {
        const codec = await poll(canvasCodec, (c) => c === "H.264", 80, 250);
        const moving = await pictureKeepsMoving();
        const select = await dom(viewer, PROFILE_SEL);
        r.check(
          "호스트 주입 stc-corrupt@every:1: 사다리가 스칼라 판 → 새 Worker → 새 캡쳐 실행을 거쳐 끝에 닿고, 원격 PC 가 H.264 를 내므로 H.264 안전망으로 이어진다(gave-up then=h264 · data-codec=H.264 · [화면] 안전망 표시) — 접속은 그대로",
          started && ladder && gaveUp[0]?.then === "h264" && codec === "H.264" && moving.ok && select?.data.h264Fallback === "true" && (await viewerState()) === "connected",
          `새 실행=${started} · 단계 ${J(steps)} · ${J(gaveUp)} · data-codec=${J(codec)} · ${J(moving.hashes)} · 안전망=${select?.data.h264Fallback}`,
        );
        // 주입을 푼 뒤 단계를 고르면 화면 코덱을 처음부터 다시 쓴다
        await checkScreenProfilePick("사다리 끝(H.264 안전망) 뒤 ", "textFirst", sizedColumns);
        r.check("사다리 끝 접속을 끊는다", await disconnectViewer(), String(await endReason()));
      } else {
        const ended = await poll(endReason, (v) => v === "decoderFailed", 40, 250);
        const text = (await dom(viewer, '[data-gpv="remote-viewer-end-reason"]'))?.text ?? "";
        r.check(
          "호스트 주입 stc-corrupt@every:1(H.264 인코더가 없는 호스트): 사다리가 스칼라 판 → 새 Worker → 새 캡쳐 실행을 거쳐 끝에 닿아 접속을 끝내고(gave-up then=end-session · decoderFailed) 끝 화면에 요약을 보인다",
          started && ladder && gaveUp[0]?.then === "end-session" && ended === "decoderFailed" && text.includes("되풀이해 실패") && text.includes("스칼라 판"),
          `새 실행=${started} · 단계 ${J(steps)} · ${J(gaveUp)} · 끝 사유=${ended} · ${text.slice(0, 160)}`,
        );
      }
    }
  };

  let myViewerId = null;
  let hostAddress = null;
  let hostId = null;

  try {
    // ════ 켜기 · 주소 · 기기 등록 ════
    if (prod) {
      const on = await callIn(main, "remote_host_config_set", { patch: { enabled: true } });
      if (!r.check("(prod) 수신 켜기(remote_host_config_set)", on.ok, on.ok ? "" : `${on.code} ${on.message}`)) return;
    } else {
      // 타이틀바 "원격" → 패널 → [설정에서 켜기]
      if (!r.check('타이틀바에 "원격" 버튼', await click(main, '[data-gpv="remote-button"]'))) return;
      const panel = await poll(() => dom(main, '[data-gpv="remote-panel"]'), (v) => !!v, 20, 250);
      if (!r.check("버튼을 누르면 원격 패널이 열린다", !!panel)) return;
      const off = await poll(() => dom(main, '[data-gpv="remote-receive-state"]'), (v) => !!v, 40, 250);
      r.check("패널: 처음에는 수신이 꺼져 있다", off?.data.state === "off", J(off?.data));
      myViewerId = (await poll(() => dom(main, '[data-gpv="remote-viewer-id"] input'), (v) => !!v?.value, 40, 250))?.value ?? null;
      r.check("패널: 내 뷰어 ID 가 나온다(gpv-rv1:…)", /^gpv-rv1:.{20,}/.test(myViewerId ?? ""), String(myViewerId).slice(0, 24));
      await click(main, '[data-gpv="remote-enable-in-settings"]');
      const box = await poll(() => dom(main, '[data-gpv="remote-host-enable"]'), (v) => !!v, 40, 250);
      if (!r.check('패널의 [설정에서 켜기] → 설정 › 원격이 열린다', !!box && box.checked === false, J(box))) return;
      await click(main, '[data-gpv="remote-host-enable"]');
    }
    // 처음 켜면 실행 파일 사본을 만들고(36MB 해시·복사) 호스트 net 이 로컬 릴레이에 붙는다.
    const listening = await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && s.r.listening === true, 120, 250);
    if (!r.check("켜면 상태가 '받는 중'이 된다(호스트 net 이 릴레이에 붙었다)", listening.ok && listening.r.listening === true,
      listening.ok ? `relay=${listening.r.relay} error=${listening.r.error}` : `${listening.code} ${listening.message}`)) return;
    // 키가 빠지면(undefined) 화면의 `unavailableReason !== null` 판정이 받는 중인 PC 를 '받을 수 없음'으로 그린다
    r.check("net 이 답한 상태에는 '받을 수 없음' 사유가 null 로 실려 있다", listening.r.unavailableReason === null, J(listening.r.unavailableReason));
    const address = await poll(() => callIn(main, "remote_host_address"), (a) => a.ok && !!a.r.address, 40, 250);
    hostAddress = address.ok ? address.r.address : null;
    if (!r.check("이 PC 주소가 나온다(gpv-rh1:…)", /^gpv-rh1:.{20,}/.test(hostAddress ?? ""), String(hostAddress).slice(0, 24))) return;

    if (prod) {
      myViewerId = (await callIn(main, "remote_viewer_identity")).r ?? null;
      const added = await callIn(main, "remote_host_peer_add", { viewerId: myViewerId, name: PEER_NAME, allowControl: true });
      const saved = await callIn(main, "remote_viewer_add_host", { address: hostAddress, name: HOST_NAME });
      hostId = saved.ok ? saved.r.hostId : null;
      if (!r.check("(prod) 기기 등록 · 호스트 저장", added.ok && !!hostId, `${added.ok ? "" : added.message} ${saved.ok ? "" : saved.message}`)) return;
    } else {
      const shown = await poll(() => dom(main, '[data-gpv="remote-host-state"]'), (v) => v?.data.state === "listening", 40, 250);
      const shownAddress = await poll(() => dom(main, '[data-gpv="remote-host-address"] input'), (v) => !!v?.value, 40, 250);
      r.check("설정 › 원격: 상태 줄이 '받는 중'이고 호스트 주소가 같은 값으로 나온다",
        shown?.data.state === "listening" && shownAddress?.value === hostAddress, `${J(shown?.data)} · ${String(shownAddress?.value).slice(0, 24)}`);
      // [기기 추가] — 내 뷰어 ID 를 붙여 넣는다
      await click(main, '[data-gpv="remote-add-device-open"]');
      await poll(() => dom(main, '[data-gpv="remote-add-device-id"]'), (v) => !!v, 20, 250);
      await typeInto(main, '[data-gpv="remote-add-device-id"]', myViewerId);
      await typeInto(main, '[data-gpv="remote-add-device-name"]', PEER_NAME);
      const tail = await poll(() => dom(main, '[data-gpv="remote-add-device-tail"]'), (v) => !!v, 20, 250);
      r.check("기기 추가: 붙여 넣은 ID 의 끝 12자를 크게 보인다", !!tail && tail.text.length >= 12 && myViewerId.replace(/[^A-Za-z0-9]/g, "").endsWith(tail.text.replace(/[^A-Za-z0-9]/g, "")), J(tail?.text));
      await click(main, '[data-gpv="remote-add-device-submit"]');
      const row = await poll(() => dom(main, `[data-gpv="remote-peer-row"][data-viewer-id=${J(myViewerId)}]`), (v) => !!v, 40, 250);
      if (!r.check("기기 추가 → 목록에 그 기기가 생긴다", !!row && row.text.includes(PEER_NAME), row?.text.slice(0, 80))) return;
      // 공유기 포트 열기 요청 — 켜면 host.json 에 남고 엔드포인트를 다시 열어도 받는 중으로 돌아온다. 끄고 다음으로 간다.
      const mapBox = await poll(() => dom(main, '[data-gpv="remote-port-mapping"]'), (v) => !!v, 20, 250);
      r.check("설정 › 원격: 공유기 포트 열기 요청 체크박스가 있고 처음엔 꺼져 있다", mapBox?.checked === false, J(mapBox));
      for (const want of [true, false]) {
        await click(main, '[data-gpv="remote-port-mapping"]');
        const cfg = await poll(() => callIn(main, "remote_host_config_get"), (c) => c.ok && c.r.portMapping === want, 40, 250);
        const back = await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && s.r.listening === true, 120, 250);
        const ticked = await poll(() => dom(main, '[data-gpv="remote-port-mapping"]'), (v) => v?.checked === want, 20, 250);
        r.check(`포트 열기 요청 ${want ? "켜기" : "끄기"}: 저장되고 · 다시 열린 엔드포인트가 받는 중이고 · 체크박스가 따라온다`,
          cfg.ok && cfg.r.portMapping === want && back.ok && back.r.listening === true && ticked?.checked === want,
          `${J(cfg.ok ? cfg.r : cfg.message)} · listening=${back.ok && back.r.listening} · checked=${ticked?.checked}`);
      }
      const audit = await callIn(main, "remote_host_audit_tail", { limit: 20 });
      const mapLines = audit.ok ? audit.r.filter((e) => e.kind === "portMappingChanged").map((e) => e.enabled) : null;
      r.check("감사 기록에 포트 열기 요청 켬 · 끔이 남는다(최신이 먼저: 끔 → 켬)", J(mapLines) === J([false, true]), J(audit.ok ? mapLines : audit.message));
      if (process.env.GPV_E2E_SHOTS) {
        await main.eval(`document.querySelector('[data-gpv="remote-peer-row"]')?.scrollIntoView({ block: "center" })`);
        await sleep(400);
        await shot(main, "02-settings-remote.png");
      }
      // 설정을 닫는다(Esc)
      await main.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
      if ((await poll(() => dom(main, '[data-gpv="remote-host-enable"]'), (v) => v === null, 12, 250)) !== null)
        await main.eval(`window.__gpv.ui.getState().setSettingsOpen(false)`);

      // 패널: 받는 중 · 이 PC 주소 → 호스트 주소를 붙여 넣고 [접속]
      await click(main, '[data-gpv="remote-button"]');
      const state = await poll(() => dom(main, '[data-gpv="remote-receive-state"]'), (v) => v?.data.state === "listening", 40, 250);
      const thisPc = await poll(() => dom(main, '[data-gpv="remote-this-pc-address"] input'), (v) => !!v?.value, 40, 250);
      r.check("패널: '받는 중'과 이 PC 주소가 나온다", state?.data.state === "listening" && thisPc?.value === hostAddress, `${J(state?.data)} · ${String(thisPc?.value).slice(0, 24)}`);
      await sleep(300);
      await shot(main, "01-remote-panel.png");
      await typeInto(main, '[data-gpv="remote-address-input"]', hostAddress);
      await typeInto(main, '[data-gpv="remote-name-input"]', HOST_NAME);
      await watchApproval();
      r.check("패널: 주소와 이름을 넣으면 [접속]이 눌린다", await click(main, '[data-gpv="remote-connect"]'));
    }

    // ════ 접속 ① — [보기만 허용] ════
    if (prod) {
      const opened = await callIn(main, "open_remote_viewer_window", { origin: await main.eval("location.origin"), hostId, want: "control" });
      if (!r.check("(prod) 뷰어 창 열기", opened.ok, opened.ok ? "" : `${opened.code} ${opened.message}`)) return;
    }
    if (!r.check("새 창(remote-viewer)이 뜨고 CDP 로 붙는다", !!(await attachViewer()))) return;
    if (!prod) {
      const hosts = await callIn(main, "remote_viewer_hosts");
      hostId = hosts.ok ? (hosts.r.find((h) => h.name === HOST_NAME)?.hostId ?? null) : null;
    }
    const pending = await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && !!s.r.pendingApproval, 80, 250);
    const request = pending.ok ? pending.r.pendingApproval : null;
    if (!r.check("호스트에 승인 요청이 온다(제어 요청 · 등록한 이름으로)", request?.want === "control" && request?.name === PEER_NAME && request?.firstControlApproval === true,
      J(request && { want: request.want, name: request.name, first: request.firstControlApproval }))) return;
    r.check("그동안 뷰어 창은 '승인 대기'다", (await poll(viewerState, (s) => s === "awaitingApproval", 40, 250)) === "awaitingApproval", String(await viewerState()));
    const blank = await viewer.eval(SAMPLE_CANVAS).catch(() => null);
    r.check("반증: 승인 전의 canvas 는 아래 영상 판정에서 떨어진다(그려진 것이 없다) — 그 판정이 아무 화면에서나 통과하는 것이 아니다", !!blank && !showsTestPattern(blank), J(blank));

    if (prod) {
      // 승인 대기 중의 입력은 어디에도 닿지 않는다(세션이 아직 없다)
      await callIn(viewer, "remote_viewer_input", { sessionId: await viewerSessionId(), events: [{ t: "key", code: "KeyB", down: true, repeat: false }] });
      const decided = await callIn(main, "remote_host_session_decide", { requestId: request.requestId, decision: "view", remember: false });
      if (!r.check("(prod) 보기만 허용(remote_host_session_decide)", decided.ok, decided.ok ? "" : `${decided.code} ${decided.message}`)) return;
    } else {
      if (!r.check("메인 창에 승인 모달이 뜬다", !!(await waitApproval()))) return;
      await sleep(250);
      await shot(main, "03-approval-modal.png");
      const seen = await poll(() => approvalEvents(request.requestId), (e) => e.length >= 2, 40, 250);
      const [shownAt, armedAt] = seen;
      r.check(
        "승인 모달: 뜬 순간 포커스는 버튼이 아니라 창 자체에 있고, 두 [허용]은 눌리지 않으며 [거절]은 눌린다",
        shownAt?.active === "remote-approval" && shownAt.armed === "false" && shownAt.view === true && shownAt.control === true && shownAt.reject === false,
        J(shownAt),
      );
      r.check(
        "승인 모달: [보기만 허용]은 뜬 뒤 1.5초가 지나야 풀린다(이르게 풀리지 않는다)",
        armedAt?.armed === "true" && armedAt.view === false && armedAt.at - shownAt.at >= 1450 && armedAt.at - shownAt.at < 8000,
        armedAt ? `${Math.round(armedAt.at - shownAt.at)}ms 뒤 · view.disabled=${armedAt.view}` : "풀리지 않음",
      );
      // 풀린 뒤 글자 키가 닿으면(치던 타자) 다시 묶였다가 1.5초 뒤 풀린다
      await main.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "a", code: "KeyA", bubbles: true }))`);
      const rearmed = await poll(() => approvalEvents(request.requestId), (e) => e.length >= 4, 40, 250);
      r.check(
        "승인 모달: 풀린 뒤 글자 키가 닿으면 다시 묶이고, 1.5초 조용해야 다시 풀린다",
        rearmed[2]?.armed === "false" && rearmed[2].view === true && rearmed[3]?.armed === "true" && rearmed[3].at - rearmed[2].at >= 1400,
        J(rearmed.slice(2).map((e) => [e.armed, Math.round(e.at - shownAt.at)])),
      );
      // 승인 창이 떠 있는 동안: canvas 이벤트도, 커맨드를 직접 불러도 도우미에 닿지 않는다
      await viewer.eval(SEND_INPUT).catch(() => null);
      await callIn(viewer, "remote_viewer_input", { sessionId: await viewerSessionId(), events: [{ t: "key", code: "KeyB", down: true, repeat: false }] });
      await sleep(600);
      r.check("승인 모달이 떠 있는 동안 보낸 입력은 가짜 도우미의 기록에 없다(세션 줄조차 없다)", fakeSessions().length === 0, `세션 ${fakeSessions().length}개`);
      const control = await dom(main, '[data-gpv="remote-approval-control"]');
      r.check("승인 모달: 처음 제어를 허용하는 기기라 [제어 허용]은 아직 묶여 있다(10초)", control?.disabled === true && /\(\d+\)/.test(control.text), J(control?.text));
      if (!r.check("[보기만 허용]을 누르면 모달이 닫힌다", await decide("view"))) return;
    }
    const connected1 = await poll(viewerState, (s) => s === "connected", 80, 250);
    const permission1 = await dom(viewer, '[data-gpv="remote-viewer-permission"]');
    if (!r.check("뷰어 창이 connected 가 되고 권한은 '보기'다(제어를 요청했지만 호스트가 보기만 줬다)",
      connected1 === "connected" && permission1?.data.permission === "view", `${connected1} · ${J(permission1?.data)} · 끝 사유=${await endReason()}`)) return;
    // 보기 전용 세션에는 파일이 없다 — 버튼은 이유를 단 채 꺼져 있고, 버튼을 건너뛰어 커맨드를 직접 불러도 Rust 가 거절한다
    const filesViewOnly = await poll(() => dom(viewer, '[data-gpv="remote-viewer-files"]'), (v) => !!v, 20, 250);
    r.check(
      `${prod ? "(prod) " : ""}보기 전용 세션: 툴바 [파일] 버튼이 꺼져 있고 이유는 '보기 전용'이다`,
      filesViewOnly?.disabled === true && filesViewOnly.data.availability === "viewOnly",
      J(filesViewOnly && { disabled: filesViewOnly.disabled, ...filesViewOnly.data }),
    );
    const openFilesInView = await callIn(viewer, "remote_viewer_open_files", { sessionId: await viewerSessionId() });
    r.check(
      `${prod ? "(prod) " : ""}보기 전용 세션: 뷰어 창이 remote_viewer_open_files 를 직접 불러도 거절된다(PERMISSION_DENIED — 버튼만 끈 것이 아니다)`,
      openFilesInView.ok === false && openFilesInView.code === "PERMISSION_DENIED",
      openFilesInView.ok ? "통과!" : `${openFilesInView.code} ${openFilesInView.message}`,
    );
    const pic1 = await waitForPicture();
    r.check(
      `${prod ? "(prod · CSP 아래) " : ""}뷰어 canvas 에 시험 무늬가 그려진다 — 1280×720 비율이고 색이 여러 가지다(빈 canvas 는 0×0)`,
      showsTestPattern(pic1) && pic1.invisible === false,
      pictureDetail(pic1),
    );
    const moving1 = await pictureKeepsMoving();
    r.check(`${prod ? "(prod) " : ""}그 뒤로도 프레임이 계속 그려진다(1.2초 간격 세 번이 전부 다르다 — 첫 장에서 멎으면 같다)`, moving1.ok, J(moving1.hashes));
    // 새 앱끼리는 자체 화면 코덱(stc1)이 기본이다 — 장은 같은 출처 Worker 의 WASM 이 푼다. prod 는 릴리스 CSP 아래에서 그것이 되는지다
    // (메인 스레드 WASM 은 아래 대조처럼 거절된다). data-codec 은 마지막으로 **그린** 장의 코덱이다(1초 묶음 측정).
    const codec1 = await poll(canvasCodec, (c) => c === "stc1", 40, 250);
    r.check(
      `${prod ? "(prod · CSP 아래) " : ""}위 화면은 자체 화면 코덱(stc1)으로 그려졌다 — Worker 의 WASM 이 장을 풀었다(canvas data-codec)`,
      codec1 === "stc1",
      `data-codec=${J(codec1)}`,
    );
    // stc 화소는 WebGL 화가에게 디코더 캔버스의 바이트 순서(B G R x)로 가고 셰이더가 바로잡는다 — 빠뜨리면 빨강 · 파랑이 바뀐 채 그려진다
    const barOrder1 = await poll(() => viewer.eval(SAMPLE_BAR_ORDER).catch(() => null), (o) => o !== null, 20, 250);
    r.check(`${prod ? "(prod) " : ""}색 막대가 제 색 차례로 그려진다 — 흰 막대 오른쪽이 노랑(빨강 · 파랑이 바뀌면 청록)`, barOrder1 === "yellow", J(barOrder1));
    await shot(viewer, prod ? "04-viewer-test-pattern-prod.png" : "04-viewer-test-pattern.png");
    if (prod) {
      // 빈 모듈(매직+버전 8바이트) 컴파일 — CSP 가 막으면 CompileError. 72 와 같은 대조다.
      const wasm = await viewer.eval(`WebAssembly.compile(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0])).then(() => "compiled", (e) => "refused: " + e.message)`);
      r.check(
        "(prod 양성 대조) 뷰어 창에도 CSP 가 걸려 있다 — 메인 스레드 WASM 컴파일이 거절된다(그 창에서 위 영상이 디코드돼 그려졌다)",
        typeof wasm === "string" && wasm.startsWith("refused"),
        String(wasm).slice(0, 180),
      );
      // 결함 주입(remote-screen-fault.ts · Worker 의 주입 처리)은 DEV 분기 안이라 릴리스 번들에서 빠져야 한다 — 이 창이 실제로 받은 번들(진입 ·
      // 미리 읽기 · 화면 코덱 Worker)을 훑는다. 낱말은 tests/remote/check-remote-fault-not-shipped.mjs 의 FAULT_MARKERS 와 같다.
      const scan = await viewer.eval(`(async () => {
        const queue = [], seen = new Set();
        const add = (u) => { const url = new URL(u, location.href); if (url.origin === location.origin && !seen.has(url.href)) { seen.add(url.href); queue.push(url.href); } };
        for (const s of document.scripts) if (s.src) add(s.src);
        for (const l of document.querySelectorAll('link[rel="modulepreload"]')) add(l.href);
        const found = { markers: [], decoder: false, worker: false }, files = [];
        while (queue.length) {
          const url = queue.shift();
          const res = await fetch(url);
          if (!res.ok) { files.push(url + " " + res.status); continue; }
          const text = await res.text();
          files.push(url.slice(location.origin.length));
          for (const m of text.matchAll(/\\/assets\\/screen-codec\\.worker-[\\w-]+\\.js/g)) add(m[0]);
          for (const marker of ["gpv.remoteFault", "fault injection", "loadSimd"]) if (text.includes(marker)) found.markers.push(marker + " @ " + url.slice(location.origin.length));
          found.decoder ||= text.includes("no frame came out of the worker for");
          found.worker ||= text.includes("stc_decoder_open");
        }
        return { ...found, files };
      })()`).catch((e) => ({ error: e.message }));
      r.check(
        "(prod) 뷰어 창이 받은 번들(진입 · 미리 읽기 · 화면 코덱 Worker)에 결함 주입의 키 · 문구가 없다 — 디코더와 Worker 코드는 실렸다(엉뚱한 파일을 훑지 않았다)",
        !!scan && !scan.error && scan.markers.length === 0 && scan.decoder === true && scan.worker === true,
        J(scan).slice(0, 400),
      );
    }
    const path = await poll(() => dom(viewer, '[data-gpv="remote-viewer-path"]'), (v) => !!v?.data.path, 20, 250);
    r.check("툴바: 연결 경로(직접/중계)가 나온다", path?.data.path === "direct" || path?.data.path === "relayed", J(path?.data));

    // 보기 전용: canvas 이벤트로도, 커맨드를 직접 불러도 입력이 기록되지 않는다(뒤의 것은 호스트 net 이 버려야 한다)
    await viewer.eval(SEND_INPUT);
    const direct = await callIn(viewer, "remote_viewer_input", { sessionId: await viewerSessionId(), events: [{ t: "key", code: "KeyB", down: true, repeat: false }, { t: "move", x: 1, y: 1 }, { t: "hangulToggle" }, { t: "secureAttention" }] });
    const hangulInViewOnly = await dom(viewer, '[data-gpv="remote-viewer-hangul"]');
    const secureAttentionInViewOnly = await dom(viewer, '[data-gpv="remote-viewer-secure-attention"]');
    await sleep(1200);
    const view = lastSession();
    r.check(
      "[보기만 허용] 세션: 가짜 도우미의 기록에 세션은 있고(permission view) 입력은 한 줄도 없다(툴바 [한/영] · [Ctrl+Alt+Del] 도 없다) — canvas 이벤트로도, remote_viewer_input 을 직접 불러도",
      fakeSessions().length === 1 && view?.start.permission === "view" && view.start.label === PEER_NAME && inputsOf(view).length === 0 && !hangulInViewOnly && !secureAttentionInViewOnly,
      `세션 ${fakeSessions().length}개 · ${J(view?.start)} · 입력 ${inputsOf(view).length}줄 · 직접 호출=${direct.ok ? "ok" : direct.code} · [한/영] 버튼=${!!hangulInViewOnly} · [Ctrl+Alt+Del] 버튼=${!!secureAttentionInViewOnly}`,
    );

    await checkViewerWindowBoundary(prod ? "(prod) 뷰어 창 경계 " : "뷰어 창 경계 ");

    if (prod) {
      // [화면] 고르기 — 훅 없이(DOM · 앱 로그) stc1 이 아닌 단계를 프로필마다 하나씩 고르고 글자 우선으로 되돌린다: 같은 Worker · WASM 이 CSP 아래에서
      // 그것을 그리고, 되돌리면 stc1 이다(H.264 로 가지 않는다)
      const sizedProd = screenCodecRuns()[0]?.columns ?? 1;
      for (const profile of PROD_STEPS) await checkScreenProfilePick("(prod · CSP 아래) ", profile, sizedProd);
      await checkScreenProfilePick("(prod) ", "textFirst", sizedProd);
      // 보조 화면 창도 CSP 아래에서 stc1 로 그린다 — 창 종류는 같아도 페이지(?remoteView=1)가 달라 Worker · WASM 을 따로 띄운다
      await checkExtraViewWindow("(prod · CSP 아래) ", { screenProfiles: false });
      // 끊고 닫는다 — prod 블록은 여기까지다
      await click(viewer, '[data-gpv="remote-viewer-disconnect"]');
      r.check("(prod) [끊기] → 뷰어 창이 끊김 화면(stopped)", (await poll(endReason, (v) => v === "stopped", 40, 250)) === "stopped", String(await endReason()));
      // 파일 보내기 한 건 — 실제 번들의 뷰어 net · 호스트 net 이 파일 스트림을 나르는가(제어 세션이 있어야 한다)
      await click(viewer, '[data-gpv="remote-viewer-reconnect"]');
      const pendingP = await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && !!s.r.pendingApproval, 80, 250);
      const requestP = pendingP.ok ? pendingP.r.pendingApproval : null;
      const decidedP = requestP ? await callIn(main, "remote_host_session_decide", { requestId: requestP.requestId, decision: "control", remember: false }) : null;
      const controlP = await poll(() => dom(viewer, '[data-gpv="remote-viewer-permission"]'), (v) => v?.data.permission === "control", 80, 250);
      if (!r.check("(prod) 다시 접속 → 제어 허용(remote_host_session_decide) → 권한 '제어'", decidedP?.ok === true && controlP?.data.permission === "control",
        `${decidedP?.ok ? "" : decidedP?.message ?? "승인 요청 없음"} · ${await viewerState()} · 끝 사유=${await endReason()}`)) return;
      const filesP = await poll(() => dom(viewer, '[data-gpv="remote-viewer-files"]'), (v) => !!v && !v.disabled, 20, 250);
      r.check("(prod) 제어 세션: 툴바 [파일] 버튼이 켜져 있다", filesP?.disabled === false && filesP.data.availability === "ready", J(filesP?.data));
      const sessionP = await viewerSessionId();
      const openedP = await callIn(viewer, "remote_viewer_open_files", { sessionId: sessionP });
      const docP = openedP.ok ? await connectDocWindowProd({ port }) : null;
      fileWindow = docP?.cdp ?? null;
      if (r.check("(prod) remote_viewer_open_files → 파일 창(문서 창)이 뜨고 CDP 로 붙는다", !!fileWindow, openedP.ok ? J(docP?.label) : `${openedP.code} ${openedP.message}`)) {
        await checkFileRoundTrip("(prod) ", sessionP, { withDownload: false });
      }
      await click(viewer, '[data-gpv="remote-viewer-disconnect"]');
      return;
    }

    // ── 뷰어 창 밖에서의 connect — 메인 창이 부르면 그 창 몫의 Channel 큐를 통째로 버리게 된다 ──
    const liveSessionId = await viewerSessionId();
    const wrongWindow = await main.eval(`(async () => { const T = window.__TAURI_INTERNALS__;
      try { await T.invoke("remote_viewer_connect", { sessionId: ${J(liveSessionId)}, onMessage: "__CHANNEL__:" + T.transformCallback(() => {}) }); return { ok: true }; }
      catch (e) { return { ok: false, code: e && e.code, message: e && e.message }; } })()`);
    r.check("메인 창에서 remote_viewer_connect 를 부르면 거절된다(PERMISSION_DENIED) — 접속은 원격 창에서만 시작한다",
      wrongWindow.ok === false && wrongWindow.code === "PERMISSION_DENIED", J(wrongWindow));
    // 세션 id 를 받는 커맨드는 그 탭의 주인 창만 다룬다 — 다른 창(여기서는 메인)이 남의 탭에 입력 · 끊기를 넣지 못한다
    const notOwner = [];
    for (const [cmd, args] of [
      ["remote_viewer_input", { sessionId: liveSessionId, events: [{ t: "key", code: "KeyC", down: true, repeat: false }] }],
      ["remote_viewer_disconnect", { sessionId: liveSessionId }],
      ["remote_viewer_close_tab", { sessionId: liveSessionId }],
      ["remote_viewer_move_tab_to_new_window", { sessionId: liveSessionId }],
    ]) notOwner.push([cmd, await callIn(main, cmd, args)]);
    r.check("다른 창이 그 탭의 세션 id 로 입력 · 끊기 · 닫기 · 옮기기를 부르면 거절된다(PERMISSION_DENIED)",
      Number.isInteger(liveSessionId) && notOwner.every(([, res]) => res.ok === false && res.code === "PERMISSION_DENIED"),
      `세션 #${liveSessionId} · ` + J(notOwner.map(([cmd, res]) => `${cmd}:${res.ok ? "통과!" : res.code}`)));
    r.check("그 호출들이 지금 접속을 끊지 않았다", (await viewerState()) === "connected", String(await viewerState()));

    // ════ (d) 남의 Channel 데이터 — 뷰어 창과 인앱 브라우저의 외부 페이지가 메인 창의 터미널 출력을 꺼내 가지 못한다 ════
    {
      mkdirSync(scratch, { recursive: true });
      const big = join(scratch, "big.txt");
      const second = join(scratch, "second.txt");
      writeFileSync(big, `${"Z".repeat(4000)}\n`);
      writeFileSync(second, "GPV74-SECOND-CHUNK-OK\n");
      await new Promise((res) => server.listen(0, "127.0.0.1", res));
      const outsideUrl = `http://127.0.0.1:${server.address().port}/`;
      const opened = await main.eval(`window.__TAURI_INTERNALS__.invoke("browser_open", { browserId: ${J(BROWSER_ID)}, url: ${J(outsideUrl)}, bounds: { x: 200, y: 200, width: 320, height: 200 } }).then(() => true, (e) => (e && e.message) || String(e))`);
      const hello = await poll(async () => probe.hello, (v) => !!v, 60, 250);
      r.check("인앱 브라우저에 외부(로컬 테스트) 페이지가 뜬다", opened === true && !!hello, `browser_open=${opened} · ${J(hello)}`);
      const outsideCanInvoke = hello?.invoke === "function";
      r.info(`인앱 브라우저의 외부 페이지: window.__TAURI_INTERNALS__=${hello?.internals} · invoke=${hello?.invoke} · origin=${hello?.origin}`);

      // 프로브 터미널(화면에 뜨지 않는다 — 프런트 스토어에 등록하지 않는다)
      await main.eval(`(() => { const T = window.__TAURI_INTERNALS__; const p = (window.__gpv74Term = { text: "", bytes: 0 });
        const dec = new TextDecoder();
        p.ref = "__CHANNEL__:" + T.transformCallback((raw) => { const m = raw && raw.message; if (m == null) return;
          const a = m instanceof ArrayBuffer ? new Uint8Array(m) : Uint8Array.from(m); p.bytes += a.length; p.text += dec.decode(a, { stream: true }); });
        return true; })()`);
      const term = await callIn(main, "term_open", { termId: TERM_ID, projectId: fix.projectId, cols: 120, rows: 40, onData: await main.eval("window.__gpv74Term.ref") });
      // 셸이 **글자를 찍을 때까지**(프롬프트) — ConPTY 가 먼저 보내는 제어 시퀀스 23바이트만 온 상태에서 명령을 쓰면 아직 안 뜬
      // 셸이 삼킬 수 있다(06 과 같은 판정. 원시 채널은 첫 출력이 3~4초 늦다).
      const glyphs = () =>
        main.eval(String.raw`window.__gpv74Term.text.replace(/\x1b\][\s\S]*?(?:\x07|\x1b\\)/g, "").replace(/\x1b\[[0-9;?]*[ -\/]*[@-~]/g, "").replace(/\s/g, "").length`);
      const prompt = await poll(glyphs, (n) => n > 0, 100, 250);
      await sleep(500);
      // 영상을 잠깐 멈춘다 — 큰 Channel 메시지의 순번은 전 창 공용이라, 흐르는 중이면 아래에서 두드리는 번호에 뷰어 창 **자신의**
      // 프레임이 섞인다(자기 것은 꺼내지는 게 맞고, 꺼내면 그 Channel 이 그 순번에서 멎는다).
      await click(viewer, '[data-gpv="remote-viewer-pause"]');
      let still = null;
      for (let i = 0, same = 0; i < 40 && same < 3; i++) {
        await sleep(300);
        const h = (await viewer.eval(SAMPLE_CANVAS).catch(() => null))?.hash ?? null;
        same = h !== null && h === still ? same + 1 : 0;
        still = h;
      }
      if (r.check("메인 창에 프로브 터미널이 뜬다(셸 프롬프트까지)", term.ok && prompt > 0, term.ok ? `글자 ${prompt}자` : `${term.code} ${term.message}`)) {
        await main.eval(HOLD_CHANNEL_FETCH);
        try {
          await callIn(main, "term_write", { termId: TERM_ID, data: `cat '${big}'\r` });
          const heldIds = await poll(() => main.eval("window.__gpv74Held.ids"), (ids) => ids.length > 0, 60, 250);
          await sleep(300);
          const ids = await main.eval("window.__gpv74Held.ids");
          if (r.check("메인 창의 큰 터미널 출력(4,000자)이 Channel 큐에 머문다(메인 창의 fetch 를 붙잡았다)", heldIds.length > 0, `붙잡은 id ${J(ids)}`)) {
            // 순번은 전 창 공용이다 — 붙잡은 id 와 그 앞뒤 50개를 전부 두드린다
            const around = [...new Set(ids.flatMap((id) => Array.from({ length: 101 }, (_, k) => id - 50 + k)).filter((n) => n >= 0))];
            const fromViewer = await viewer.eval(`Promise.all(${J(around)}.map((id) =>
              window.__TAURI_INTERNALS__.invoke("plugin:__TAURI_CHANNEL__|fetch", null, { headers: { "Tauri-Channel-Id": String(id) } }).then(
                (v) => ({ id, ok: true, bytes: v && v.byteLength !== undefined ? v.byteLength : null }),
                (e) => ({ id, ok: false, err: typeof e === "string" ? e : JSON.stringify(e) }))))`);
            const tookV = fromViewer.filter((x) => x.ok);
            r.check(
              `뷰어 창이 남의 Channel 데이터를 꺼내지 못한다 — id ${around.length}개(메인 창의 것 ${ids.length}개와 그 앞뒤 50개)를 두드려 전부 'data not found'`,
              fromViewer.length === around.length && tookV.length === 0 && fromViewer.every((x) => x.err === "data not found"),
              tookV.length ? `꺼내 감: ${J(tookV)}` : `거절 ${fromViewer.length}건 · 사유 ${J([...new Set(fromViewer.map((x) => x.err))])}`,
            );
            if (outsideCanInvoke) {
              probe.results.length = 0;
              giveProbeJob({ ids: around });
              const fromOutside = (await poll(async () => probe.results[0], (v) => !!v, 60, 250)) ?? [];
              const tookO = fromOutside.filter((x) => x.ok);
              r.check(
                `인앱 브라우저의 외부 페이지도 꺼내지 못한다 — 같은 id ${around.length}개가 전부 거절된다`,
                fromOutside.length === around.length && tookO.length === 0,
                tookO.length ? `꺼내 감: ${J(tookO)}` : `거절 ${fromOutside.length}건 · 사유 ${J([...new Set(fromOutside.map((x) => x.err))]).slice(0, 200)}`,
              );
              // 같은 페이지가 앱 커맨드를 부르면 ACL 에서 끝난다 — 위의 'data not found' 는 ACL 을 지나 **처리기가** 한 답이다
              // (Tauri 는 Channel fetch 를 ACL 검사에서 뺀다). 처리기가 주인을 보지 않던 때에는 그 자리에서 데이터가 나갔다.
              probe.results.length = 0;
              giveProbeJob({ cmd: "get_settings" });
              const acl = ((await poll(async () => probe.results[0], (v) => !!v, 40, 250)) ?? [])[0];
              r.check(
                "대조: 그 외부 페이지가 앱 커맨드(get_settings)를 부르면 ACL 이 거절한다 — Channel fetch 만 ACL 을 지나 처리기까지 닿는다",
                !!acl && acl.ok === false && acl.err !== "data not found" && !/timeout/.test(acl.err) && fromOutside.every((x) => x.err === "data not found"),
                J(acl).slice(0, 220),
              );
            } else {
              r.skip("인앱 브라우저의 외부 페이지도 꺼내지 못한다", `그 페이지에서 invoke 를 부를 수 없다(internals=${hello?.internals}) — 이 변형은 닿지 않는다`);
            }
          }
        } finally {
          await main.eval(RELEASE_CHANNEL_FETCH);
        }
        const zs = () => main.eval(`(window.__gpv74Term.text.match(/Z{20,}/g) || []).join("").length`);
        const got = await poll(zs, (n) => n >= 4000, 60, 250);
        r.check("붙잡은 fetch 를 풀면 메인 창의 터미널이 그 출력을 **빠짐없이** 받는다(Z 4,000자 — 남이 꺼내 갔으면 영영 오지 않는다)", got === 4000, `Z ${got}자`);
        await callIn(main, "term_write", { termId: TERM_ID, data: `cat '${second}'\r` });
        const next = await poll(() => main.eval(`window.__gpv74Term.text.includes("GPV74-SECOND-CHUNK-OK")`), (v) => v === true, 60, 250);
        r.check("이어서 낸 출력도 도착한다(그 Channel 이 멎지 않았다)", next === true);
      }
      await callIn(main, "term_close", { termId: TERM_ID });
      giveProbeJob({ done: true });
      await callIn(main, "browser_close", { browserId: BROWSER_ID });
      // 다시 보기 → 호스트가 새 캡쳐 run 을 시작한다(재시작은 1초에 한 번이라 최대 2초 뒤)
      await click(viewer, '[data-gpv="remote-viewer-pause"]');
      await poll(() => viewer.eval(SAMPLE_CANVAS).catch(() => null), (s) => !!s && s.hash !== still, 60, 250);
      const resumed = await pictureKeepsMoving();
      r.check("일시정지 → 다시 보기 뒤 영상이 이어진다(뷰어 창의 Channel 은 두드린 뒤에도 자기 것을 받는다)", resumed.ok, J(resumed.hashes));
    }

    // ── 뷰어 쪽 [끊기] ──
    const firstConnect = lastConnect();
    r.check("[끊기]가 눌린다", await click(viewer, '[data-gpv="remote-viewer-disconnect"]'));
    r.check("[끊기] → 뷰어 창은 끊김 화면(stopped)", (await poll(endReason, (v) => v === "stopped", 40, 250)) === "stopped", String(await endReason()));
    const ended1 = await poll(async () => lastSession(), (s) => s?.lines.at(-1)?.marker === "sessionEnd", 40, 250);
    r.check(
      "[끊기] → 호스트도 끝난다: 기록 파일 끝이 releaseAll · sessionEnd(viewerLeft) 이고 호스트 상태의 세션이 비었다",
      ended1?.lines.at(-2)?.marker === "releaseAll" && ended1.lines.at(-1).reason === "viewerLeft" &&
        (await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && s.r.session === null, 20, 250)).r?.session === null,
      J(ended1?.lines.slice(-2)),
    );
    const book1 = await poll(async () => viewerConnects().get(firstConnect?.seq), (c) => c?.finished !== undefined, 40, 250);
    r.check(
      "접속이 끝날 때의 장부: 창이 '끝냈다'고 돌려준 바이트가 보낸 것의 대부분이다(영상이 디코드돼 그려졌다)",
      book1?.sent > 100_000 && book1.finished > book1.sent * 0.8 && book1.finished <= book1.sent,
      J(book1),
    );

    // ════ 화면 코덱 실패 사다리 — 보기 전용 접속 둘(뷰어 주입 · 호스트 주입). 제어 세션 ②의 "처음 제어 허용" 앞에 둔다 ════
    await checkViewerStallRecovers();
    if (faultFile) await checkHostFaultLadder(screenCodecRuns()[0]?.columns ?? 1);
    else r.skip("호스트 결함 주입(장 손상 · 자식 죽음 · 사다리 끝)", "드라이버가 주입 파일(GPV_E2E_REMOTE_FAULT_FILE)을 주지 않았다 — tests/e2e/shard.mjs 로 돌려라");

    // ════ 접속 ② — [제어 허용](처음이라 10초) ════
    await watchApproval();
    r.check("끊김 화면의 [다시 접속]이 눌린다", await click(viewer, '[data-gpv="remote-viewer-reconnect"]'));
    const modal2 = await waitApproval();
    if (!r.check("다시 접속하면 승인부터 다시다(모달이 다시 뜬다)", !!modal2 && modal2.data.requestId !== request.requestId, J(modal2?.data))) return;
    if (!r.check("[제어 허용]을 누르면 모달이 닫힌다", await decide("control", 120))) return;
    const events2 = await approvalEvents(modal2.data.requestId);
    const controlFreed = events2.find((e) => e.control === false);
    r.check(
      "처음 제어를 허용하는 기기의 [제어 허용]은 모달이 뜬 뒤 10초가 지나야 풀린다",
      !!controlFreed && controlFreed.at - events2[0].at >= 9500,
      controlFreed ? `${Math.round(controlFreed.at - events2[0].at)}ms 뒤` : J(events2.map((e) => [e.armed, e.control])),
    );
    const permission2 = await poll(() => dom(viewer, '[data-gpv="remote-viewer-permission"]'), (v) => !!v, 80, 250);
    if (!r.check("뷰어 창이 connected · 권한 '제어'", permission2?.data.permission === "control", `${await viewerState()} · ${J(permission2?.data)} · 끝 사유=${await endReason()}`)) return;
    const pic2 = await waitForPicture();
    r.check("제어 세션에서도 영상이 그려진다", showsTestPattern(pic2), pictureDetail(pic2));

    // 세션 중에 PID 를 적어 둔다 — 정리는 이 값으로 잰다
    const connect2 = lastConnect();
    const hostPids = (() => {
      try {
        return JSON.parse(readFileSync(hostPidFile, "utf8")).processes.map((p) => p.pid);
      } catch {
        return [];
      }
    })();
    const sessionPids = { viewerNet: connect2?.pid, agent: hostPids[1], capture: capturePids().at(-1) };
    const hostNetPid = hostPids[0];
    r.check(
      "세션 중: 뷰어 net · 도우미 · 캡쳐 자식 · 호스트 net 의 PID 를 읽었고 넷 다 살아 있다",
      [sessionPids.viewerNet, sessionPids.agent, sessionPids.capture, hostNetPid].every((p) => Number.isInteger(p) && pidAlive(p)),
      J({ ...sessionPids, hostNet: hostNetPid }),
    );

    // 키 · 마우스 · 휠 → 가짜 도우미의 기록
    await viewer.eval(SEND_INPUT);
    const typed = await poll(async () => inputsOf(lastSession()), (l) => l.length >= EXPECTED_INPUT.length, 40, 250);
    r.check(
      "제어 세션: canvas 의 마우스 · 키 · 휠이 가짜 도우미의 기록에 code · 좌표(영상의 25%·50% → 16384·32768 …) · 순서 그대로 적힌다",
      lastSession()?.start.permission === "control" && sameInput(typed, EXPECTED_INPUT),
      J(typed).slice(0, 420),
    );

    // 툴바 수치(fps · 전송량 · 화질 단)는 접힌 채 시작하고 경로 표시를 누르면 펼쳐진다 — 늘 펼쳐 두면 탭 줄이 가득 찬다(2026-12-11)
    const statsShown = () => viewer.eval(`!!document.querySelector('[data-gpv="remote-viewer-video-stats"]')`);
    const statsBefore = await statsShown();
    await shot(viewer, "06-viewer-control-toolbar.png");
    await click(viewer, '[data-gpv="remote-viewer-path"]');
    const statsOpened = await poll(statsShown, (v) => v === true, 20, 250);
    await shot(viewer, "07-viewer-control-toolbar-stats.png");
    await click(viewer, '[data-gpv="remote-viewer-path"]');
    const statsClosed = await poll(statsShown, (v) => v === false, 20, 250);
    r.check(
      "툴바 수치는 접힌 채 시작하고, 경로 표시를 누르면 펼쳐지고 다시 누르면 접힌다",
      statsBefore === false && statsOpened === true && statsClosed === false,
      `처음=${statsBefore} · 누른 뒤=${statsOpened} · 다시 누른 뒤=${statsClosed}`,
    );

    // [새로 고침]은 stc1 일 때만 있다 — 누르면 초기화 장을 받고 영상은 그대로 이어진다.
    const refreshShown = await poll(() => dom(viewer, '[data-gpv="remote-viewer-screen-refresh"]'), (v) => !!v, 20, 250);
    const refreshClicked = await click(viewer, '[data-gpv="remote-viewer-screen-refresh"]');
    const afterRefresh = await pictureKeepsMoving();
    r.check(
      "stc1 세션: 툴바 [새로 고침]이 있고, 누른 뒤에도 영상이 stc1 로 이어진다",
      !!refreshShown && refreshClicked && afterRefresh.ok && (await canvasCodec()) === "stc1",
      `버튼=${!!refreshShown} · 눌림=${refreshClicked} · ${J(afterRefresh.hashes)} · data-codec=${J(await canvasCodec())}`,
    );
    // [화면] 고르기 — 처음은 글자 우선이고 원래 크기다. 단계를 고르면 같은 세션의 캡쳐가 그 단계의 인자로 다시 뜨고(호스트가 캡쳐를 다시
    // 띄운다), 주 화면은 그 단계의 자체 화면 코덱(stc1 · stc2 · stc3)이다. 접속은 끊기지 않는다.
    const profileStart = await poll(() => dom(viewer, PROFILE_SEL), (v) => !!v, 20, 250);
    const sizeStart = await poll(() => canvasVideoSize(), (v) => !!v, 20, 250);
    const sized = screenCodecRuns()[0]?.columns ?? null;
    r.check(
      "[화면] 고르기가 있고 처음은 글자 우선이다 — 원래 크기의 stc1 · 상자 강조색 없음 · H.264 안전망 꺼짐",
      profileStart?.value === "textFirst" && profileStart.data.h264Fallback === "false" && sizeStart === `${FAKE_W}x${FAKE_H}` && (await canvasCodec()) === "stc1" && (await profileAccented()) === false && sized !== null,
      `${J(profileStart && { value: profileStart.value, ...profileStart.data })} · data-video-size=${J(sizeStart)} · 첫 실행 ${J(screenCodecRuns()[0])}`,
    );
    // stc1 이 아닌 단계로 시작해 글자 우선으로 끝난다 — 단계마다 주 화면이 그 단계의 코덱으로 그려진다
    const notStc1 = [...STC2_STEPS, ...STC3_STEPS];
    const profileOrder = [...notStc1, ...["videoSmooth", "videoSharp", "slowLink"].filter((p) => !notStc1.includes(p)), "textFirst"];
    for (const profile of profileOrder) await checkScreenProfilePick("", profile, sized ?? 1);
    const refreshInVideo = await poll(() => dom(viewer, '[data-gpv="remote-viewer-screen-refresh"]'), (v) => !!v, 20, 250);
    r.check("동영상 단계를 지나도 [새로 고침]은 남는다(네 단계 모두 자체 화면 코덱 실행이다)", !!refreshInVideo, `[새로 고침]=${!!refreshInVideo}`);

    // H.264 안전망 — 화면 코덱이 거듭 실패했을 때 창이 보내는 커맨드를 직접 부른다(고르기에는 H.264 자리가 없다). 단계를 다시 고르면 stc1 로 돌아온다.
    const fallbackSent = await callIn(viewer, "remote_viewer_screen_profile", { sessionId: await viewerSessionId(), profile: "textFirst", h264Fallback: true });
    if (FAKE_HOST_HAS_H264) {
      const codecH264 = await poll(canvasCodec, (c) => c === "H.264", 80, 250);
      const movingH264 = await pictureKeepsMoving();
      const refreshInH264 = await poll(() => dom(viewer, '[data-gpv="remote-viewer-screen-refresh"]'), (v) => !v, 20, 250);
      r.check(
        "H.264 안전망(remote_viewer_screen_profile h264Fallback) → 같은 세션이 H.264 로 그려지고 영상이 이어진다 · [새로 고침]은 사라진다",
        fallbackSent.ok && codecH264 === "H.264" && movingH264.ok && !refreshInH264,
        `${fallbackSent.ok ? "ok" : fallbackSent.message} · data-codec=${J(codecH264)} · ${J(movingH264.hashes)} · [새로 고침]=${!!refreshInH264}`,
      );
    } else {
      // H.264 인코더가 없는 호스트 — 자체 화면 코덱이 마지막 후보로 화면을 잇는다
      const movingTail = await pictureKeepsMoving();
      r.check(
        "H.264 안전망(H.264 인코더가 없는 호스트) → 자체 화면 코덱이 화면을 잇고 접속은 그대로다",
        fallbackSent.ok && movingTail.ok && (await canvasCodec()) === "stc1" && (await viewerState()) === "connected",
        `${fallbackSent.ok ? "ok" : fallbackSent.message} · data-codec=${J(await canvasCodec())} · ${J(movingTail.hashes)} · ${await viewerState()}`,
      );
    }
    await checkScreenProfilePick("H.264 안전망 뒤 ", "videoSmooth", sized ?? 1);
    await checkScreenProfilePick("", "textFirst", sized ?? 1);
    r.check("[화면] 단계를 오가도 접속은 그대로다", (await viewerState()) === "connected", String(await viewerState()));
    await checkExtraViewWindow("", { screenProfiles: true });
    // 모드를 바꿀 때마다 캡쳐 자식이 새로 뜬다 — 세션 뒤 정리 판정은 지금 살아 있는 자식으로 한다(앞 자식 · 보조 화면 자식은 이미 끝났다).
    sessionPids.capture = capturePids().filter(captureChildAlive).at(-1) ?? capturePids().at(-1);

    // 툴바 [한/영] — 키 위치가 아니라 hangulToggle 하나로 간다. 누를 때 포커스를 가져가면 canvas blur 가 키를 떼고 타자가 끊긴다.
    const hangulMouseDownKeepsFocus = await viewer.eval(`(() => { const b = document.querySelector('[data-gpv="remote-viewer-hangul"]'); if (!b) return null;
      const ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true }); b.dispatchEvent(ev); return ev.defaultPrevented; })()`);
    const hangulClicked = await click(viewer, '[data-gpv="remote-viewer-hangul"]');
    const toggled = await poll(async () => inputsOf(lastSession()), (l) => l.length > EXPECTED_INPUT.length, 40, 250);
    r.check(
      "툴바 [한/영]: 누르면 가짜 도우미의 기록에 hangulToggle 하나가 붙고, 누르는 동안 canvas 의 포커스를 가져가지 않는다",
      hangulClicked && hangulMouseDownKeepsFocus === true && toggled.length === EXPECTED_INPUT.length + 1 && toggled.at(-1)?.t === "hangulToggle",
      `버튼=${hangulClicked} · mousedown 기본 동작 막음=${hangulMouseDownKeepsFocus} · 마지막 ${J(toggled.slice(EXPECTED_INPUT.length))}`,
    );

    // 툴바 [Ctrl+Alt+Del] — 이 PC(Windows)가 호스트라 보인다. 키 셋이 아니라 secureAttention 하나로 간다(SAS 는 호스트의 권한 입력 중계가 낸다).
    const sasMouseDownKeepsFocus = await viewer.eval(`(() => { const b = document.querySelector('[data-gpv="remote-viewer-secure-attention"]'); if (!b) return null;
      const ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true }); b.dispatchEvent(ev); return ev.defaultPrevented; })()`);
    const sasClicked = await click(viewer, '[data-gpv="remote-viewer-secure-attention"]');
    const attention = await poll(async () => inputsOf(lastSession()), (l) => l.length > EXPECTED_INPUT.length + 1, 40, 250);
    r.check(
      "툴바 [Ctrl+Alt+Del]: Windows 호스트면 보이고, 누르면 가짜 도우미의 기록에 secureAttention 하나가 붙고, 누르는 동안 canvas 의 포커스를 가져가지 않는다",
      sasClicked && sasMouseDownKeepsFocus === true && attention.length === EXPECTED_INPUT.length + 2 && attention.at(-1)?.t === "secureAttention",
      `버튼=${sasClicked} · mousedown 기본 동작 막음=${sasMouseDownKeepsFocus} · 마지막 ${J(attention.slice(EXPECTED_INPUT.length))}`,
    );

    // ════ 파일 — 제어 세션의 툴바 [파일] → 별도 문서 창 → 나열 · 보내기 · 받기(디스크로) ════
    let fileWindowLabel = null;
    {
      const filesBtn = await poll(() => dom(viewer, '[data-gpv="remote-viewer-files"]'), (v) => !!v && !v.disabled, 20, 250);
      r.check("제어 세션: 툴바 [파일] 버튼이 켜져 있다(availability=ready)", filesBtn?.disabled === false && filesBtn.data.availability === "ready", J(filesBtn?.data));
      // 탭 우클릭 메뉴에도 [파일] — 같은 권한 판정이라 제어 세션에선 켜져 있다. 메뉴는 Esc 로 닫는다.
      await viewer.eval(`(() => { const t = document.querySelector('[data-gpv="remote-viewer-tab"]'); const r = t.getBoundingClientRect();
        t.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: r.left + 10, clientY: r.bottom })); })()`).catch(() => null);
      const menuFiles = await poll(() => dom(viewer, '[data-gpv="remote-viewer-tab-menu-openFiles"]'), (v) => !!v, 20, 250);
      r.check("제어 세션: 탭 우클릭 메뉴에 [파일] 항목이 켜져 있다", menuFiles?.disabled === false, J(menuFiles));
      await viewer.eval(`window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))`).catch(() => null);
      const sessionId = await viewerSessionId();
      const before = await docWindowsBefore(main);
      const clicked = await click(viewer, '[data-gpv="remote-viewer-files"]');
      const opened = clicked ? await newDocWindow(main, before) : null;
      fileWindowLabel = opened?.label ?? null;
      fileWindow = opened ? await connectLabel(opened.label, { port }).catch(() => null) : null;
      if (r.check("[파일]을 누르면 파일 창(문서 창)이 뜨고 CDP 로 붙는다", !!fileWindow, `눌림=${clicked} · ${J(opened)}`)) {
        await shot(fileWindow, "05-file-window.png");
        await checkFileRoundTrip("", sessionId, { withDownload: true });
      }
    }

    // 세션 중 호스트에서 기기 추가 — 권한을 올리는 변경이라 거부된다
    const addWhileSession = await callIn(main, "remote_host_peer_add", { viewerId: myViewerId, name: "gpv74-during-session", allowControl: true });
    const peersAfter = await callIn(main, "remote_host_peers");
    r.check(
      "세션 중 호스트에서 [기기 추가] → 거부(BUSY)되고 목록은 그대로다",
      addWhileSession.ok === false && addWhileSession.code === "BUSY" && peersAfter.ok && peersAfter.r.length === 1 && peersAfter.r[0].name === PEER_NAME,
      `${addWhileSession.ok ? "통과!" : `${addWhileSession.code} ${addWhileSession.message}`} · 기기 ${peersAfter.r?.map((p) => p.name)}`,
    );
    const dot = await poll(() => dom(main, '[data-gpv="remote-button-session"]'), (v) => !!v, 20, 250);
    r.check("메인 창 타이틀바의 원격 버튼에 '접속 중' 점이 붙는다", !!dot);

    // ════ 뷰어 창을 닫고 곧바로 다시 연다 — 옛 접속의 정리가 새 접속의 프레임을 지우면 영상이 조용히 멎는다 ════
    const sessionsBefore = fakeSessions().length;
    const closedAt = Date.now();
    await viewer.eval(`void window.__TAURI_INTERNALS__.invoke("remote_viewer_close_window", {})`).catch(() => {});
    viewer.close();
    viewer = null;
    r.check("뷰어 창이 닫힌다", (await poll(viewerWindowGone, (v) => v === true, 40, 100)) === true);
    if (fileWindowLabel) {
      fileWindow?.close();
      fileWindow = null;
      const fileWindowGone = await poll(async () => !(await docWindowsBefore(main)).visible.includes(fileWindowLabel), (v) => v === true, 40, 250);
      r.check("뷰어 창을 닫으면(그 탭이 끝나면) 그 탭의 파일 창도 닫힌다", fileWindowGone === true, `파일 창 ${fileWindowLabel}`);
    }
    await watchApproval();
    const reopened = await callIn(main, "open_remote_viewer_window", { origin: await main.eval("location.origin"), hostId, want: "control" });
    const reopenMs = Date.now() - closedAt;
    r.info(`닫고 ${reopenMs}ms 뒤 다시 열었다(옛 뷰어 net 의 종료 유예 2초 안이어야 순서 가드를 지난다)`);
    if (!r.check("닫은 직후 같은 PC 로 다시 연다", reopened.ok && !!(await attachViewer()), reopened.ok ? "" : `${reopened.code} ${reopened.message}`)) return;
    const gone = await poll(async () => Object.entries(sessionPids).filter(([, p]) => pidAlive(p)).map(([n]) => n), (alive) => alive.length === 0, 60, 250);
    r.check(
      "뷰어 창을 닫으면 세션 중에 적어 둔 PID(뷰어 net · 도우미 · 캡쳐 자식)가 15초 안에 전부 사라진다 — 호스트 net 은 남아 다음 접속을 받는다",
      gone.length === 0 && pidAlive(hostNetPid),
      gone.length ? `아직 살아 있음: ${gone.join(", ")}` : `${((Date.now() - closedAt) / 1000).toFixed(1)}s 안 · 호스트 net ${pidAlive(hostNetPid) ? "생존" : "사라짐!"}`,
    );
    const closedSession = fakeSessions()[sessionsBefore - 1];
    const released = closedSession?.lines.find((l) => l.marker === "releaseAll" && l.released?.length);
    r.check(
      "닫힌 세션의 기록 끝: 떼지 않고 둔 ShiftLeft 를 호스트가 뗐고(releaseAll) sessionEnd 로 끝났다",
      released?.released.some((e) => e.code === "ShiftLeft" && e.down === false) && closedSession.lines.at(-1)?.marker === "sessionEnd",
      J(closedSession?.lines.slice(-2)).slice(0, 300),
    );
    const pending3 = await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && !!s.r.pendingApproval, 150, 100);
    const request3 = pending3.ok ? pending3.r.pendingApproval : null;
    if (!r.check("다시 연 창의 접속도 승인부터다 — 제어를 허용한 적 있는 기기라 이번에는 10초 묶음이 없다",
      request3?.want === "control" && request3.firstControlApproval === false, J(request3 && { want: request3.want, first: request3.firstControlApproval }))) return;
    // 승인은 커맨드로 곧바로 한다 — 화면의 1.5초를 기다리면 옛 접속의 정리(뷰어 net 종료를 최대 2초 기다린다)가 늘 먼저 끝나,
    // "옛 정리가 새 접속의 프레임을 지운다"가 일어날 틈이 아예 없어진다.
    const decided3 = await callIn(main, "remote_host_session_decide", { requestId: request3.requestId, decision: "control", remember: false });
    const permission3 = await poll(() => dom(viewer, '[data-gpv="remote-viewer-permission"]'), (v) => !!v, 80, 250);
    r.check("곧바로 제어를 허용하면 다시 연 창이 connected · 권한 '제어'", decided3.ok && permission3?.data.permission === "control", `${decided3.ok ? "" : decided3.message} ${await viewerState()} · 끝 사유=${await endReason()}`);
    const pic3 = await waitForPicture();
    {
      const log = appLog();
      const oldEnded = log.search(new RegExp(`\\(connect #${connect2?.seq}[,)][^\\n]*sent to the window`));
      const newConnected = log.indexOf(`connected (connect #${lastConnect()?.seq},`);
      r.info(`옛 접속(#${connect2?.seq})의 정리 줄은 새 접속(#${lastConnect()?.seq})의 connected 줄보다 ${oldEnded < 0 ? "아직 없다" : oldEnded < newConnected ? "먼저다" : "나중이다"} · 닫은 뒤 첫 그림까지 ${Date.now() - closedAt}ms`);
    }
    const moving3 = await pictureKeepsMoving();
    r.check(
      "다시 연 창에 영상이 그려지고 **계속** 그려진다(옛 접속의 정리가 새 접속의 큐를 지웠다면 첫 큰 프레임에서 멎는다)",
      showsTestPattern(pic3) && moving3.ok,
      `${pictureDetail(pic3)} · ${J(moving3.hashes)}`,
    );

    // 끊기기 전에 이 접속의 파일 창을 다시 열어 둔다 — 아래에서 "끊긴 접속의 전송은 재접속을 기다린다"를 그 창으로 잰다
    {
      const before = await docWindowsBefore(main);
      const reopenedFiles = (await click(viewer, '[data-gpv="remote-viewer-files"]')) ? await newDocWindow(main, before) : null;
      fileWindow = reopenedFiles ? await connectLabel(reopenedFiles.label, { port }).catch(() => null) : null;
      const remote = { kind: "remoteDesktop", sessionId: await viewerSessionId() };
      // 그 창의 fm_remote_open 이 끝나야 스토어에 연결이 선다
      if (fileWindow && !(await poll(() => fmIn(fileWindow, prod, remote, "list", { path: makeFileDirs().host }), (v) => v.ok, 60, 250)).ok) fileWindow = null;
    }

    // ── 호스트 쪽 [끊기](패널) ──
    await click(main, '[data-gpv="remote-button"]');
    const stopBtn = await poll(() => dom(main, '[data-gpv="remote-session-stop"]'), (v) => !!v, 40, 250);
    r.check("패널에 들어와 있는 접속과 [끊기]가 나온다", !!stopBtn && !!(await dom(main, '[data-gpv="remote-host-session"]')));
    await click(main, '[data-gpv="remote-session-stop"]');
    r.check("호스트가 끊으면 뷰어 창에 사유가 나온다(bye:hostStopped)", (await poll(endReason, (v) => !!v, 40, 250)) === "bye:hostStopped", String(await endReason()));
    // hostHandover 만 스스로 다시 건다(remote-logon-screen §4.5 (1) 3) — 그 밖 사유는 [다시 접속] 버튼만. 인계 쪽 단언은 사용자 net 에
    // ExitForLogonHandover 를 보낼 dev 도구 커맨드가 생기면 붙인다.
    await sleep(1_500);
    const autoAfterStop = await dom(viewer, '[data-gpv="remote-viewer-reconnecting"]');
    const buttonAfterStop = await dom(viewer, '[data-gpv="remote-viewer-reconnect"]');
    r.check("hostHandover 가 아닌 끝(bye:hostStopped)은 자동 재접속 없이 [다시 접속] 버튼만 나온다", !autoAfterStop && !!buttonAfterStop, `자동=${!!autoAfterStop} · 버튼=${!!buttonAfterStop}`);
    const ended3 = await poll(async () => lastSession(), (s) => s?.lines.at(-1)?.marker === "sessionEnd", 40, 250);
    r.check("호스트 쪽 [끊기] → 기록 파일 끝이 releaseAll · sessionEnd(hostStopped)", ended3?.lines.at(-2)?.marker === "releaseAll" && ended3.lines.at(-1).reason === "hostStopped", J(ended3?.lines.slice(-2)));
    // 끊긴 접속에서 시작한 전송은 실패로 끝나지 않고 재접속을 기다린다(remote-file-transfer-design §12 ③) — 파일 창의 스토어로 실제 경로를
    // 탄다. 엔진이 끊김을 "그 파일의 확인 실패"로 세면 기다림 줄이 안 나온다. X 를 누르면 기다리기가 멈춘다(5초 탐침 타이머도 같이).
    if (r.check("끊기기 전에 다시 연 파일 창이 살아 있다", !!fileWindow)) {
      const { host, local } = makeFileDirs();
      writeFileSync(join(local, "while-cut.bin"), randomBytes(10_000));
      const awaitingRow = () => dom(fileWindow, '[data-gpv="fm-transfer-awaiting-reconnect"]');
      const enqueued = await fileWindow
        .eval(`(async () => { const { useFileTransfers } = await import("/src/stores/fileTransfers.ts");
          useFileTransfers.getState().enqueue("upload", [{ path: ${J(join(local, "while-cut.bin"))}, isDir: false }], ${J(host)}); return true; })()`)
        .catch((e) => e.message);
      const waiting = await poll(awaitingRow, (v) => !!v, 60, 250);
      const cutJob = await fileWindow.eval(`(async () => { const { useFileTransfers } = await import("/src/stores/fileTransfers.ts");
        const j = useFileTransfers.getState().jobs.at(-1); return j ? { status: j.status, summary: j.summary, error: j.error, awaiting: j.awaitingReconnect } : null; })()`);
      r.check(
        "끊긴 접속에서 시작한 전송은 실패가 아니라 '다시 연결되면 이어서 전송'으로 기다린다(요약 disconnected · 실패 0) — 파일은 가지 않았다",
        !!waiting && cutJob?.awaiting === true && cutJob.summary?.disconnected === true && cutJob.summary.failed === 0 && !existsSync(join(host, "while-cut.bin")),
        `올림=${enqueued} · ${J(cutJob)}`,
      );
      await click(fileWindow, '[data-gpv="fm-transfer-awaiting-reconnect"] button');
      const stopped = await poll(awaitingRow, (v) => v === null, 20, 250);
      r.check("기다림 줄의 X 를 누르면 기다리기가 멈추고 [이어서 전송] 버튼은 남는다", stopped === null && !!(await dom(fileWindow, '[data-gpv="fm-transfer-resume"]')), J(stopped));
    }
    await main.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    const addAfterSession =await callIn(main, "remote_host_peer_add", { viewerId: myViewerId, name: "gpv74-after-session", allowControl: true });
    r.check("제어 세션이 끝난 직후에도 [기기 추가]는 거부된다(BUSY — 10분)", addAfterSession.ok === false && addAfterSession.code === "BUSY",
      addAfterSession.ok ? "통과!" : `${addAfterSession.code}`);

    // ════ 승인 거절(그 전에: 승인 대기 중 메인 창을 다시 불러도 모달이 되살아난다) ════
    await click(viewer, '[data-gpv="remote-viewer-reconnect"]');
    const modal4 = await waitApproval();
    if (!r.check("다시 접속 → 승인 모달", !!modal4)) return;
    await main._send("Page.reload", {});
    await sleep(500);
    const revived = await poll(() => dom(main, '[data-gpv="remote-approval"]'), (v) => !!v, 120, 250);
    if (!r.check("승인 대기 중 메인 창을 다시 불러도 같은 요청의 승인 모달이 되살아난다(이벤트가 아니라 remote_host_status 의 미결 요청으로)",
      !!revived && revived.data.requestId === modal4.data.requestId, `${J(modal4.data.requestId)} → ${J(revived?.data.requestId)}`)) return;
    // 승인 대기가 0.5초 넘게 살아 있어야 창이 JSON 메시지의 바이트를 한 번은 돌려준다(250ms 묶음)
    await sleep(1000);
    r.check("[거절]은 기다리지 않고 눌린다", await decide("reject", 4));
    r.check("거절 → 뷰어 창에 사유(denied:rejected)", (await poll(endReason, (v) => !!v, 40, 250)) === "denied:rejected", String(await endReason()));
    const rejectedConnect = lastConnect();
    const book = await poll(async () => viewerConnects().get(rejectedConnect?.seq), (c) => c?.finished !== undefined, 40, 250);
    r.check(
      "영상이 한 장도 안 온 접속(거절)에서도 창이 받은 JSON 메시지의 바이트를 돌려줬다(window finished > 0 — 안 돌려주면 8MiB 장부에 쌓이기만 한다)",
      book?.finished > 0 && book.finished <= book.sent,
      J(book),
    );
    r.check("거절된 접속은 세션이 아니다(가짜 도우미의 기록에 세션이 늘지 않았다)", fakeSessions().length === sessionsBefore + 1, `세션 ${fakeSessions().length}개`);
    const audit = await callIn(main, "remote_host_audit_tail", { limit: 50 });
    const kinds = audit.ok ? audit.r.map((e) => e.kind) : [];
    // 보기 전용은 첫 접속 ①과 결함 주입 접속 둘이다 — 주입 접속을 건너뛴 회차(드라이버가 주입 파일을 안 줌)는 하나 적다
    const viewSessions = faultFile ? 3 : 2;
    r.check(
      `호스트 접속 기록: 기기 추가 · 세션 시작 ${viewSessions + 2} · 세션 종료 ${viewSessions + 2}(보기 ${viewSessions} · 제어 2)이 남았다`,
      kinds.filter((k) => k === "sessionStarted").length === viewSessions + 2 && kinds.filter((k) => k === "sessionEnded").length === viewSessions + 2 && kinds.includes("peerAdded") &&
        audit.r.filter((e) => e.kind === "sessionStarted").map((e) => e.permission).sort().join() === ["control", "control", ...Array(viewSessions).fill("view")].join(),
      J(kinds),
    );
    r.skip("승인 거절이 호스트 접속 기록에 한 줄", "접속 기록(RemoteAuditEvent)에 거절 종류가 아직 없다 — 설계 §5.7 의 항목 목록에도 빠져 있다(§12.3 ③ 표와 어긋남)");

    // ════ 미등록 — 기기를 지운 뒤 접속 ════
    const removed = await callIn(main, "remote_host_peer_remove", { viewerId: myViewerId });
    r.check("기기 삭제(내리는 변경)는 제어 세션 직후에도 된다", removed.ok, removed.ok ? "" : `${removed.code} ${removed.message}`);
    await click(viewer, '[data-gpv="remote-viewer-reconnect"]');
    r.check("삭제된 기기로 접속 → 뷰어 창에 '호스트가 이 기기를 모른다'(unknownToHost) — 승인 모달도 30초 대기도 없이",
      (await poll(endReason, (v) => !!v, 60, 250)) === "unknownToHost" && (await dom(main, '[data-gpv="remote-approval"]')) === null, String(await endReason()));
    const audit2 = await poll(() => callIn(main, "remote_host_audit_tail", { limit: 50 }), (a) => a.ok && a.r.some((e) => e.kind === "unknownKeyRefused"), 40, 500);
    r.check("호스트 접속 기록에 미등록 키 거절이 건수로 남는다", audit2.ok && audit2.r.some((e) => e.kind === "unknownKeyRefused" && e.count >= 1) && audit2.r.some((e) => e.kind === "peerRemoved"),
      J(audit2.ok ? audit2.r.slice(0, 3) : audit2.message).slice(0, 260));

    // 로그: 정상 접속 · 끊기에서 창이 프레임을 가져가지 않아 버려진 것이 무더기로 나오지 않는다
    const dropped = [...appLog().matchAll(/dropped (\d+) queued messages the viewer window never took/g)].map((m) => Number(m[1]));
    r.check("앱 로그: '창이 가져가지 않아 버린 메시지'가 무더기로 나오지 않는다(접속마다 가는 중이던 몇 건까지)", dropped.every((n) => n <= 8), J(dropped));
    const blocked = (appLog().match(/window command blocked: /g) || []).length;
    r.check("앱 로그: 뷰어 창의 거절된 커맨드가 기록된다([remote-viewer] window command blocked)", blocked >= 3, `${blocked}줄`);
  } finally {
    // 무엇이 남았든 거둔다 — 이 앱의 다음 스위트가 원격 창 · 수신 · 프로브를 물려받지 않게.
    giveProbeJob({ done: true });
    viewer?.close();
    fileWindow?.close();
    await main.eval(RELEASE_CHANNEL_FETCH).catch(() => {});
    await main.eval(`window.__gpv74Approval?.observer.disconnect()`).catch(() => {});
    await main.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`).catch(() => {});
    for (const [cmd, args] of [
      ["term_close", { termId: TERM_ID }],
      ["browser_close", { browserId: BROWSER_ID }],
      ["remote_viewer_close_window", {}],
      ["remote_host_config_set", { patch: { enabled: false } }],
      ...(myViewerId ? [["remote_host_peer_remove", { viewerId: myViewerId }]] : []),
      ...(hostId ? [["remote_viewer_forget_host", { hostId }]] : []),
    ]) {
      await main.try(cmd, args);
    }
    // 위에서 메인 창을 한 번 다시 불렀다 — 다음 스위트가 덜 뜬 창(dev 훅 · Monaco 프리로드 전)을 만나지 않게 러너의 시작 대기와 같은 것을 기다린다.
    if (!prod) await poll(() => main.eval("!!window.__gpv && !!window.__monaco").catch(() => false), (v) => v === true, 60, 500);
    // 외부 페이지의 /job 연결이 열린 채일 수 있다 — 기다리지 않고 끊는다.
    server.close();
    server.closeAllConnections?.();
    rmSync(scratch, { recursive: true, force: true });
    for (const dir of [fileDirs.host, fileDirs.local]) if (dir) rmSync(dir, { recursive: true, force: true });
    if (existsSync(hostPidFile)) {
      // 호스트 net 프로세스는 앱이 끝날 때까지 남는다(상태 조회에 답한다) — 내려가야 하는 것은 수신과 세션이다.
      const off = await poll(() => callIn(main, "remote_host_status"), (s) => s.ok && !s.r.enabled && !s.r.listening && s.r.session === null, 40, 250);
      r.check(
        "정리: 수신이 꺼졌고 남은 세션 · 뷰어 창이 없다",
        off.ok && off.r.enabled === false && off.r.listening === false && off.r.session === null &&
          (await poll(viewerWindowGone, (v) => v === true, 40, 100)) === true,
        off.ok ? `enabled=${off.r.enabled} listening=${off.r.listening} session=${J(off.r.session)}` : off.message,
      );
    }
  }
}
